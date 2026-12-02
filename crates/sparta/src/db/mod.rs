//! Encrypted SQLite (SQLCipher) database: open, verify the key, migrate.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::Connection;

pub mod audit;
pub mod catalogs;
pub mod members;
pub mod payments;
pub(crate) mod schema;

#[derive(Debug)]
pub enum OpenError {
    /// The file exists but cannot be read with the embedded key
    /// (wrong key, not a database, or damaged). Nothing was modified.
    CannotDecrypt(String),
    /// Any other failure (disk, permissions, migration).
    Other(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::CannotDecrypt(e) => write!(f, "database cannot be opened with this key: {e}"),
            OpenError::Other(e) => write!(f, "database error: {e}"),
        }
    }
}

pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    /// Open (or create) the encrypted database and bring its schema up to date.
    ///
    /// A new file is encrypted from its first page: the key is set before
    /// anything is written. An existing file that does not open with the key
    /// is left untouched and reported as `CannotDecrypt`.
    pub fn open(path: &Path, key: &str) -> Result<Db, OpenError> {
        let conn = open_connection(path, key)?;
        let mut conn = conn;
        schema::migrate(&mut conn).map_err(|e| OpenError::Other(e.to_string()))?;
        Ok(Db {
            conn: Mutex::new(conn),
        })
    }

    /// Lock the connection. A poisoned lock is recovered: SQLite keeps its own
    /// consistency, a panic in one request must not stop the program.
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Open a connection and prove that the key fits, without migrating.
pub fn open_connection(path: &Path, key: &str) -> Result<Connection, OpenError> {
    let existed = path.metadata().map(|m| m.len() > 0).unwrap_or(false);
    let conn = Connection::open(path).map_err(|e| OpenError::Other(e.to_string()))?;
    conn.pragma_update(None, "key", key)
        .map_err(|e| OpenError::Other(e.to_string()))?;
    // The first real read fails when the key is wrong or the file is not a
    // SQLCipher database.
    let check: rusqlite::Result<i64> =
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0));
    if let Err(err) = check {
        return Err(if existed {
            OpenError::CannotDecrypt(err.to_string())
        } else {
            OpenError::Other(err.to_string())
        });
    }
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| OpenError::Other(e.to_string()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| OpenError::Other(e.to_string()))?;
    Ok(conn)
}

/// Read a value from the `meta` table.
pub fn meta_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    use rusqlite::OptionalExtension;
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| row.get(0))
        .optional()
}

/// Insert or replace a value in the `meta` table.
pub fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_db(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sparta-db-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("gym.db")
    }

    fn cleanup(path: &Path) {
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn new_database_is_encrypted_on_disk() {
        let path = temp_db("encrypted");
        {
            let db = Db::open(&path, "test-key").unwrap();
            meta_set(&db.lock(), "probe", "PLAINTEXT-MARKER-12345").unwrap();
        }
        let bytes = fs::read(&path).unwrap();
        // A plain SQLite file starts with this header; SQLCipher files do not.
        assert!(!bytes.starts_with(b"SQLite format 3"));
        let marker = b"PLAINTEXT-MARKER-12345";
        assert!(!bytes.windows(marker.len()).any(|w| w == marker));
        cleanup(&path);
    }

    #[test]
    fn reopens_with_the_same_key_and_keeps_data() {
        let path = temp_db("reopen");
        {
            let db = Db::open(&path, "test-key").unwrap();
            meta_set(&db.lock(), "probe", "hello").unwrap();
        }
        let db = Db::open(&path, "test-key").unwrap();
        assert_eq!(meta_get(&db.lock(), "probe").unwrap().as_deref(), Some("hello"));
        drop(db);
        cleanup(&path);
    }

    #[test]
    fn wrong_key_is_rejected_and_file_is_untouched() {
        let path = temp_db("wrongkey");
        {
            Db::open(&path, "right-key").unwrap();
        }
        let before = fs::read(&path).unwrap();
        match Db::open(&path, "wrong-key") {
            Err(OpenError::CannotDecrypt(_)) => {}
            other => panic!("expected CannotDecrypt, got {:?}", other.err()),
        }
        assert_eq!(fs::read(&path).unwrap(), before);
        // The right key still works afterwards.
        Db::open(&path, "right-key").unwrap();
        cleanup(&path);
    }

    #[test]
    fn plain_sqlite_or_garbage_file_is_rejected() {
        let path = temp_db("garbage");
        fs::write(&path, vec![0x42u8; 8192]).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            Db::open(&path, "any-key"),
            Err(OpenError::CannotDecrypt(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), before);
        cleanup(&path);
    }

    #[test]
    fn migrations_are_idempotent() {
        let path = temp_db("migrate");
        {
            Db::open(&path, "k").unwrap();
        }
        let db = Db::open(&path, "k").unwrap();
        let version: i64 = db
            .lock()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, schema::LATEST_VERSION);
        drop(db);
        cleanup(&path);
    }
}
