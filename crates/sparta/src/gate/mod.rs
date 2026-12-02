//! Access reader ("torno") integration.
//!
//! The program talks to the reader through the `GateDriver` trait; the driver
//! is chosen by `gate.driver` in settings.json. Today there is one driver,
//! `anviz_tcp`, for Anviz terminals over their TC_B protocol.

pub mod anviz;
pub mod protocol;
pub mod sim;
pub mod sync;

use std::collections::HashMap;
use std::fmt;

use serde::Serialize;

use crate::settings;

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct DeviceInfo {
    pub model: String,
    pub firmware: String,
    pub serial: String,
    pub users: Option<u32>,
    pub fingerprints: Option<u32>,
    pub cards: Option<u32>,
    pub records: Option<u32>,
}

/// A user stored on the reader.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GateUser {
    pub user_id: String,
    /// Card number; empty when the user has no card.
    pub card: String,
    pub name: String,
    pub enabled: bool,
    /// Access group on the reader, when the driver has such a notion.
    pub group: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateError {
    /// The reader cannot be reached; the operation should be retried later.
    Offline(String),
    /// The reader answered, but refused or did not understand the command.
    Device(String),
    /// The user does not exist on the reader.
    NoSuchUser(String),
    /// Wrong settings (unknown driver, bad address).
    Config(String),
}

impl GateError {
    /// Connection-level failure: nothing else will work until it is back.
    pub fn is_offline(&self) -> bool {
        matches!(self, GateError::Offline(_))
    }
}

impl fmt::Display for GateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GateError::Offline(text) => write!(f, "reader unreachable: {text}"),
            GateError::Device(text) => write!(f, "reader error: {text}"),
            GateError::NoSuchUser(id) => write!(f, "user {id} is not on the reader"),
            GateError::Config(text) => write!(f, "reader settings: {text}"),
        }
    }
}

/// What the program needs from an access reader.
pub trait GateDriver: Send {
    /// Open the connection (and authenticate when a password is set).
    fn connect(&mut self) -> Result<(), GateError>;
    fn device_info(&mut self) -> Result<DeviceInfo, GateError>;
    fn list_users(&mut self) -> Result<Vec<GateUser>, GateError>;
    /// Allow or deny entry for a user without removing the card or the
    /// fingerprints from the reader.
    fn set_user_enabled(&mut self, user_id: &str, enabled: bool) -> Result<(), GateError>;
    /// Create a user with a card; returns the new user id. Part of the
    /// driver contract; the interface does not call it yet.
    #[allow(dead_code)]
    fn add_user(&mut self, card: &str, name: &str) -> Result<String, GateError>;
    /// Connect and read the device information.
    fn test_connection(&mut self) -> Result<DeviceInfo, GateError>;
}

/// Build the driver named in the settings. `restore_groups` maps a reader
/// user id to the access group it had before this program disabled it.
pub fn make_driver(gate: &settings::Gate, restore_groups: HashMap<String, u8>) -> Result<Box<dyn GateDriver>, GateError> {
    match gate.driver.trim().to_ascii_lowercase().as_str() {
        "anviz_tcp" => Ok(Box::new(anviz::AnvizTcp::new(gate, restore_groups))),
        other => Err(GateError::Config(format!("unknown gate.driver \"{other}\""))),
    }
}
