//! `settings.json`: every field has a default, so a partial file is fine.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub activation_code: String,
    pub port: u16,
    pub autostart: bool,
    pub open_browser_on_start: bool,
    pub gym_name: String,
    /// Logo of the top bar: a picture file, relative to the exe folder or
    /// absolute. See `logo.rs`.
    pub logo_path: String,
    pub currency: String,
    pub billing: Billing,
    pub backup: Backup,
    pub gate: Gate,
    pub intake: Intake,
    pub mcp: Mcp,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            activation_code: String::new(),
            port: 8777,
            autostart: true,
            open_browser_on_start: true,
            gym_name: "Sparta Gym".to_string(),
            logo_path: crate::logo::DEFAULT_PATH.to_string(),
            currency: "EUR".to_string(),
            billing: Billing::default(),
            backup: Backup::default(),
            gate: Gate::default(),
            intake: Intake::default(),
            mcp: Mcp::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Billing {
    /// Days after "Día Pago" during which an unpaid month does not block access.
    pub grace_days: u32,
    /// How many months before the current one also block access when unpaid.
    /// 0 = only the current month is checked.
    pub lookback_months: u32,
    /// Block members automatically when a month is unpaid past its deadline.
    /// Off by default: the operator blocks and unblocks by hand.
    pub auto_block: bool,
}

