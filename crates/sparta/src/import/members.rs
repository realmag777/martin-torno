//! Member import from a CSV or Excel export with a column mapping chosen in
//! the interface.
//!
//! Peculiarities of the old program that are handled here:
//! * the member number is written in front of the surnames
//!   ("1107 ROMA GIRBES"); it becomes the "Código" of the member, so
//!   people keep the number they are known by;
//! * "Observaciones" holds hand-written payment notes; they are copied as
//!   they are and never interpreted.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

use super::{find_column, normalize, parse_bool, parse_date, Action, FieldInfo, Importer, Mapping, RowPlan, Summary, Table};
use crate::db::members::{self, Member};

pub struct MembersImporter;

/// Target fields with the column titles that usually feed them.
const FIELDS: &[(&str, &str, &[&str])] = &[
    ("codigo", "f.codigo", &["codigo", "cod", "n tarjeta", "no tarjeta", "num tarjeta", "numero tarjeta", "numero", "n socio", "num socio", "socio"]),
    ("nombre_completo", "import.nombre_completo", &["nombre completo", "apellidos y nombre", "nombre y apellidos", "socio nombre"]),
    ("apellidos", "f.apellidos", &["apellidos", "apellido"]),
    ("nombre", "f.nombre", &["nombre"]),
    ("nif", "f.nif", &["nif", "dni", "nie", "n i f", "d n i"]),
    ("f_alta", "f.f_alta", &["f de alta", "f alta", "fecha de alta", "fecha alta", "alta"]),
    ("tlf", "f.tlf", &["tlf", "telefono", "tel", "movil", "telefono 1", "tlf 1"]),
    ("observaciones", "f.observaciones", &["observaciones", "notas", "comentarios", "obs"]),
    ("f_nac", "f.f_nac", &["f nac", "f nacimiento", "fecha de nacimiento", "fecha nacimiento", "nacimiento"]),
    ("sexo", "f.sexo", &["sexo", "genero"]),
    ("profesion", "f.profesion", &["profesion"]),
    ("direccion", "f.direccion", &["direccion", "domicilio", "calle"]),
    ("poblacion", "f.poblacion", &["poblacion", "localidad", "ciudad", "municipio"]),
    ("provincia", "f.provincia", &["provincia"]),
    ("cp", "f.cp", &["c p", "cp", "codigo postal", "cod postal"]),
    ("telefono2", "f.telefono2", &["telefono 2", "tlf 2", "tel 2", "telefono2"]),
    ("motivo_alta", "f.motivo_alta", &["motivo de alta", "motivo alta", "motivo"]),
    ("email", "f.email", &["email", "e mail", "correo", "correo electronico", "mail"]),
    ("cuota", "f.cuota", &["cuota", "tarifa"]),
    ("dia_pago", "f.dia_pago", &["dia pago", "dia de pago"]),
    ("activo", "card.activo", &["activo", "activa"]),
    ("rfid_card", "f.rfid_card", &["tarjeta rfid", "rfid", "card no", "card"]),
];

/// The text fields that map one to one onto the card.
const PLAIN_TEXT: &[&str] = &[
    "nif", "tlf", "observaciones", "profesion", "direccion", "poblacion", "provincia", "cp", "telefono2",
    "motivo_alta", "email", "rfid_card",
];

/// A member number as it can be used for "Código": digits only, not zero.
fn clean_number(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 9 || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let trimmed = text.trim_start_matches('0');
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

/// Split "1107 ROMA GIRBES" into the member number and the surnames.
pub fn split_number_prefix(apellidos: &str) -> (Option<String>, String) {
    let trimmed = apellidos.trim();
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 6 {
        return (None, trimmed.to_string());
    }
    let rest = &trimmed[digits.len()..];
    // The number must be followed by a separator and then a name.
    let name = rest.trim_start_matches([' ', '-', '.', '\t']);
    if rest.len() == name.len() || name.is_empty() || !name.chars().any(|c| c.is_alphabetic()) {
        return (None, trimmed.to_string());
    }
    (Some(digits), name.trim().to_string())
}

/// Split "APELLIDOS, NOMBRE" (or a name without comma) into its parts.
fn split_full_name(full: &str) -> (String, String) {
    match full.split_once(',') {
        Some((apellidos, nombre)) => (apellidos.trim().to_string(), nombre.trim().to_string()),
        None => (full.trim().to_string(), String::new()),
    }
}

fn parse_sexo(text: &str) -> Option<&'static str> {
    match normalize(text).as_str() {
        "m" | "h" | "v" | "hombre" | "varon" | "masculino" | "male" => Some("M"),
        "f" | "mujer" | "femenino" | "female" => Some("F"),
        _ => None,
    }
}

