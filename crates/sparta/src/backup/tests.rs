//! Backup and restore tests on temporary folders with a real encrypted
//! database (debug builds use the development key).

use super::*;
use crate::db::members;
use crate::i18n::Dict;

const MARKER: &str = "ZZMARKERAPELLIDO";

struct Sandbox {
    root: PathBuf,
    paths: Paths,
    db: Db,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("sparta-backup-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = Paths::from_base(root.join("app"), false);
        paths.ensure_dirs().unwrap();
        let db = Db::open(&paths.db, &dbkey::db_key()).unwrap();
        Sandbox { root, paths, db }
    }

    fn add_member(&self, apellidos: &str) -> i64 {
        let member = members::validate(&members::Member {
            activo: true,
            nombre: "Ana".into(),
            apellidos: apellidos.into(),
            dia_pago: 5,
            ..members::Member::default()
        })
        .unwrap();
        members::create(&self.db.lock(), &member, "test", "2026-11-18 10:00:00", "2026-11-18").unwrap()
    }

    fn member_count(&self) -> i64 {
        self.db
            .lock()
            .query_row("SELECT count(*) FROM members", [], |r| r.get(0))
            .unwrap()
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn archive(&self, password: &str) -> PathBuf {
        let out = self.root.join("backup.zip");
        create_archive(&self.db, &self.paths, password, &out, &self.work()).unwrap();
        out
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn entry_names(zip_path: &Path) -> Vec<String> {
    let archive = ZipArchive::new(File::open(zip_path).unwrap()).unwrap();
    let mut names: Vec<String> = archive.file_names().map(|n| n.unwrap().to_string()).collect();
    names.sort();
    names
}

// ------------------------------------------------------------- JSON export

#[test]
fn json_export_round_trips_and_detects_tampering() {
    let plain = br#"{"hello":"world"}"#;
    let sealed = encrypt_json(plain).unwrap();
    assert!(sealed.starts_with(JSON_MAGIC));
    assert!(!contains(&sealed, b"hello"));
    assert_eq!(decrypt_json(&sealed).unwrap(), plain);
    // Two encryptions of the same text differ (random nonce).
    assert_ne!(encrypt_json(plain).unwrap(), sealed);
    // A flipped bit is detected.
    let mut broken = sealed.clone();
    let last = broken.len() - 1;
    broken[last] ^= 1;
    assert!(decrypt_json(&broken).is_err());
    assert!(decrypt_json(b"{\"plain\":true}").is_err());
    assert!(decrypt_json(b"").is_err());
}

#[test]
fn export_lists_every_table_with_its_rows() {
    let sandbox = Sandbox::new("export");
    sandbox.add_member(MARKER);
    let export = export_json(&sandbox.db.lock()).unwrap();
    assert_eq!(export["format"], "sparta-gym-export");
    let tables = export["tables"].as_object().unwrap();
    for table in ["members", "payments", "tariffs", "lookups", "audit_log", "meta"] {
        assert!(tables.contains_key(table), "{table}");
    }
    assert_eq!(tables["members"][0]["apellidos"], MARKER);
}

// ---------------------------------------------------------------- archive

#[test]
fn archive_holds_only_encrypted_data() {
    let sandbox = Sandbox::new("archive");
    let id = sandbox.add_member(MARKER);
    fs::write(media::photo_path(&sandbox.paths.photos, id), b"JPEGDATA").unwrap();
    fs::create_dir_all(sandbox.paths.docs.join(id.to_string())).unwrap();
    fs::write(sandbox.paths.docs.join(id.to_string()).join("20261118-101500.jpg"), b"SCANDATA").unwrap();
    // Files that do not belong to the program are left out.
    fs::write(sandbox.paths.photos.join("notes.txt"), b"x").unwrap();

    let zip_path = sandbox.archive("");
    assert_eq!(
        entry_names(&zip_path),
        vec![
            format!("docs/{id}/20261118-101500.jpg"),
            "gym.db".to_string(),
            "gym.json.enc".to_string(),
            format!("photos/{id}.jpg"),
        ]
    );
    // Neither the database nor the JSON export is readable inside the zip.
    let bytes = fs::read(&zip_path).unwrap();
    assert!(!contains(&bytes, MARKER.as_bytes()));
    assert!(!contains(&bytes, b"SQLite format 3"));

    let mut archive = ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
    let mut sealed = Vec::new();
    archive.by_name(JSON_ENTRY).unwrap().read_to_end(&mut sealed).unwrap();
    let export: Value = serde_json::from_slice(&decrypt_json(&sealed).unwrap()).unwrap();
    assert_eq!(export["tables"]["members"][0]["apellidos"], MARKER);
    // The scratch snapshot is gone.
    assert!(!sandbox.work().join("snapshot.db").exists());
}

#[test]
fn snapshot_is_encrypted_with_the_same_key() {
    let sandbox = Sandbox::new("snapshot");
    sandbox.add_member(MARKER);
    let target = sandbox.root.join("snap.db");
    snapshot_db(&sandbox.db, &target).unwrap();
    let bytes = fs::read(&target).unwrap();
    assert!(!bytes.starts_with(b"SQLite format 3"));
    assert!(!contains(&bytes, MARKER.as_bytes()));
    let conn = db::open_connection(&target, &dbkey::db_key()).unwrap();
    let count: i64 = conn.query_row("SELECT count(*) FROM members", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
    assert!(db::open_connection(&target, "another-key").is_err());
}

// ---------------------------------------------------------------- restore

#[test]
fn restore_brings_back_database_and_files() {
    let sandbox = Sandbox::new("restore");
    let id = sandbox.add_member("Original");
    let photo = media::photo_path(&sandbox.paths.photos, id);
    fs::write(&photo, b"OLD-PHOTO").unwrap();
    let zip_path = sandbox.archive("");

    // Changes made after the backup.
    sandbox.add_member("Added later");
    fs::write(&photo, b"NEW-PHOTO").unwrap();
    assert_eq!(sandbox.member_count(), 2);

    let summary = restore_archive(&sandbox.db, &sandbox.paths, "", &zip_path, &sandbox.work()).unwrap();
    assert_eq!(summary.members, 1);
    assert_eq!(summary.photos, 1);
    assert_eq!(sandbox.member_count(), 1);
    assert_eq!(fs::read(&photo).unwrap(), b"OLD-PHOTO");

    // The state from before the restore is kept aside, encrypted.
    let safety = sandbox.paths.data.join(&summary.safety_copy);
    let conn = db::open_connection(&safety, &dbkey::db_key()).unwrap();
    let count: i64 = conn.query_row("SELECT count(*) FROM members", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 2);

    // The live database keeps working after the restore.
    sandbox.add_member("After restore");
    assert_eq!(sandbox.member_count(), 2);
}

#[test]
fn password_protected_archive_needs_the_right_password() {
    let sandbox = Sandbox::new("password");
    sandbox.add_member(MARKER);
    let zip_path = sandbox.archive("s3cret");
    sandbox.add_member("Added later");

    for wrong in ["", "wrong"] {
        match restore_archive(&sandbox.db, &sandbox.paths, wrong, &zip_path, &sandbox.work()) {
            Err(RestoreError::Password) => {}
            other => panic!("expected a password error for {wrong:?}, got {other:?}"),
        }
        assert_eq!(sandbox.member_count(), 2, "database must stay untouched");
    }
    let summary = restore_archive(&sandbox.db, &sandbox.paths, "s3cret", &zip_path, &sandbox.work()).unwrap();
    assert_eq!(summary.members, 1);
}

#[test]
fn foreign_or_broken_archives_change_nothing() {
    let sandbox = Sandbox::new("foreign");
    sandbox.add_member(MARKER);

    // Not a zip at all.
    let garbage = sandbox.root.join("garbage.zip");
    fs::write(&garbage, b"this is not a zip file").unwrap();
    assert!(matches!(
        restore_archive(&sandbox.db, &sandbox.paths, "", &garbage, &sandbox.work()),
        Err(RestoreError::NotOurs(_))
    ));

    // A zip without a database.
    let empty = sandbox.root.join("empty.zip");
    let mut zip = ZipWriter::new(File::create(&empty).unwrap());
    zip.start_file("readme.txt", SimpleFileOptions::default()).unwrap();
    zip.write_all(b"hello").unwrap();
    zip.finish().unwrap();
    assert!(matches!(
        restore_archive(&sandbox.db, &sandbox.paths, "", &empty, &sandbox.work()),
        Err(RestoreError::NotOurs(_))
    ));

    // A zip whose gym.db was made with another key.
    let other_db = sandbox.root.join("other.db");
    drop(Db::open(&other_db, "some-other-key").unwrap());
    let alien = sandbox.root.join("alien.zip");
    let mut zip = ZipWriter::new(File::create(&alien).unwrap());
    zip.start_file(DB_ENTRY, SimpleFileOptions::default().compression_method(CompressionMethod::Stored))
        .unwrap();
    zip.write_all(&fs::read(&other_db).unwrap()).unwrap();
    zip.finish().unwrap();
    assert!(matches!(
        restore_archive(&sandbox.db, &sandbox.paths, "", &alien, &sandbox.work()),
        Err(RestoreError::NotOurs(_))
    ));

    assert_eq!(sandbox.member_count(), 1);
    // No safety copy is made when the archive is rejected.
    let leftovers: Vec<_> = fs::read_dir(&sandbox.paths.data)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("pre-restore-"))
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn restore_ignores_entries_outside_the_media_folders() {
    let sandbox = Sandbox::new("zipslip");
    sandbox.add_member(MARKER);
    let good = sandbox.archive("");

    // Rebuild the archive with hostile extra entries.
    let hostile = sandbox.root.join("hostile.zip");
    let mut source = ZipArchive::new(File::open(&good).unwrap()).unwrap();
    let mut db_bytes = Vec::new();
    source.by_name(DB_ENTRY).unwrap().read_to_end(&mut db_bytes).unwrap();
    let mut zip = ZipWriter::new(File::create(&hostile).unwrap());
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file(DB_ENTRY, stored).unwrap();
    zip.write_all(&db_bytes).unwrap();
    for name in [
        "photos/../../evil.jpg",
        "../evil.jpg",
        "photos/abc.jpg",
        "photos/1.exe",
        "docs/1/../../evil.jpg",
        "docs/1/evil.exe",
        "settings.json",
    ] {
        zip.start_file(name, stored).unwrap();
        zip.write_all(b"EVIL").unwrap();
    }
    zip.start_file("photos/7.jpg", stored).unwrap();
    zip.write_all(b"FINE").unwrap();
    zip.finish().unwrap();

    let summary = restore_archive(&sandbox.db, &sandbox.paths, "", &hostile, &sandbox.work()).unwrap();
    assert_eq!((summary.photos, summary.docs), (1, 0));
    assert_eq!(fs::read(sandbox.paths.photos.join("7.jpg")).unwrap(), b"FINE");
    // Nothing named "evil" appeared anywhere in the sandbox.
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else {
                found.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&sandbox.root, &mut files);
    assert!(!files.iter().any(|f| {
        let name = f.file_name().unwrap().to_string_lossy().to_lowercase();
        name.contains("evil") || name == "settings.json" || name.ends_with(".exe")
    }));
}

#[test]
fn media_targets_accept_only_expected_names() {
    let paths = Paths::from_base(PathBuf::from("X"), false);
    assert!(media_target(&paths, "photos/12.jpg").is_some());
    assert!(media_target(&paths, "docs/12/20261118-101500.jpg").is_some());
    assert!(media_target(&paths, "docs\\12\\20261118-101500_2.jpg").is_some());
    for bad in [
        "photos/12.png",
        "photos/a/12.jpg",
        "photos/.jpg",
        "photos/..jpg",
        "docs/12/a.jpg",
        "docs/x/20261118-101500.jpg",
        "docs/12/sub/20261118-101500.jpg",
        "gym.db",
        "photos/",
    ] {
        assert!(media_target(&paths, bad).is_none(), "{bad}");
    }
}

// --------------------------------------------------- delivery and rotation

fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap()
}

#[test]
fn delivery_names_files_writes_atomically_and_rotates() {
    let sandbox = Sandbox::new("deliver");
    let archive = sandbox.root.join("built.zip");
    fs::write(&archive, b"ZIPDATA").unwrap();
    let dir = sandbox.root.join("target");
    fs::create_dir_all(&dir).unwrap();
    // Older copies and a foreign file already in the folder.
    for name in ["sparta-backup-2026-11-15.zip", "sparta-backup-2026-11-16.zip", "sparta-backup-2026-11-17.zip", "otros.zip"] {
        fs::write(dir.join(name), b"old").unwrap();
    }

    let (first, deleted) = deliver(&archive, &dir, at(2026, 11, 18, 3, 0), 2, 0).unwrap();
    assert_eq!(first, "sparta-backup-2026-11-18.zip");
    assert_eq!(deleted, 2);
    // A second copy on the same day gets the time suffix; the day's older
    // copy is then removed by the retention rule.
    let (second, _) = deliver(&archive, &dir, at(2026, 11, 18, 17, 45), 2, 0).unwrap();
    assert_eq!(second, "sparta-backup-2026-11-18-1745.zip");

    // The plain file of the day is gone by now; a third copy must still get
    // a time suffix so that it sorts as the newest one.
    let (third, _) = deliver(&archive, &dir, at(2026, 11, 18, 18, 10), 2, 0).unwrap();
    assert_eq!(third, "sparta-backup-2026-11-18-1810.zip");

    let mut left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    left.sort();
    assert_eq!(
        left,
        vec!["otros.zip", "sparta-backup-2026-11-17.zip", "sparta-backup-2026-11-18-1810.zip"]
    );
    assert_eq!(fs::read(dir.join(&third)).unwrap(), b"ZIPDATA");
}

#[test]
fn delivery_reports_a_missing_folder() {
    let sandbox = Sandbox::new("missing");
    let archive = sandbox.root.join("built.zip");
    fs::write(&archive, b"ZIPDATA").unwrap();
    let missing = sandbox.root.join("no-such-folder");
    assert!(deliver(&archive, &missing, at(2026, 11, 18, 3, 0), 30, 12).is_err());
    assert!(!missing.exists());
}

// -------------------------------------------------------------- indicator

#[test]
fn indicator_colours() {
    let dict = Dict::load(Path::new("no-such-folder"));
    let today = NaiveDate::from_ymd_opt(2026, 11, 18).unwrap();
    let dirs = vec!["E:\\SpartaBackup".to_string()];

    let none = indicator_for(&dict, &[], None, None, today);
    assert_eq!(none.color, "orange");
    assert_eq!(none.text, "Carpeta de copias sin elegir");

    let bad = indicator_for(&dict, &dirs, Some("E:\\SpartaBackup"), Some(at(2026, 11, 18, 3, 0)), today);
    assert_eq!(bad.color, "red");
    assert_eq!(bad.text, "Ruta de copias no válida: E:\\SpartaBackup");

    let fresh = indicator_for(&dict, &dirs, None, Some(at(2026, 11, 18, 3, 0)), today);
    assert_eq!(fresh.color, "green");
    assert_eq!(fresh.text, "Última copia: 18/11/2026 03:00");

    // Two days old is still fine, three days old is not.
    assert_eq!(indicator_for(&dict, &dirs, None, Some(at(2026, 11, 16, 3, 0)), today).color, "green");
    assert_eq!(indicator_for(&dict, &dirs, None, Some(at(2026, 11, 15, 23, 59)), today).color, "red");

    assert_eq!(indicator_for(&dict, &dirs, None, None, today).color, "orange");
}

#[test]
fn backup_settings_from_the_screen_are_checked() {
    let current = crate::settings::Backup {
        dirs: vec!["E:\\Old".to_string()],
        hour: 3,
        keep_daily: 30,
        keep_monthly: 12,
        password: "secreto".to_string(),
    };
    let input = |dirs: &[&str], hour, keep_daily, keep_monthly| ConfigInput {
        dirs: dirs.iter().map(|d| d.to_string()).collect(),
        hour,
        keep_daily,
        keep_monthly,
    };
    // Blank lines and repeats are dropped; the password is carried over.
    let ok = validate_config(&input(&[" E:\\SpartaBackup ", "", "e:\\spartabackup", "G:\\Mi unidad\\Sparta"], 22, 14, 6), &current).unwrap();
    assert_eq!(ok.dirs, vec!["E:\\SpartaBackup".to_string(), "G:\\Mi unidad\\Sparta".to_string()]);
    assert_eq!((ok.hour, ok.keep_daily, ok.keep_monthly), (22, 14, 6));
    assert_eq!(ok.password, "secreto");
    // No folder at all is allowed: it switches the backups off.
    assert!(validate_config(&input(&[], 3, 30, 12), &current).unwrap().dirs.is_empty());

    assert_eq!(validate_config(&input(&["copias"], 3, 30, 12), &current).unwrap_err(), "error.dir_invalid");
    assert_eq!(validate_config(&input(&[], 24, 30, 12), &current).unwrap_err(), "error.backup_settings_invalid");
    assert_eq!(validate_config(&input(&[], 3, 0, 12), &current).unwrap_err(), "error.backup_settings_invalid");
    assert_eq!(validate_config(&input(&[], 3, 30, 121), &current).unwrap_err(), "error.backup_settings_invalid");
    let many: Vec<String> = (0..6).map(|i| format!("E:\\Copias{i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(validate_config(&input(&many, 3, 30, 12), &current).unwrap_err(), "error.backup_settings_invalid");
}

#[test]
fn demo_copies_go_to_their_own_sub_folder() {
    assert_eq!(delivery_dir(false, "E:\\SpartaBackup"), PathBuf::from("E:\\SpartaBackup"));
    assert_eq!(delivery_dir(true, "E:\\SpartaBackup"), Path::new("E:\\SpartaBackup").join("demo"));
}
