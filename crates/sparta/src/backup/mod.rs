//! Backups: a zip with an encrypted database snapshot, an encrypted JSON
//! export and the photo and document folders; restore from such a zip.
//!
//! Nothing readable ever leaves the program: `gym.db` inside the zip is a
//! SQLCipher file with the same key, `gym.json.enc` is AES-256-GCM with a key
//! derived from it. Plain JSON is only produced on request by the program.

pub mod rotation;

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::Aes256Gcm;
use anyhow::{anyhow, bail, Context};
use chrono::{NaiveDate, NaiveDateTime, Timelike};
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{json, Map, Value};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use crate::app::{now_string, App, AppState};
use crate::db::{self, Db};
use crate::dbkey;
use crate::media;
use crate::paths::Paths;

const DB_ENTRY: &str = "gym.db";
const JSON_ENTRY: &str = "gym.json.enc";
/// Header of the encrypted JSON export: magic, then a 12-byte nonce.
const JSON_MAGIC: &[u8; 6] = b"SPGJ1\n";
const NONCE_LEN: usize = 12;
/// A backup older than this turns the indicator red.
const STALE_AFTER_DAYS: i64 = 2;

// ------------------------------------------------------------ JSON export

/// All tables as JSON. Used for the encrypted export inside backups and for
/// the explicit "export data" action of the program.
pub fn export_json(conn: &Connection) -> rusqlite::Result<Value> {
    let mut tables = Map::new();
    let names: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for table in names {
        // Table names come from sqlite_master of our own schema.
        let mut stmt = conn.prepare(&format!("SELECT * FROM \"{}\"", table.replace('"', "\"\"")))?;
        let columns: Vec<String> = stmt.column_names().map(|c| c.to_string()).collect();
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let mut object = Map::new();
            for (index, column) in columns.iter().enumerate() {
                let value = match row.get_ref(index)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(i) => json!(i),
                    ValueRef::Real(f) => json!(f),
                    ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
                    ValueRef::Blob(b) => Value::String(b.iter().map(|x| format!("{x:02x}")).collect()),
                };
                object.insert(column.clone(), value);
            }
            out.push(Value::Object(object));
        }
        tables.insert(table, Value::Array(out));
    }
    let schema_version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(json!({
        "format": "sparta-gym-export",
        "format_version": 1,
        "schema_version": schema_version,
        "exported_at": now_string(),
        "tables": tables,
    }))
}

fn json_cipher() -> anyhow::Result<Aes256Gcm> {
    Aes256Gcm::new_from_slice(&dbkey::derived_key("backup-json")).map_err(|_| anyhow!("bad key length"))
}

/// Encrypt the JSON export: magic + random nonce + ciphertext with tag.
pub fn encrypt_json(plain: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|e| anyhow!("no random source: {e}"))?;
    let sealed = json_cipher()?
        .encrypt(&nonce.into(), plain)
        .map_err(|_| anyhow!("encryption failed"))?;
    let mut out = Vec::with_capacity(JSON_MAGIC.len() + NONCE_LEN + sealed.len());
    out.extend_from_slice(JSON_MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Decrypt an export produced by `encrypt_json` with the same embedded key.
/// The program itself only writes these files; tests read them back.
#[cfg_attr(not(test), allow(dead_code))]
pub fn decrypt_json(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    let header = JSON_MAGIC.len() + NONCE_LEN;
    if data.len() < header || &data[..JSON_MAGIC.len()] != JSON_MAGIC {
        bail!("not an encrypted export");
    }
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&data[JSON_MAGIC.len()..header]);
    json_cipher()?
        .decrypt(&nonce.into(), &data[header..])
        .map_err(|_| anyhow!("wrong key or damaged export"))
}

// ---------------------------------------------------------------- archive

/// Entry names accepted when restoring; everything else in a zip is ignored,
/// so an archive can never write outside the photo and document folders.
fn media_target(paths: &Paths, entry: &str) -> Option<PathBuf> {
    let entry = entry.replace('\\', "/");
    if let Some(name) = entry.strip_prefix("photos/") {
        let stem = name.strip_suffix(".jpg")?;
        if !stem.is_empty() && stem.len() <= 18 && stem.chars().all(|c| c.is_ascii_digit()) {
            return Some(paths.photos.join(name));
        }
        return None;
    }
    if let Some(rest) = entry.strip_prefix("docs/") {
        let (member, name) = rest.split_once('/')?;
        if !member.is_empty()
            && member.len() <= 18
            && member.chars().all(|c| c.is_ascii_digit())
            && media::is_safe_doc_name(name)
        {
            return Some(paths.docs.join(member).join(name));
        }
    }
    None
}