/// A row turned into the values it wants to set, plus what went wrong.
#[derive(Debug, Default)]
struct Draft {
    /// Field name -> new value, only for fields present and non-empty.
    values: HashMap<&'static str, String>,
    warnings: Vec<String>,
}

fn draft_from_row(row: &[String], mapping: &Mapping) -> Draft {
    let mut draft = Draft::default();
    let get = |field: &str| -> String {
        mapping
            .get(field)
            .map(|column| Table::cell(row, *column).trim().to_string())
            .unwrap_or_default()
    };

    let typed = get("codigo");
    let mut codigo = clean_number(&typed).unwrap_or_default();
    if codigo.is_empty() && !typed.is_empty() {
        draft.warnings.push(format!("import.warn_codigo|{typed}"));
    }
    let mut apellidos = get("apellidos");
    let mut nombre = get("nombre");
    let full = get("nombre_completo");
    if !full.is_empty() && apellidos.is_empty() {
        let (a, n) = split_full_name(&full);
        apellidos = a;
        if nombre.is_empty() {
            nombre = n;
        }
    }
    // The member number in front of the surnames.
    let (prefix, rest) = split_number_prefix(&apellidos);
    if let Some(number) = prefix {
        apellidos = rest;
        let number = clean_number(&number).unwrap_or_default();
        if codigo.is_empty() {
            codigo = number;
        } else if codigo != number {
            draft.warnings.push(format!("import.warn_number_mismatch|{number}"));
        }
    }
    for (field, value) in [("codigo", codigo), ("apellidos", apellidos), ("nombre", nombre)] {
        if !value.is_empty() {
            draft.values.insert(field, value);
        }
    }

    for field in PLAIN_TEXT {
        let value = get(field);
        if !value.is_empty() {
            draft.values.insert(field, value);
        }
    }
    for field in ["f_alta", "f_nac"] {
        let value = get(field);
        if !value.is_empty() {
            match parse_date(&value) {
                Some(date) => {
                    draft.values.insert(field, date);
                }
                None => draft.warnings.push(format!("import.warn_date|{value}")),
            }
        }
    }
    let sexo = get("sexo");
    if !sexo.is_empty() {
        match parse_sexo(&sexo) {
            Some(code) => {
                draft.values.insert("sexo", code.to_string());
            }
            None => draft.warnings.push(format!("import.warn_sexo|{sexo}")),
        }
    }
    let dia = get("dia_pago");
    if !dia.is_empty() {
        match dia.parse::<u32>() {
            Ok(day) if (1..=28).contains(&day) => {
                draft.values.insert("dia_pago", day.to_string());
            }
            Ok(day) if (29..=31).contains(&day) => {
                draft.values.insert("dia_pago", "28".to_string());
                draft.warnings.push(format!("import.warn_dia_pago|{dia}"));
            }
            _ => draft.warnings.push(format!("import.warn_dia_pago|{dia}")),
        }
    }
    if mapping.contains_key("activo") {
        let value = get("activo");
        if !value.is_empty() {
            draft.values.insert("activo", if parse_bool(&value) { "1" } else { "0" }.to_string());
        }
    }
    let cuota = get("cuota");
    if !cuota.is_empty() {
        draft.values.insert("cuota", cuota);
    }
    draft
}

