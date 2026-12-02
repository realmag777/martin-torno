//! Database-level tests of the access recompute, the overview and the audit.

use super::*;
use crate::db::{members, payments, schema};
use chrono::NaiveDate;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

/// In-memory database with one member on the 35.00 fee, due day 5.
fn setup() -> (Connection, Settings, i64) {
    let mut conn = Connection::open_in_memory().unwrap();
    schema::migrate(&mut conn).unwrap();
    let tariff: i64 = conn
        .query_row("SELECT id FROM tariffs WHERE name = 'Sala Fitness'", [], |r| r.get(0))
        .unwrap();
    let member = members::validate(&members::Member {
        activo: true,
        nombre: "Ana".into(),
        apellidos: "Roma Girbes".into(),
        f_alta: Some("2026-09-01".into()),
        dia_pago: 5,
        tariff_id: Some(tariff),
        ..members::Member::default()
    })
    .unwrap();
    let id = members::create(&conn, &member, "test", "2026-09-01 10:00:00", "2026-09-01").unwrap();
    // These tests cover the optional automatic blocking; the manual default
    // has its own tests below.
    let mut settings = Settings::default();
    settings.billing.auto_block = true;
    (conn, settings, id)
}

fn pay(conn: &Connection, id: i64, year: i32, month: u32, cents: i64) {
    let change = payments::CellChange {
        year,
        month,
        cuota_cents: Some(cents),
        ..payments::CellChange::default()
    };
    payments::apply_changes(conn, id, &[change], "test", "2026-11-18 10:00:00").unwrap();
}