fn sorted_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.sort();
    files
}

/// Take an encrypted snapshot of the live database with `VACUUM INTO`.
/// The working file is never copied directly.
pub fn snapshot_db(db: &Db, target: &Path) -> anyhow::Result<()> {
    if target.exists() {
        fs::remove_file(target)?;
    }
    let target_text = target.to_string_lossy().to_string();
    {
        let conn = db.lock();
        conn.execute("VACUUM INTO ?1", [&target_text])
            .context("VACUUM INTO failed")?;
    }
    // The snapshot must be a SQLCipher file that opens with our key.
    let mut head = [0u8; 16];
    File::open(target)?.read_exact(&mut head)?;
    if head.starts_with(b"SQLite format 3") {
        let _ = fs::remove_file(target);
        bail!("snapshot is not encrypted");
    }
    db::open_connection(target, &dbkey::db_key()).map_err(|e| anyhow!("snapshot unreadable: {e}"))?;
    Ok(())
}

/// Build the backup zip at `out`. `work` is a private scratch folder.
pub fn create_archive(db: &Db, paths: &Paths, password: &str, out: &Path, work: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(work)?;
    let snapshot = work.join("snapshot.db");
    snapshot_db(db, &snapshot)?;

    let export = {
        let conn = db::open_connection(&snapshot, &dbkey::db_key()).map_err(|e| anyhow!(e.to_string()))?;
        export_json(&conn)?
    };
    let sealed_json = encrypt_json(&serde_json::to_vec(&export)?)?;

    // Everything inside is already compressed or encrypted, so entries are
    // stored as they are.
    let options = || {
        let base = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);
        if password.is_empty() {
            base
        } else {
            base.with_aes_encryption(AesMode::Aes256, password)
        }
    };

    let mut zip = ZipWriter::new(File::create(out)?);
    zip.start_file(DB_ENTRY, options())?;
    io::copy(&mut File::open(&snapshot)?, &mut zip)?;
    zip.start_file(JSON_ENTRY, options())?;
    zip.write_all(&sealed_json)?;

    for file in sorted_files(&paths.photos) {
        let Some(name) = file.file_name().and_then(|n| n.to_str()) else { continue };
        let entry = format!("photos/{name}");
        if file.is_file() && media_target(paths, &entry).is_some() {
            zip.start_file(entry, options())?;
            io::copy(&mut File::open(&file)?, &mut zip)?;
        }
    }
    for member_dir in sorted_files(&paths.docs) {
        let Some(member) = member_dir.file_name().and_then(|n| n.to_str()) else { continue };
        if !member_dir.is_dir() {
            continue;
        }
        for file in sorted_files(&member_dir) {
            let Some(name) = file.file_name().and_then(|n| n.to_str()) else { continue };
            let entry = format!("docs/{member}/{name}");
            if file.is_file() && media_target(paths, &entry).is_some() {
                zip.start_file(entry, options())?;
                io::copy(&mut File::open(&file)?, &mut zip)?;
            }
        }
    }
    let file = zip.finish()?;
    file.sync_all()?;
    let _ = fs::remove_file(&snapshot);
    Ok(())
}

#[derive(Debug)]
pub enum RestoreError {
    /// The zip is password protected and the configured password does not fit.
    Password,
    /// The archive has no database, or it does not open with this exe's key.
    NotOurs(String),
    Other(anyhow::Error),
}

impl From<anyhow::Error> for RestoreError {
    fn from(err: anyhow::Error) -> Self {
        RestoreError::Other(err)
    }
}

impl From<io::Error> for RestoreError {
    fn from(err: io::Error) -> Self {
        RestoreError::Other(err.into())
    }
}

impl From<rusqlite::Error> for RestoreError {
    fn from(err: rusqlite::Error) -> Self {
        RestoreError::Other(err.into())
    }
}

