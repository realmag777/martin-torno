//! Shared application state.

use std::sync::Arc;

use tokio::sync::Notify;

use crate::backup::BackupState;
use crate::db::Db;
use crate::i18n::Dict;
use crate::paths::Paths;
use crate::settings::Settings;

pub struct App {
    pub paths: Paths,
    pub settings: Settings,
    pub db: Db,
    pub dict: Dict,
    /// Running on the demo database (`--demo`).
    pub demo: bool,
    /// Signalled whenever a wanted access state may have changed.
    pub access_notify: Notify,
    /// Backup run state and folder checks.
    pub backup: BackupState,
    /// The uploaded import file between its preview and apply steps.
    pub import_session: std::sync::Mutex<Option<crate::import::Session>>,
    /// Live state of the access reader.
    pub gate: crate::gate::sync::GateShared,
    /// Valid phone upload links.
    pub intake: crate::intake::IntakeState,
}

pub type AppState = Arc<App>;

impl App {
    /// Tell the reader synchronizer that there may be work to do.
    pub fn access_changed(&self) {
        self.access_notify.notify_one();
    }
}

/// Today's date in the local time zone.
pub fn today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

/// Current local time as `YYYY-MM-DD HH:MM:SS`.
pub fn now_string() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}
