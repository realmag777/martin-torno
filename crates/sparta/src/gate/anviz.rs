//! `anviz_tcp` driver: Anviz terminals over TCP (default port 5010).
//!
//! Disabling a user: the user's access group is set to 0. The manual defines
//! group 0 as "normal close" and group 1 as "normal open"; groups 2-16 are
//! bound to time zones. A user in group 0 is never let in, while the user
//! record, the card number and the fingerprint templates stay on the
//! terminal. Enabling puts the user back into the group it had before
//! (group 1 when that is not known).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use super::protocol::{self, Layout, Response, UserRecord, GROUP_CLOSED, GROUP_OPEN};
use super::{DeviceInfo, GateDriver, GateError, GateUser};
use crate::settings;

/// Upper bound of download rounds; far above any real user count.
const MAX_PACKAGES: usize = 4000;

pub struct AnvizTcp {
    address: String,
    device_id: u32,
    password: String,
    timeout: Duration,
    stream: Option<TcpStream>,
    layout: Option<Layout>,
    /// Records from the last download, by user id.
    cache: HashMap<String, UserRecord>,
    /// Group to give back when a user is enabled again.
    restore_groups: HashMap<String, u8>,
}

impl AnvizTcp {
    pub fn new(gate: &settings::Gate, restore_groups: HashMap<String, u8>) -> AnvizTcp {
        AnvizTcp {
            address: format!("{}:{}", gate.ip.trim(), gate.port),
            device_id: gate.device_id,
            password: gate.comm_password.clone(),
            timeout: Duration::from_millis(gate.timeout_ms.max(200)),
            stream: None,
            layout: None,
            cache: HashMap::new(),
            restore_groups,
        }
    }

    fn offline(&mut self, text: String) -> GateError {
        // A broken connection is dropped so that the next call reconnects.
        self.stream = None;
        GateError::Offline(text)
    }

    fn open(&mut self) -> Result<(), GateError> {
        let address: SocketAddr = self
            .address
            .to_socket_addrs()
            .map_err(|e| GateError::Config(format!("bad address {}: {e}", self.address)))?
            .next()
            .ok_or_else(|| GateError::Config(format!("bad address {}", self.address)))?;
        let stream = TcpStream::connect_timeout(&address, self.timeout)
            .map_err(|e| GateError::Offline(format!("{}: {e}", self.address)))?;
        stream.set_read_timeout(Some(self.timeout)).ok();
        stream.set_write_timeout(Some(self.timeout)).ok();
        stream.set_nodelay(true).ok();
        self.stream = Some(stream);
        Ok(())
    }

    /// Send a command and read its answer frame.
    fn transact(&mut self, cmd: u8, data: &[u8]) -> Result<Response, GateError> {
        if self.stream.is_none() {
            self.connect()?;
        }
        let request = protocol::build_request(self.device_id, cmd, data);
        let result = {
            let stream = self.stream.as_mut().expect("connected");
            exchange(stream, &request)
        };
        let response = match result {
            Ok(response) => response,
            Err(text) => return Err(self.offline(text)),
        };
        if response.cmd != (cmd & 0x7F) {
            return Err(GateError::Device(format!(
                "answer to command 0x{:02X} instead of 0x{cmd:02X}",
                response.cmd
            )));
        }
        Ok(response)
    }

    /// Like `transact`, but a RET other than success is an error.
    fn command(&mut self, cmd: u8, data: &[u8]) -> Result<Vec<u8>, GateError> {
        let response = self.transact(cmd, data)?;
        if response.ret != protocol::RET_SUCCESS {
            return Err(GateError::Device(format!(
                "command 0x{cmd:02X}: {}",
                protocol::ret_name(response.ret)
            )));
        }
        Ok(response.data)
    }

