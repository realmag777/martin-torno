//! Keeps the access reader in line with the wanted access state of every
//! member.
//!
//! * The wanted state lives in the database (`members.access_allowed`); the
//!   state last confirmed on the reader is `members.gate_state`. Whatever
//!   differs is the queue: it survives restarts and is retried until the
//!   reader accepts it.
//! * `dry_run`: nothing is sent to the reader; the program only records what
//!   it would do.
//! * Before the first real change the user list of the reader is saved to
//!   `logs\gate-snapshot-<timestamp>.json`.
//! * A change of many members at once waits for a confirmation in the
//!   interface.
//! * Every command is written to `gate_events`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::json;

use super::{make_driver, DeviceInfo, GateDriver, GateError, GateUser};
use crate::app::{now_string, App, AppState};
use crate::db::{self, Db};
use crate::settings;

/// From this many changes on, a confirmation is needed.
pub const BULK_CONFIRM_FROM: usize = 5;

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct PendingChange {
    pub member_id: i64,
    pub name: String,
    pub device_user_id: String,
    pub enable: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    /// disabled | dry_run | connected | offline | unknown
    pub state: String,
    pub last_ok: Option<String>,
    pub last_error: Option<String>,
    /// Changes not yet on the reader.
    pub pending: Vec<PendingChange>,
    /// The pending changes wait for "Aplicar" in the interface.
    pub awaiting_confirmation: bool,
    pub device: Option<DeviceInfo>,
    pub busy: bool,
}

/// Reader state shared between the worker, the API and the indicator.
#[derive(Default)]
pub struct GateShared {
    status: Mutex<Status>,
}

impl GateShared {
    pub fn snapshot(&self) -> Status {
        self.status.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn update(&self, change: impl FnOnce(&mut Status)) {
        change(&mut self.status.lock().unwrap_or_else(|p| p.into_inner()));
    }
}

/// Everything a synchronization needs; built from `App` or by tests.
pub struct Ctx<'a> {
    pub db: &'a Db,
    pub gate: &'a settings::Gate,
    pub logs_dir: &'a Path,
    pub shared: &'a GateShared,
}

impl<'a> Ctx<'a> {
    pub fn of(app: &'a App) -> Ctx<'a> {
        Ctx { db: &app.db, gate: &app.settings.gate, logs_dir: &app.paths.logs, shared: &app.gate }
    }
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Report {
    pub state: String,
    pub applied: usize,
    pub failed: usize,
    pub pending: usize,
    pub awaiting_confirmation: bool,
    pub error: Option<String>,
}

fn event(conn: &Connection, member_id: Option<i64>, device_user_id: &str, command: &str, result: &str, detail: &str) {
    let outcome = conn.execute(
        "INSERT INTO gate_events(at, member_id, device_user_id, command, result, detail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![now_string(), member_id, device_user_id, command, result, detail],
    );
    if let Err(err) = outcome {
        log::error!("cannot write a gate event: {err}");
    }
}

/// A member bound to a reader user, with its wanted and last known state.
struct Bound {
    member_id: i64,
    name: String,
    wanted: bool,
    gate_state: Option<String>,
    /// Resolved reader user id; `None` when the card is not known.
    device_user_id: Option<String>,
}

/// Members that have a card. The reader user is found by "Tarjeta RFID"
/// and, when the reader list does not know the card, by the stored link.
fn bound_members(conn: &Connection) -> rusqlite::Result<Vec<Bound>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.apellidos, m.nombre, m.access_allowed, m.gate_state,
                m.rfid_card, m.device_user_id,
                (SELECT d.device_user_id FROM device_users d WHERE d.card = m.rfid_card LIMIT 1)
         FROM members m
         WHERE m.rfid_card <> ''
         ORDER BY m.apellidos COLLATE NOCASE, m.nombre COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |row| {
        let apellidos: String = row.get(1)?;
        let nombre: String = row.get(2)?;
        let own_id: String = row.get(6)?;
        let by_card: Option<String> = row.get(7)?;
        Ok(Bound {
            member_id: row.get(0)?,
            name: format!("{apellidos} {nombre}").trim().to_string(),
            wanted: row.get(3)?,
            gate_state: row.get(4)?,
            device_user_id: by_card.or(if own_id.is_empty() { None } else { Some(own_id) }),
        })
    })?;
    rows.collect()
}

