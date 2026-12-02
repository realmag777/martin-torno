//! Machine fingerprint: three identifiers that survive reboots and reinstalls
//! of the program.
//!
//! * `machine_guid`  - HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid
//! * `board_serial`  - baseboard serial number from the SMBIOS table (the same
//!   value WMI reports as `Win32_BaseBoard.SerialNumber`; read directly so the
//!   program does not depend on the WMI service being healthy)
//! * `disk_serial`   - serial number of the physical disk that holds the
//!   system volume; falls back to the volume serial number

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineParts {
    pub machine_guid: String,
    pub board_serial: String,
    pub disk_serial: String,
}

/// Read the fingerprint of the current computer. Parts that cannot be read are
/// left empty; activation tolerates one differing part.
pub fn read_machine_parts() -> MachineParts {
    imp::read()
}

/// Extract the baseboard serial number from a raw SMBIOS table
/// (the payload that follows the `RawSMBIOSData` header).
pub fn board_serial_from_smbios(table: &[u8]) -> Option<String> {
    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let kind = table[pos];
        let len = table[pos + 1] as usize;
        if len < 4 || pos + len > table.len() {
            return None;
        }
        // The string area follows the formatted area and ends with a double NUL.
        let strings_start = pos + len;
        let mut end = strings_start;
        loop {
            if end + 1 >= table.len() {
                return None;
            }
            if table[end] == 0 && table[end + 1] == 0 {
                break;
            }
            end += 1;
        }
        if kind == 2 && len > 0x07 {
            let index = table[pos + 0x07] as usize;
            if index == 0 {
                return None;
            }
            let strings = &table[strings_start..end];
            let found = strings
                .split(|b| *b == 0)
                .nth(index - 1)
                .map(|s| String::from_utf8_lossy(s).trim().to_string());
            return found.filter(|s| !s.is_empty());
        }
        // End-of-table structure.
        if kind == 127 {
            return None;
        }
        pos = end + 2;
    }
    None
}

