//! Glue between the database and the pure billing rules: loads members and
//! payments, recomputes the wanted access state, builds the member list with
//! debts and the headline figures.

use std::collections::HashMap;

use chrono::NaiveDate;
use rusqlite::{params, Connection};
use serde::Serialize;

use crate::billing::{self, AccessReason, BillingMember, MonthState, Rules, Ym};
use crate::db;
use crate::settings::Settings;

/// Fee payments of all (or one) members, by month.
pub struct Ledger {
    paid: HashMap<(i64, Ym), i64>,
}

impl Ledger {
    pub fn load(conn: &Connection, member: Option<i64>) -> rusqlite::Result<Ledger> {
        let mut paid = HashMap::new();
        let mut stmt = conn.prepare(
            "SELECT member_id, year, month, amount_cents FROM payments
             WHERE ?1 IS NULL OR member_id = ?1",
        )?;
        let mut rows = stmt.query([member])?;
        while let Some(row) = rows.next()? {
            let member_id: i64 = row.get(0)?;
            let ym = Ym::new(row.get(1)?, row.get(2)?);
            let amount: i64 = row.get(3)?;
            *paid.entry((member_id, ym)).or_insert(0) += amount;
        }
        Ok(Ledger { paid })
    }

    pub fn paid(&self, member_id: i64, ym: Ym) -> i64 {
        self.paid.get(&(member_id, ym)).copied().unwrap_or(0)
    }
}

/// Billing rules from the settings.
pub fn rules(settings: &Settings) -> Rules {
    Rules {
        grace_days: settings.billing.grace_days,
        lookback_months: settings.billing.lookback_months,
        auto_block: settings.billing.auto_block,
    }
}

/// A member row with everything the rules and the list need.
pub struct Loaded {
    pub id: i64,
    pub nombre: String,
    pub apellidos: String,
    pub nif: String,
    pub tlf: String,
    pub telefono2: String,
    pub rfid_card: String,
    pub photo_version: i64,
    pub stored_allowed: bool,
    pub stored_reason: String,
    pub billing: BillingMember,
}

fn parse_date(text: Option<String>) -> Option<NaiveDate> {
    text.and_then(|t| NaiveDate::parse_from_str(&t, "%Y-%m-%d").ok())
}

pub fn load_members(conn: &Connection, member: Option<i64>) -> rusqlite::Result<Vec<Loaded>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.nombre, m.apellidos, m.nif, m.tlf, m.telefono2, m.rfid_card,
                m.photo_version, m.access_allowed, m.access_reason,
                m.activo, m.acceso_denegado, m.f_alta, m.f_baja, m.dia_pago,
                m.precios_personalizados, m.precio_personal_cents, t.price_cents
         FROM members m LEFT JOIN tariffs t ON t.id = m.tariff_id
         WHERE (?1 IS NULL OR m.id = ?1)
         ORDER BY m.apellidos COLLATE NOCASE, m.nombre COLLATE NOCASE, m.id",
    )?;
    let rows = stmt.query_map([member], |row| {
        let custom_prices: bool = row.get(15)?;
        let personal: Option<i64> = row.get(16)?;
        let tariff_price: Option<i64> = row.get(17)?;
        let price_cents = match (custom_prices, personal) {
            (true, Some(cents)) => cents,
            _ => tariff_price.unwrap_or(0),
        };
        Ok(Loaded {
            id: row.get(0)?,
            nombre: row.get(1)?,
            apellidos: row.get(2)?,
            nif: row.get(3)?,
            tlf: row.get(4)?,
            telefono2: row.get(5)?,
            rfid_card: row.get(6)?,
            photo_version: row.get(7)?,
            stored_allowed: row.get(8)?,
            stored_reason: row.get(9)?,
            billing: BillingMember {
                activo: row.get(10)?,
                acceso_denegado: row.get(11)?,
                f_alta: parse_date(row.get(12)?),
                f_baja: parse_date(row.get(13)?),
                dia_pago: row.get(14)?,
                price_cents,
                custom_prices,
            },
        })
    })?;
    rows.collect()
}

/// A member whose wanted access state changed during a recompute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessChange {
    pub member_id: i64,
    pub allowed: bool,
    pub reason: AccessReason,
}

