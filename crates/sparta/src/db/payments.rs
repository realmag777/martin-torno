//! Fee payments: one row per member and month. Every change is written to
//! the audit log with the old and the new value.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::audit;

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct MonthPayments {
    pub month: u32,
    pub cuota_cents: i64,
}

/// The twelve months of a year for one member.
pub fn year_grid(conn: &Connection, member_id: i64, year: i32) -> rusqlite::Result<Vec<MonthPayments>> {
    let mut grid: Vec<MonthPayments> = (1..=12).map(|month| MonthPayments { month, cuota_cents: 0 }).collect();
    let mut stmt = conn.prepare("SELECT month, amount_cents FROM payments WHERE member_id = ?1 AND year = ?2")?;
    let mut rows = stmt.query(params![member_id, year])?;
    while let Some(row) = rows.next()? {
        let month: u32 = row.get(0)?;
        if let Some(cell) = grid.get_mut(month as usize - 1) {
            cell.cuota_cents = row.get(1)?;
        }
    }
    Ok(grid)
}

/// A requested change of one month: the amount paid, 0 to clear the month.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CellChange {
    pub year: i32,
    pub month: u32,
    pub cuota_cents: Option<i64>,
}

fn stored(conn: &Connection, member_id: i64, year: i32, month: u32) -> rusqlite::Result<Option<(i64, i64)>> {
    conn.query_row(
        "SELECT id, amount_cents FROM payments WHERE member_id = ?1 AND year = ?2 AND month = ?3",
        params![member_id, year, month],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
}

/// Set the amount paid for one month. A month with nothing paid has no row.
/// Returns `true` when something changed.
fn write_month(
    conn: &Connection,
    member_id: i64,
    year: i32,
    month: u32,
    amount_cents: i64,
    actor: &str,
    now: &str,
) -> rusqlite::Result<bool> {
    let describe = |amount: i64| json!({ "year": year, "month": month, "amount_cents": amount });
    match stored(conn, member_id, year, month)? {
        None if amount_cents == 0 => Ok(false),
        None => {
            conn.execute(
                "INSERT INTO payments(member_id, year, month, amount_cents, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![member_id, year, month, amount_cents, now],
            )?;
            audit::record(conn, now, actor, "payment", Some(member_id), "create", None, Some(&describe(amount_cents)))?;
            Ok(true)
        }
        Some((_, old)) if old == amount_cents => Ok(false),
        Some((id, old)) => {
            let was = describe(old);
            if amount_cents == 0 {
                conn.execute("DELETE FROM payments WHERE id = ?1", [id])?;
                audit::record(conn, now, actor, "payment", Some(member_id), "delete", Some(&was), None)?;
            } else {
                conn.execute(
                    "UPDATE payments SET amount_cents = ?1, updated_at = ?2 WHERE id = ?3",
                    params![amount_cents, now, id],
                )?;
                audit::record(
                    conn,
                    now,
                    actor,
                    "payment",
                    Some(member_id),
                    "update",
                    Some(&was),
                    Some(&describe(amount_cents)),
                )?;
            }
            Ok(true)
        }
    }
}

/// Apply a batch of month changes for one member. The caller wraps this in a
/// transaction. Returns the number of months that changed.
pub fn apply_changes(
    conn: &Connection,
    member_id: i64,
    changes: &[CellChange],
    actor: &str,
    now: &str,
) -> rusqlite::Result<usize> {
    let mut changed = 0;
    for change in changes {
        if !(1..=12).contains(&change.month) {
            continue;
        }
        if let Some(cents) = change.cuota_cents {
            if write_month(conn, member_id, change.year, change.month, cents.max(0), actor, now)? {
                changed += 1;
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{members, schema};

    fn setup() -> (Connection, i64) {
        let mut conn = Connection::open_in_memory().unwrap();
        schema::migrate(&mut conn).unwrap();
        let card = members::validate(&members::Member {
            activo: true,
            nombre: "Ana".into(),
            apellidos: "Roma Girbes".into(),
            dia_pago: 5,
            ..members::Member::default()
        })
        .unwrap();
        let id = members::create(&conn, &card, "test", "2026-11-18 10:00:00", "2026-11-18").unwrap();
        (conn, id)
    }

    fn change(month: u32, cents: i64) -> CellChange {
        CellChange { year: 2026, month, cuota_cents: Some(cents) }
    }

    #[test]
    fn months_are_set_changed_and_cleared_with_an_audit_trail() {
        let (conn, id) = setup();
        let now = "2026-11-18 10:00:00";
        assert_eq!(apply_changes(&conn, id, &[change(10, 3500), change(11, 3500)], "ui", now).unwrap(), 2);
        // The same values again change nothing.
        assert_eq!(apply_changes(&conn, id, &[change(10, 3500)], "ui", now).unwrap(), 0);
        // A new amount, a cleared month, a month that was never paid, a bad month.
        let batch = [change(10, 2000), change(11, 0), change(12, 0), change(13, 3500)];
        assert_eq!(apply_changes(&conn, id, &batch, "ui", now).unwrap(), 2);
        let grid = year_grid(&conn, id, 2026).unwrap();
        assert_eq!(grid.len(), 12);
        assert_eq!((grid[9].cuota_cents, grid[10].cuota_cents, grid[11].cuota_cents), (2000, 0, 0));

        let actions: Vec<String> = audit::for_member(&conn, id, 20)
            .unwrap()
            .into_iter()
            .filter(|e| e.entity == "payment")
            .map(|e| e.action)
            .collect();
        assert_eq!(actions.iter().filter(|a| *a == "create").count(), 2);
        assert_eq!(actions.iter().filter(|a| *a == "update").count(), 1);
        assert_eq!(actions.iter().filter(|a| *a == "delete").count(), 1);
    }

    #[test]
    fn a_negative_amount_clears_nothing_and_stores_nothing() {
        let (conn, id) = setup();
        assert_eq!(apply_changes(&conn, id, &[change(5, -100)], "ui", "x").unwrap(), 0);
        assert_eq!(year_grid(&conn, id, 2026).unwrap()[4].cuota_cents, 0);
    }
}
