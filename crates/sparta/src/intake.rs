//! New-member intake from a phone on the local network.
//!
//! The owner shows a QR code; the newcomer's phone opens a one-page upload
//! form on a separate port and sends two pictures: the member and the filled
//! paper form. They land in the "Altas pendientes" queue, from which a card
//! is filled in. The link carries a random token that works for one intake
//! and fifteen minutes.

use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::app::now_string;
use crate::media;
use crate::paths::Paths;

pub const TOKEN_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Picture of the person.
    Photo,
    /// Picture of the filled paper form.
    Form,
}

impl Kind {
    pub fn parse(text: &str) -> Option<Kind> {
        match text {
            "photo" => Some(Kind::Photo),
            "form" => Some(Kind::Form),
            _ => None,
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Kind::Photo => "photo.jpg",
            Kind::Form => "form.jpg",
        }
    }

    fn column(self) -> &'static str {
        match self {
            Kind::Photo => "has_photo",
            Kind::Form => "has_form",
        }
    }
}

struct TokenInfo {
    created: Instant,
    /// The intake this token feeds, once the first picture has arrived.
    intake_id: Option<i64>,
}

/// Upload tokens that are currently valid. Kept in memory only: a restart
/// simply invalidates open links.
#[derive(Default)]
pub struct IntakeState {
    tokens: Mutex<HashMap<String, TokenInfo>>,
}

impl IntakeState {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, TokenInfo>> {
        self.tokens.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Create a token: 128 random bits as hex.
    pub fn new_token(&self) -> anyhow::Result<String> {
        self.new_token_at(Instant::now())
    }

    fn new_token_at(&self, now: Instant) -> anyhow::Result<String> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| anyhow!("no random source: {e}"))?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut tokens = self.lock();
        tokens.retain(|_, info| now.duration_since(info.created) < TOKEN_TTL);
        tokens.insert(token.clone(), TokenInfo { created: now, intake_id: None });
        Ok(token)
    }

    /// Whether the token exists and has not expired.
    pub fn is_valid(&self, token: &str) -> bool {
        self.is_valid_at(token, Instant::now())
    }

    fn is_valid_at(&self, token: &str, now: Instant) -> bool {
        self.lock()
            .get(token)
            .map(|info| now.duration_since(info.created) < TOKEN_TTL)
            .unwrap_or(false)
    }

    fn intake_of(&self, token: &str) -> Option<Option<i64>> {
        let tokens = self.lock();
        let info = tokens.get(token)?;
        if info.created.elapsed() >= TOKEN_TTL {
            return None;
        }
        Some(info.intake_id)
    }

    fn bind(&self, token: &str, intake_id: i64) {
        if let Some(info) = self.lock().get_mut(token) {
            info.intake_id = Some(intake_id);
        }
    }

    /// The phone pressed "done": the link stops working.
    pub fn finish(&self, token: &str) {
        self.lock().remove(token);
    }
}

pub fn intake_dir(paths: &Paths, id: i64) -> PathBuf {
    paths.data.join("intake").join(id.to_string())
}

pub fn file_path(paths: &Paths, id: i64, kind: Kind) -> PathBuf {
    intake_dir(paths, id).join(kind.file_name())
}

/// Store a picture sent from the phone. The first picture of a token creates
/// the intake; a second picture of the same kind replaces the first one.
pub fn save_upload(
    state: &IntakeState,
    db: &crate::db::Db,
    paths: &Paths,
    token: &str,
    kind: Kind,
    upload: &[u8],
) -> anyhow::Result<i64> {
    let Some(bound) = state.intake_of(token) else {
        bail!("token expired");
    };
    // Decode before anything is created: a bad file leaves no empty intake.
    let jpeg = media::to_jpeg(upload, media::SCAN_MAX_SIDE)?;
    let id = match bound {
        Some(id) => id,
        None => {
            let id = create(&db.lock())?;
            state.bind(token, id);
            id
        }
    };
    media::write_atomic(&file_path(paths, id, kind), &jpeg)?;
    mark_file(&db.lock(), id, kind)?;
    Ok(id)
}