impl Default for Billing {
    fn default() -> Self {
        Billing {
            grace_days: 5,
            lookback_months: 0,
            auto_block: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Backup {
    pub dirs: Vec<String>,
    pub hour: u32,
    pub keep_daily: u32,
    pub keep_monthly: u32,
    pub password: String,
}

impl Default for Backup {
    fn default() -> Self {
        Backup {
            dirs: Vec::new(),
            hour: 3,
            keep_daily: 30,
            keep_monthly: 12,
            password: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Gate {
    pub enabled: bool,
    pub dry_run: bool,
    pub driver: String,
    pub ip: String,
    pub port: u16,
    pub device_id: u32,
    pub comm_password: String,
    pub timeout_ms: u64,
    pub sync_interval_min: u32,
}

impl Default for Gate {
    fn default() -> Self {
        Gate {
            enabled: false,
            dry_run: true,
            driver: "anviz_tcp".to_string(),
            ip: "192.168.1.218".to_string(),
            port: 5010,
            device_id: 1,
            comm_password: String::new(),
            timeout_ms: 3000,
            sync_interval_min: 10,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Intake {
    pub lan_upload_enabled: bool,
    pub lan_port: u16,
    /// Address the phone page listens on; "0.0.0.0" means every interface.
    pub lan_bind: String,
}

impl Default for Intake {
    fn default() -> Self {
        Intake {
            lan_upload_enabled: false,
            lan_port: 8778,
            lan_bind: "0.0.0.0".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Mcp {
    pub enabled: bool,
}

#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Parse(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "cannot read settings.json: {e}"),
            LoadError::Parse(e) => write!(f, "settings.json is not valid JSON: {e}"),
        }
    }
}

impl Settings {
    /// Parse the text of a settings file. A UTF-8 BOM (Notepad adds one) is
    /// accepted.
    pub fn parse(text: &str) -> Result<Settings, LoadError> {
        let text = text.trim_start_matches('\u{feff}');
        let mut settings: Settings =
            serde_json::from_str(text).map_err(|e| LoadError::Parse(e.to_string()))?;
        settings.normalize();
        Ok(settings)
    }

    /// Load the file; when it does not exist, write one with the defaults so
    /// the installer has something to edit.
    pub fn load_or_create(path: &Path) -> Result<Settings, LoadError> {
        if !path.exists() {
            let settings = Settings::default();
            if let Ok(text) = serde_json::to_string_pretty(&settings) {
                // Not fatal: the program can still run on defaults.
                let _ = fs::write(path, text);
            }
            return Ok(settings);
        }
        let bytes = fs::read(path).map_err(LoadError::Io)?;
        let text = String::from_utf8_lossy(&bytes);
        Settings::parse(&text)
    }

    /// Write new backup settings into the file, leaving everything else in
    /// it as it is. A missing or unreadable file is replaced by `self`.
    pub fn save_backup(&self, path: &Path, backup: &Backup) -> std::io::Result<()> {
        let current = fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        let text = match patch_backup_json(&current, backup) {
            Some(text) => text,
            None => {
                let mut whole = self.clone();
                whole.backup = backup.clone();
                serde_json::to_string_pretty(&whole).map_err(std::io::Error::other)?
            }
        };
        // Write next to the file and swap, so a crash cannot leave half a file.
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }

    /// Keep out-of-range values from breaking the program.
    fn normalize(&mut self) {
        if self.port == 0 {
            self.port = 8777;
        }
        if self.backup.hour > 23 {
            self.backup.hour = 3;
        }
        if self.gate.sync_interval_min == 0 {
            self.gate.sync_interval_min = 10;
        }
        if self.gate.timeout_ms == 0 {
            self.gate.timeout_ms = 3000;
        }
        if self.gym_name.trim().is_empty() {
            self.gym_name = "Sparta Gym".to_string();
        }
        if self.logo_path.trim().is_empty() {
            self.logo_path = crate::logo::DEFAULT_PATH.to_string();
        }
        self.backup.dirs.retain(|d| !d.trim().is_empty());
    }
}

/// The text of a settings file with its backup folders and schedule
/// replaced. Fields the program does not know and the zip password are kept.
/// `None` when the text is not a JSON object.
pub fn patch_backup_json(text: &str, backup: &Backup) -> Option<String> {
    let mut root: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let section = root
        .entry("backup".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if !section.is_object() {
        *section = serde_json::Value::Object(serde_json::Map::new());
    }
    let section = section.as_object_mut()?;
    section.insert("dirs".to_string(), serde_json::json!(backup.dirs));
    section.insert("hour".to_string(), serde_json::json!(backup.hour));
    section.insert("keep_daily".to_string(), serde_json::json!(backup.keep_daily));
    section.insert("keep_monthly".to_string(), serde_json::json!(backup.keep_monthly));
    serde_json::to_string_pretty(&root).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_backup_settings_keeps_the_rest_of_the_file() {
        let before = "\u{feff}{\n  \"activation_code\": \"AAAA-BBBB-CCCC-DDDD\",\n  \"future_option\": 7,\n  \"backup\": {\"dirs\": [], \"password\": \"secreto\", \"hour\": 3}\n}";
        let backup = Backup {
            dirs: vec!["E:\\SpartaBackup".to_string()],
            hour: 22,
            keep_daily: 14,
            keep_monthly: 6,
            password: "ignored".to_string(),
        };
        let after = patch_backup_json(before, &backup).unwrap();
        let value: serde_json::Value = serde_json::from_str(&after).unwrap();
        assert_eq!(value["activation_code"], "AAAA-BBBB-CCCC-DDDD");
        assert_eq!(value["future_option"], 7);
        assert_eq!(value["backup"]["dirs"][0], "E:\\SpartaBackup");
        assert_eq!(value["backup"]["hour"], 22);
        assert_eq!(value["backup"]["keep_daily"], 14);
        assert_eq!(value["backup"]["keep_monthly"], 6);
        // The password is the installer's business and is left alone.
        assert_eq!(value["backup"]["password"], "secreto");
        // The result is still a valid settings file.
        let parsed = Settings::parse(&after).unwrap();
        assert_eq!(parsed.backup.dirs, vec!["E:\\SpartaBackup".to_string()]);
        assert_eq!(parsed.backup.password, "secreto");

        // A file without the section gets one; broken text is refused.
        let fresh = patch_backup_json("{}", &backup).unwrap();
        assert_eq!(Settings::parse(&fresh).unwrap().backup.hour, 22);
        assert!(patch_backup_json("{port: 1", &backup).is_none());
        assert!(patch_backup_json("", &backup).is_none());
    }

    #[test]
    fn empty_object_gives_defaults() {
        let s = Settings::parse("{}").unwrap();
        assert_eq!(s.port, 8777);
        assert!(s.autostart);
        assert_eq!(s.billing.grace_days, 5);
        assert!(!s.billing.auto_block);
        assert!(s.gate.dry_run);
        assert!(!s.gate.enabled);
        assert_eq!(s.gate.port, 5010);
        assert!(s.backup.dirs.is_empty());
        assert_eq!(s.logo_path, "assets/logo.svg");
        assert_eq!(Settings::parse(r#"{"logo_path": " "}"#).unwrap().logo_path, "assets/logo.svg");
    }

    #[test]
    fn partial_sections_keep_other_defaults() {
        let s = Settings::parse(r#"{"port": 9000, "gate": {"ip": "10.0.0.5"}}"#).unwrap();
        assert_eq!(s.port, 9000);
        assert_eq!(s.gate.ip, "10.0.0.5");
        assert_eq!(s.gate.port, 5010);
        assert!(s.gate.dry_run);
    }

    #[test]
    fn bom_and_unknown_fields_are_accepted() {
        let s = Settings::parse("\u{feff}{\"gym_name\": \"X\", \"future_option\": 1}").unwrap();
        assert_eq!(s.gym_name, "X");
    }

    #[test]
    fn broken_json_is_an_error() {
        assert!(matches!(Settings::parse("{port: 1"), Err(LoadError::Parse(_))));
    }

    #[test]
    fn sample_from_the_spec_parses() {
        let text = r#"{
          "activation_code": "", "port": 8777, "autostart": true,
          "open_browser_on_start": true, "gym_name": "Sparta Gym", "currency": "EUR",
          "billing": {"grace_days": 5},
          "backup": {"dirs": ["G:\\Mi unidad\\Sparta Backups", "E:\\SpartaBackup"],
                     "hour": 3, "keep_daily": 30, "keep_monthly": 12, "password": ""},
          "gate": {"enabled": false, "dry_run": true, "driver": "anviz_tcp",
                   "ip": "192.168.1.218", "port": 5010, "device_id": 1,
                   "comm_password": "", "timeout_ms": 3000, "sync_interval_min": 10},
          "intake": {"lan_upload_enabled": false, "lan_port": 8778},
          "mcp": {"enabled": false}
        }"#;
        let s = Settings::parse(text).unwrap();
        assert_eq!(s.backup.dirs.len(), 2);
        assert_eq!(s.backup.dirs[0], "G:\\Mi unidad\\Sparta Backups");
    }
}
