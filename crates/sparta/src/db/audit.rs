//! Audit log: who changed what, when, the old value and the new value.

use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::Value;

#[allow(clippy::too_many_arguments)]
pub fn record(
    conn: &Connection,
    at: &str,
    actor: &str,
    entity: &str,
    entity_id: Option<i64>,
    action: &str,
    before: Option<&Value>,
    after: Option<&Value>,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO audit_log(at, actor, entity, entity_id, action, before, after)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            at,
            actor,
            entity,
            entity_id,
            action,
            before.map(Value::to_string),
            after.map(Value::to_string),
        ],
    )?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub id: i64,
    pub at: String,
    pub actor: String,
    pub entity: String,
    pub action: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

/// Latest changes of one member: the card itself and its payments.
pub fn for_member(conn: &Connection, member_id: i64, limit: u32) -> rusqlite::Result<Vec<Entry>> {
    let mut stmt = conn.prepare(
        "SELECT id, at, actor, entity, action, before, after FROM audit_log
         WHERE entity_id = ?1 AND entity IN ('member', 'payment')
         ORDER BY id DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![member_id, limit], |row| {
        let before: Option<String> = row.get(5)?;
        let after: Option<String> = row.get(6)?;
        Ok(Entry {
            id: row.get(0)?,
            at: row.get(1)?,
            actor: row.get(2)?,
            entity: row.get(3)?,
            action: row.get(4)?,
            before: before.and_then(|text| serde_json::from_str(&text).ok()),
            after: after.and_then(|text| serde_json::from_str(&text).ok()),
        })
    })?;
    rows.collect()
}