pub fn create(conn: &Connection) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO intakes(created_at, status) VALUES (?1, 'pending')",
        [now_string()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn mark_file(conn: &Connection, id: i64, kind: Kind) -> rusqlite::Result<()> {
    // `column` is one of two fixed names, never user input.
    conn.execute(
        &format!("UPDATE intakes SET {} = 1 WHERE id = ?1", kind.column()),
        [id],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Pending {
    pub id: i64,
    pub created_at: String,
    pub has_photo: bool,
    pub has_form: bool,
}

pub fn list_pending(conn: &Connection) -> rusqlite::Result<Vec<Pending>> {
    let mut stmt = conn.prepare(
        "SELECT id, created_at, has_photo, has_form FROM intakes
         WHERE status = 'pending' AND (has_photo = 1 OR has_form = 1)
         ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(Pending {
            id: row.get(0)?,
            created_at: row.get(1)?,
            has_photo: row.get(2)?,
            has_form: row.get(3)?,
        })
    })?;
    rows.collect()
}

fn pending(conn: &Connection, id: i64) -> rusqlite::Result<Option<Pending>> {
    conn.query_row(
        "SELECT id, created_at, has_photo, has_form FROM intakes WHERE id = ?1 AND status = 'pending'",
        [id],
        |row| {
            Ok(Pending {
                id: row.get(0)?,
                created_at: row.get(1)?,
                has_photo: row.get(2)?,
                has_form: row.get(3)?,
            })
        },
    )
    .optional()
}

#[derive(Debug)]
pub enum AssignError {
    NoSuchIntake,
    NoSuchMember,
    Other(anyhow::Error),
}

impl From<rusqlite::Error> for AssignError {
    fn from(err: rusqlite::Error) -> Self {
        AssignError::Other(err.into())
    }
}

impl From<std::io::Error> for AssignError {
    fn from(err: std::io::Error) -> Self {
        AssignError::Other(err.into())
    }
}

impl From<anyhow::Error> for AssignError {
    fn from(err: anyhow::Error) -> Self {
        AssignError::Other(err)
    }
}

/// Attach the pictures of an intake to a member: the photo becomes the
/// member photo, the form goes to the member's documents. The intake leaves
/// the queue.
pub fn assign(conn: &Connection, paths: &Paths, id: i64, member_id: i64) -> Result<(), AssignError> {
    let Some(intake) = pending(conn, id)? else {
        return Err(AssignError::NoSuchIntake);
    };
    let exists: i64 = conn.query_row("SELECT count(*) FROM members WHERE id = ?1", [member_id], |r| r.get(0))?;
    if exists == 0 {
        return Err(AssignError::NoSuchMember);
    }
    if intake.has_photo {
        let bytes = fs::read(file_path(paths, id, Kind::Photo))?;
        media::save_photo(&paths.photos, member_id, &bytes)?;
        conn.execute(
            "UPDATE members SET photo_version = photo_version + 1 WHERE id = ?1",
            [member_id],
        )?;
    }
    if intake.has_form {
        let bytes = fs::read(file_path(paths, id, Kind::Form))?;
        media::save_doc(&paths.docs, member_id, &bytes)?;
    }
    conn.execute(
        "UPDATE intakes SET status = 'done', member_id = ?1, closed_at = ?2 WHERE id = ?3",
        params![member_id, now_string(), id],
    )?;
    remove_files(paths, id);
    Ok(())
}

/// Drop an intake from the queue together with its pictures.
pub fn discard(conn: &Connection, paths: &Paths, id: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE intakes SET status = 'discarded', closed_at = ?1 WHERE id = ?2 AND status = 'pending'",
        params![now_string(), id],
    )?;
    if changed > 0 {
        remove_files(paths, id);
    }
    Ok(changed > 0)
}

/// Pictures of people's documents are not kept once the intake is closed.
fn remove_files(paths: &Paths, id: i64) {
    let dir = intake_dir(paths, id);
    for kind in [Kind::Photo, Kind::Form] {
        let _ = fs::remove_file(dir.join(kind.file_name()));
    }
    let _ = fs::remove_dir(&dir);
}

/// The address of this computer on the local network, found by asking the
/// system which interface it would use for an outside address. No packet is
/// sent.
pub fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    if ip.is_unspecified() || ip.is_loopback() {
        None
    } else {
        Some(ip)
    }
}