/// Write the drafted values onto a card. Returns the changed fields as
/// `(field, old, new)`.
fn apply_draft(card: &mut Member, draft: &Draft, tariffs: &HashMap<String, i64>, warnings: &mut Vec<String>) -> Vec<(String, String, String)> {
    let mut changes = Vec::new();
    let set_text = |field: &str, slot: &mut String, value: &str, changes: &mut Vec<(String, String, String)>| {
        if slot != value {
            changes.push((field.to_string(), slot.clone(), value.to_string()));
            *slot = value.to_string();
        }
    };
    for (field, value) in &draft.values {
        match *field {
            // A new member takes the number of the file; an existing one keeps its own.
            "codigo" => {
                if card.id == 0 {
                    card.id = value.parse().unwrap_or(0);
                    changes.push((field.to_string(), String::new(), value.clone()));
                }
            }
            "apellidos" => set_text(field, &mut card.apellidos, value, &mut changes),
            "nombre" => set_text(field, &mut card.nombre, value, &mut changes),
            "nif" => set_text(field, &mut card.nif, &value.to_ascii_uppercase(), &mut changes),
            "tlf" => set_text(field, &mut card.tlf, value, &mut changes),
            "observaciones" => set_text(field, &mut card.observaciones, value, &mut changes),
            "profesion" => set_text(field, &mut card.profesion, value, &mut changes),
            "direccion" => set_text(field, &mut card.direccion, value, &mut changes),
            "poblacion" => set_text(field, &mut card.poblacion, value, &mut changes),
            "provincia" => set_text(field, &mut card.provincia, value, &mut changes),
            "cp" => set_text(field, &mut card.cp, value, &mut changes),
            "telefono2" => set_text(field, &mut card.telefono2, value, &mut changes),
            "motivo_alta" => set_text(field, &mut card.motivo_alta, value, &mut changes),
            "email" => {
                if value.contains('@') && !value.contains(' ') {
                    set_text(field, &mut card.email, value, &mut changes);
                } else {
                    warnings.push(format!("import.warn_email|{value}"));
                }
            }
            "rfid_card" => set_text(field, &mut card.rfid_card, value, &mut changes),
            "sexo" => set_text(field, &mut card.sexo, value, &mut changes),
            "f_alta" | "f_nac" => {
                let slot = if *field == "f_alta" { &mut card.f_alta } else { &mut card.f_nac };
                if slot.as_deref() != Some(value.as_str()) {
                    changes.push((field.to_string(), slot.clone().unwrap_or_default(), value.clone()));
                    *slot = Some(value.clone());
                }
            }
            "dia_pago" => {
                let day: u32 = value.parse().unwrap_or(1);
                if card.dia_pago != day {
                    changes.push((field.to_string(), card.dia_pago.to_string(), day.to_string()));
                    card.dia_pago = day;
                }
            }
            "activo" => {
                let flag = value == "1";
                if card.activo != flag {
                    changes.push((field.to_string(), card.activo.to_string(), flag.to_string()));
                    card.activo = flag;
                }
            }
            "cuota" => match tariffs.get(&normalize(value)) {
                Some(id) => {
                    if card.tariff_id != Some(*id) {
                        changes.push(("cuota".to_string(), String::new(), value.clone()));
                        card.tariff_id = Some(*id);
                    }
                }
                None => warnings.push(format!("import.warn_cuota|{value}")),
            },
            _ => {}
        }
    }
    changes.sort();
    changes
}

fn tariff_index(conn: &Connection) -> rusqlite::Result<HashMap<String, i64>> {
    let mut stmt = conn.prepare("SELECT id, name FROM tariffs")?;
    let rows = stmt.query_map([], |row| Ok((normalize(&row.get::<_, String>(1)?), row.get::<_, i64>(0)?)))?;
    rows.collect()
}