/// Recompute the wanted access state of all members (or one) and store it.
/// Returns the members whose allowed/denied state flipped.
pub fn recompute(
    conn: &Connection,
    settings: &Settings,
    today: NaiveDate,
    now: &str,
    member: Option<i64>,
) -> rusqlite::Result<Vec<AccessChange>> {
    let rules = rules(settings);
    let ledger = Ledger::load(conn, member)?;
    let members = load_members(conn, member)?;
    let mut changes = Vec::new();
    for m in &members {
        let decision = billing::access_decision(&m.billing, &rules, &|ym| ledger.paid(m.id, ym), today);
        let reason = decision.reason.as_str();
        if decision.allowed == m.stored_allowed && reason == m.stored_reason {
            continue;
        }
        let flipped = decision.allowed != m.stored_allowed;
        conn.execute(
            "UPDATE members SET access_allowed = ?1, access_reason = ?2,
                access_changed_at = CASE WHEN ?3 THEN ?4 ELSE access_changed_at END
             WHERE id = ?5",
            params![decision.allowed, reason, flipped, now, m.id],
        )?;
        if flipped {
            changes.push(AccessChange {
                member_id: m.id,
                allowed: decision.allowed,
                reason: decision.reason,
            });
        }
    }
    if !changes.is_empty() {
        log::info!("access recomputed: {} member(s) changed state", changes.len());
    }
    Ok(changes)
}

/// One line of the member list.
#[derive(Debug, Serialize)]
pub struct MemberSummary {
    pub id: i64,
    pub nombre: String,
    pub apellidos: String,
    pub nif: String,
    pub tlf: String,
    pub telefono2: String,
    pub rfid_card: String,
    pub activo: bool,
    pub acceso_denegado: bool,
    pub access_allowed: bool,
    pub access_reason: &'static str,
    pub debt_cents: i64,
    pub debt_months: usize,
    pub pago_proximo: bool,
    pub photo_version: i64,
}

/// Figures of the top bar.
#[derive(Debug, Default, Serialize)]
pub struct Figures {
    pub socios_activos: i64,
    pub cobrado_mes_cents: i64,
    pub pendiente_mes_cents: i64,
    pub esperado_mes_cents: i64,
    pub deudores: i64,
    pub bloqueados: i64,
}

#[derive(Debug, Serialize)]
pub struct Overview {
    pub figures: Figures,
    pub members: Vec<MemberSummary>,
}

/// Member list with debts plus the headline figures, in one pass.
pub fn overview(conn: &Connection, settings: &Settings, today: NaiveDate) -> rusqlite::Result<Overview> {
    let rules = rules(settings);
    let ledger = Ledger::load(conn, None)?;
    let loaded = load_members(conn, None)?;
    let current = Ym::of(today);
    let mut figures = Figures::default();
    let mut members = Vec::with_capacity(loaded.len());

    figures.cobrado_mes_cents = conn.query_row(
        "SELECT coalesce(sum(amount_cents), 0) FROM payments WHERE year = ?1 AND month = ?2",
        params![current.year, current.month],
        |row| row.get(0),
    )?;

    for m in loaded {
        let paid = |ym: Ym| ledger.paid(m.id, ym);
        let decision = billing::access_decision(&m.billing, &rules, &paid, today);
        let debt = billing::debt(&m.billing, &paid, today);
        let debt_cents: i64 = debt.iter().map(|d| d.owed_cents).sum();
        let pago_proximo = billing::payment_soon(&m.billing, &rules, &paid, today);

        if m.billing.activo {
            figures.socios_activos += 1;
            if !decision.allowed {
                figures.bloqueados += 1;
            }
            let paid_now = paid(current);
            match billing::month_state(&m.billing, current, paid_now, today) {
                MonthState::Pendiente | MonthState::Parcial => {
                    figures.esperado_mes_cents += m.billing.price_cents;
                    figures.pendiente_mes_cents += (m.billing.price_cents - paid_now).max(0);
                }
                MonthState::Pagado => {
                    figures.esperado_mes_cents += m.billing.price_cents.max(paid_now);
                }
                MonthState::NoAplica | MonthState::Futuro => {}
            }
        }
        if debt_cents > 0 {
            figures.deudores += 1;
        }
        members.push(MemberSummary {
            id: m.id,
            nombre: m.nombre,
            apellidos: m.apellidos,
            nif: m.nif,
            tlf: m.tlf,
            telefono2: m.telefono2,
            rfid_card: m.rfid_card,
            activo: m.billing.activo,
            acceso_denegado: m.billing.acceso_denegado,
            access_allowed: decision.allowed,
            access_reason: decision.reason.as_str(),
            debt_cents,
            debt_months: debt.len(),
            pago_proximo,
            photo_version: m.photo_version,
        });
    }
    Ok(Overview { figures, members })
}

