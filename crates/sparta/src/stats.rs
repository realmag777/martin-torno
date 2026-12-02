//! Statistics panel: twelve months of revenue, sign-ups, leaves and unpaid
//! fees, the current month's expected and collected amounts, and the debtor
//! list.

use chrono::NaiveDate;
use rusqlite::{params, Connection};
use serde::Serialize;

use crate::access::{self, Ledger};
use crate::billing::{self, Ym};
use crate::settings::Settings;

#[derive(Debug, Serialize)]
pub struct MonthStat {
    pub year: i32,
    pub month: u32,
    pub revenue_cents: i64,
    pub altas: i64,
    pub bajas: i64,
    /// Members whose fee of this month is still owed today.
    pub impagos: Vec<Unpaid>,
    pub impago_cents: i64,
}

/// One member who has not paid a month.
#[derive(Debug, Serialize)]
pub struct Unpaid {
    pub id: i64,
    pub nombre: String,
    pub apellidos: String,
    pub owed_cents: i64,
}

#[derive(Debug, Serialize)]
pub struct Debtor {
    pub id: i64,
    pub nombre: String,
    pub apellidos: String,
    pub activo: bool,
    pub debt_cents: i64,
    pub debt_months: usize,
}

#[derive(Debug, Serialize)]
pub struct Stats {
    pub months: Vec<MonthStat>,
    pub esperado_mes_cents: i64,
    pub cobrado_mes_cents: i64,
    pub debtors: Vec<Debtor>,
    pub debt_total_cents: i64,
}

fn count_in_month(conn: &Connection, column: &str, ym: Ym) -> rusqlite::Result<i64> {
    // `column` is one of two fixed names chosen by this module, never user input.
    conn.query_row(
        &format!("SELECT count(*) FROM members WHERE substr({column}, 1, 7) = ?1"),
        [format!("{:04}-{:02}", ym.year, ym.month)],
        |row| row.get(0),
    )
}

pub fn build(conn: &Connection, settings: &Settings, today: NaiveDate) -> rusqlite::Result<Stats> {
    let current = Ym::of(today);
    let mut months = Vec::with_capacity(12);
    for back in (0..12).rev() {
        let ym = current.add(-back);
        let revenue_cents: i64 = conn.query_row(
            "SELECT coalesce(sum(amount_cents), 0) FROM payments WHERE year = ?1 AND month = ?2",
            params![ym.year, ym.month],
            |row| row.get(0),
        )?;
        months.push(MonthStat {
            year: ym.year,
            month: ym.month,
            revenue_cents,
            altas: count_in_month(conn, "f_alta", ym)?,
            bajas: count_in_month(conn, "f_baja", ym)?,
            impagos: Vec::new(),
            impago_cents: 0,
        });
    }

    let overview = access::overview(conn, settings, today)?;
    let ledger = Ledger::load(conn, None)?;
    let mut debtors = Vec::new();
    for m in access::load_members(conn, None)? {
        let items = billing::debt(&m.billing, &|ym| ledger.paid(m.id, ym), today);
        let debt_cents: i64 = items.iter().map(|i| i.owed_cents).sum();
        // The same unpaid months, spread over the months of the chart.
        for item in &items {
            let slot = months
                .iter_mut()
                .find(|s| s.year == item.ym.year && s.month == item.ym.month);
            if let Some(slot) = slot {
                slot.impago_cents += item.owed_cents;
                slot.impagos.push(Unpaid {
                    id: m.id,
                    nombre: m.nombre.clone(),
                    apellidos: m.apellidos.clone(),
                    owed_cents: item.owed_cents,
                });
            }
        }
        if debt_cents > 0 {
            debtors.push(Debtor {
                id: m.id,
                nombre: m.nombre,
                apellidos: m.apellidos,
                activo: m.billing.activo,
                debt_cents,
                debt_months: items.len(),
            });
        }
    }
    debtors.sort_by(|a, b| b.debt_cents.cmp(&a.debt_cents).then(a.apellidos.cmp(&b.apellidos)));
    let debt_total_cents = debtors.iter().map(|d| d.debt_cents).sum();
    for slot in &mut months {
        slot.impagos.sort_by(|a, b| a.apellidos.cmp(&b.apellidos).then(a.nombre.cmp(&b.nombre)));
    }

    Ok(Stats {
        months,
        esperado_mes_cents: overview.figures.esperado_mes_cents,
        cobrado_mes_cents: overview.figures.cobrado_mes_cents,
        debtors,
        debt_total_cents,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{members, payments, schema};

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn member(conn: &Connection, nombre: &str, apellidos: &str, f_alta: &str) -> i64 {
        let tariff: i64 = conn
            .query_row("SELECT id FROM tariffs WHERE name = 'Sala Fitness'", [], |r| r.get(0))
            .unwrap();
        let card = members::validate(&members::Member {
            activo: true,
            nombre: nombre.into(),
            apellidos: apellidos.into(),
            f_alta: Some(f_alta.into()),
            dia_pago: 5,
            tariff_id: Some(tariff),
            ..members::Member::default()
        })
        .unwrap();
        members::create(conn, &card, "test", "2026-01-01 10:00:00", f_alta).unwrap()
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

    #[test]
    fn unpaid_fees_are_counted_in_the_month_they_belong_to() {
        let mut conn = Connection::open_in_memory().unwrap();
        schema::migrate(&mut conn).unwrap();
        // Ana joined in August and paid August and October only.
        let ana = member(&conn, "Ana", "Roma Girbes", "2026-08-10");
        pay(&conn, ana, 2026, 8, 3500);
        pay(&conn, ana, 2026, 10, 3500);
        // Luis joined in September, paid half of September and nothing else.
        let luis = member(&conn, "Luis", "Abad Soler", "2026-09-01");
        pay(&conn, luis, 2026, 9, 2000);
        // Eva joined in November and has paid it.
        let eva = member(&conn, "Eva", "Zamora Ruiz", "2026-11-02");
        pay(&conn, eva, 2026, 11, 3500);

        let stats = build(&conn, &Settings::default(), d(2026, 11, 18)).unwrap();
        assert_eq!(stats.months.len(), 12);
        let month = |m: u32| stats.months.iter().find(|s| s.year == 2026 && s.month == m).unwrap();
        let names = |m: u32| month(m).impagos.iter().map(|u| u.apellidos.as_str()).collect::<Vec<_>>();

        // Nobody owes a month from before joining.
        assert!(month(7).impagos.is_empty());
        assert!(month(8).impagos.is_empty());
        // September: Ana skipped it, Luis still owes the other half.
        assert_eq!(names(9), vec!["Abad Soler", "Roma Girbes"]);
        assert_eq!(month(9).impago_cents, 1500 + 3500);
        assert_eq!(month(9).impagos[0].owed_cents, 1500);
        // October: only Luis.
        assert_eq!(names(10), vec!["Abad Soler"]);
        // November is past its due day: Ana and Luis, not Eva.
        assert_eq!(names(11), vec!["Abad Soler", "Roma Girbes"]);
        // The chart and the debtor list are two views of the same months.
        let charted: i64 = stats.months.iter().map(|s| s.impago_cents).sum();
        assert_eq!(charted, stats.debt_total_cents);
        assert_eq!(stats.debtors.len(), 2);
    }
}