fn zip_error(err: zip::result::ZipError) -> RestoreError {
    match err {
        zip::result::ZipError::InvalidPassword => RestoreError::Password,
        other => {
            let text = other.to_string();
            if text.to_lowercase().contains("password") {
                RestoreError::Password
            } else {
                RestoreError::Other(anyhow!(text))
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RestoreSummary {
    pub members: i64,
    pub photos: usize,
    pub docs: usize,
    /// Copy of the database as it was right before the restore.
    pub safety_copy: String,
}

/// Restore the database and files from a backup zip.
///
/// Order: check the archive completely first, copy the current database
/// aside, and only then replace anything.
pub fn restore_archive(
    db: &Db,
    paths: &Paths,
    password: &str,
    zip_path: &Path,
    work: &Path,
) -> Result<RestoreSummary, RestoreError> {
    fs::create_dir_all(work)?;
    let mut archive = ZipArchive::new(File::open(zip_path)?)
        .map_err(|e| RestoreError::NotOurs(format!("not a zip archive: {e}")))?;

    // 1. Extract and verify the database before touching anything.
    let incoming = work.join("incoming.db");
    {
        let mut entry = archive.by_name_decrypt(DB_ENTRY, password.as_bytes()).map_err(|e| match e {
            zip::result::ZipError::FileNotFound => RestoreError::NotOurs("no gym.db in the archive".into()),
            other => zip_error(other),
        })?;
        let mut out = File::create(&incoming)?;
        io::copy(&mut entry, &mut out).map_err(|e| {
            if e.to_string().to_lowercase().contains("password") {
                RestoreError::Password
            } else {
                RestoreError::Other(e.into())
            }
        })?;
    }
    let source = db::open_connection(&incoming, &dbkey::db_key())
        .map_err(|e| RestoreError::NotOurs(e.to_string()))?;
    let version: i64 = source.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 || version > db::schema::LATEST_VERSION {
        return Err(RestoreError::NotOurs(format!("unsupported schema version {version}")));
    }

    // 2. Safety copy of the current database.
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let safety = paths.data.join(format!("pre-restore-{stamp}.db"));
    snapshot_db(db, &safety).map_err(RestoreError::Other)?;

    // 3. Replace the live database content in one step.
    {
        let mut live = db.lock();
        {
            let backup = rusqlite::backup::Backup::new(&source, &mut live)?;
            backup.run_to_completion(256, Duration::ZERO, None)?;
        }
        db::schema::migrate(&mut live)?;
    }
    drop(source);
    let _ = fs::remove_file(&incoming);

    // 4. Photos and documents. Existing files with the same name are
    //    replaced; files that are not in the archive stay.
    let mut photos = 0;
    let mut docs = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index_decrypt(index, password.as_bytes()).map_err(zip_error)?;
        if entry.is_dir() {
            continue;
        }
        let name = match entry.name() {
            Ok(name) => name.to_string(),
            Err(_) => continue,
        };
        let Some(target) = media_target(paths, &name) else { continue };
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        media::write_atomic(&target, &bytes)?;
        if name.starts_with("photos/") {
            photos += 1;
        } else {
            docs += 1;
        }
    }

    let members: i64 = db.lock().query_row("SELECT count(*) FROM members", [], |row| row.get(0))?;
    Ok(RestoreSummary {
        members,
        photos,
        docs,
        safety_copy: safety.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string(),
    })
}

// ------------------------------------------------- scheduled / manual run

/// Run-time backup state shared by the scheduler, the API and the indicator.
#[derive(Default)]
pub struct BackupState {
    inner: Mutex<StateInner>,
    /// Settings saved from the settings screen in this run. Until then the
    /// ones read from settings.json at start are in force.
    saved: std::sync::RwLock<Option<crate::settings::Backup>>,
}

/// Backup settings in force right now.
pub fn config(app: &App) -> crate::settings::Backup {
    app.backup
        .saved
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or_else(|| app.settings.backup.clone())
}

/// Folders and schedule as the settings screen sends them.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ConfigInput {
    pub dirs: Vec<String>,
    pub hour: u32,
    pub keep_daily: u32,
    pub keep_monthly: u32,
}

/// Most folders a backup is delivered to.
const MAX_DIRS: usize = 5;

/// Check what the settings screen sent. Returns the dictionary key of the
/// problem. The zip password is not editable here and is carried over.
pub fn validate_config(input: &ConfigInput, current: &crate::settings::Backup) -> Result<crate::settings::Backup, &'static str> {
    if input.hour > 23 || !(1..=365).contains(&input.keep_daily) || input.keep_monthly > 120 {
        return Err("error.backup_settings_invalid");
    }
    let mut dirs: Vec<String> = Vec::new();
    for dir in &input.dirs {
        let dir = dir.trim();
        if dir.is_empty() {
            continue;
        }
        if !Path::new(dir).is_absolute() {
            return Err("error.dir_invalid");
        }
        if !dirs.iter().any(|known| known.eq_ignore_ascii_case(dir)) {
            dirs.push(dir.to_string());
        }
    }
    if dirs.len() > MAX_DIRS {
        return Err("error.backup_settings_invalid");
    }
    Ok(crate::settings::Backup {
        dirs,
        hour: input.hour,
        keep_daily: input.keep_daily,
        keep_monthly: input.keep_monthly,
        password: current.password.clone(),
    })
}

/// Save new folders and schedule: into settings.json, so they survive a
/// restart, and into the running program, so they apply at once.
pub fn save_config(app: &App, input: &ConfigInput) -> Result<(), &'static str> {
    let current = config(app);
    let wanted = validate_config(input, &current)?;
    // A folder that is being added must exist; kept ones may be offline.
    for dir in &wanted.dirs {
        let known = current.dirs.iter().any(|old| old.eq_ignore_ascii_case(dir));
        if !known && !Path::new(dir).is_dir() {
            return Err("error.dir_invalid");
        }
    }
    app.settings.save_backup(&app.paths.settings, &wanted).map_err(|err| {
        log::error!("cannot write settings.json: {err}");
        "error.settings_write"
    })?;
    log::info!(
        "backup settings saved: {} folder(s), daily at {}:00, keep {} daily and {} monthly",
        wanted.dirs.len(),
        wanted.hour,
        wanted.keep_daily,
        wanted.keep_monthly
    );
    *app.backup.saved.write().unwrap_or_else(|p| p.into_inner()) = Some(wanted);
    // Folder checks are cached; the list has changed.
    app.backup.inner.lock().unwrap_or_else(|p| p.into_inner()).dir_checks.clear();
    Ok(())
}

