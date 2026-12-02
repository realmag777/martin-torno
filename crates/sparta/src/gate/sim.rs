//! A small stand-in for an Anviz terminal, speaking the same TC_B frames over
//! TCP. It exists for automated tests and for trying the program without the
//! real hardware (`sparta.exe --gate-sim <port>`). It implements only the
//! commands the driver uses.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use super::protocol::{self, Layout, UserRecord};

/// What the simulated terminal holds and how it should behave.
pub struct SimState {
    pub layout: Layout,
    pub users: Vec<UserRecord>,
    /// Communication password; `None` = no authentication needed.
    pub password: Option<String>,
    /// Refuse every upload (to test error handling).
    pub refuse_uploads: bool,
    /// Commands received, in order.
    pub log: Vec<u8>,
    /// Number of accepted record uploads.
    pub uploads: usize,
}

#[cfg_attr(not(test), allow(dead_code))]
pub struct Simulator {
    pub address: SocketAddr,
    state: Arc<Mutex<SimState>>,
    stop: Arc<AtomicBool>,
}

impl Simulator {
    /// Start listening on 127.0.0.1; port 0 picks a free port.
    pub fn start(port: u16, layout: Layout, users: Vec<UserRecord>) -> std::io::Result<Simulator> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let state = Arc::new(Mutex::new(SimState {
            layout,
            users,
            password: None,
            refuse_uploads: false,
            log: Vec::new(),
            uploads: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = state.clone();
        let thread_stop = stop.clone();
        std::thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let state = thread_state.clone();
                        let stop = thread_stop.clone();
                        std::thread::spawn(move || serve(stream, state, stop));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        Ok(Simulator { address, state, stop })
    }

    /// Inspect or change the terminal from a test.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn state(&self) -> MutexGuard<'_, SimState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Stop accepting and answering; existing sockets go silent.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Simulator {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A request frame split into its parts: (device id, command, data).
fn parse_request(buffer: &[u8]) -> Option<(usize, u32, u8, Vec<u8>)> {
    if buffer.len() < 8 || buffer[0] != protocol::STX {
        return None;
    }
    let len = u16::from_be_bytes([buffer[6], buffer[7]]) as usize;
    let total = 8 + len + 2;
    if buffer.len() < total {
        return None;
    }
    let crc = u16::from_le_bytes([buffer[total - 2], buffer[total - 1]]);
    if crc != protocol::crc16(&buffer[..total - 2]) {
        return None;
    }
    let device = u32::from_be_bytes([buffer[1], buffer[2], buffer[3], buffer[4]]);
    Some((total, device, buffer[5], buffer[8..8 + len].to_vec()))
}

fn serve(mut stream: TcpStream, state: Arc<Mutex<SimState>>, stop: Arc<AtomicBool>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 2048];
    let mut authenticated = false;
    let mut cursor = 0usize;
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(err) if matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(_) => return,
        }
        while let Some((used, device, cmd, data)) = parse_request(&buffer) {
            buffer.drain(..used);
            let (ret, answer) = {
                let mut state = state.lock().unwrap_or_else(|p| p.into_inner());
                state.log.push(cmd);
                handle(&mut state, cmd, &data, &mut authenticated, &mut cursor)
            };
            let frame = protocol::build_response(device, cmd, ret, &answer);
            if stream.write_all(&frame).is_err() {
                return;
            }
        }
        if buffer.len() > 8192 {
            buffer.clear();
        }
    }
}

fn handle(state: &mut SimState, cmd: u8, data: &[u8], authenticated: &mut bool, cursor: &mut usize) -> (u8, Vec<u8>) {
    let ok = protocol::RET_SUCCESS;
    let fail = protocol::RET_FAIL;
    if cmd == protocol::CMD_CONNECT_AUTH {
        let given: String = data
            .get(12..24)
            .unwrap_or(&[])
            .iter()
            .take_while(|b| **b != 0)
            .map(|b| *b as char)
            .collect();
        *authenticated = state.password.as_deref().map(|p| p == given).unwrap_or(true);
        return (if *authenticated { ok } else { fail }, Vec::new());
    }
    if state.password.is_some() && !*authenticated {
        return (fail, Vec::new());
    }
    match cmd {
        protocol::CMD_GET_CONFIG_1 => {
            let mut answer = vec![0u8; 18];
            answer[..8].copy_from_slice(b"SIM01.00");
            answer[17] = 2;
            (ok, answer)
        }
        protocol::CMD_GET_MODEL => (ok, b"SIMULADO".to_vec()),
        protocol::CMD_GET_SERIAL => (ok, b"SIM0000000000001".to_vec()),
        protocol::CMD_GET_RECORDS_INFO => {
            let users = state.users.len() as u32;
            let cards = state.users.iter().filter(|u| u.card().is_some()).count() as u32;
            let mut answer = Vec::with_capacity(18);
            for value in [users, 0, 0, cards, 0, 0] {
                answer.extend_from_slice(&value.to_be_bytes()[1..]);
            }
            (ok, answer)
        }
        _ if cmd == state.layout.download_cmd() => {
            let parameter = data.first().copied().unwrap_or(0);
            let wanted = data.get(1).copied().unwrap_or(0).min(state.layout.max_records()) as usize;
            if parameter == 1 {
                *cursor = 0;
            }
            let end = (*cursor + wanted).min(state.users.len());
            let slice = &state.users[(*cursor).min(end)..end];
            let mut answer = vec![slice.len() as u8];
            for user in slice {
                answer.extend_from_slice(&user.raw);
            }
            *cursor = end;
            (ok, answer)
        }
        _ if cmd == state.layout.upload_cmd() => {
            if state.refuse_uploads {
                return (fail, Vec::new());
            }
            let size = state.layout.record_len();
            let count = data.first().copied().unwrap_or(0) as usize;
            if data.len() != 1 + count * size {
                return (fail, Vec::new());
            }
            let mut mask: u16 = 0;
            for (index, chunk) in data[1..].chunks_exact(size).enumerate() {
                let Some(incoming) = UserRecord::parse(state.layout, chunk) else { continue };
                match state.users.iter_mut().find(|u| u.user_id() == incoming.user_id()) {
                    Some(existing) => {
                        // Like the terminal, keep the stored fingerprint status
                        // and take everything else from the upload.
                        let group = incoming.group();
                        let kept = existing.clone();
                        let mut merged = incoming.raw.clone();
                        let differs: Vec<usize> = (0..size).filter(|i| kept.upload_bytes()[*i] != kept.raw[*i]).collect();
                        for i in differs {
                            merged[i] = kept.raw[i];
                        }
                        *existing = UserRecord { layout: state.layout, raw: merged }.with_group(group);
                    }
                    None => state.users.push(incoming),
                }
                state.uploads += 1;
                mask |= 1 << index;
            }
            (ok, mask.to_be_bytes().to_vec())
        }
        _ => (fail, Vec::new()),
    }
}

/// Fictional users for a simulated terminal: ids from `first_id`, cards
/// following the pattern used by the demo database.
pub fn demo_users(layout: Layout, count: usize) -> Vec<UserRecord> {
    (0..count)
        .map(|index| {
            let id = 1001 + index as u64;
            let card = 3_100_000 + index as u64 * 37;
            UserRecord::new_user(layout, id, Some(card), &format!("SOCIO {id}"))
        })
        .collect()
}
