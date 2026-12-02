//! `--seed-demo [N]`: a separate database with fictional members (60 unless a
//! number is given, for example 2000 to try the interface at full size) and
//! two years of payments in assorted states. No real client data is involved.
//!
//! The data tells one story, so that a walk through the filters adds up:
//! - most members have paid the current month;
//! - some have not paid it yet: either the due day is still a few days away
//!   ("Pago próximo") or it has passed and they owe one month ("Deudores");
//! - whoever owes two months or more has been blocked by the operator, with
//!   the unpaid months named in the notes ("Bloqueados");
//! - nobody else is blocked, and nobody who left owes anything.

use std::fs;

use anyhow::Context;
use chrono::{Datelike, NaiveDate};

use crate::access;
use crate::app::now_string;
use crate::billing::Ym;
use crate::db::{members, payments, Db};
use crate::dbkey;
use crate::paths::Paths;
use crate::settings::Settings;

/// Small deterministic generator, so every seeding gives the same members.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len() as u64) as usize]
    }
}

const NOMBRES_M: &[&str] = &[
    "Antonio", "Manuel", "José", "Francisco", "David", "Javier", "Daniel", "Carlos", "Miguel",
    "Alejandro", "Rafael", "Pablo", "Sergio", "Jorge", "Alberto",
];
const NOMBRES_F: &[&str] = &[
    "María", "Carmen", "Ana", "Isabel", "Laura", "Marta", "Cristina", "Lucía", "Elena", "Paula",
    "Sara", "Raquel", "Nuria", "Silvia", "Patricia",
];
const APELLIDOS: &[&str] = &[
    "García", "Martínez", "López", "Sánchez", "Pérez", "Gómez", "Fernández", "Ruiz", "Díaz",
    "Moreno", "Muñoz", "Álvarez", "Romero", "Navarro", "Torres", "Domínguez", "Vázquez", "Ramos",
    "Gil", "Serrano", "Blanco", "Molina", "Morales", "Ortega", "Delgado", "Castro", "Ortiz",
    "Rubio", "Marín", "Sanz", "Iglesias", "Medina", "Cortés", "Garrido", "Castillo", "Santos",
    "Lozano", "Guerrero", "Cano", "Prieto",
];
const PROFESIONES: &[&str] = &[
    "Administrativo", "Estudiante", "Comercial", "Enfermera", "Mecánico", "Profesor", "Autónomo",
    "Operario", "Camarero", "Jubilado",
];
const MOTIVOS: &[&str] = &["Recomendación", "Cercanía", "Internet", "Publicidad"];
const POBLACIONES: &[&str] = &["Ibi", "Onil", "Castalla", "Tibi", "Alcoy"];
const MESES: &[&str] = &[
    "enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre",
    "octubre", "noviembre", "diciembre",
];
const CALLES: &[&str] = &[
    "Calle Mayor", "Avenida de la Provincia", "Calle San Roque", "Calle Les Eres",
    "Avenida Juan Carlos I", "Calle Dr. Waksman", "Calle Virgen de los Desamparados",
];

/// What kind of payment history a demo member gets.
#[derive(Clone, Copy, PartialEq)]
enum Profile {
    /// Paid up to the current month.
    Regular,
    /// Has not paid the current month and its due day has passed.
    CurrentUnpaid,
    /// Has not paid the current month yet; the due day is three days away.
    DueSoon,
    /// Owes two months and has been blocked.
    BlockedTwo,
    /// Owes three months and has been blocked for longer.
    BlockedThree,
    /// Paid a part of the current month.
    Partial,
    /// Left some months ago, with everything paid.
    Baja,
    /// Paid one month ahead.
    Advance,
    /// Paid until the end of the year.
    PaidYear,
    CustomPrice,
    /// A minor on the reduced fee.
    Minor,
    /// Signed up today and paid the first month.
    NewPaid,
}

impl Profile {
    fn blocked(self) -> bool {
        matches!(self, Profile::BlockedTwo | Profile::BlockedThree)
    }
}

/// Number of members without an explicit count.
pub const DEFAULT_MEMBERS: usize = 60;
/// Upper limit of `--seed-demo N`.
pub const MAX_MEMBERS: usize = 20_000;

