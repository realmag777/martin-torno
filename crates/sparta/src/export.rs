//! Export to CSV files that Excel opens directly: the member list and the
//! fee payments of one year. Semicolons separate the columns, numbers use a
//! decimal comma and dates read day/month/year, as a Spanish Excel expects.

use std::collections::HashMap;

use chrono::NaiveDate;
use rusqlite::Connection;

use crate::access::{self, Ledger};
use crate::billing::Ym;
use crate::i18n::Dict;
use crate::settings::Settings;

/// Which members go into the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    All,
    Active,
    Debtors,
    Blocked,
    Left,
}

impl Which {
    pub fn parse(text: &str) -> Which {
        match text {
            "activos" => Which::Active,
            "deudores" => Which::Debtors,
            "bloqueados" => Which::Blocked,
            "bajas" => Which::Left,
            _ => Which::All,
        }
    }
}

/// One CSV field. Quoted when it holds a separator, a quote or a line break.
/// A text that Excel would run as a formula gets a leading apostrophe.
pub fn csv_field(text: &str) -> String {
    let guarded;
    let text = if text.starts_with('=') || text.starts_with('@') {
        guarded = format!("'{text}");
        guarded.as_str()
    } else {
        text
    };
    if text.contains([';', '"', '\n', '\r']) || text.starts_with(' ') || text.ends_with(' ') {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

pub fn csv_line(fields: &[String]) -> String {
    let mut line = fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(";");
    line.push_str("\r\n");
    line
}

/// "3500" cents as "35,00".
fn money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let cents = cents.abs();
    format!("{sign}{},{:02}", cents / 100, cents % 100)
}

/// "2026-11-18" as "18/11/2026"; anything else is passed through.
fn date(iso: &Option<String>) -> String {
    match iso {
        Some(text) => NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .map(|d| d.format("%d/%m/%Y").to_string())
            .unwrap_or_else(|_| text.clone()),
        None => String::new(),
    }
}

/// The member list with fee, debt and access state, one row per member.
pub fn members_csv(
    conn: &Connection,
    settings: &Settings,
    dict: &Dict,
    today: NaiveDate,
    which: Which,
) -> rusqlite::Result<String> {
    let overview = access::overview(conn, settings, today)?;
    let state: HashMap<i64, &access::MemberSummary> = overview.members.iter().map(|m| (m.id, m)).collect();
    let prices: HashMap<i64, i64> = access::load_members(conn, None)?
        .into_iter()
        .map(|m| (m.id, m.billing.price_cents))
        .collect();
    let yes_no = |value: bool| dict.t(if value { "app.yes" } else { "app.no" });

    let header = [
        "f.codigo", "f.apellidos", "f.nombre", "f.nif", "f.tlf", "f.telefono2", "f.email", "f.f_nac",
        "f.sexo", "f.profesion", "f.direccion", "f.poblacion", "f.provincia", "f.cp", "f.motivo_alta",
        "f.f_alta", "export.f_baja", "card.activo", "card.acceso_denegado", "export.f_bloqueo", "f.cuota",
        "set.tariff_price", "f.dia_pago", "export.debt_months", "export.debt_amount", "f.rfid_card",
        "f.observaciones",
    ];
    let mut out = String::from("\u{feff}");
    out.push_str(&csv_line(&header.iter().map(|key| dict.t(key)).collect::<Vec<_>>()));

    let mut stmt = conn.prepare(
        "SELECT m.id, m.id, m.apellidos, m.nombre, m.nif, m.tlf, m.telefono2, m.email, m.f_nac,
                m.sexo, m.profesion, m.direccion, m.poblacion, m.provincia, m.cp, m.motivo_alta,
                m.f_alta, m.f_baja, m.activo, m.acceso_denegado, m.f_bloqueo, t.name, m.dia_pago,
                m.rfid_card, m.observaciones
         FROM members m LEFT JOIN tariffs t ON t.id = m.tariff_id
         ORDER BY m.apellidos COLLATE NOCASE, m.nombre COLLATE NOCASE, m.id",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let activo: bool = row.get(18)?;
        let denied: bool = row.get(19)?;
        let summary = state.get(&id);
        let debt_cents = summary.map(|s| s.debt_cents).unwrap_or(0);
        let debt_months = summary.map(|s| s.debt_months).unwrap_or(0);
        let allowed = summary.map(|s| s.access_allowed).unwrap_or(activo && !denied);
        let wanted = match which {
            Which::All => true,
            Which::Active => activo,
            Which::Debtors => debt_cents > 0,
            Which::Blocked => activo && !allowed,
            Which::Left => !activo,
        };
        if !wanted {
            continue;
        }
        let text = |index: usize| -> rusqlite::Result<String> {
            Ok(row.get::<_, Option<String>>(index)?.unwrap_or_default())
        };
        let dia_pago: i64 = row.get(22)?;
        out.push_str(&csv_line(&[
            id.to_string(),
            text(2)?,
            text(3)?,
            text(4)?,
            text(5)?,
            text(6)?,
            text(7)?,
            date(&row.get(8)?),
            text(9)?,
            text(10)?,
            text(11)?,
            text(12)?,
            text(13)?,
            text(14)?,
            text(15)?,
            date(&row.get(16)?),
            date(&row.get(17)?),
            yes_no(activo),
            yes_no(denied),
            if denied { date(&row.get(20)?) } else { String::new() },
            text(21)?,
            money(prices.get(&id).copied().unwrap_or(0)),
            dia_pago.to_string(),
            debt_months.to_string(),
            money(debt_cents),
            text(23)?,
            text(24)?,
        ]));
    }
    Ok(out)
}

/// Fee payments of one year: a row per member, a column per month, and a
/// last row with the totals. Members with nothing paid that year are listed
/// only while they are active.
pub fn payments_csv(conn: &Connection, dict: &Dict, year: i32) -> rusqlite::Result<String> {
    let ledger = Ledger::load(conn, None)?;
    let months = dict.t("months.short");
    let mut header = vec![dict.t("f.codigo"), dict.t("f.apellidos"), dict.t("f.nombre")];
    header.extend(months.split(',').map(|name| name.trim().to_string()));
    header.push(dict.t("debt.total"));

    let mut out = String::from("\u{feff}");
    out.push_str(&csv_line(&header));
    let mut totals = [0i64; 12];
    for member in access::load_members(conn, None)? {
        let paid: Vec<i64> = (1..=12).map(|month| ledger.paid(member.id, Ym::new(year, month))).collect();
        let sum: i64 = paid.iter().sum();
        if sum == 0 && !member.billing.activo {
            continue;
        }
        let mut line = vec![member.id.to_string(), member.apellidos, member.nombre];
        for (index, cents) in paid.iter().enumerate() {
            totals[index] += cents;
            line.push(if *cents == 0 { String::new() } else { money(*cents) });
        }
        line.push(money(sum));
        out.push_str(&csv_line(&line));
    }
    let mut last = vec![dict.t("debt.total"), String::new(), String::new()];
    last.extend(totals.iter().map(|cents| money(*cents)));
    last.push(money(totals.iter().sum()));
    out.push_str(&csv_line(&last));
    Ok(out)
}

/// The members of a list on screen, in the order given, as a printable
/// table: number, name, phone, access state, since when, months and amount
/// owed. Unknown ids are skipped.
pub fn list_table(
    conn: &Connection,
    settings: &Settings,
    dict: &Dict,
    today: NaiveDate,
    title: &str,
    ids: &[i64],
) -> rusqlite::Result<crate::pdf::Table> {
    use crate::pdf::{Column, Table, CONTENT_W};

    let overview = access::overview(conn, settings, today)?;
    let state: HashMap<i64, &access::MemberSummary> = overview.members.iter().map(|m| (m.id, m)).collect();
    // Since when a member is blocked or gone.
    let mut since: HashMap<i64, (Option<String>, Option<String>)> = HashMap::new();
    let mut stmt = conn.prepare("SELECT id, f_bloqueo, f_baja FROM members")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        since.insert(row.get(0)?, (row.get(1)?, row.get(2)?));
    }
    let currency = if settings.currency.eq_ignore_ascii_case("EUR") { "€" } else { settings.currency.as_str() };

    let mut lines = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(member) = state.get(id) else { continue };
        let (blocked, left) = since.get(id).cloned().unwrap_or_default();
        let when = if !member.activo {
            date(&left)
        } else if member.acceso_denegado {
            date(&blocked)
        } else {
            String::new()
        };
        lines.push(vec![
            member.id.to_string(),
            format!("{}, {}", member.apellidos, member.nombre).trim_matches([',', ' ']).to_string(),
            member.tlf.clone(),
            dict.t(&format!("status.{}", member.access_reason)),
            when,
            if member.debt_months > 0 { member.debt_months.to_string() } else { String::new() },
            if member.debt_cents > 0 { format!("{} {currency}", money(member.debt_cents)) } else { String::new() },
        ]);
    }

    let title: String = title.trim().chars().take(80).collect();
    let column = |key: &str, width: f32, right: bool| Column { title: dict.t(key), width, right };
    let columns = vec![
        column("f.codigo", 36.0, false),
        column("stats.member", 146.0, false),
        column("f.tlf", 62.0, false),
        column("pdf.state", 133.0, false),
        column("pdf.since", 54.0, false),
        column("stats.months_owed", 32.0, true),
        column("export.debt_amount", 52.0, true),
    ];
    debug_assert!((columns.iter().map(|c| c.width).sum::<f32>() - CONTENT_W).abs() < 0.5);
    Ok(Table {
        title: if title.is_empty() { settings.gym_name.clone() } else { format!("{} · {title}", settings.gym_name) },
        subtitle: format!(
            "{} · {}",
            dict.tf("pdf.generated", &[("date", &today.format("%d/%m/%Y").to_string())]),
            dict.tf("list.count", &[("n", &lines.len().to_string())]),
        ),
        columns,
        rows: lines,
        page_text: dict.t("pdf.page"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{members, payments, schema};
    use std::path::Path;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn fields_are_quoted_only_when_needed() {
        assert_eq!(csv_field("Roma Girbes"), "Roma Girbes");
        assert_eq!(csv_field("Calle Mayor; 3"), "\"Calle Mayor; 3\"");
        assert_eq!(csv_field("dice \"hola\""), "\"dice \"\"hola\"\"\"");
        assert_eq!(csv_field("dos\nlíneas"), "\"dos\nlíneas\"");
        // A text Excel would run as a formula is defused; a phone is left alone.
        assert_eq!(csv_field("=1+1"), "'=1+1");
        assert_eq!(csv_field("+34 600 111 222"), "+34 600 111 222");
        assert_eq!(csv_line(&["a".into(), "b;c".into()]), "a;\"b;c\"\r\n");
    }

    #[test]
    fn amounts_and_dates_read_the_spanish_way() {
        assert_eq!(money(3500), "35,00");
        assert_eq!(money(5), "0,05");
        assert_eq!(money(123456), "1234,56");
        assert_eq!(date(&Some("2026-11-18".into())), "18/11/2026");
        assert_eq!(date(&None), "");
    }

    fn setup() -> (Connection, Dict) {
        let mut conn = Connection::open_in_memory().unwrap();
        schema::migrate(&mut conn).unwrap();
        let tariff: i64 = conn
            .query_row("SELECT id FROM tariffs WHERE name = 'Sala Fitness'", [], |r| r.get(0))
            .unwrap();
        let add = |nombre: &str, apellidos: &str, id: i64, f_alta: &str, denied: bool| -> i64 {
            let card = members::validate(&members::Member {
                id,
                activo: true,
                acceso_denegado: denied,
                nombre: nombre.into(),
                apellidos: apellidos.into(),
                f_alta: Some(f_alta.into()),
                dia_pago: 5,
                tariff_id: Some(tariff),
                direccion: "Calle Mayor; 3".into(),
                ..members::Member::default()
            })
            .unwrap();
            members::create(&conn, &card, "test", "2026-11-18 10:00:00", "2026-11-18").unwrap()
        };
        let ana = add("Ana", "Roma Girbes", 1107, "2026-09-01", false);
        let luis = add("Luis", "Abad Soler", 1108, "2026-10-01", true);
        let pay = |id: i64, month: u32, cents: i64| {
            let change = payments::CellChange { year: 2026, month, cuota_cents: Some(cents) };
            payments::apply_changes(&conn, id, &[change], "test", "2026-11-18 10:00:00").unwrap();
        };
        pay(ana, 9, 3500);
        pay(ana, 10, 3500);
        pay(ana, 11, 3500);
        pay(luis, 10, 2000);
        (conn, Dict::load(Path::new("no-such-folder")))
    }

    #[test]
    fn member_list_carries_debt_and_block_and_can_be_filtered() {
        let (conn, dict) = setup();
        let settings = Settings::default();
        let today = d(2026, 11, 18);
        let all = members_csv(&conn, &settings, &dict, today, Which::All).unwrap();
        assert!(all.starts_with('\u{feff}'), "Excel needs the byte order mark");
        let lines: Vec<&str> = all.trim_start_matches('\u{feff}').lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("Código;Apellidos;Nombre;NIF;"));
        // Sorted by surname: Luis first. He is blocked and owes 15 + 35.
        let luis: Vec<&str> = lines[1].split(';').collect();
        assert_eq!(&luis[..3], ["1108", "Abad Soler", "Luis"]);
        assert!(lines[1].contains("\"Calle Mayor; 3\""));
        assert!(lines[1].contains(";Sí;Sí;18/11/2026;Sala Fitness;35,00;5;2;50,00;"));
        assert!(lines[2].contains(";Sí;No;;Sala Fitness;35,00;5;0;0,00;"));

        let count = |which| members_csv(&conn, &settings, &dict, today, which).unwrap().lines().count() - 1;
        assert_eq!(count(Which::Active), 2);
        assert_eq!(count(Which::Debtors), 1);
        assert_eq!(count(Which::Blocked), 1);
        assert_eq!(count(Which::Left), 0);
        assert_eq!(Which::parse("deudores"), Which::Debtors);
        assert_eq!(Which::parse("whatever"), Which::All);
    }

    #[test]
    fn the_list_on_screen_becomes_a_printable_table() {
        let (conn, dict) = setup();
        let settings = Settings::default();
        // The order of the screen is kept; an unknown id is skipped.
        let table = list_table(&conn, &settings, &dict, d(2026, 11, 18), " Bloqueados ", &[1108, 9999, 1107]).unwrap();
        assert_eq!(table.title, "Sparta Gym · Bloqueados");
        assert_eq!(table.subtitle, "Generado el 18/11/2026 · 2 socios");
        assert_eq!(table.columns.len(), 7);
        assert_eq!(
            table.rows[0],
            ["1108", "Abad Soler, Luis", "", "Bloqueado · acceso denegado", "18/11/2026", "2", "50,00 €"]
        );
        assert_eq!(table.rows[1], ["1107", "Roma Girbes, Ana", "", "Permitido", "", "", ""]);
        let pdf = crate::pdf::render(&table);
        assert!(pdf.starts_with(b"%PDF-1.4"));
    }

    #[test]
    fn payments_of_a_year_have_a_column_per_month_and_totals() {
        let (conn, dict) = setup();
        let csv = payments_csv(&conn, &dict, 2026).unwrap();
        let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').lines().collect();
        assert_eq!(lines[0], "Código;Apellidos;Nombre;Ene;Feb;Mar;Abr;May;Jun;Jul;Ago;Sep;Oct;Nov;Dic;Total");
        assert_eq!(lines[1], "1108;Abad Soler;Luis;;;;;;;;;;20,00;;;20,00");
        assert_eq!(lines[2], "1107;Roma Girbes;Ana;;;;;;;;;35,00;35,00;35,00;;105,00");
        assert_eq!(lines[3], "Total;;;0,00;0,00;0,00;0,00;0,00;0,00;0,00;0,00;35,00;55,00;35,00;0,00;125,00");
        // Another year: both are active, so they are listed with nothing paid.
        let empty = payments_csv(&conn, &dict, 2025).unwrap();
        assert_eq!(empty.lines().count(), 4);
    }
}