fn state_text(allowed: bool, dry: bool) -> &'static str {
    match (allowed, dry) {
        (true, false) => "allowed",
        (false, false) => "blocked",
        (true, true) => "dry_allowed",
        (false, true) => "dry_blocked",
    }
}

fn set_member_state(conn: &Connection, member_id: i64, state: &str, error: Option<&str>) {
    let outcome = conn.execute(
        "UPDATE members SET gate_state = ?1, gate_synced_at = ?2, gate_error = ?3 WHERE id = ?4",
        params![state, now_string(), error, member_id],
    );
    if let Err(err) = outcome {
        log::error!("cannot store the gate state of member {member_id}: {err}");
    }
}

fn to_pending(bound: &Bound, device_user_id: &str) -> PendingChange {
    PendingChange {
        member_id: bound.member_id,
        name: bound.name.clone(),
        device_user_id: device_user_id.to_string(),
        enable: bound.wanted,
    }
}

/// Groups to restore when a user is enabled again, remembered per user.
fn restore_groups(conn: &Connection) -> HashMap<String, u8> {
    let mut map = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT device_user_id, restore_group FROM device_users WHERE restore_group IS NOT NULL") {
        if let Ok(rows) = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))) {
            for (id, group) in rows.flatten() {
                map.insert(id, group.clamp(0, 255) as u8);
            }
        }
    }
    map
}

/// Insert or update one reader user as the terminal reports it. A user that
/// did not change keeps its row untouched.
fn store_user(conn: &Connection, user: &GateUser, now: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO device_users(device_user_id, card, name, enabled, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(device_user_id) DO UPDATE SET
             card = excluded.card, name = excluded.name, enabled = excluded.enabled,
             updated_at = excluded.updated_at
         WHERE card <> excluded.card OR name <> excluded.name OR enabled IS NOT excluded.enabled",
        params![user.user_id, user.card, user.name, user.enabled, now],
    )?;
    Ok(())
}

/// Store the reader's user list in `device_users`, where cards are resolved
/// to reader users. Users no longer on the reader are removed.
pub fn store_device_users(conn: &Connection, users: &[GateUser]) -> rusqlite::Result<()> {
    let now = now_string();
    for user in users {
        store_user(conn, user, &now)?;
        if let Some(group) = user.group {
            // Remember the last group in which the user could enter.
            conn.execute(
                "UPDATE device_users SET group_code = ?1,
                    restore_group = CASE WHEN ?1 <> 0 THEN ?1 ELSE restore_group END
                 WHERE device_user_id = ?2",
                params![group as i64, user.user_id],
            )?;
        }
    }
    let ids: Vec<&str> = users.iter().map(|u| u.user_id.as_str()).collect();
    let stored: Vec<String> = conn
        .prepare("SELECT device_user_id FROM device_users")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in stored {
        if !ids.contains(&id.as_str()) {
            conn.execute("DELETE FROM device_users WHERE device_user_id = ?1", [&id])?;
        }
    }
    Ok(())
}

/// Save the reader's user list to a file before the first real change.
fn save_snapshot(logs_dir: &Path, info: &Option<DeviceInfo>, users: &[GateUser]) -> std::io::Result<PathBuf> {
    fs::create_dir_all(logs_dir)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let path = logs_dir.join(format!("gate-snapshot-{stamp}.json"));
    let body = json!({
        "taken_at": now_string(),
        "device": info,
        "users": users,
    });
    fs::write(&path, serde_json::to_vec_pretty(&body).unwrap_or_default())?;
    Ok(path)
}

fn finish(ctx: &Ctx, report: Report, pending: Vec<PendingChange>) -> Report {
    ctx.shared.update(|status| {
        status.state = report.state.clone();
        status.pending = pending;
        status.awaiting_confirmation = report.awaiting_confirmation;
        status.busy = false;
        match &report.error {
            Some(error) => status.last_error = Some(error.clone()),
            None if report.state == "connected" => {
                status.last_ok = Some(now_string());
                status.last_error = None;
            }
            None => {}
        }
    });
    report
}