/// Where the archives of a configured folder go. Copies of the demo
/// database are kept apart, in a sub-folder, so they never mix with real ones.
fn delivery_dir(demo: bool, dir: &str) -> PathBuf {
    if demo {
        Path::new(dir).join("demo")
    } else {
        PathBuf::from(dir)
    }
}

#[derive(Default)]
struct StateInner {
    running: bool,
    last_attempt: Option<Instant>,
    /// Result of the last write check per folder: `None` = fine.
    dir_checks: Vec<(String, Instant, Option<String>)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DirResult {
    pub dir: String,
    pub ok: bool,
    pub file: Option<String>,
    pub error: Option<String>,
    pub deleted: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub at: String,
    pub ok: bool,
    pub results: Vec<DirResult>,
}

/// Check that a folder exists and accepts new files.
fn check_dir(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err("folder does not exist".to_string());
    }
    let probe = dir.join(format!(".sparta-write-test-{}.tmp", std::process::id()));
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(err) => Err(format!("cannot write: {err}")),
    }
}

/// Copy the finished archive into one folder under its final name and apply
/// the retention rule there.
fn deliver(archive: &Path, dir: &Path, now: NaiveDateTime, keep_daily: u32, keep_monthly: u32) -> Result<(String, usize), String> {
    check_dir(dir)?;
    let today = now.date();
    // The first copy of a day has no time in its name; any further copy does,
    // even when the first one has already been rotated away.
    let has_copy_today = fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .any(|n| rotation::parse_name(&n).map(|stamp| stamp.date == today).unwrap_or(false))
        })
        .unwrap_or(false);
    let name = if has_copy_today {
        rotation::file_name(today, Some((now.hour(), now.minute())))
    } else {
        rotation::file_name(today, None)
    };
    let final_path = dir.join(&name);
    // Write under a temporary name first: cloud sync tools must never see a
    // half-written .zip.
    let tmp_path = dir.join(format!("{}.tmp", name.trim_end_matches(".zip")));
    let copy = fs::copy(archive, &tmp_path)
        .and_then(|_| {
            if final_path.exists() {
                fs::remove_file(&final_path)?;
            }
            fs::rename(&tmp_path, &final_path)
        });
    if let Err(err) = copy {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("cannot write the backup: {err}"));
    }

    // Retention: only files matching our own name pattern can be removed.
    let names: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().is_file())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    let mut deleted = 0;
    for victim in rotation::victims(&names, keep_daily, keep_monthly) {
        if victim != name && fs::remove_file(dir.join(&victim)).is_ok() {
            deleted += 1;
        }
    }
    Ok((name, deleted))
}