    /// Download all users with one record layout. `Ok(None)` means the
    /// terminal does not speak this command set.
    fn download_with(&mut self, candidates: &[Layout], expected: Option<u32>) -> Result<Option<Vec<UserRecord>>, GateError> {
        let cmd = candidates[0].download_cmd();
        let mut layout: Option<Layout> = None;
        let mut users: Vec<UserRecord> = Vec::new();
        let mut first = true;
        for _ in 0..MAX_PACKAGES {
            let want = layout.map(Layout::max_records).unwrap_or(candidates[0].max_records());
            let parameter = if first { 1 } else { 0 };
            let response = match self.transact(cmd, &[parameter, want]) {
                Ok(response) => response,
                // No answer to the very first package: unsupported command.
                Err(GateError::Offline(_)) if first => return Ok(None),
                Err(GateError::Device(_)) if first => return Ok(None),
                Err(err) => return Err(err),
            };
            if response.ret == protocol::RET_EMPTY {
                self.layout = Some(layout.unwrap_or(candidates[0]));
                return Ok(Some(users));
            }
            if response.ret != protocol::RET_SUCCESS {
                if first {
                    return Ok(None);
                }
                return Err(GateError::Device(format!(
                    "command 0x{cmd:02X}: {}",
                    protocol::ret_name(response.ret)
                )));
            }
            first = false;
            let count = response.data.first().copied().unwrap_or(0);
            if count == 0 {
                break;
            }
            if layout.is_none() {
                layout = candidates
                    .iter()
                    .copied()
                    .find(|candidate| response.data.len() == 1 + count as usize * candidate.record_len());
            }
            let Some(current) = layout else {
                return Err(GateError::Device(format!(
                    "command 0x{cmd:02X}: unexpected package of {} bytes for {count} records",
                    response.data.len()
                )));
            };
            let package = protocol::parse_user_package(current, &response.data).ok_or_else(|| {
                GateError::Device(format!("command 0x{cmd:02X}: malformed user package"))
            })?;
            users.extend(package);
            if let Some(total) = expected {
                if users.len() as u32 >= total {
                    break;
                }
            }
        }
        self.layout = Some(layout.unwrap_or(candidates[0]));
        Ok(Some(users))
    }

    fn download_users(&mut self) -> Result<Vec<UserRecord>, GateError> {
        // The number of users tells when the download is complete.
        let expected = match self.transact(protocol::CMD_GET_RECORDS_INFO, &[]) {
            Ok(response) if response.ret == protocol::RET_SUCCESS => {
                protocol::parse_records_info(&response.data).map(|info| info.users)
            }
            Ok(_) => None,
            Err(err) if err.is_offline() => return Err(err),
            Err(_) => None,
        };
        // Try the command sets from the most common platform to the oldest.
        let attempts: [&[Layout]; 3] = [&[Layout::Ext30, Layout::Ext40], &[Layout::P761], &[Layout::Basic27]];
        let known = self.layout;
        let ordered: Vec<&[Layout]> = match known {
            Some(layout) => attempts.iter().copied().filter(|set| set.contains(&layout)).collect(),
            None => attempts.to_vec(),
        };
        for candidates in ordered {
            if self.stream.is_none() {
                self.connect()?;
            }
            if let Some(users) = self.download_with(candidates, expected)? {
                self.cache = users.iter().map(|u| (u.user_id().to_string(), u.clone())).collect();
                return Ok(users);
            }
        }
        Err(GateError::Device(
            "the terminal did not answer any of the user download commands (0x72, 0x22, 0x42)".to_string(),
        ))
    }

    fn record_of(&mut self, user_id: &str) -> Result<UserRecord, GateError> {
        if !self.cache.contains_key(user_id) {
            self.download_users()?;
        }
        self.cache
            .get(user_id)
            .cloned()
            .ok_or_else(|| GateError::NoSuchUser(user_id.to_string()))
    }

    fn upload(&mut self, record: &UserRecord) -> Result<(), GateError> {
        let cmd = record.layout.upload_cmd();
        let data = self.command(cmd, &protocol::upload_package(record))?;
        // The answer is a bit mask: bit 0 is the first (only) record.
        let accepted = match data.len() {
            0 => true,
            1 => data[0] & 1 == 1,
            _ => data[data.len() - 1] & 1 == 1 || data[0] & 1 == 1,
        };
        if !accepted {
            return Err(GateError::Device(format!(
                "command 0x{cmd:02X}: the terminal refused the record of user {}",
                record.user_id()
            )));
        }
        self.cache.insert(record.user_id().to_string(), record.clone());
        Ok(())
    }
}