/// Dry run: record what would be done, send nothing.
fn sync_dry(ctx: &Ctx) -> Report {
    let conn = ctx.db.lock();
    let bound = match bound_members(&conn) {
        Ok(bound) => bound,
        Err(err) => return Report { state: "dry_run".into(), error: Some(err.to_string()), ..Report::default() },
    };
    let mut would = Vec::new();
    for member in &bound {
        let wanted = state_text(member.wanted, true);
        if member.gate_state.as_deref() == Some(wanted) {
            continue;
        }
        let device_user_id = member.device_user_id.clone().unwrap_or_default();
        let command = if member.wanted { "enable" } else { "disable" };
        log::info!(
            "dry run: would {command} reader user {device_user_id} ({})",
            member.name
        );
        event(&conn, Some(member.member_id), &device_user_id, command, "dry_run", "");
        set_member_state(&conn, member.member_id, wanted, None);
        would.push(to_pending(member, &device_user_id));
    }
    drop(conn);
    let applied = would.len();
    finish(ctx, Report { state: "dry_run".into(), applied, ..Report::default() }, Vec::new())
}

fn offline_report(ctx: &Ctx, err: &GateError, pending: Vec<PendingChange>) -> Report {
    let state = if err.is_offline() { "offline" } else { "connected" };
    log::warn!("reader sync stopped: {err}");
    let report = Report {
        state: state.to_string(),
        pending: pending.len(),
        error: Some(err.to_string()),
        ..Report::default()
    };
    finish(ctx, report, pending)
}