/// Remove scratch folders left by an interrupted run.
fn clean_work_dirs(data_dir: &Path) {
    if let Ok(entries) = fs::read_dir(data_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("backup-work-") && entry.path().is_dir() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Make a backup now and deliver it to every configured folder.
pub fn run(app: &App) -> anyhow::Result<Outcome> {
    let config = config(app);
    if config.dirs.is_empty() {
        bail!("no backup folder configured");
    }
    {
        let mut state = app.backup.inner.lock().unwrap_or_else(|p| p.into_inner());
        if state.running {
            bail!("a backup is already running");
        }
        state.running = true;
        state.last_attempt = Some(Instant::now());
    }
    let result = run_inner(app);
    {
        let mut state = app.backup.inner.lock().unwrap_or_else(|p| p.into_inner());
        state.running = false;
        if let Ok(outcome) = &result {
            state.dir_checks = outcome
                .results
                .iter()
                .map(|r| (r.dir.clone(), Instant::now(), r.error.clone()))
                .collect();
        }
    }
    result
}

fn run_inner(app: &App) -> anyhow::Result<Outcome> {
    let config = config(app);
    clean_work_dirs(&app.paths.data);
    let now = chrono::Local::now().naive_local();
    let work = app.paths.data.join(format!("backup-work-{}", now.format("%Y%m%d-%H%M%S")));
    let archive = work.join("backup.zip");
    let built = create_archive(&app.db, &app.paths, &config.password, &archive, &work);
    if let Err(err) = built {
        let _ = fs::remove_dir_all(&work);
        log::error!("backup failed: {err:#}");
        let conn = app.db.lock();
        let _ = db::meta_set(&conn, "backup_last_error", &format!("{err:#}"));
        return Err(err);
    }

    let mut results = Vec::new();
    for dir in &config.dirs {
        let target = delivery_dir(app.demo, dir);
        // The demo sub-folder is made on demand inside an existing folder.
        if app.demo && Path::new(dir).is_dir() {
            let _ = fs::create_dir_all(&target);
        }
        let outcome = deliver(&archive, &target, now, config.keep_daily, config.keep_monthly);
        match outcome {
            Ok((file, deleted)) => {
                log::info!("backup written to {dir}\\{file} ({deleted} old file(s) removed)");
                results.push(DirResult { dir: dir.clone(), ok: true, file: Some(file), error: None, deleted });
            }
            Err(error) => {
                log::error!("backup to {dir} failed: {error}");
                results.push(DirResult { dir: dir.clone(), ok: false, file: None, error: Some(error), deleted: 0 });
            }
        }
    }
    let _ = fs::remove_dir_all(&work);

    let at = now_string();
    let ok = results.iter().any(|r| r.ok);
    {
        let conn = app.db.lock();
        if ok {
            let _ = db::meta_set(&conn, "backup_last_ok", &at);
        }
        let errors: Vec<String> = results
            .iter()
            .filter_map(|r| r.error.as_ref().map(|e| format!("{}: {e}", r.dir)))
            .collect();
        let _ = db::meta_set(&conn, "backup_last_error", &errors.join("; "));
    }
    Ok(Outcome { at, ok, results })
}

/// Background task: one backup per day, at `backup.hour` or as soon after it
/// as the computer is on.
pub async fn scheduler(app: AppState) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        // Demo data is copied only when the operator asks for it.
        let config = config(&app);
        if app.demo || config.dirs.is_empty() {
            continue;
        }
        let now = chrono::Local::now().naive_local();
        if now.hour() < config.hour {
            continue;
        }
        let done_today = last_ok(&app).map(|at| at.date() == now.date()).unwrap_or(false);
        if done_today {
            continue;
        }
        let recently_tried = {
            let state = app.backup.inner.lock().unwrap_or_else(|p| p.into_inner());
            state.running || state.last_attempt.map(|t| t.elapsed() < Duration::from_secs(30 * 60)).unwrap_or(false)
        };
        if recently_tried {
            continue;
        }
        let task_app = app.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(err) = run(&task_app) {
                log::error!("scheduled backup failed: {err:#}");
            }
        })
        .await;
    }
}

