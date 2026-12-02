//! Small Windows helpers: error dialog, single instance, default browser,
//! autostart entry.

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

type Handle = *mut c_void;

const MB_OK: u32 = 0x0;
const MB_ICONERROR: u32 = 0x10;
const MB_SETFOREGROUND: u32 = 0x1_0000;
const ERROR_ALREADY_EXISTS: u32 = 183;
const SW_SHOWNORMAL: i32 = 1;

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: Handle, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16) -> Handle;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: Handle) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: Handle,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show_cmd: i32,
    ) -> isize;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Modal error window. The program has no console, so this is the only way
/// to tell the user why it did not start.
pub fn error_box(text: &str) {
    // Development builds stay silent: the reason is in the log, and a modal
    // window must not pop up on the developer's desktop during test runs.
    if cfg!(debug_assertions) {
        log::error!("startup error (dialog suppressed in debug build): {text}");
        return;
    }
    let text = wide(text);
    let caption = wide("Sparta Gym");
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// Holds the named mutex that marks the running instance.
pub struct InstanceGuard {
    handle: Handle,
}

// The handle is only closed on drop; it is never used from two threads.
unsafe impl Send for InstanceGuard {}
unsafe impl Sync for InstanceGuard {}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateMutexW and is closed once.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

pub enum Instance {
    /// This process is the first one.
    First(InstanceGuard),
    /// Another copy is already running.
    AlreadyRunning,
}

/// Claim the single-instance mutex for the current Windows session.
pub fn claim_single_instance(name: &str) -> Instance {
    let wide_name = wide(&format!("Local\\{name}"));
    // SAFETY: the name is NUL-terminated; GetLastError is read right after.
    unsafe {
        let handle = CreateMutexW(ptr::null(), 0, wide_name.as_ptr());
        let last_error = GetLastError();
        if handle.is_null() {
            // Cannot create the mutex at all: do not block the start.
            return Instance::First(InstanceGuard { handle });
        }
        if last_error == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            return Instance::AlreadyRunning;
        }
        Instance::First(InstanceGuard { handle })
    }
}

/// Open a URL in the default browser.
pub fn open_browser(url: &str) {
    let operation = wide("open");
    let target = wide(url);
    // SAFETY: NUL-terminated strings that outlive the call.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result <= 32 {
        log::warn!("cannot open the browser at {url} (ShellExecute code {result})");
    }
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "SpartaGym";

/// Add or remove the autostart entry of the current user so that it matches
/// the `autostart` setting and points at the current location of the exe.
pub fn apply_autostart(enabled: bool, exe: &Path) {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = match hkcu.open_subkey_with_flags(RUN_KEY, KEY_READ | KEY_WRITE) {
        Ok(key) => key,
        Err(err) => {
            log::warn!("autostart: cannot open the Run key: {err}");
            return;
        }
    };
    let current: Option<String> = key.get_value(RUN_VALUE).ok();
    if enabled {
        let wanted = format!("\"{}\"", exe.display());
        if current.as_deref() != Some(wanted.as_str()) {
            match key.set_value(RUN_VALUE, &wanted) {
                Ok(()) => log::info!("autostart: entry written"),
                Err(err) => log::warn!("autostart: cannot write the entry: {err}"),
            }
        }
    } else if current.is_some() {
        match key.delete_value(RUN_VALUE) {
            Ok(()) => log::info!("autostart: entry removed"),
            Err(err) => log::warn!("autostart: cannot remove the entry: {err}"),
        }
    }
}