/// Find the member a row refers to: by "Código", then by NIF.
fn find_existing(conn: &Connection, draft: &Draft) -> rusqlite::Result<Option<i64>> {
    if let Some(number) = draft.values.get("codigo") {
        let found: Option<i64> = conn
            .query_row("SELECT id FROM members WHERE id = ?1", [number], |r| r.get(0))
            .optional()?;
        if found.is_some() {
            return Ok(found);
        }
    }
    if let Some(nif) = draft.values.get("nif") {
        let found: Option<i64> = conn
            .query_row(
                "SELECT id FROM members WHERE nif = ?1 COLLATE NOCASE ORDER BY id LIMIT 1",
                [nif],
                |r| r.get(0),
            )
            .optional()?;
        return Ok(found);
    }
    Ok(None)
}

/// The decision for one row together with the card to write.
struct Decision {
    plan: RowPlan,
    target: Option<i64>,
    card: Option<Member>,
}

fn decide(conn: &Connection, table: &Table, mapping: &Mapping) -> anyhow::Result<Vec<Decision>> {
    let tariffs = tariff_index(conn)?;
    let mut seen_numbers: HashSet<String> = HashSet::new();
    let mut seen_nifs: HashSet<String> = HashSet::new();
    let mut decisions = Vec::with_capacity(table.rows.len());

    for (index, row) in table.rows.iter().enumerate() {
        let line = table.line(index);
        let draft = draft_from_row(row, mapping);
        let mut warnings = draft.warnings.clone();
        let apellidos = draft.values.get("apellidos").cloned().unwrap_or_default();
        let nombre = draft.values.get("nombre").cloned().unwrap_or_default();
        let number = draft.values.get("codigo").cloned().unwrap_or_default();
        let title = [number.as_str(), apellidos.as_str(), nombre.as_str()]
            .iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        let skip = |warnings: Vec<String>, title: String| Decision {
            plan: RowPlan { line, action: Action::Skip, title, changes: Vec::new(), warnings },
            target: None,
            card: None,
        };

        if apellidos.is_empty() && nombre.is_empty() {
            warnings.push("import.warn_no_name".to_string());
            decisions.push(skip(warnings, title));
            continue;
        }
        // The same member twice in one file: keep the first row.
        let nif_key = draft.values.get("nif").map(|n| n.to_ascii_uppercase());
        let duplicate = (!number.is_empty() && !seen_numbers.insert(number.clone()))
            || nif_key.as_ref().map(|n| !seen_nifs.insert(n.clone())).unwrap_or(false);
        if duplicate {
            warnings.push("import.warn_duplicate".to_string());
            decisions.push(skip(warnings, title));
            continue;
        }

        let existing = find_existing(conn, &draft)?;
        let mut card = match existing {
            Some(id) => members::get(conn, id)?.unwrap_or_default(),
            None => Member {
                activo: true,
                dia_pago: 1,
                ..Member::default()
            },
        };
        let changes = apply_draft(&mut card, &draft, &tariffs, &mut warnings);
        let card = match members::validate(&card) {
            Ok(card) => card,
            Err(invalid) => {
                warnings.push(invalid.code.to_string());
                decisions.push(skip(warnings, title));
                continue;
            }
        };
        let action = match existing {
            Some(_) if changes.is_empty() => Action::Skip,
            Some(_) => Action::Update,
            None => Action::Create,
        };
        if action == Action::Skip {
            warnings.push("import.info_unchanged".to_string());
        }
        let changes_text = changes
            .iter()
            .map(|(field, old, new)| {
                if existing.is_some() && !old.is_empty() {
                    format!("{field}: {old} → {new}")
                } else {
                    format!("{field}: {new}")
                }
            })
            .collect();
        decisions.push(Decision {
            plan: RowPlan { line, action, title, changes: changes_text, warnings },
            target: existing,
            card: if action == Action::Skip { None } else { Some(card) },
        });
    }
    Ok(decisions)
}