// -------------------------------------------------------------- indicator

fn last_ok(app: &App) -> Option<NaiveDateTime> {
    let conn = app.db.lock();
    db::meta_get(&conn, "backup_last_ok")
        .ok()
        .flatten()
        .and_then(|text| NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M:%S").ok())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Indicator {
    pub color: &'static str,
    pub text: String,
}

/// Decide the colour and text of the backup indicator.
pub fn indicator_for(
    dict: &crate::i18n::Dict,
    dirs: &[String],
    bad_dir: Option<&str>,
    last_ok: Option<NaiveDateTime>,
    today: NaiveDate,
) -> Indicator {
    if dirs.is_empty() {
        return Indicator { color: "orange", text: dict.t("backup.not_configured") };
    }
    if let Some(path) = bad_dir {
        return Indicator { color: "red", text: dict.tf("backup.invalid_path", &[("path", path)]) };
    }
    match last_ok {
        None => Indicator { color: "orange", text: dict.t("backup.never") },
        Some(at) => {
            let date = at.format("%d/%m/%Y %H:%M").to_string();
            if (today - at.date()).num_days() > STALE_AFTER_DAYS {
                Indicator { color: "red", text: dict.tf("backup.old", &[("date", &date)]) }
            } else {
                Indicator { color: "green", text: dict.tf("backup.last", &[("date", &date)]) }
            }
        }
    }
}

/// Current folder problems, re-checked at most every ten minutes per folder
/// so that cloud-synced folders are not written to on every status poll.
fn first_bad_dir(app: &App) -> Option<String> {
    let mut state = app.backup.inner.lock().unwrap_or_else(|p| p.into_inner());
    for dir in &config(app).dirs {
        let path = Path::new(dir);
        if !path.is_dir() {
            return Some(dir.clone());
        }
        let cached = state
            .dir_checks
            .iter()
            .find(|(d, at, _)| d == dir && at.elapsed() < Duration::from_secs(600))
            .map(|(_, _, error)| error.clone());
        let error = match cached {
            Some(error) => error,
            None => {
                let error = check_dir(path).err();
                state.dir_checks.retain(|(d, _, _)| d != dir);
                state.dir_checks.push((dir.clone(), Instant::now(), error.clone()));
                error
            }
        };
        if error.is_some() {
            return Some(dir.clone());
        }
    }
    None
}

pub fn indicator(app: &App) -> Indicator {
    let bad = first_bad_dir(app);
    indicator_for(
        &app.dict,
        &config(app).dirs,
        bad.as_deref(),
        last_ok(app),
        crate::app::today(),
    )
}

/// Details for the settings window.
pub fn status(app: &App) -> Value {
    let config = config(app);
    let dirs: Vec<Value> = config
        .dirs
        .iter()
        .map(|dir| {
            let error = check_dir(Path::new(dir)).err();
            json!({ "dir": dir, "ok": error.is_none(), "error": error })
        })
        .collect();
    let conn = app.db.lock();
    json!({
        "demo": app.demo,
        "dirs": dirs,
        "hour": config.hour,
        "keep_daily": config.keep_daily,
        "keep_monthly": config.keep_monthly,
        "encrypted_zip": !config.password.is_empty(),
        "last_ok": db::meta_get(&conn, "backup_last_ok").ok().flatten(),
        "last_error": db::meta_get(&conn, "backup_last_error").ok().flatten().filter(|e| !e.is_empty()),
    })
}

#[cfg(test)]
mod tests;