/// Write a request and read one complete response frame.
fn exchange(stream: &mut TcpStream, request: &[u8]) -> Result<Response, String> {
    stream.write_all(request).map_err(|e| format!("send failed: {e}"))?;
    let mut buffer: Vec<u8> = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    loop {
        match protocol::parse_response(&buffer) {
            Ok(response) => return Ok(response),
            Err(protocol::FrameError::Incomplete(_)) => {}
            Err(other) => return Err(other.to_string()),
        }
        let read = stream.read(&mut chunk).map_err(|e| format!("no answer: {e}"))?;
        if read == 0 {
            return Err("connection closed by the terminal".to_string());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > 64 * 1024 {
            return Err("answer too long".to_string());
        }
    }
}

fn to_gate_user(record: &UserRecord) -> GateUser {
    GateUser {
        user_id: record.user_id().to_string(),
        card: record.card().map(|c| c.to_string()).unwrap_or_default(),
        name: record.name(),
        enabled: record.enabled(),
        group: Some(record.group()),
    }
}

impl GateDriver for AnvizTcp {
    fn connect(&mut self) -> Result<(), GateError> {
        self.open()?;
        if !self.password.is_empty() {
            let request = protocol::build_request(self.device_id, protocol::CMD_CONNECT_AUTH, &protocol::auth_package(&self.password));
            let result = {
                let stream = self.stream.as_mut().expect("connected");
                exchange(stream, &request)
            };
            match result {
                Ok(response) if response.ret == protocol::RET_SUCCESS => {}
                Ok(response) => {
                    self.stream = None;
                    return Err(GateError::Device(format!(
                        "communication password rejected: {}",
                        protocol::ret_name(response.ret)
                    )));
                }
                Err(text) => return Err(self.offline(text)),
            }
        }
        Ok(())
    }

    fn device_info(&mut self) -> Result<DeviceInfo, GateError> {
        // Configuration 1 is answered by every terminal; it proves the link.
        let config = self.command(protocol::CMD_GET_CONFIG_1, &[])?;
        let mut info = DeviceInfo {
            firmware: protocol::ascii_field(&config[..config.len().min(8)]),
            ..DeviceInfo::default()
        };
        // The rest is optional: older firmware may not know these commands.
        match self.transact(protocol::CMD_GET_MODEL, &[]) {
            Ok(response) if response.ret == protocol::RET_SUCCESS => info.model = protocol::ascii_field(&response.data),
            Err(err) if err.is_offline() => return Err(err),
            _ => {}
        }
        match self.transact(protocol::CMD_GET_SERIAL, &[]) {
            Ok(response) if response.ret == protocol::RET_SUCCESS => info.serial = protocol::ascii_field(&response.data),
            Err(err) if err.is_offline() => return Err(err),
            _ => {}
        }
        match self.transact(protocol::CMD_GET_RECORDS_INFO, &[]) {
            Ok(response) if response.ret == protocol::RET_SUCCESS => {
                if let Some(records) = protocol::parse_records_info(&response.data) {
                    info.users = Some(records.users);
                    info.fingerprints = Some(records.fingerprints);
                    info.cards = Some(records.cards);
                    info.records = Some(records.records);
                }
            }
            Err(err) if err.is_offline() => return Err(err),
            _ => {}
        }
        Ok(info)
    }

    fn list_users(&mut self) -> Result<Vec<GateUser>, GateError> {
        Ok(self.download_users()?.iter().map(to_gate_user).collect())
    }

    fn set_user_enabled(&mut self, user_id: &str, enabled: bool) -> Result<(), GateError> {
        let record = self.record_of(user_id)?;
        let group = if enabled {
            match self.restore_groups.get(user_id) {
                Some(group) if *group != GROUP_CLOSED => *group,
                _ if record.group() != GROUP_CLOSED => record.group(),
                _ => GROUP_OPEN,
            }
        } else {
            if record.group() != GROUP_CLOSED {
                self.restore_groups.insert(user_id.to_string(), record.group());
            }
            GROUP_CLOSED
        };
        if record.group() == group {
            return Ok(());
        }
        self.upload(&record.with_group(group))
    }

    fn add_user(&mut self, card: &str, name: &str) -> Result<String, GateError> {
        let users = self.download_users()?;
        let layout = self.layout.unwrap_or(Layout::Ext30);
        let card_number = match card.trim() {
            "" => None,
            text => Some(text.parse::<u64>().map_err(|_| GateError::Config(format!("card number \"{text}\" is not a number")))?),
        };
        if let Some(number) = card_number {
            if users.iter().any(|u| u.card() == Some(number)) {
                return Err(GateError::Device(format!("card {number} is already on the terminal")));
            }
        }
        let next_id = users.iter().map(UserRecord::user_id).max().unwrap_or(0) + 1;
        let record = UserRecord::new_user(layout, next_id, card_number, name);
        self.upload(&record)?;
        Ok(next_id.to_string())
    }

    fn test_connection(&mut self) -> Result<DeviceInfo, GateError> {
        self.stream = None;
        self.connect()?;
        self.device_info()
    }
}
