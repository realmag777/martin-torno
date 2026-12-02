//! Anviz TC_B wire protocol (as described in the manufacturer's
//! "TC_B Communication Protocol User Manual"): frames, checksum and the user
//! records of the terminal. Pure functions; no sockets here.
//!
//! Request:  STX 0xA5 | CH (4, device id) | CMD | LEN (2) | DATA | CRC16 (L, H)
//! Response: STX 0xA5 | CH (4) | ACK = CMD + 0x80 | RET | LEN (2) | DATA | CRC16

use std::fmt;

pub const STX: u8 = 0xA5;
/// A response has STX, CH, ACK, RET and LEN before the data.
pub const RESPONSE_HEADER: usize = 9;
const CRC_LEN: usize = 2;

// Commands used by this program.
pub const CMD_CONNECT_AUTH: u8 = 0x04;
pub const CMD_GET_SERIAL: u8 = 0x24;
pub const CMD_GET_CONFIG_1: u8 = 0x30;
pub const CMD_GET_RECORDS_INFO: u8 = 0x3C;
pub const CMD_GET_MODEL: u8 = 0x48;

pub const RET_SUCCESS: u8 = 0x00;
pub const RET_FAIL: u8 = 0x01;
pub const RET_FULL: u8 = 0x04;
pub const RET_EMPTY: u8 = 0x05;
pub const RET_NO_USER: u8 = 0x06;
pub const RET_TIME_OUT: u8 = 0x08;
pub const RET_USER_OCCUPIED: u8 = 0x0A;
pub const RET_FINGER_OCCUPIED: u8 = 0x0B;
pub const RET_LOCKED: u8 = 0x0F;

/// Meaning of the RET byte, in the manual's words.
pub fn ret_name(ret: u8) -> &'static str {
    match ret {
        RET_SUCCESS => "ACK_SUCCESS",
        RET_FAIL => "ACK_FAIL",
        RET_FULL => "ACK_FULL (user limit reached)",
        RET_EMPTY => "ACK_EMPTY (no users)",
        RET_NO_USER => "ACK_NO_USER (no such user)",
        RET_TIME_OUT => "ACK_TIME_OUT",
        RET_USER_OCCUPIED => "ACK_USER_OCCUPIED (user already exists)",
        RET_FINGER_OCCUPIED => "ACK_FINGER_OCCUPIED",
        RET_LOCKED => "ACK_LOCKED",
        _ => "unknown return code",
    }
}

/// Lookup table of the checksum, built at compile time.
const CRC_TABLE: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut index = 0;
    while index < 256 {
        let mut crc = index as u16;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 };
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
};

/// CRC-16 used by the protocol: reflected polynomial 0x8408, initial value
/// 0xFFFF, no final XOR.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for byte in data {
        crc ^= *byte as u16;
        crc = (crc >> 8) ^ CRC_TABLE[(crc & 0xFF) as usize];
    }
    crc
}

/// Build a command frame.
pub fn build_request(device_id: u32, cmd: u8, data: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(8 + data.len() + CRC_LEN);
    frame.push(STX);
    frame.extend_from_slice(&device_id.to_be_bytes());
    frame.push(cmd);
    frame.extend_from_slice(&(data.len() as u16).to_be_bytes());
    frame.extend_from_slice(data);
    let crc = crc16(&frame);
    frame.push((crc & 0xFF) as u8);
    frame.push((crc >> 8) as u8);
    frame
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub device_id: u32,
    /// The acknowledged command (ACK - 0x80).
    pub cmd: u8,
    pub ret: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// More bytes are needed; the value is the total frame length when known.
    Incomplete(Option<usize>),
    BadStart(u8),
    BadChecksum { expected: u16, found: u16 },
    /// The ACK byte has no 0x80 bit, so this is not a response.
    NotAResponse(u8),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::Incomplete(_) => write!(f, "incomplete frame"),
            FrameError::BadStart(byte) => write!(f, "frame does not start with 0xA5 (got 0x{byte:02X})"),
            FrameError::BadChecksum { expected, found } => {
                write!(f, "bad checksum (expected 0x{expected:04X}, found 0x{found:04X})")
            }
            FrameError::NotAResponse(byte) => write!(f, "not a response frame (ACK byte 0x{byte:02X})"),
        }
    }
}