#[cfg(windows)]
mod imp {
    use super::{board_serial_from_smbios, MachineParts};
    use std::ffi::c_void;
    use std::ptr;

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const OPEN_EXISTING: u32 = 3;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    /// 'RSMB' as a firmware table provider signature.
    const RSMB: u32 = 0x5253_4D42;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemFirmwareTable(
            provider: u32,
            table_id: u32,
            buffer: *mut u8,
            buffer_size: u32,
        ) -> u32;
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *const c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: Handle,
        ) -> Handle;
        fn DeviceIoControl(
            device: Handle,
            io_control_code: u32,
            in_buffer: *const c_void,
            in_buffer_size: u32,
            out_buffer: *mut c_void,
            out_buffer_size: u32,
            bytes_returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetVolumeInformationW(
            root_path_name: *const u16,
            volume_name_buffer: *mut u16,
            volume_name_size: u32,
            volume_serial_number: *mut u32,
            maximum_component_length: *mut u32,
            file_system_flags: *mut u32,
            file_system_name_buffer: *mut u16,
            file_system_name_size: u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn machine_guid() -> String {
        use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
        use winreg::RegKey;
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(
                "SOFTWARE\\Microsoft\\Cryptography",
                KEY_READ | KEY_WOW64_64KEY,
            )
            .and_then(|key| key.get_value::<String, _>("MachineGuid"))
            .unwrap_or_default()
    }

    fn board_serial() -> String {
        // SAFETY: the first call asks for the required size, the second fills a
        // buffer of exactly that size.
        unsafe {
            let size = GetSystemFirmwareTable(RSMB, 0, ptr::null_mut(), 0);
            if size < 8 {
                return String::new();
            }
            let mut buf = vec![0u8; size as usize];
            let written = GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr(), size);
            if written < 8 || written as usize > buf.len() {
                return String::new();
            }
            // RawSMBIOSData header: 4 bytes of version info + u32 table length.
            let table_len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
            let end = (8 + table_len).min(written as usize);
            board_serial_from_smbios(&buf[8..end]).unwrap_or_default()
        }
    }

    fn system_drive() -> String {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        let drive = drive.trim().trim_end_matches('\\').to_string();
        if drive.len() == 2 && drive.ends_with(':') {
            drive
        } else {
            "C:".to_string()
        }
    }

    fn physical_disk_serial(drive: &str) -> Option<String> {
        let path = wide(&format!("\\\\.\\{}", drive));
        // SAFETY: plain Win32 calls with buffers owned by this function. The
        // device is opened with zero access rights, which needs no elevation.
        unsafe {
            let handle = CreateFileW(
                path.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE || handle.is_null() {
                return None;
            }
            // STORAGE_PROPERTY_QUERY { StorageDeviceProperty = 0,
            // PropertyStandardQuery = 0, AdditionalParameters[1] }.
            let query = [0u8; 12];
            let mut out = vec![0u8; 4096];
            let mut returned = 0u32;
            let ok = DeviceIoControl(
                handle,
                IOCTL_STORAGE_QUERY_PROPERTY,
                query.as_ptr() as *const c_void,
                query.len() as u32,
                out.as_mut_ptr() as *mut c_void,
                out.len() as u32,
                &mut returned,
                ptr::null_mut(),
            );
            CloseHandle(handle);
            if ok == 0 || (returned as usize) < 28 {
                return None;
            }
            // STORAGE_DEVICE_DESCRIPTOR.SerialNumberOffset is the u32 at byte 24.
            let offset = u32::from_le_bytes([out[24], out[25], out[26], out[27]]) as usize;
            if offset == 0 || offset >= returned as usize {
                return None;
            }
            let tail = &out[offset..returned as usize];
            let end = tail.iter().position(|b| *b == 0).unwrap_or(tail.len());
            let serial = String::from_utf8_lossy(&tail[..end]).trim().to_string();
            if serial.is_empty() {
                None
            } else {
                Some(serial)
            }
        }
    }

    fn volume_serial(drive: &str) -> Option<String> {
        let root = wide(&format!("{}\\", drive));
        let mut serial = 0u32;
        // SAFETY: only the serial number out-pointer is requested.
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                ptr::null_mut(),
                0,
                &mut serial,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
            )
        };
        if ok == 0 {
            None
        } else {
            Some(format!("VOL-{:08X}", serial))
        }
    }

    fn disk_serial() -> String {
        let drive = system_drive();
        physical_disk_serial(&drive)
            .or_else(|| volume_serial(&drive))
            .unwrap_or_default()
    }

    pub fn read() -> MachineParts {
        MachineParts {
            machine_guid: machine_guid(),
            board_serial: board_serial(),
            disk_serial: disk_serial(),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::MachineParts;

    /// The program targets Windows only; other systems get an empty
    /// fingerprint so the pure logic can still be unit-tested there.
    pub fn read() -> MachineParts {
        MachineParts::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build one SMBIOS structure: formatted area plus its string set.
    fn structure(kind: u8, formatted_tail: &[u8], strings: &[&str]) -> Vec<u8> {
        let mut out = vec![kind, (4 + formatted_tail.len()) as u8, 0, 0];
        out.extend_from_slice(formatted_tail);
        if strings.is_empty() {
            out.extend_from_slice(&[0, 0]);
        } else {
            for s in strings {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            out.push(0);
        }
        out
    }

    #[test]
    fn finds_baseboard_serial_after_other_structures() {
        let mut table = structure(0, &[1, 2, 0, 0, 3], &["Vendor", "1.0", "01/01/2020"]);
        // Type 2: manufacturer=1, product=2, version=3, serial=4.
        table.extend(structure(2, &[1, 2, 3, 4], &["ACME", "B450", "Rev 1", " SN-12345 "]));
        table.extend(structure(127, &[], &[]));
        assert_eq!(board_serial_from_smbios(&table).as_deref(), Some("SN-12345"));
    }

    #[test]
    fn missing_serial_string_gives_none() {
        let mut table = structure(2, &[1, 2, 3, 0], &["ACME", "B450", "Rev 1"]);
        table.extend(structure(127, &[], &[]));
        assert_eq!(board_serial_from_smbios(&table), None);
    }

    #[test]
    fn truncated_table_does_not_panic() {
        assert_eq!(board_serial_from_smbios(&[2, 8, 0]), None);
        assert_eq!(board_serial_from_smbios(&[2, 200, 0, 0, 1]), None);
        assert_eq!(board_serial_from_smbios(&[]), None);
    }
}
