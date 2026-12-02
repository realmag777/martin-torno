//! Editable catalogs: fees ("Cuota"), professions and sign-up reasons.

use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Tariff {
    pub id: i64,
    pub name: String,
    pub price_cents: i64,
    /// How many members use this fee.
    pub members: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Lookup {
    pub id: i64,
    pub value: String,
}

pub const LOOKUP_KINDS: [&str; 2] = ["profesion", "motivo_alta"];

pub fn tariffs(conn: &Connection) -> rusqlite::Result<Vec<Tariff>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.name, t.price_cents,
                (SELECT count(*) FROM members m WHERE m.tariff_id = t.id)
         FROM tariffs t ORDER BY t.name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(Tariff {
            id: row.get(0)?,
            name: row.get(1)?,
            price_cents: row.get(2)?,
            members: row.get(3)?,
        })
    })?;
    rows.collect()
}

pub fn tariff_create(conn: &Connection, name: &str, price_cents: i64) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO tariffs(name, price_cents) VALUES (?1, ?2)",
        params![name, price_cents],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn tariff_update(conn: &Connection, id: i64, name: &str, price_cents: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE tariffs SET name = ?1, price_cents = ?2 WHERE id = ?3",
        params![name, price_cents, id],
    )?;
    Ok(changed > 0)
}

/// Number of members that use the fee; a fee in use is not deleted.
pub fn tariff_usage(conn: &Connection, id: i64) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT count(*) FROM members WHERE tariff_id = ?1",
        [id],
        |row| row.get(0),
    )
}

pub fn tariff_delete(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM tariffs WHERE id = ?1", [id])? > 0)
}

pub fn lookups(conn: &Connection, kind: &str) -> rusqlite::Result<Vec<Lookup>> {
    let mut stmt = conn.prepare(
        "SELECT id, value FROM lookups WHERE kind = ?1 ORDER BY value COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([kind], |row| {
        Ok(Lookup {
            id: row.get(0)?,
            value: row.get(1)?,
        })
    })?;
    rows.collect()
}

pub fn lookup_create(conn: &Connection, kind: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO lookups(kind, value) VALUES (?1, ?2)",
        params![kind, value],
    )?;
    Ok(())
}

pub fn lookup_delete(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM lookups WHERE id = ?1", [id])? > 0)
}