/// Total length of the response frame that starts at `buffer[0]`, once its
/// header has arrived.
pub fn response_len(buffer: &[u8]) -> Option<usize> {
    if buffer.len() < RESPONSE_HEADER {
        return None;
    }
    let data_len = u16::from_be_bytes([buffer[7], buffer[8]]) as usize;
    Some(RESPONSE_HEADER + data_len + CRC_LEN)
}

/// Parse one response frame from the start of `buffer`.
pub fn parse_response(buffer: &[u8]) -> Result<Response, FrameError> {
    if let Some(first) = buffer.first() {
        if *first != STX {
            return Err(FrameError::BadStart(*first));
        }
    }
    let Some(total) = response_len(buffer) else {
        return Err(FrameError::Incomplete(None));
    };
    if buffer.len() < total {
        return Err(FrameError::Incomplete(Some(total)));
    }
    let body = &buffer[..total - CRC_LEN];
    let expected = crc16(body);
    let found = u16::from_le_bytes([buffer[total - 2], buffer[total - 1]]);
    if expected != found {
        return Err(FrameError::BadChecksum { expected, found });
    }
    let ack = buffer[5];
    if ack & 0x80 == 0 {
        return Err(FrameError::NotAResponse(ack));
    }
    Ok(Response {
        device_id: u32::from_be_bytes([buffer[1], buffer[2], buffer[3], buffer[4]]),
        cmd: ack & 0x7F,
        ret: buffer[6],
        data: buffer[RESPONSE_HEADER..total - CRC_LEN].to_vec(),
    })
}

/// Build a response frame. Used by the built-in terminal simulator and tests.
pub fn build_response(device_id: u32, cmd: u8, ret: u8, data: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(RESPONSE_HEADER + data.len() + CRC_LEN);
    frame.push(STX);
    frame.extend_from_slice(&device_id.to_be_bytes());
    frame.push(cmd | 0x80);
    frame.push(ret);
    frame.extend_from_slice(&(data.len() as u16).to_be_bytes());
    frame.extend_from_slice(data);
    let crc = crc16(&frame);
    frame.push((crc & 0xFF) as u8);
    frame.push((crc >> 8) as u8);
    frame
}

/// The three user record formats of the protocol. Which one a terminal
/// speaks depends on its hardware platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Commands 0x42 / 0x43: 27-byte records, 3-byte card number.
    Basic27,
    /// Commands 0x72 / 0x73, ANSI names: 30-byte records.
    Ext30,
    /// Commands 0x72 / 0x73, Unicode names: 40-byte records.
    Ext40,
    /// Commands 0x22 / 0x23 ("761 platform"): 84-byte records.
    P761,
}

impl Layout {
    pub fn record_len(self) -> usize {
        match self {
            Layout::Basic27 => 27,
            Layout::Ext30 => 30,
            Layout::Ext40 => 40,
            Layout::P761 => 84,
        }
    }

    pub fn download_cmd(self) -> u8 {
        match self {
            Layout::Basic27 => 0x42,
            Layout::Ext30 | Layout::Ext40 => 0x72,
            Layout::P761 => 0x22,
        }
    }

    pub fn upload_cmd(self) -> u8 {
        match self {
            Layout::Basic27 => 0x43,
            Layout::Ext30 | Layout::Ext40 => 0x73,
            Layout::P761 => 0x23,
        }
    }

    /// Largest number of records in one package.
    pub fn max_records(self) -> u8 {
        match self {
            Layout::Basic27 | Layout::Ext30 => 12,
            Layout::Ext40 => 8,
            Layout::P761 => 6,
        }
    }

    /// Byte ranges and offsets inside a record: (card, name, group, fp status).
    fn fields(self) -> (std::ops::Range<usize>, std::ops::Range<usize>, usize, std::ops::Range<usize>) {
        match self {
            Layout::Basic27 => (8..11, 11..21, 22, 24..26),
            Layout::Ext30 => (8..12, 12..22, 23, 25..27),
            Layout::Ext40 => (8..12, 12..32, 33, 35..37),
            Layout::P761 => (8..12, 12..76, 77, 79..81),
        }
    }

    fn unicode_name(self) -> bool {
        matches!(self, Layout::Ext40 | Layout::P761)
    }
}