fn stored(conn: &Connection, id: i64) -> (bool, String) {
    conn.query_row(
        "SELECT access_allowed, access_reason FROM members WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

#[test]
fn recompute_blocks_after_deadline_and_unblocks_on_payment() {
    let (conn, settings, id) = setup();
    let now = "2026-11-18 10:00:00";
    // Within the deadline: allowed, marked as pending.
    assert!(recompute(&conn, &settings, d(2026, 11, 10), now, None).unwrap().is_empty());
    assert_eq!(stored(&conn, id), (true, "gracia".to_string()));
    // The day after the deadline: flips to denied and is reported once.
    let changes = recompute(&conn, &settings, d(2026, 11, 11), now, None).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(!changes[0].allowed);
    assert_eq!(stored(&conn, id), (false, "impago".to_string()));
    assert!(recompute(&conn, &settings, d(2026, 11, 12), now, None).unwrap().is_empty());
    // Paying the month restores access at once.
    pay(&conn, id, 2026, 11, 3500);
    let changes = recompute(&conn, &settings, d(2026, 11, 12), now, Some(id)).unwrap();
    assert_eq!(
        changes,
        vec![AccessChange {
            member_id: id,
            allowed: true,
            reason: AccessReason::Ok
        }]
    );
    assert_eq!(stored(&conn, id), (true, "ok".to_string()));
}

#[test]
fn overview_counts_debt_and_figures() {
    let (conn, settings, id) = setup();
    pay(&conn, id, 2026, 9, 3500);
    pay(&conn, id, 2026, 11, 2000);
    let overview = overview(&conn, &settings, d(2026, 11, 18)).unwrap();
    let row = overview.members.iter().find(|m| m.id == id).unwrap();
    // October unpaid (35.00) + November partial (15.00 left).
    assert_eq!(row.debt_cents, 5000);
    assert_eq!(row.debt_months, 2);
    assert!(!row.access_allowed);
    assert_eq!(overview.figures.socios_activos, 1);
    assert_eq!(overview.figures.cobrado_mes_cents, 2000);
    assert_eq!(overview.figures.pendiente_mes_cents, 1500);
    assert_eq!(overview.figures.deudores, 1);
    assert_eq!(overview.figures.bloqueados, 1);
}

#[test]
fn grid_reports_month_states() {
    let (conn, _, id) = setup();
    pay(&conn, id, 2026, 9, 3500);
    pay(&conn, id, 2026, 10, 1000);
    let grid = grid(&conn, d(2026, 11, 18), id, 2026).unwrap().unwrap();
    let states: Vec<&str> = grid.months.iter().map(|m| m.state).collect();
    assert_eq!(&states[..8], &["no_aplica"; 8]);
    assert_eq!(&states[8..], &["pagado", "parcial", "pendiente", "futuro"]);
    assert_eq!(grid.price_cents, 3500);
}

#[test]
fn payment_changes_are_audited_with_old_and_new_values() {
    let (conn, _settings, id) = setup();
    pay(&conn, id, 2026, 11, 2000);
    pay(&conn, id, 2026, 11, 3500);
    pay(&conn, id, 2026, 11, 3500); // no change, no audit entry
    pay(&conn, id, 2026, 11, 0); // removes the row
    let entries = crate::db::audit::for_member(&conn, id, 50).unwrap();
    let payments: Vec<_> = entries.iter().filter(|e| e.entity == "payment").collect();
    assert_eq!(payments.len(), 3);
    // Newest first: delete, update, create.
    assert_eq!(payments[0].action, "delete");
    assert_eq!(payments[0].before.as_ref().unwrap()["amount_cents"], 3500);
    assert_eq!(payments[1].action, "update");
    assert_eq!(payments[1].before.as_ref().unwrap()["amount_cents"], 2000);
    assert_eq!(payments[1].after.as_ref().unwrap()["amount_cents"], 3500);
    assert_eq!(payments[2].action, "create");
    let rows: i64 = conn
        .query_row("SELECT count(*) FROM payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn member_update_audits_only_changed_fields_and_stamps_leave_date() {
    let (conn, _settings, id) = setup();
    let mut card = members::get(&conn, id).unwrap().unwrap();
    card.tlf = "600111222".into();
    card.activo = false;
    let card = members::validate(&card).unwrap();
    assert!(members::update(&conn, id, &card, "test", "2026-11-18 10:00:00", "2026-11-18").unwrap());
    let saved = members::get(&conn, id).unwrap().unwrap();
    assert_eq!(saved.f_baja.as_deref(), Some("2026-11-18"));
    let entries = crate::db::audit::for_member(&conn, id, 10).unwrap();
    let update = entries.iter().find(|e| e.action == "update").unwrap();
    let after = update.after.as_ref().unwrap().as_object().unwrap();
    let mut keys: Vec<&str> = after.keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, vec!["activo", "f_baja", "tlf"]);
    assert_eq!(update.before.as_ref().unwrap()["tlf"], "");
    // Re-activating clears the leave date.
    let mut card = saved.clone();
    card.activo = true;
    members::update(&conn, id, &card, "test", "2026-11-19 10:00:00", "2026-11-19").unwrap();
    assert_eq!(members::get(&conn, id).unwrap().unwrap().f_baja, None);
}

#[test]
fn by_default_nobody_is_blocked_for_not_paying() {
    let (conn, _auto, id) = setup();
    let settings = Settings::default();
    let now = "2026-11-18 10:00:00";
    // Two unpaid months, far past the deadline: access stays allowed.
    assert!(recompute(&conn, &settings, d(2026, 11, 25), now, None).unwrap().is_empty());
    assert_eq!(stored(&conn, id), (true, "gracia".to_string()));
    let overview = overview(&conn, &settings, d(2026, 11, 25)).unwrap();
    let row = overview.members.iter().find(|m| m.id == id).unwrap();
    assert!(row.access_allowed);
    // The debt is still shown, so the operator can decide.
    assert_eq!(row.debt_months, 3);
    assert_eq!(overview.figures.bloqueados, 0);
    assert_eq!(overview.figures.deudores, 1);
}

#[test]
fn operator_block_is_dated_and_survives_payments() {
    let (conn, _auto, id) = setup();
    let settings = Settings::default();
    let mut card = members::get(&conn, id).unwrap().unwrap();
    assert_eq!(card.f_bloqueo, None);
    card.acceso_denegado = true;
    members::update(&conn, id, &card, "test", "2026-11-18 10:00:00", "2026-11-18").unwrap();
    let changes = recompute(&conn, &settings, d(2026, 11, 18), "2026-11-18 10:00:00", Some(id)).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(!changes[0].allowed);
    assert_eq!(stored(&conn, id), (false, "manual".to_string()));
    assert_eq!(members::get(&conn, id).unwrap().unwrap().f_bloqueo.as_deref(), Some("2026-11-18"));

    // Paying everything does not lift the block, and the date stays.
    for month in 9..=12 {
        pay(&conn, id, 2026, month, 3500);
    }
    assert!(recompute(&conn, &settings, d(2026, 12, 5), "2026-12-05 10:00:00", Some(id)).unwrap().is_empty());
    assert_eq!(stored(&conn, id), (false, "manual".to_string()));
    // Saving the card again for another reason keeps the original date.
    let mut card = members::get(&conn, id).unwrap().unwrap();
    card.tlf = "600".into();
    members::update(&conn, id, &card, "test", "2026-12-05 10:00:00", "2026-12-05").unwrap();
    assert_eq!(members::get(&conn, id).unwrap().unwrap().f_bloqueo.as_deref(), Some("2026-11-18"));

    // The operator lifts it: access returns and the date is cleared.
    let mut card = members::get(&conn, id).unwrap().unwrap();
    card.acceso_denegado = false;
    members::update(&conn, id, &card, "test", "2026-12-06 10:00:00", "2026-12-06").unwrap();
    let changes = recompute(&conn, &settings, d(2026, 12, 6), "2026-12-06 10:00:00", Some(id)).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(changes[0].allowed);
    assert_eq!(members::get(&conn, id).unwrap().unwrap().f_bloqueo, None);
    // Both moments are in the audit log.
    let entries = crate::db::audit::for_member(&conn, id, 20).unwrap();
    let blocks = entries
        .iter()
        .filter(|e| e.action == "update")
        .filter(|e| e.after.as_ref().map(|a| a.get("acceso_denegado").is_some()).unwrap_or(false))
        .count();
    assert_eq!(blocks, 2);
}