/// One synchronization pass. `confirmed` lets a change of many members
/// through; without it such a change only becomes visible as pending.
pub fn sync_once(ctx: &Ctx, confirmed: bool) -> Report {
    if !ctx.gate.enabled {
        return finish(ctx, Report { state: "disabled".into(), ..Report::default() }, Vec::new());
    }
    ctx.shared.update(|status| status.busy = true);
    if ctx.gate.dry_run {
        return sync_dry(ctx);
    }

    // Changes known from the database, in case the reader is unreachable.
    let (known_pending, restore) = {
        let conn = ctx.db.lock();
        let bound = bound_members(&conn).unwrap_or_default();
        let pending: Vec<PendingChange> = bound
            .iter()
            .filter(|m| m.gate_state.as_deref() != Some(state_text(m.wanted, false)))
            .map(|m| to_pending(m, m.device_user_id.as_deref().unwrap_or("")))
            .collect();
        (pending, restore_groups(&conn))
    };

    let mut driver: Box<dyn GateDriver> = match make_driver(ctx.gate, restore) {
        Ok(driver) => driver,
        Err(err) => return offline_report(ctx, &err, known_pending),
    };
    let info = match driver.test_connection() {
        Ok(info) => info,
        Err(err) => return offline_report(ctx, &err, known_pending),
    };
    ctx.shared.update(|status| status.device = Some(info.clone()));
    let users = match driver.list_users() {
        Ok(users) => users,
        Err(err) => return offline_report(ctx, &err, known_pending),
    };

    // Database work is done in short sections; the lock is never held while
    // waiting for the reader.
    let conn = ctx.db.lock();
    // The list as it was before this program changed anything.
    if db::meta_get(&conn, "gate_snapshot_done").ok().flatten().is_none() {
        match save_snapshot(ctx.logs_dir, &Some(info.clone()), &users) {
            Ok(path) => {
                log::info!("reader user list saved to {}", path.display());
                event(&conn, None, "", "snapshot", "ok", &path.display().to_string());
                let _ = db::meta_set(&conn, "gate_snapshot_done", &now_string());
            }
            Err(err) => {
                // Without the safety copy nothing is changed on the reader.
                drop(conn);
                let failure = GateError::Device(format!("cannot save the user list snapshot: {err}"));
                return offline_report(ctx, &failure, known_pending);
            }
        }
    }
    if let Err(err) = store_device_users(&conn, &users) {
        log::error!("cannot store the reader user list: {err}");
    }
    match crate::db::members::link_by_card(&conn, &now_string()) {
        Ok(0) => {}
        Ok(linked) => log::info!("{linked} member(s) linked to reader users by their card"),
        Err(err) => log::error!("cannot link members by card: {err}"),
    }

    // Compare the wanted state with what the reader really has.
    let on_reader: HashMap<&str, &GateUser> = users.iter().map(|u| (u.user_id.as_str(), u)).collect();
    let bound = match bound_members(&conn) {
        Ok(bound) => bound,
        Err(err) => {
            drop(conn);
            return offline_report(ctx, &GateError::Device(err.to_string()), known_pending);
        }
    };
    let mut changes: Vec<(Bound, String)> = Vec::new();
    for member in bound {
        let user = member.device_user_id.as_deref().and_then(|id| on_reader.get(id).copied());
        match user {
            None => {
                if member.gate_state.as_deref() != Some("error") {
                    event(&conn, Some(member.member_id), member.device_user_id.as_deref().unwrap_or(""), "check", "error", "not on the reader");
                }
                set_member_state(&conn, member.member_id, "error", Some("torno.err_missing"));
            }
            Some(user) if user.enabled == member.wanted => {
                let state = state_text(member.wanted, false);
                if member.gate_state.as_deref() != Some(state) {
                    set_member_state(&conn, member.member_id, state, None);
                }
            }
            Some(user) => {
                let id = user.user_id.clone();
                changes.push((member, id));
            }
        }
    }

    drop(conn);
    let pending: Vec<PendingChange> = changes.iter().map(|(member, id)| to_pending(member, id)).collect();
    if pending.len() >= BULK_CONFIRM_FROM && !confirmed {
        log::info!("reader: {} changes wait for confirmation", pending.len());
        let report = Report {
            state: "connected".into(),
            pending: pending.len(),
            awaiting_confirmation: true,
            ..Report::default()
        };
        return finish(ctx, report, pending);
    }

    let mut applied = 0;
    let mut failed = 0;
    let mut left: Vec<PendingChange> = Vec::new();
    let mut fatal: Option<GateError> = None;
    for (index, (member, device_user_id)) in changes.iter().enumerate() {
        let command = if member.wanted { "enable" } else { "disable" };
        let outcome = driver.set_user_enabled(device_user_id, member.wanted);
        let conn = ctx.db.lock();
        match outcome {
            Ok(()) => {
                event(&conn, Some(member.member_id), device_user_id, command, "ok", "");
                set_member_state(&conn, member.member_id, state_text(member.wanted, false), None);
                let _ = conn.execute(
                    "UPDATE device_users SET enabled = ?1 WHERE device_user_id = ?2",
                    params![member.wanted, device_user_id],
                );
                applied += 1;
            }
            Err(err) if err.is_offline() => {
                event(&conn, Some(member.member_id), device_user_id, command, "offline", &err.to_string());
                left = pending[index..].to_vec();
                fatal = Some(err);
                break;
            }
            Err(err) => {
                event(&conn, Some(member.member_id), device_user_id, command, "error", &err.to_string());
                set_member_state(&conn, member.member_id, "error", Some(&err.to_string()));
                left.push(pending[index].clone());
                failed += 1;
            }
        }
    }
    if applied > 0 || failed > 0 {
        log::info!("reader sync: {applied} applied, {failed} failed, {} left", left.len());
    }
    match fatal {
        Some(err) => {
            let report = Report {
                state: "offline".into(),
                applied,
                failed,
                pending: left.len(),
                error: Some(err.to_string()),
                ..Report::default()
            };
            finish(ctx, report, left)
        }
        None => {
            let report = Report { state: "connected".into(), applied, failed, pending: left.len(), ..Report::default() };
            finish(ctx, report, left)
        }
    }
}

/// Connect to the reader and read its information (button "Probar conexión").
pub fn test(ctx: &Ctx) -> Result<DeviceInfo, GateError> {
    let mut driver = make_driver(ctx.gate, HashMap::new())?;
    let info = driver.test_connection()?;
    ctx.shared.update(|status| status.device = Some(info.clone()));
    Ok(info)
}

/// Read the reader's user list into `device_users` without changing the
/// reader. Allowed in dry-run mode too: it only reads.
pub fn refresh_users(ctx: &Ctx) -> Result<usize, GateError> {
    let mut driver = make_driver(ctx.gate, HashMap::new())?;
    driver.connect()?;
    let users = driver.list_users()?;
    let conn = ctx.db.lock();
    store_device_users(&conn, &users).map_err(|e| GateError::Device(e.to_string()))?;
    event(&conn, None, "", "list", "ok", &format!("{} users", users.len()));
    Ok(users.len())
}