impl Importer for MembersImporter {
    fn kind(&self) -> &'static str {
        "members"
    }

    fn fields(&self) -> Vec<FieldInfo> {
        FIELDS.iter().map(|(key, label, _)| FieldInfo { key, label }).collect()
    }

    fn guess_mapping(&self, headers: &[String]) -> Mapping {
        let mut mapping = Mapping::new();
        let mut taken = Vec::new();
        for (key, _, synonyms) in FIELDS {
            if let Some(column) = find_column(headers, synonyms, &taken) {
                mapping.insert(key.to_string(), column);
                taken.push(column);
            }
        }
        mapping
    }

    fn plan(&self, conn: &Connection, table: &Table, mapping: &Mapping) -> anyhow::Result<Vec<RowPlan>> {
        Ok(decide(conn, table, mapping)?.into_iter().map(|d| d.plan).collect())
    }

    fn apply(&self, conn: &Connection, table: &Table, mapping: &Mapping, now: &str, today: &str) -> anyhow::Result<Summary> {
        let decisions = decide(conn, table, mapping)?;
        let mut summary = Summary::default();
        for decision in decisions {
            match (decision.plan.action, decision.card) {
                (Action::Create, Some(mut card)) => {
                    members::resolve_reader_user(conn, None, &mut card)?;
                    let id = members::create(conn, &card, "import", now, today)?;
                    // An imported "baja" has no known leave date.
                    if !card.activo {
                        conn.execute("UPDATE members SET f_baja = NULL WHERE id = ?1", params![id])?;
                    }
                    summary.created += 1;
                }
                (Action::Update, Some(mut card)) => {
                    if let Some(id) = decision.target {
                        let stored = members::get(conn, id)?;
                        members::resolve_reader_user(conn, stored.as_ref(), &mut card)?;
                        members::update(conn, id, &card, "import", now, today)?;
                        summary.updated += 1;
                    }
                }
                _ => summary.skipped += 1,
            }
        }
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema;
    use crate::import::read_csv;

    fn conn() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        schema::migrate(&mut conn).unwrap();
        conn
    }

    fn import(conn: &Connection, csv: &str) -> (Vec<RowPlan>, Summary) {
        let table = read_csv(csv.as_bytes()).unwrap();
        let importer = MembersImporter;
        let mapping = importer.guess_mapping(&table.headers);
        let plans = importer.plan(conn, &table, &mapping).unwrap();
        let summary = importer
            .apply(conn, &table, &mapping, "2026-11-18 10:00:00", "2026-11-18")
            .unwrap();
        (plans, summary)
    }

    fn member_by_number(conn: &Connection, number: &str) -> Member {
        members::get(conn, number.parse().unwrap()).unwrap().unwrap()
    }

    #[test]
    fn number_prefix_is_split_from_the_surnames() {
        assert_eq!(split_number_prefix("1107 ROMA GIRBES"), (Some("1107".into()), "ROMA GIRBES".into()));
        assert_eq!(split_number_prefix(" 25-PEREZ"), (Some("25".into()), "PEREZ".into()));
        assert_eq!(split_number_prefix("ROMA GIRBES"), (None, "ROMA GIRBES".into()));
        assert_eq!(split_number_prefix("1107"), (None, "1107".into()));
        assert_eq!(split_number_prefix("1107ROMA"), (None, "1107ROMA".into()));
        assert_eq!(split_number_prefix("2 DE MAYO"), (Some("2".into()), "DE MAYO".into()));
        assert_eq!(split_number_prefix("12345678 X"), (None, "12345678 X".into()));
    }

    #[test]
    fn mapping_is_guessed_from_spanish_titles() {
        let headers: Vec<String> = ["Código", "Apellidos", "Nombre", "NIF", "F. de Alta", "Tlf", "Observaciones", "Población", "C.P.", "EMail", "Cuota"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mapping = MembersImporter.guess_mapping(&headers);
        assert_eq!(mapping.get("apellidos"), Some(&1));
        assert_eq!(mapping.get("nombre"), Some(&2));
        assert_eq!(mapping.get("nif"), Some(&3));
        assert_eq!(mapping.get("f_alta"), Some(&4));
        assert_eq!(mapping.get("tlf"), Some(&5));
        assert_eq!(mapping.get("observaciones"), Some(&6));
        assert_eq!(mapping.get("poblacion"), Some(&7));
        assert_eq!(mapping.get("cp"), Some(&8));
        assert_eq!(mapping.get("email"), Some(&9));
        assert_eq!(mapping.get("cuota"), Some(&10));
        assert_eq!(mapping.get("codigo"), Some(&0));
    }

    #[test]
    fn import_creates_members_with_the_old_program_quirks() {
        let conn = conn();
        let csv = "Apellidos;Nombre;NIF;F. de Alta;Tlf;Observaciones;Sexo;Cuota;Día Pago\n\
                   1107 ROMA GIRBES;Ana;12345678z;05/03/2019;600111222;2025 SALA FITNESS 35/<06<07<09;F;sala fitness;5\n\
                   1108 PEREZ SANZ;Luis;;12-01-2020;;;H;Tarifa rara;31\n";
        let (plans, summary) = import(&conn, csv);
        assert_eq!((summary.created, summary.updated, summary.skipped), (2, 0, 0));
        assert_eq!(plans[0].action, Action::Create);

        let ana = member_by_number(&conn, "1107");
        assert_eq!(ana.apellidos, "ROMA GIRBES");
        assert_eq!(ana.nombre, "Ana");
        assert_eq!(ana.nif, "12345678Z");
        assert_eq!(ana.f_alta.as_deref(), Some("2019-03-05"));
        assert_eq!(ana.sexo, "F");
        assert_eq!(ana.dia_pago, 5);
        // The payment notes are copied untouched.
        assert_eq!(ana.observaciones, "2025 SALA FITNESS 35/<06<07<09");
        assert!(ana.tariff_id.is_some());
        assert!(ana.activo);

        let luis = member_by_number(&conn, "1108");
        assert_eq!(luis.sexo, "M");
        assert_eq!(luis.dia_pago, 28);
        assert_eq!(luis.tariff_id, None);
        assert!(plans[1].warnings.iter().any(|w| w.starts_with("import.warn_cuota")));
        assert!(plans[1].warnings.iter().any(|w| w.starts_with("import.warn_dia_pago")));
        // No payments are invented from the notes.
        let payments: i64 = conn.query_row("SELECT count(*) FROM payments", [], |r| r.get(0)).unwrap();
        assert_eq!(payments, 0);
    }

    #[test]
    fn second_import_updates_only_what_changed() {
        let conn = conn();
        import(&conn, "Apellidos;Nombre;Tlf;Población\n1107 ROMA GIRBES;Ana;600111222;Ibi\n");
        let csv = "Apellidos;Nombre;Tlf;Población\n1107 ROMA GIRBES;Ana;699999999;\n1109 NUEVO;Paco;;Onil\n";
        let table = read_csv(csv.as_bytes()).unwrap();
        let mapping = MembersImporter.guess_mapping(&table.headers);
        let plans = MembersImporter.plan(&conn, &table, &mapping).unwrap();
        assert_eq!(plans[0].action, Action::Update);
        assert_eq!(plans[0].changes, vec!["tlf: 600111222 → 699999999"]);
        assert_eq!(plans[1].action, Action::Create);
        // The preview did not write anything.
        assert_eq!(member_by_number(&conn, "1107").tlf, "600111222");

        let summary = MembersImporter
            .apply(&conn, &table, &mapping, "2026-11-19 10:00:00", "2026-11-19")
            .unwrap();
        assert_eq!((summary.created, summary.updated, summary.skipped), (1, 1, 0));
        let ana = member_by_number(&conn, "1107");
        assert_eq!(ana.tlf, "699999999");
        // An empty cell never erases existing data.
        assert_eq!(ana.poblacion, "Ibi");
        let count: i64 = conn.query_row("SELECT count(*) FROM members", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 2);
        // The change is in the audit log under the "import" actor.
        let actor: String = conn
            .query_row(
                "SELECT actor FROM audit_log WHERE entity = 'member' AND action = 'update' ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(actor, "import");
    }

    #[test]
    fn unchanged_duplicate_and_nameless_rows_are_skipped() {
        let conn = conn();
        import(&conn, "Apellidos;Nombre\n1107 ROMA GIRBES;Ana\n");
        let csv = "Apellidos;Nombre;NIF\n1107 ROMA GIRBES;Ana;\n1110 UNO;A;11111111H\n1110 UNO;A;\n1111 DOS;B;11111111h\n;;22222222J\n";
        let (plans, summary) = import(&conn, csv);
        let actions: Vec<Action> = plans.iter().map(|p| p.action).collect();
        assert_eq!(actions, vec![Action::Skip, Action::Create, Action::Skip, Action::Skip, Action::Skip]);
        assert!(plans[0].warnings.contains(&"import.info_unchanged".to_string()));
        assert!(plans[2].warnings.contains(&"import.warn_duplicate".to_string()));
        assert!(plans[3].warnings.contains(&"import.warn_duplicate".to_string()));
        assert!(plans[4].warnings.contains(&"import.warn_no_name".to_string()));
        assert_eq!((summary.created, summary.updated, summary.skipped), (1, 0, 4));
        assert_eq!(plans[4].line, 6);
    }

    #[test]
    fn full_name_column_and_inactive_members() {
        let conn = conn();
        let csv = "Nombre completo;Activo;EMail;F. nac.\n\
                   1201 LOPEZ DIAZ, Marta;N;marta@example.com;01/02/1990\n\
                   1202 SOLO APELLIDO;S;no-es-correo;ayer\n";
        let (plans, summary) = import(&conn, csv);
        assert_eq!(summary.created, 2);
        let marta = member_by_number(&conn, "1201");
        assert_eq!((marta.apellidos.as_str(), marta.nombre.as_str()), ("LOPEZ DIAZ", "Marta"));
        assert!(!marta.activo);
        assert_eq!(marta.f_baja, None);
        assert_eq!(marta.f_nac.as_deref(), Some("1990-02-01"));
        let solo = member_by_number(&conn, "1202");
        assert_eq!(solo.apellidos, "SOLO APELLIDO");
        assert_eq!(solo.email, "");
        for prefix in ["import.warn_email", "import.warn_date"] {
            assert!(plans[1].warnings.iter().any(|w| w.starts_with(prefix)), "{prefix}");
        }
    }

    #[test]
    fn the_number_of_the_old_program_becomes_the_codigo() {
        let conn = conn();
        let csv = "Código;Apellidos;Nombre;Tarjeta RFID\n0450;PEREZ SANZ;Luis;0003101480\nA-7;SIN NUMERO;Eva;\n";
        let (plans, summary) = import(&conn, csv);
        assert_eq!(summary.created, 2);
        let luis = member_by_number(&conn, "450");
        assert_eq!((luis.id, luis.nombre.as_str(), luis.rfid_card.as_str()), (450, "Luis", "3101480"));
        // A number that is not a number is reported and the member gets the next free one.
        assert!(plans[1].warnings.iter().any(|w| w.starts_with("import.warn_codigo")));
        let eva: i64 = conn.query_row("SELECT id FROM members WHERE nombre = 'Eva'", [], |r| r.get(0)).unwrap();
        assert_eq!(eva, 451);
        // The same file again changes nothing and creates nobody.
        let (_, again) = import(&conn, "Código;Apellidos;Nombre\n450;PEREZ SANZ;Luis\n");
        assert_eq!((again.created, again.updated), (0, 0));
    }

    #[test]
    fn existing_member_is_matched_by_nif_when_there_is_no_number() {
        let conn = conn();
        import(&conn, "Apellidos;Nombre;NIF\nROMA GIRBES;Ana;12345678Z\n");
        let (plans, summary) = import(&conn, "Apellidos;Nombre;NIF;Tlf\nROMA GIRBES;Ana;12345678z;600\n");
        assert_eq!(plans[0].action, Action::Update);
        assert_eq!(summary.updated, 1);
        let count: i64 = conn.query_row("SELECT count(*) FROM members", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
    }
}