/// Access group meaning "normal close": the door never opens for the user.
/// The card and the fingerprints stay on the terminal.
pub const GROUP_CLOSED: u8 = 0;
/// Access group meaning "normal open": no time restriction.
pub const GROUP_OPEN: u8 = 1;

/// One user as stored on the terminal. The raw bytes are kept, so writing a
/// record back changes nothing except what was changed on purpose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRecord {
    pub layout: Layout,
    pub raw: Vec<u8>,
}

impl UserRecord {
    pub fn parse(layout: Layout, raw: &[u8]) -> Option<UserRecord> {
        if raw.len() != layout.record_len() {
            return None;
        }
        Some(UserRecord { layout, raw: raw.to_vec() })
    }

    /// User id: five bytes, big endian.
    pub fn user_id(&self) -> u64 {
        self.raw[..5].iter().fold(0u64, |acc, b| (acc << 8) | *b as u64)
    }

    /// Card number; `None` when the field is all 0xFF ("no card").
    pub fn card(&self) -> Option<u64> {
        let (card, _, _, _) = self.layout.fields();
        let bytes = &self.raw[card];
        if bytes.iter().all(|b| *b == 0xFF) {
            return None;
        }
        Some(bytes.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64))
    }

    pub fn name(&self) -> String {
        let (_, name, _, _) = self.layout.fields();
        let bytes = &self.raw[name];
        if self.layout.unicode_name() {
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .take_while(|unit| *unit != 0 && *unit != 0xFFFF)
                .collect();
            String::from_utf16_lossy(&units).trim().to_string()
        } else {
            let end = bytes.iter().position(|b| *b == 0 || *b == 0xFF).unwrap_or(bytes.len());
            // Single-byte names: Western European code page.
            encoding_rs::WINDOWS_1252.decode(&bytes[..end]).0.trim().to_string()
        }
    }

    pub fn group(&self) -> u8 {
        let (_, _, group, _) = self.layout.fields();
        self.raw[group]
    }

    /// The door opens for this user (any group other than "normal close").
    pub fn enabled(&self) -> bool {
        self.group() != GROUP_CLOSED
    }

    /// The same record with another access group.
    pub fn with_group(&self, group: u8) -> UserRecord {
        let (_, _, offset, _) = self.layout.fields();
        let mut raw = self.raw.clone();
        raw[offset] = group;
        UserRecord { layout: self.layout, raw }
    }

    /// The record as it must be sent in an upload command. The manual states
    /// that the fingerprint enrolment status is "constant zero" on upload.
    pub fn upload_bytes(&self) -> Vec<u8> {
        let (_, _, _, fp) = self.layout.fields();
        let mut raw = self.raw.clone();
        for byte in &mut raw[fp] {
            *byte = 0;
        }
        raw
    }

    /// A new user record: card and name set, no password, group "normal
    /// open", ordinary user rights. Unused fields are 0xFF as the manual asks.
    pub fn new_user(layout: Layout, user_id: u64, card: Option<u64>, name: &str) -> UserRecord {
        let (card_range, name_range, group, fp) = layout.fields();
        let mut raw = vec![0xFFu8; layout.record_len()];
        let id = user_id.to_be_bytes();
        raw[..5].copy_from_slice(&id[3..8]);
        if let Some(card) = card {
            let width = card_range.len();
            let bytes = card.to_be_bytes();
            raw[card_range.clone()].copy_from_slice(&bytes[8 - width..]);
        }
        for byte in &mut raw[name_range.clone()] {
            *byte = 0;
        }
        if layout.unicode_name() {
            for (slot, unit) in raw[name_range].chunks_exact_mut(2).zip(name.encode_utf16()) {
                slot.copy_from_slice(&unit.to_be_bytes());
            }
        } else {
            let encoded = encoding_rs::WINDOWS_1252.encode(name).0;
            for (slot, byte) in raw[name_range].iter_mut().zip(encoded.iter()) {
                *slot = *byte;
            }
        }
        raw[group] = GROUP_OPEN;
        for byte in &mut raw[fp] {
            *byte = 0;
        }
        // Special info: bits 7-6 = 1 (ordinary user); bit 4 = 32-bit card.
        let last = layout.record_len() - 1;
        raw[last] = if card_range.len() == 4 { 0x50 } else { 0x40 };
        UserRecord { layout, raw }
    }
}