/// Last commands sent (or simulated), newest first.
pub fn recent_events(conn: &Connection, limit: u32) -> rusqlite::Result<Vec<serde_json::Value>> {
    let mut stmt = conn.prepare(
        "SELECT e.at, e.member_id, e.device_user_id, e.command, e.result, e.detail,
                (SELECT trim(m.apellidos || ' ' || m.nombre) FROM members m WHERE m.id = e.member_id)
         FROM gate_events e ORDER BY e.id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |row| {
        Ok(json!({
            "at": row.get::<_, String>(0)?,
            "member_id": row.get::<_, Option<i64>>(1)?,
            "device_user_id": row.get::<_, String>(2)?,
            "command": row.get::<_, String>(3)?,
            "result": row.get::<_, String>(4)?,
            "detail": row.get::<_, String>(5)?,
            "member": row.get::<_, Option<String>>(6)?,
        }))
    })?;
    rows.collect()
}

/// Background task: synchronize after every change of a wanted state and on
/// the configured interval.
pub async fn worker(app: AppState) {
    let interval = Duration::from_secs(app.settings.gate.sync_interval_min.max(1) as u64 * 60);
    loop {
        let task_app = app.clone();
        let _ = tokio::task::spawn_blocking(move || {
            sync_once(&Ctx::of(&task_app), false);
        })
        .await;
        if !app.settings.gate.enabled {
            // Nothing to do until the program is restarted with the reader on.
            return;
        }
        tokio::select! {
            _ = app.access_notify.notified() => {
                // Let a burst of edits settle into one pass.
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
            _ = tokio::time::sleep(interval) => {}
        }
    }
}

/// `sparta.exe --gate-test`: write the device information and the user list
/// to `logs\gate-report.txt`.
pub fn write_gate_report(gate: &settings::Gate, logs_dir: &Path) -> std::io::Result<PathBuf> {
    use std::fmt::Write as _;
    let path = logs_dir.join("gate-report.txt");
    let mut text = String::new();
    let _ = writeln!(text, "Sparta Gym - gate test");
    let _ = writeln!(text, "Date:      {}", now_string());
    let _ = writeln!(text, "Driver:    {}", gate.driver);
    let _ = writeln!(text, "Address:   {}:{}", gate.ip, gate.port);
    let _ = writeln!(text, "Device id: {}", gate.device_id);
    let _ = writeln!(text, "Timeout:   {} ms", gate.timeout_ms);
    let _ = writeln!(text);

    let outcome: Result<(DeviceInfo, Vec<GateUser>), GateError> = (|| {
        let mut driver = make_driver(gate, HashMap::new())?;
        let info = driver.test_connection()?;
        let users = driver.list_users()?;
        Ok((info, users))
    })();
    match outcome {
        Ok((info, users)) => {
            let show = |value: Option<u32>| value.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string());
            let _ = writeln!(text, "RESULT: CONNECTED");
            let _ = writeln!(text, "Model:        {}", info.model);
            let _ = writeln!(text, "Firmware:     {}", info.firmware);
            let _ = writeln!(text, "Serial:       {}", info.serial);
            let _ = writeln!(text, "Users:        {}", show(info.users));
            let _ = writeln!(text, "Fingerprints: {}", show(info.fingerprints));
            let _ = writeln!(text, "Cards:        {}", show(info.cards));
            let _ = writeln!(text, "Records:      {}", show(info.records));
            let _ = writeln!(text);
            let _ = writeln!(text, "Users read from the terminal: {}", users.len());
            let _ = writeln!(text, "{:>10}  {:>12}  {:<24}  {:<9}  {}", "ID", "CARD", "NAME", "STATUS", "GROUP");
            for user in &users {
                let _ = writeln!(
                    text,
                    "{:>10}  {:>12}  {:<24}  {:<9}  {}",
                    user.user_id,
                    if user.card.is_empty() { "-" } else { user.card.as_str() },
                    user.name,
                    if user.enabled { "enabled" } else { "disabled" },
                    user.group.map(|g| g.to_string()).unwrap_or_default()
                );
            }
        }
        Err(err) => {
            let _ = writeln!(text, "RESULT: FAILED");
            let _ = writeln!(text, "Error:  {err}");
        }
    }
    fs::create_dir_all(logs_dir)?;
    // Windows line endings: the file is meant to be opened in Notepad.
    fs::write(&path, text.replace('\n', "\r\n"))?;
    Ok(path)
}

#[cfg(test)]
mod tests;