/// One month of the payment grid as the interface shows it.
#[derive(Debug, Serialize)]
pub struct GridMonth {
    pub month: u32,
    pub cuota_cents: i64,
    pub state: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Grid {
    pub year: i32,
    /// Expected price of one month for this member.
    pub price_cents: i64,
    pub custom_prices: bool,
    pub months: Vec<GridMonth>,
}

/// Payment grid of one member for one year, with the state of every month.
pub fn grid(conn: &Connection, today: NaiveDate, member_id: i64, year: i32) -> rusqlite::Result<Option<Grid>> {
    let Some(member) = load_members(conn, Some(member_id))?.into_iter().next() else {
        return Ok(None);
    };
    let cells = db::payments::year_grid(conn, member_id, year)?;
    let months = cells
        .into_iter()
        .map(|cell| {
            let ym = Ym::new(year, cell.month);
            let state = billing::month_state(&member.billing, ym, cell.cuota_cents, today);
            GridMonth {
                month: cell.month,
                cuota_cents: cell.cuota_cents,
                state: state.as_str(),
            }
        })
        .collect();
    Ok(Some(Grid {
        year,
        price_cents: member.billing.price_cents,
        custom_prices: member.billing.custom_prices,
        months,
    }))
}

#[derive(Debug, Serialize)]
pub struct DebtLine {
    pub year: i32,
    pub month: u32,
    pub owed_cents: i64,
}

#[derive(Debug, Serialize)]
pub struct DebtReport {
    pub total_cents: i64,
    pub lines: Vec<DebtLine>,
}

/// "Mostrar deuda": unpaid months of one member and the total.
pub fn debt_report(conn: &Connection, today: NaiveDate, member_id: i64) -> rusqlite::Result<Option<DebtReport>> {
    let Some(member) = load_members(conn, Some(member_id))?.into_iter().next() else {
        return Ok(None);
    };
    let ledger = Ledger::load(conn, Some(member_id))?;
    let items = billing::debt(&member.billing, &|ym| ledger.paid(member_id, ym), today);
    let lines: Vec<DebtLine> = items
        .iter()
        .map(|item| DebtLine {
            year: item.ym.year,
            month: item.ym.month,
            owed_cents: item.owed_cents,
        })
        .collect();
    Ok(Some(DebtReport {
        total_cents: lines.iter().map(|l| l.owed_cents).sum(),
        lines,
    }))
}

/// Recompute every member and wake the reader synchronizer when something
/// flipped. Used at start-up, on the timer and after midnight.
pub fn recompute_all(app: &crate::app::App, why: &str) {
    let now = crate::app::now_string();
    let mut conn = app.db.lock();
    let result = conn
        .transaction()
        .and_then(|tx| {
            let changes = recompute(&tx, &app.settings, crate::app::today(), &now, None)?;
            tx.commit()?;
            Ok(changes)
        });
    drop(conn);
    match result {
        Ok(changes) => {
            if !changes.is_empty() {
                log::info!("recompute ({why}): {} change(s)", changes.len());
                app.access_changed();
            }
        }
        Err(err) => log::error!("recompute ({why}) failed: {err}"),
    }
}

/// Background task: recompute on the configured interval and right after the
/// date changes (midnight), so deadlines take effect without any click.
pub async fn ticker(app: crate::app::AppState) {
    use std::time::{Duration, Instant};
    let interval = Duration::from_secs(app.settings.gate.sync_interval_min.max(1) as u64 * 60);
    let mut last_date = crate::app::today();
    let mut last_run = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(20)).await;
        let date = crate::app::today();
        let midnight = date != last_date;
        if midnight || last_run.elapsed() >= interval {
            last_date = date;
            last_run = Instant::now();
            recompute_all(&app, if midnight { "midnight" } else { "timer" });
        }
    }
}

#[cfg(test)]
mod tests;