/// The mix of the first sixty members repeats for larger databases.
fn profile_for(index: usize) -> Profile {
    match index % DEFAULT_MEMBERS {
        0 | 16 | 32 | 43 => Profile::CurrentUnpaid,
        8 | 24 => Profile::DueSoon,
        40 | 41 => Profile::BlockedTwo,
        42 => Profile::BlockedThree,
        44..=45 => Profile::Partial,
        46..=48 => Profile::Baja,
        52..=53 => Profile::Advance,
        54 => Profile::PaidYear,
        55 => Profile::CustomPrice,
        57 => Profile::Minor,
        58 | 59 => Profile::NewPaid,
        _ => Profile::Regular,
    }
}

/// "octubre y noviembre", "septiembre, octubre y noviembre".
fn month_list(months: &[Ym]) -> String {
    let names: Vec<&str> = months.iter().map(|ym| MESES[(ym.month as usize - 1) % 12]).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} y {}", rest.join(", "), last),
        Some((last, _)) => (*last).to_string(),
        None => String::new(),
    }
}

fn first_of(ym: Ym, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(ym.year, ym.month, day.clamp(1, 28)).expect("valid date")
}

/// Create the demo database from scratch. Returns the number of members.
pub fn seed_demo(paths: &Paths, settings: &Settings, today: NaiveDate, members: usize) -> anyhow::Result<usize> {
    // Only the demo file is ever replaced; `paths` must be the demo layout.
    anyhow::ensure!(
        paths.db.file_name().and_then(|n| n.to_str()) == Some("demo.db"),
        "seeding is only allowed on the demo database"
    );
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut name = paths.db.clone().into_os_string();
        name.push(suffix);
        let _ = fs::remove_file(name);
    }
    let db = Db::open(&paths.db, &dbkey::db_key())
        .map_err(|e| anyhow::anyhow!(e.to_string()))
        .context("cannot create the demo database")?;
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    let now = now_string();
    let today_text = today.format("%Y-%m-%d").to_string();
    let current = Ym::of(today);
    tx.execute(
        "INSERT INTO tariffs(name, price_cents) VALUES ('Sala + Clases', 4500)",
        [],
    )?;
    let tariff = |name: &str| -> rusqlite::Result<(i64, i64)> {
        tx.query_row(
            "SELECT id, price_cents FROM tariffs WHERE name = ?1",
            [name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    };
    let (sala_id, sala_price) = tariff("Sala Fitness")?;
    let (menor_id, menor_price) = tariff("Cuota menor")?;
    let (clases_id, clases_price) = tariff("Sala + Clases")?;

    let mut rng = Rng(0x5EED_5A27A);
    let total = members.clamp(1, MAX_MEMBERS);

    for index in 0..total {
        let profile = profile_for(index);
        let female = rng.below(2) == 0;
        let nombre = if female { rng.pick(NOMBRES_F) } else { rng.pick(NOMBRES_M) };
        let apellidos = format!("{} {}", rng.pick(APELLIDOS), rng.pick(APELLIDOS));

        // Sign-up between 30 months and 1 month ago; newcomers this month.
        let months_ago = match profile {
            Profile::NewPaid => 0,
            // Long enough ago to have a history before leaving or owing.
            Profile::Baja | Profile::BlockedTwo | Profile::BlockedThree => 10 + rng.below(20) as i32,
            _ => 1 + rng.below(30) as i32,
        };
        let alta_ym = current.add(-months_ago);
        let alta_day = match profile {
            Profile::NewPaid => today.day().min(28).max(1),
            _ => 1 + rng.below(28) as u32,
        };
        let f_alta = first_of(alta_ym, alta_day).min(today);

        let (tariff_id, price) = match profile {
            Profile::Minor => (menor_id, menor_price),
            Profile::CustomPrice => (sala_id, 2000),
            _ if index % 5 == 3 => (clases_id, clases_price),
            _ => (sala_id, sala_price),
        };
        let birth_year = match profile {
            Profile::Minor => 2010 + rng.below(4) as i32,
            _ => 1962 + rng.below(44) as i32,
        };
        let f_nac = NaiveDate::from_ymd_opt(birth_year, 1 + rng.below(12) as u32, 1 + rng.below(28) as u32)
            .expect("valid date");
        let leave_ym = current.add(-(3 + rng.below(6) as i32));

        // The due day decides who already owes the current month.
        let random_day = [1u32, 5, 5, 5, 10, 15][rng.below(6) as usize];
        let dia_pago = match profile {
            // Three days from now: not owed yet, listed under "Pago próximo".
            Profile::DueSoon => (today.day() + 3).min(28),
            // Already passed, so the unpaid current month counts as debt.
            Profile::CurrentUnpaid | Profile::BlockedTwo | Profile::BlockedThree => {
                if random_day <= today.day() { random_day } else { 1 }
            }
            _ => random_day,
        };
        // The last month this profile has paid.
        let last_paid = match profile {
            Profile::Regular | Profile::CustomPrice | Profile::Minor
            | Profile::NewPaid => current,
            Profile::CurrentUnpaid | Profile::DueSoon | Profile::Partial => current.add(-1),
            Profile::BlockedTwo => current.add(-2),
            Profile::BlockedThree => current.add(-3),
            Profile::Baja => leave_ym,
            Profile::Advance => current.add(1),
            Profile::PaidYear => Ym::new(current.year, 12),
        };
        // Blocked members: the months they owe, for the note on the card.
        let mut owed = Vec::new();
        if profile.blocked() {
            let mut ym = last_paid.add(1);
            while ym <= current {
                owed.push(ym);
                ym = ym.add(1);
            }
        }

        let mut member = members::Member {
            // Member numbers start at 1001, like in a gym that has been open for years.
            id: 1001 + index as i64,
            activo: profile != Profile::Baja,
            acceso_denegado: profile.blocked(),
            nif: format!("{:08}{}", 10_000_000 + rng.below(89_000_000), (b'A' + rng.below(26) as u8) as char),
            f_alta: Some(f_alta.format("%Y-%m-%d").to_string()),
            nombre: nombre.to_string(),
            apellidos,
            tlf: format!("6{:08}", rng.below(100_000_000)),
            f_nac: Some(f_nac.format("%Y-%m-%d").to_string()),
            sexo: if female { "F" } else { "M" }.to_string(),
            profesion: if profile == Profile::Minor {
                "Estudiante".to_string()
            } else {
                rng.pick(PROFESIONES).to_string()
            },
            direccion: format!("{}, {}", rng.pick(CALLES), 1 + rng.below(90)),
            poblacion: rng.pick(POBLACIONES).to_string(),
            provincia: "Alicante".to_string(),
            cp: "03440".to_string(),
            motivo_alta: rng.pick(MOTIVOS).to_string(),
            email: format!("socio{}@example.com", 1001 + index),
            tariff_id: Some(tariff_id),
            dia_pago,
            precios_personalizados: profile == Profile::CustomPrice,
            precio_personal_cents: if profile == Profile::CustomPrice { Some(2000) } else { None },
            rfid_card: format!("{:07}", 3_100_000 + index * 37),
            device_user_id: format!("{}", 1001 + index),
            observaciones: match profile {
                Profile::BlockedTwo => format!("Bloqueado por impago de {}.", month_list(&owed)),
                Profile::BlockedThree => {
                    format!("Bloqueado por impago de {}. Avisado por teléfono, no contesta.", month_list(&owed))
                }
                Profile::CurrentUnpaid if index % DEFAULT_MEMBERS == 43 => {
                    format!("Ha avisado de que paga {} esta semana.", MESES[(current.month as usize - 1) % 12])
                }
                Profile::Advance => "Paga por adelantado.".to_string(),
                Profile::PaidYear => "Ha pagado el año completo.".to_string(),
                _ => String::new(),
            },
            ..members::Member::default()
        };
        let clean = members::validate(&member).map_err(|e| anyhow::anyhow!("demo member invalid: {}", e.code))?;
        member = clean;
        let id = members::create(&tx, &member, "seed", &now, &today_text)?;
        if profile.blocked() {
            // Blocked a few days after the second unpaid month fell due.
            let second_unpaid = if profile == Profile::BlockedThree { current.add(-1) } else { current };
            let f_bloqueo = (first_of(second_unpaid, dia_pago) + chrono::Duration::days(6)).min(today);
            tx.execute(
                "UPDATE members SET f_bloqueo = ?1 WHERE id = ?2",
                rusqlite::params![f_bloqueo.format("%Y-%m-%d").to_string(), id],
            )?;
        }
        if profile == Profile::Baja {
            let f_baja = first_of(leave_ym, 20).max(f_alta);
            tx.execute(
                "UPDATE members SET f_baja = ?1 WHERE id = ?2",
                rusqlite::params![f_baja.format("%Y-%m-%d").to_string(), id],
            )?;
        }

        // Payment history from sign-up (or the billing start) up to the last
        // month this profile has paid.
        let first = alta_ym;
        let mut changes = Vec::new();
        let mut ym = first;
        while ym <= last_paid {
            changes.push(payments::CellChange {
                year: ym.year,
                month: ym.month,
                cuota_cents: Some(price),
                ..payments::CellChange::default()
            });
            ym = ym.add(1);
        }
        if profile == Profile::Partial {
            changes.push(payments::CellChange {
                year: current.year,
                month: current.month,
                cuota_cents: Some(2000),
                ..payments::CellChange::default()
            });
        }
        payments::apply_changes(&tx, id, &changes, "seed", &now)?;
    }

    access::recompute(&tx, settings, today, &now, None)?;
    tx.commit()?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_lists_read_naturally() {
        assert_eq!(month_list(&[Ym::new(2026, 10), Ym::new(2026, 11)]), "octubre y noviembre");
        assert_eq!(month_list(&[Ym::new(2026, 11), Ym::new(2026, 12), Ym::new(2027, 1)]), "noviembre, diciembre y enero");
        assert_eq!(month_list(&[Ym::new(2026, 3)]), "marzo");
    }

    /// The story of the demo holds on any day: start, middle and end of a
    /// month, and across the turn of the year.
    #[test]
    fn demo_data_adds_up_on_any_day() {
        let days = [(2026, 11, 18), (2026, 12, 1), (2027, 1, 28), (2026, 3, 31), (2026, 6, 4)];
        for (index, (y, m, d)) in days.into_iter().enumerate() {
            let today = NaiveDate::from_ymd_opt(y, m, d).unwrap();
            let root = std::env::temp_dir().join(format!("sparta-seed-test-{}-{index}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let paths = Paths::from_base(root.clone(), true);
            paths.ensure_dirs().unwrap();
            let settings = Settings::default();
            assert_eq!(seed_demo(&paths, &settings, today, 180).unwrap(), 180);

            let db = Db::open(&paths.db, &dbkey::db_key()).map_err(|e| e.to_string()).unwrap();
            let conn = db.lock();
            let overview = access::overview(&conn, &settings, today).unwrap();
            let current = Ym::of(today);
            let mut blocked = 0;
            let mut due_soon = 0;
            let mut debtors = 0;
            for member in &overview.members {
                let (notes, f_alta, f_bloqueo): (String, String, Option<String>) = conn
                    .query_row(
                        "SELECT observaciones, f_alta, f_bloqueo FROM members WHERE id = ?1",
                        [member.id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .unwrap();
                let who = format!("{today}: {} {}", member.nombre, member.apellidos);
                if !member.activo {
                    assert_eq!(member.debt_months, 0, "{who} left and still owes");
                    assert!(!member.acceso_denegado, "{who} left and is also blocked");
                    continue;
                }
                if member.acceso_denegado {
                    blocked += 1;
                    assert!(member.debt_months >= 2, "{who} is blocked but owes {} month(s)", member.debt_months);
                    assert!(notes.starts_with("Bloqueado por impago de "), "{who}: note {notes:?}");
                    let since = f_bloqueo.unwrap_or_else(|| panic!("{who} has no block date"));
                    assert!(since.as_str() <= today.format("%Y-%m-%d").to_string().as_str(), "{who} is blocked in the future");
                } else {
                    assert!(member.debt_months <= 1, "{who} owes {} months and is not blocked", member.debt_months);
                    assert!(!notes.starts_with("Bloqueado"), "{who} is not blocked but the note says so");
                }
                if f_alta.starts_with(&format!("{:04}-{:02}", current.year, current.month)) {
                    assert_eq!(member.debt_cents, 0, "{who} joined this month and already owes");
                }
                if member.pago_proximo {
                    due_soon += 1;
                }
                if member.debt_cents > 0 {
                    debtors += 1;
                }
            }
            // Every filter has someone to show, and debtors stay a minority.
            assert_eq!(blocked, 9, "{today}");
            assert_eq!(overview.figures.bloqueados, 9, "{today}");
            assert!(due_soon >= 6, "{today}: only {due_soon} under Pago próximo");
            assert!(debtors >= 21 && debtors * 4 < overview.members.len(), "{today}: {debtors} debtors");
            // Members keep the numbers they were given, starting at 1001.
            assert_eq!(overview.members.iter().map(|m| m.id).min(), Some(1001));
            drop(conn);
            drop(db);
            let _ = fs::remove_dir_all(&root);
        }
    }
}