/// Split the data of a "download users" answer into records.
/// The first byte is the number of valid records.
pub fn parse_user_package(layout: Layout, data: &[u8]) -> Option<Vec<UserRecord>> {
    let count = *data.first()? as usize;
    let size = layout.record_len();
    if data.len() != 1 + count * size {
        return None;
    }
    Some(
        data[1..]
            .chunks_exact(size)
            .filter_map(|chunk| UserRecord::parse(layout, chunk))
            .collect(),
    )
}

/// Data of an upload command for one record.
pub fn upload_package(record: &UserRecord) -> Vec<u8> {
    let mut data = Vec::with_capacity(1 + record.raw.len());
    data.push(1);
    data.extend_from_slice(&record.upload_bytes());
    data
}

/// Data of the connection authentication command (0x04): 12 bytes of user
/// name (empty for non-iris terminals) and 12 bytes of password.
pub fn auth_package(password: &str) -> Vec<u8> {
    let mut data = vec![0u8; 24];
    for (slot, byte) in data[12..].iter_mut().zip(password.bytes()) {
        *slot = byte;
    }
    data
}

/// Counters from "Get Records Info" (0x3C): six 3-byte big-endian numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecordsInfo {
    pub users: u32,
    pub fingerprints: u32,
    pub passwords: u32,
    pub cards: u32,
    pub records: u32,
    pub new_records: u32,
}

pub fn parse_records_info(data: &[u8]) -> Option<RecordsInfo> {
    if data.len() < 18 {
        return None;
    }
    let number = |index: usize| -> u32 {
        let at = index * 3;
        ((data[at] as u32) << 16) | ((data[at + 1] as u32) << 8) | data[at + 2] as u32
    };
    Some(RecordsInfo {
        users: number(0),
        fingerprints: number(1),
        passwords: number(2),
        cards: number(3),
        records: number(4),
        new_records: number(5),
    })
}