/// QR code of a URL as an SVG image.
pub fn qr_svg(url: &str) -> anyhow::Result<String> {
    let code = qrcode::QrCode::new(url.as_bytes()).map_err(|e| anyhow!("cannot build the QR code: {e}"))?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(260, 260)
        .quiet_zone(true)
        .build())
}

pub fn upload_url(ip: IpAddr, port: u16, token: &str) -> String {
    format!("http://{ip}:{port}/alta?t={token}")
}

/// Whether a path lies inside the intake folder (defensive check for API
/// handlers that serve files by id).
pub fn is_intake_file(paths: &Paths, path: &Path) -> bool {
    path.starts_with(paths.data.join("intake"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{schema, Db};
    use crate::dbkey;
    use image::{DynamicImage, ImageFormat, RgbImage};
    use std::io::Cursor;

    fn png() -> Vec<u8> {
        let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(900, 600, image::Rgb([10, 120, 200])));
        let mut bytes = Vec::new();
        image.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png).unwrap();
        bytes
    }

    struct Sandbox {
        root: PathBuf,
        paths: Paths,
        db: Db,
        state: IntakeState,
    }

    impl Sandbox {
        fn new(name: &str) -> Sandbox {
            let root = std::env::temp_dir().join(format!("sparta-intake-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let paths = Paths::from_base(root.clone(), false);
            paths.ensure_dirs().unwrap();
            let db = Db::open(&paths.db, &dbkey::db_key()).unwrap();
            Sandbox { root, paths, db, state: IntakeState::default() }
        }

        fn upload(&self, token: &str, kind: Kind, bytes: &[u8]) -> anyhow::Result<i64> {
            save_upload(&self.state, &self.db, &self.paths, token, kind, bytes)
        }

        fn member(&self) -> i64 {
            let conn = self.db.lock();
            conn.execute(
                "INSERT INTO members(nombre, apellidos, created_at, updated_at) VALUES ('Eva', 'Nueva', 'x', 'x')",
                [],
            )
            .unwrap();
            conn.last_insert_rowid()
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn tokens_are_random_and_expire_after_fifteen_minutes() {
        let state = IntakeState::default();
        let start = Instant::now();
        let token = state.new_token_at(start).unwrap();
        assert_eq!(token.len(), 32);
        assert_ne!(token, state.new_token_at(start).unwrap());
        assert!(state.is_valid_at(&token, start + Duration::from_secs(14 * 60 + 59)));
        assert!(!state.is_valid_at(&token, start + Duration::from_secs(15 * 60)));
        assert!(!state.is_valid("unknown"));
        assert!(!state.is_valid(""));
        // Finishing makes the link dead at once.
        state.finish(&token);
        assert!(!state.is_valid_at(&token, start));
    }

    #[test]
    fn two_pictures_of_one_token_form_one_intake() {
        let sandbox = Sandbox::new("upload");
        let token = sandbox.state.new_token().unwrap();
        let first = sandbox.upload(&token, Kind::Photo, &png()).unwrap();
        let second = sandbox.upload(&token, Kind::Form, &png()).unwrap();
        assert_eq!(first, second);
        // Retaking a picture replaces it instead of adding an intake.
        assert_eq!(sandbox.upload(&token, Kind::Photo, &png()).unwrap(), first);
        let pending = list_pending(&sandbox.db.lock()).unwrap();
        assert_eq!(pending.len(), 1);
        assert!(pending[0].has_photo && pending[0].has_form);
        // Stored as JPEG whatever the phone sent.
        let stored = fs::read(file_path(&sandbox.paths, first, Kind::Form)).unwrap();
        assert_eq!(&stored[..3], &[0xFF, 0xD8, 0xFF]);
        assert!(is_intake_file(&sandbox.paths, &file_path(&sandbox.paths, first, Kind::Form)));

        // Another token is another intake.
        let other = sandbox.state.new_token().unwrap();
        assert_ne!(sandbox.upload(&other, Kind::Form, &png()).unwrap(), first);
        assert_eq!(list_pending(&sandbox.db.lock()).unwrap().len(), 2);
    }

    #[test]
    fn bad_tokens_and_bad_files_create_nothing() {
        let sandbox = Sandbox::new("bad");
        assert!(sandbox.upload("nope", Kind::Photo, &png()).is_err());
        let token = sandbox.state.new_token().unwrap();
        assert!(sandbox.upload(&token, Kind::Photo, b"<script>alert(1)</script>").is_err());
        sandbox.state.finish(&token);
        assert!(sandbox.upload(&token, Kind::Photo, &png()).is_err());
        assert!(list_pending(&sandbox.db.lock()).unwrap().is_empty());
        let rows: i64 = sandbox.db.lock().query_row("SELECT count(*) FROM intakes", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 0);
        assert!(!sandbox.paths.data.join("intake").exists());
    }

    #[test]
    fn assigning_moves_the_pictures_to_the_member() {
        let sandbox = Sandbox::new("assign");
        let token = sandbox.state.new_token().unwrap();
        let id = sandbox.upload(&token, Kind::Photo, &png()).unwrap();
        sandbox.upload(&token, Kind::Form, &png()).unwrap();
        let member = sandbox.member();

        assert!(matches!(assign(&sandbox.db.lock(), &sandbox.paths, id, 9999), Err(AssignError::NoSuchMember)));
        assert!(matches!(assign(&sandbox.db.lock(), &sandbox.paths, 777, member), Err(AssignError::NoSuchIntake)));
        assign(&sandbox.db.lock(), &sandbox.paths, id, member).unwrap();

        // The photo is the member photo, reduced to 600 px.
        let photo = image::load_from_memory(&fs::read(media::photo_path(&sandbox.paths.photos, member)).unwrap()).unwrap();
        assert_eq!((photo.width(), photo.height()), (600, 400));
        assert_eq!(media::list_docs(&sandbox.paths.docs, member).len(), 1);
        let version: i64 = sandbox
            .db
            .lock()
            .query_row("SELECT photo_version FROM members WHERE id = ?1", [member], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        // The intake left the queue and its pictures are gone.
        assert!(list_pending(&sandbox.db.lock()).unwrap().is_empty());
        assert!(!intake_dir(&sandbox.paths, id).exists());
        // It cannot be assigned twice.
        assert!(matches!(assign(&sandbox.db.lock(), &sandbox.paths, id, member), Err(AssignError::NoSuchIntake)));
    }

    #[test]
    fn discarding_removes_the_pictures() {
        let sandbox = Sandbox::new("discard");
        let token = sandbox.state.new_token().unwrap();
        let id = sandbox.upload(&token, Kind::Form, &png()).unwrap();
        assert!(discard(&sandbox.db.lock(), &sandbox.paths, id).unwrap());
        assert!(!discard(&sandbox.db.lock(), &sandbox.paths, id).unwrap());
        assert!(list_pending(&sandbox.db.lock()).unwrap().is_empty());
        assert!(!file_path(&sandbox.paths, id, Kind::Form).exists());
    }

    #[test]
    fn qr_code_and_url() {
        let url = upload_url("192.168.1.50".parse().unwrap(), 8778, "abc123");
        assert_eq!(url, "http://192.168.1.50:8778/alta?t=abc123");
        let svg = qr_svg(&url).unwrap();
        assert!(svg.starts_with("<?xml") || svg.starts_with("<svg"));
        assert!(svg.contains("</svg>"));
        // Nothing but the drawing: no scripts, no links.
        assert!(!svg.contains("<script") && !svg.contains("href"));
    }

    #[test]
    fn schema_has_the_intake_table() {
        let mut conn = Connection::open_in_memory().unwrap();
        schema::migrate(&mut conn).unwrap();
        assert_eq!(create(&conn).unwrap(), 1);
        // An intake without any picture is not shown.
        assert!(list_pending(&conn).unwrap().is_empty());
    }
}