/// Printable text from a fixed-width field (firmware version, model, serial).
pub fn ascii_field(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|b| **b != 0)
        .filter(|b| b.is_ascii_graphic() || **b == b' ')
        .map(|b| *b as char)
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    // The expected frames below were computed with an independent bit-by-bit
    // implementation of the checksum (no lookup table).

    #[test]
    fn checksum_matches_the_standard_check_value() {
        // CRC-16 with polynomial 0x8408 reflected, init 0xFFFF, no final XOR:
        // the catalogue check value for "123456789" is 0x6F91.
        assert_eq!(crc16(b"123456789"), 0x6F91);
        assert_eq!(crc16(b""), 0xFFFF);
    }

    #[test]
    fn request_frames_from_the_manual() {
        // "Get Device Configuration 1": STX, CH, 0x30, LEN 0x00 0x00, CRCL, CRCH.
        assert_eq!(build_request(1, 0x30, &[]), hex("A5 00 00 00 01 30 00 00 EA 0C"));
        // CH = 0 addresses any device.
        assert_eq!(build_request(0, 0x30, &[]), hex("A5 00 00 00 00 30 00 00 51 10"));
        // "Download User Data (Extended)": parameter 1 = start, 12 records.
        assert_eq!(build_request(1, 0x72, &[1, 12]), hex("A5 00 00 00 01 72 00 02 01 0C 23 6F"));
        // Device id is big endian.
        assert_eq!(&build_request(0x0102_0304, 0x30, &[])[1..5], &[1, 2, 3, 4]);
    }

    #[test]
    fn response_frames_from_the_manual() {
        // The manual's example for "Get Device Model code":
        // A5 00 00 00 01 C8 00 .. "TC400" 000 CRCL CRCH.
        let frame = hex("A5 00 00 00 01 C8 00 00 08 54 43 34 30 30 00 00 00 51 B0");
        let response = parse_response(&frame).unwrap();
        assert_eq!(response.device_id, 1);
        assert_eq!(response.cmd, CMD_GET_MODEL);
        assert_eq!(response.ret, RET_SUCCESS);
        assert_eq!(ascii_field(&response.data), "TC400");
        assert_eq!(build_response(1, 0x48, 0, b"TC400\0\0\0"), frame);

        // Failure: RET = ACK_FAIL, LEN = 0.
        let failed = parse_response(&hex("A5 00 00 00 01 F3 01 00 00 90 0C")).unwrap();
        assert_eq!((failed.cmd, failed.ret, failed.data.len()), (0x73, RET_FAIL, 0));
    }

    #[test]
    fn damaged_and_partial_frames_are_rejected() {
        let good = hex("A5 00 00 00 01 C8 00 00 08 54 43 34 30 30 00 00 00 51 B0");
        // Partial frames say how many bytes are expected.
        assert_eq!(parse_response(&good[..4]), Err(FrameError::Incomplete(None)));
        assert_eq!(parse_response(&good[..12]), Err(FrameError::Incomplete(Some(19))));
        assert_eq!(response_len(&good[..9]), Some(19));
        // One changed data byte breaks the checksum.
        let mut bad = good.clone();
        bad[10] ^= 0x01;
        assert!(matches!(parse_response(&bad), Err(FrameError::BadChecksum { .. })));
        // Wrong start byte.
        let mut bad = good.clone();
        bad[0] = 0x5A;
        assert_eq!(parse_response(&bad), Err(FrameError::BadStart(0x5A)));
        // A request echoed back is not a response.
        let echoed = build_request(1, 0x30, &[]);
        let mut padded = echoed.clone();
        padded.insert(6, 0);
        assert!(parse_response(&padded).is_err());
        // Extra bytes after a complete frame are ignored.
        let mut longer = good.clone();
        longer.extend_from_slice(&[0xA5, 0x00]);
        assert!(parse_response(&longer).is_ok());
    }

    /// A 30-byte record as the manual lays it out: id 1107, no password,
    /// card 3101480, name "ROMA ANA", department 1, group 1.
    fn ext30_record() -> Vec<u8> {
        let mut raw = vec![0u8; 30];
        raw[..5].copy_from_slice(&[0, 0, 0, 0x04, 0x53]); // 1107
        raw[5..8].copy_from_slice(&[0xFF, 0xFF, 0xFF]); // no password
        raw[8..12].copy_from_slice(&3_101_480u32.to_be_bytes());
        raw[12..20].copy_from_slice(b"ROMA ANA");
        raw[22] = 1; // department
        raw[23] = 1; // group: normal open
        raw[24] = 6; // attendance mode
        raw[25..27].copy_from_slice(&[0, 3]); // two fingerprints enrolled
        raw[27] = 0xFF;
        raw[29] = 0x50; // ordinary user, 32-bit card
        raw
    }

    #[test]
    fn extended_record_fields() {
        let record = UserRecord::parse(Layout::Ext30, &ext30_record()).unwrap();
        assert_eq!(record.user_id(), 1107);
        assert_eq!(record.card(), Some(3_101_480));
        assert_eq!(record.name(), "ROMA ANA");
        assert_eq!(record.group(), GROUP_OPEN);
        assert!(record.enabled());
        assert!(UserRecord::parse(Layout::Ext30, &[0u8; 29]).is_none());
    }

    #[test]
    fn disabling_changes_only_the_group_byte() {
        let record = UserRecord::parse(Layout::Ext30, &ext30_record()).unwrap();
        let closed = record.with_group(GROUP_CLOSED);
        assert!(!closed.enabled());
        let differing: Vec<usize> = (0..30).filter(|i| record.raw[*i] != closed.raw[*i]).collect();
        assert_eq!(differing, vec![23]);
        // Card, name and id survive; enabling restores the original bytes.
        assert_eq!(closed.card(), Some(3_101_480));
        assert_eq!(closed.name(), "ROMA ANA");
        assert_eq!(closed.with_group(1).raw, record.raw);
    }

    #[test]
    fn upload_zeroes_only_the_fingerprint_status() {
        let record = UserRecord::parse(Layout::Ext30, &ext30_record()).unwrap().with_group(GROUP_CLOSED);
        let package = upload_package(&record);
        assert_eq!(package.len(), 31);
        assert_eq!(package[0], 1);
        let sent = &package[1..];
        let differing: Vec<usize> = (0..30).filter(|i| record.raw[*i] != sent[*i]).collect();
        assert_eq!(differing, vec![26]);
        assert_eq!(&sent[25..27], &[0, 0]);
    }

    #[test]
    fn basic_and_unicode_layouts() {
        // 27-byte record: 3-byte card at 9-11, name at 12-21, group at 23.
        let mut raw = vec![0u8; 27];
        raw[4] = 7;
        raw[8..11].copy_from_slice(&[0x01, 0xE2, 0x40]); // 123456
        raw[11..15].copy_from_slice(b"LUIS");
        raw[22] = 2;
        let basic = UserRecord::parse(Layout::Basic27, &raw).unwrap();
        assert_eq!((basic.user_id(), basic.card(), basic.name().as_str(), basic.group()), (7, Some(123_456), "LUIS", 2));
        assert_eq!(basic.with_group(0).raw[22], 0);

        // 40-byte record: 20-byte UTF-16 name, group at byte 34.
        let mut raw = vec![0u8; 40];
        raw[4] = 9;
        raw[8..12].copy_from_slice(&[0xFF; 4]);
        for (slot, unit) in raw[12..32].chunks_exact_mut(2).zip("MUÑOZ".encode_utf16()) {
            slot.copy_from_slice(&unit.to_be_bytes());
        }
        raw[33] = 1;
        let unicode = UserRecord::parse(Layout::Ext40, &raw).unwrap();
        assert_eq!((unicode.user_id(), unicode.card(), unicode.name().as_str()), (9, None, "MUÑOZ"));
        assert!(unicode.enabled());
        assert_eq!(unicode.with_group(0).raw[33], 0);

        // 84-byte record of the 761 platform: group at byte 78.
        let mut raw = vec![0u8; 84];
        raw[4] = 3;
        raw[77] = 5;
        let p761 = UserRecord::parse(Layout::P761, &raw).unwrap();
        assert_eq!((p761.user_id(), p761.group()), (3, 5));
    }

    #[test]
    fn user_packages() {
        let one = ext30_record();
        let mut data = vec![2u8];
        data.extend_from_slice(&one);
        data.extend_from_slice(&one);
        let users = parse_user_package(Layout::Ext30, &data).unwrap();
        assert_eq!(users.len(), 2);
        // 121 bytes are 4 x 30 or 3 x 40: the record count decides.
        let ambiguous = vec![0u8; 121];
        let mut as_ext30 = ambiguous.clone();
        as_ext30[0] = 4;
        assert_eq!(parse_user_package(Layout::Ext30, &as_ext30).unwrap().len(), 4);
        assert!(parse_user_package(Layout::Ext40, &as_ext30).is_none());
        let mut as_ext40 = ambiguous;
        as_ext40[0] = 3;
        assert_eq!(parse_user_package(Layout::Ext40, &as_ext40).unwrap().len(), 3);
        assert!(parse_user_package(Layout::Ext30, &as_ext40).is_none());
        // A count that does not match the length is refused.
        data[0] = 3;
        assert!(parse_user_package(Layout::Ext30, &data).is_none());
        assert_eq!(parse_user_package(Layout::Ext30, &[0]).unwrap().len(), 0);
    }

    #[test]
    fn new_user_record() {
        let record = UserRecord::new_user(Layout::Ext30, 2001, Some(3_101_999), "NUEVA SOCIA EVA");
        assert_eq!(record.user_id(), 2001);
        assert_eq!(record.card(), Some(3_101_999));
        // The name field holds ten characters.
        assert_eq!(record.name(), "NUEVA SOCI");
        assert_eq!(record.group(), GROUP_OPEN);
        assert_eq!(&record.raw[5..8], &[0xFF, 0xFF, 0xFF]);
        assert_eq!(record.raw[29], 0x50);
        let no_card = UserRecord::new_user(Layout::Basic27, 5, None, "X");
        assert_eq!(no_card.card(), None);
        assert_eq!(no_card.raw[26], 0x40);
    }

    #[test]
    fn records_info_and_auth_packages() {
        let data = hex("00 00 3C 00 00 50 00 00 02 00 00 37 00 12 D6 00 00 0A");
        let info = parse_records_info(&data).unwrap();
        assert_eq!((info.users, info.fingerprints, info.passwords, info.cards, info.records, info.new_records), (60, 80, 2, 55, 4822, 10));
        assert!(parse_records_info(&data[..17]).is_none());

        let auth = auth_package("12345");
        assert_eq!(auth.len(), 24);
        assert!(auth[..12].iter().all(|b| *b == 0));
        assert_eq!(&auth[12..17], b"12345");
        assert!(auth[17..].iter().all(|b| *b == 0));
    }
}
