//! Member cards: read, create, update, with an audit trail of every change.

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::audit;

/// A member card: only what the gym fills in and uses.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Member {
    /// "Código": the one number of a member.
    pub id: i64,
    pub activo: bool,
    pub acceso_denegado: bool,
    // Who the member is and how to reach them
    pub nif: String,
    pub f_alta: Option<String>,
    pub nombre: String,
    pub apellidos: String,
    pub tlf: String,
    pub telefono2: String,
    pub email: String,
    pub observaciones: String,
    pub f_nac: Option<String>,
    pub sexo: String,
    pub profesion: String,
    pub direccion: String,
    pub poblacion: String,
    pub provincia: String,
    pub cp: String,
    pub motivo_alta: String,
    // Fee
    pub tariff_id: Option<i64>,
    pub dia_pago: u32,
    pub precios_personalizados: bool,
    pub precio_personal_cents: Option<i64>,
    // Access reader: the card the operator types.
    pub rfid_card: String,
    /// The reader's own user number for this member. An internal link that
    /// the program finds by the card; it is never shown or typed.
    #[serde(skip)]
    pub device_user_id: String,
    // Read-only for the interface
    pub f_baja: Option<String>,
    /// Date "Acceso denegado" was ticked; empty while it is clear.
    pub f_bloqueo: Option<String>,
    pub photo_version: i64,
    pub access_allowed: bool,
    pub access_reason: String,
    pub gate_state: Option<String>,
    pub gate_synced_at: Option<String>,
    pub gate_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

const COLUMNS: &str = "id, activo, acceso_denegado, nif, f_alta, nombre, apellidos, tlf, telefono2, email, \
    observaciones, f_nac, sexo, profesion, direccion, poblacion, provincia, cp, motivo_alta, tariff_id, \
    dia_pago, precios_personalizados, precio_personal_cents, rfid_card, device_user_id, f_baja, f_bloqueo, \
    photo_version, access_allowed, access_reason, gate_state, gate_synced_at, gate_error, created_at, \
    updated_at";

fn from_row(row: &Row) -> rusqlite::Result<Member> {
    Ok(Member {
        id: row.get("id")?,
        activo: row.get("activo")?,
        acceso_denegado: row.get("acceso_denegado")?,
        nif: row.get("nif")?,
        f_alta: row.get("f_alta")?,
        nombre: row.get("nombre")?,
        apellidos: row.get("apellidos")?,
        tlf: row.get("tlf")?,
        telefono2: row.get("telefono2")?,
        email: row.get("email")?,
        observaciones: row.get("observaciones")?,
        f_nac: row.get("f_nac")?,
        sexo: row.get("sexo")?,
        profesion: row.get("profesion")?,
        direccion: row.get("direccion")?,
        poblacion: row.get("poblacion")?,
        provincia: row.get("provincia")?,
        cp: row.get("cp")?,
        motivo_alta: row.get("motivo_alta")?,
        tariff_id: row.get("tariff_id")?,
        dia_pago: row.get("dia_pago")?,
        precios_personalizados: row.get("precios_personalizados")?,
        precio_personal_cents: row.get("precio_personal_cents")?,
        rfid_card: row.get("rfid_card")?,
        device_user_id: row.get("device_user_id")?,
        f_baja: row.get("f_baja")?,
        f_bloqueo: row.get("f_bloqueo")?,
        photo_version: row.get("photo_version")?,
        access_allowed: row.get("access_allowed")?,
        access_reason: row.get("access_reason")?,
        gate_state: row.get("gate_state")?,
        gate_synced_at: row.get("gate_synced_at")?,
        gate_error: row.get("gate_error")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

pub fn get(conn: &Connection, id: i64) -> rusqlite::Result<Option<Member>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM members WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()
}

/// A problem with the submitted card; `code` is a dictionary key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub code: &'static str,
}

fn invalid(code: &'static str) -> Invalid {
    Invalid { code }
}

/// Accept `YYYY-MM-DD`; empty means "no date".
fn clean_date(value: &Option<String>, code: &'static str) -> Result<Option<String>, Invalid> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(text) => NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .map(|d| Some(d.format("%Y-%m-%d").to_string()))
            .map_err(|_| invalid(code)),
    }
}

/// Trim texts and check the values a card may hold. Returns the cleaned card.
pub fn validate(input: &Member) -> Result<Member, Invalid> {
    let mut m = input.clone();
    for field in [
        &mut m.nif,
        &mut m.nombre,
        &mut m.apellidos,
        &mut m.tlf,
        &mut m.telefono2,
        &mut m.email,
        &mut m.sexo,
        &mut m.profesion,
        &mut m.direccion,
        &mut m.poblacion,
        &mut m.provincia,
        &mut m.cp,
        &mut m.motivo_alta,
        &mut m.rfid_card,
    ] {
        *field = field.trim().to_string();
    }
    if m.nombre.is_empty() && m.apellidos.is_empty() {
        return Err(invalid("error.name_required"));
    }
    m.f_alta = clean_date(&m.f_alta, "error.date_invalid")?;
    m.f_nac = clean_date(&m.f_nac, "error.date_invalid")?;
    m.sexo = m.sexo.to_ascii_uppercase();
    if !matches!(m.sexo.as_str(), "" | "M" | "F") {
        return Err(invalid("error.sexo_invalid"));
    }
    if !(1..=28).contains(&m.dia_pago) {
        return Err(invalid("error.dia_pago_invalid"));
    }
    // Card numbers are stored without leading zeros, as the reader reports
    // them, so "0003101480" and "3101480" are the same card.
    if !m.rfid_card.is_empty() && m.rfid_card.chars().all(|c| c.is_ascii_digit()) {
        let trimmed = m.rfid_card.trim_start_matches('0');
        m.rfid_card = if trimmed.is_empty() { String::new() } else { trimmed.to_string() };
    }
    m.nif = m.nif.to_ascii_uppercase();
    if !m.email.is_empty() && (!m.email.contains('@') || m.email.contains(' ')) {
        return Err(invalid("error.email_invalid"));
    }
    if let Some(cents) = m.precio_personal_cents {
        if cents < 0 {
            return Err(invalid("error.amount_invalid"));
        }
    }
    Ok(m)
}

/// Remember new drop-down values typed into the card.
fn remember_lookup(conn: &Connection, kind: &str, value: &str) -> rusqlite::Result<()> {
    if !value.is_empty() {
        conn.execute(
            "INSERT OR IGNORE INTO lookups(kind, value) VALUES (?1, ?2)",
            params![kind, value],
        )?;
    }
    Ok(())
}

/// The editable fields as a JSON object, used for the audit diff.
fn editable_json(m: &Member) -> Map<String, Value> {
    let mut value = serde_json::to_value(m).unwrap_or(Value::Null);
    let mut map = value.as_object_mut().map(std::mem::take).unwrap_or_default();
    for read_only in [
        "id",
        "photo_version",
        "access_allowed",
        "access_reason",
        "gate_state",
        "gate_synced_at",
        "gate_error",
        "created_at",
        "updated_at",
    ] {
        map.remove(read_only);
    }
    map
}

/// Create a member from a validated card. Returns the new id ("Código").
///
/// A card that carries an id is created with exactly that number, so that
/// members brought from another program keep the number people know them by.
/// The caller makes sure the number is free.
pub fn create(conn: &Connection, input: &Member, actor: &str, now: &str, today: &str) -> rusqlite::Result<i64> {
    let mut m = input.clone();
    if m.f_alta.is_none() {
        m.f_alta = Some(today.to_string());
    }
    m.f_baja = if m.activo { None } else { Some(today.to_string()) };
    m.f_bloqueo = if m.acceso_denegado { Some(today.to_string()) } else { None };
    let wanted_id = if m.id > 0 { Some(m.id) } else { None };
    conn.execute(
        "INSERT INTO members (id, activo, acceso_denegado, nif, f_alta, nombre, apellidos, tlf, telefono2,
            email, observaciones, f_nac, sexo, profesion, direccion, poblacion, provincia, cp, motivo_alta,
            tariff_id, dia_pago, precios_personalizados, precio_personal_cents, rfid_card, device_user_id,
            f_baja, f_bloqueo, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19,
            ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?28)",
        params![
            wanted_id,
            m.activo,
            m.acceso_denegado,
            m.nif,
            m.f_alta,
            m.nombre,
            m.apellidos,
            m.tlf,
            m.telefono2,
            m.email,
            m.observaciones,
            m.f_nac,
            m.sexo,
            m.profesion,
            m.direccion,
            m.poblacion,
            m.provincia,
            m.cp,
            m.motivo_alta,
            m.tariff_id,
            m.dia_pago,
            m.precios_personalizados,
            m.precio_personal_cents,
            m.rfid_card,
            m.device_user_id,
            m.f_baja,
            m.f_bloqueo,
            now,
        ],
    )?;
    let id = conn.last_insert_rowid();
    remember_lookup(conn, "profesion", &m.profesion)?;
    remember_lookup(conn, "motivo_alta", &m.motivo_alta)?;
    audit::record(
        conn,
        now,
        actor,
        "member",
        Some(id),
        "create",
        None,
        Some(&Value::Object(editable_json(&m))),
    )?;
    Ok(id)
}

/// Update a member from a validated card. Returns `false` when the member
/// does not exist. Only fields that really changed reach the audit log.
pub fn update(conn: &Connection, id: i64, input: &Member, actor: &str, now: &str, today: &str) -> rusqlite::Result<bool> {
    let Some(before) = get(conn, id)? else {
        return Ok(false);
    };
    let mut m = input.clone();
    // Clearing "Activo" stamps the leave date; ticking it again removes it.
    m.f_baja = match (before.activo, m.activo) {
        (true, false) => Some(today.to_string()),
        (false, false) => before.f_baja.clone(),
        (_, true) => None,
    };
    // Ticking "Acceso denegado" stamps the date of the block; the block and
    // its date stay until the operator clears the box.
    m.f_bloqueo = match (before.acceso_denegado, m.acceso_denegado) {
        (false, true) => Some(today.to_string()),
        (true, true) => before.f_bloqueo.clone().or_else(|| Some(today.to_string())),
        (_, false) => None,
    };
    conn.execute(
        "UPDATE members SET activo = ?1, acceso_denegado = ?2, nif = ?3, f_alta = ?4, nombre = ?5,
            apellidos = ?6, tlf = ?7, telefono2 = ?8, email = ?9, observaciones = ?10, f_nac = ?11,
            sexo = ?12, profesion = ?13, direccion = ?14, poblacion = ?15, provincia = ?16, cp = ?17,
            motivo_alta = ?18, tariff_id = ?19, dia_pago = ?20, precios_personalizados = ?21,
            precio_personal_cents = ?22, rfid_card = ?23, device_user_id = ?24, f_baja = ?25,
            f_bloqueo = ?26, updated_at = ?27
         WHERE id = ?28",
        params![
            m.activo,
            m.acceso_denegado,
            m.nif,
            m.f_alta,
            m.nombre,
            m.apellidos,
            m.tlf,
            m.telefono2,
            m.email,
            m.observaciones,
            m.f_nac,
            m.sexo,
            m.profesion,
            m.direccion,
            m.poblacion,
            m.provincia,
            m.cp,
            m.motivo_alta,
            m.tariff_id,
            m.dia_pago,
            m.precios_personalizados,
            m.precio_personal_cents,
            m.rfid_card,
            m.device_user_id,
            m.f_baja,
            m.f_bloqueo,
            now,
            id,
        ],
    )?;
    // Another reader user (or none): what was confirmed for the old one is void.
    if before.device_user_id != m.device_user_id {
        conn.execute(
            "UPDATE members SET gate_state = NULL, gate_synced_at = NULL, gate_error = NULL WHERE id = ?1",
            [id],
        )?;
    }
    remember_lookup(conn, "profesion", &m.profesion)?;
    remember_lookup(conn, "motivo_alta", &m.motivo_alta)?;

    let old = editable_json(&before);
    let new = editable_json(&m);
    let mut was = Map::new();
    let mut became = Map::new();
    for (key, new_value) in &new {
        let old_value = old.get(key).cloned().unwrap_or(Value::Null);
        if &old_value != new_value {
            was.insert(key.clone(), old_value);
            became.insert(key.clone(), new_value.clone());
        }
    }
    if !became.is_empty() {
        audit::record(
            conn,
            now,
            actor,
            "member",
            Some(id),
            "update",
            Some(&Value::Object(was)),
            Some(&Value::Object(became)),
        )?;
    }
    Ok(true)
}

/// Find the reader user of a card that is being saved.
///
/// The operator only types the card. The reader's own user number is looked
/// up in the list of reader users:
/// - a card the reader knows brings the number of its user;
/// - the same card as before keeps the link it had;
/// - another card the reader does not know yet has no link until the reader
///   learns it (`link_by_card`);
/// - no card, no link.
pub fn resolve_reader_user(conn: &Connection, stored: Option<&Member>, m: &mut Member) -> rusqlite::Result<()> {
    let (stored_card, stored_user) = stored
        .map(|s| (s.rfid_card.as_str(), s.device_user_id.as_str()))
        .unwrap_or(("", ""));
    if m.rfid_card.is_empty() {
        m.device_user_id = String::new();
        return Ok(());
    }
    let found: Option<String> = conn
        .query_row(
            "SELECT device_user_id FROM device_users WHERE card = ?1 LIMIT 1",
            [&m.rfid_card],
            |row| row.get(0),
        )
        .optional()?;
    m.device_user_id = match found {
        Some(user) => user,
        None if m.rfid_card == stored_card => stored_user.to_string(),
        None => String::new(),
    };
    Ok(())
}

/// Link members whose card the reader knows and who have no reader user yet.
/// Called whenever the list of reader users is refreshed, so a card typed
/// before the reader learned it gets its link without anyone doing anything.
/// Returns the number of members linked.
pub fn link_by_card(conn: &Connection, now: &str) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE members SET updated_at = ?1, device_user_id = (
             SELECT d.device_user_id FROM device_users d WHERE d.card = members.rfid_card LIMIT 1)
         WHERE device_user_id = '' AND rfid_card <> '' AND EXISTS (
             SELECT 1 FROM device_users d
             WHERE d.card = members.rfid_card
               AND NOT EXISTS (SELECT 1 FROM members other WHERE other.device_user_id = d.device_user_id))",
        [now],
    )
}

/// Whether another member already uses this card or its reader user.
pub fn reader_binding_conflict(conn: &Connection, id: i64, m: &Member) -> rusqlite::Result<bool> {
    let mut taken = false;
    if !m.rfid_card.is_empty() {
        let count: i64 = conn.query_row(
            "SELECT count(*) FROM members WHERE rfid_card = ?1 AND id <> ?2",
            params![m.rfid_card, id],
            |row| row.get(0),
        )?;
        taken |= count > 0;
    }
    if !m.device_user_id.is_empty() {
        let count: i64 = conn.query_row(
            "SELECT count(*) FROM members WHERE device_user_id = ?1 AND id <> ?2",
            params![m.device_user_id, id],
            |row| row.get(0),
        )?;
        taken |= count > 0;
    }
    Ok(taken)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema;

    fn base() -> Member {
        Member {
            activo: true,
            nombre: " Ana ".into(),
            apellidos: "Roma Girbes".into(),
            dia_pago: 5,
            ..Member::default()
        }
    }

    fn database() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        schema::migrate(&mut conn).unwrap();
        conn.execute(
            "INSERT INTO device_users(device_user_id, card, name, updated_at)
             VALUES ('51', '3101480', 'ROMA ANA', 'x'), ('52', '', 'SIN TARJETA', 'x')",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn validate_trims_and_normalizes() {
        let mut m = base();
        m.sexo = "f".into();
        m.nif = " 12345678z ".into();
        m.f_alta = Some("2026-11-18".into());
        m.f_nac = Some("".into());
        m.rfid_card = "0003101480".into();
        let clean = validate(&m).unwrap();
        assert_eq!(clean.nombre, "Ana");
        assert_eq!(clean.sexo, "F");
        assert_eq!(clean.nif, "12345678Z");
        assert_eq!(clean.f_nac, None);
        assert_eq!(clean.rfid_card, "3101480");
    }

    #[test]
    fn validate_rejects_bad_values() {
        let mut m = base();
        m.dia_pago = 29;
        assert_eq!(validate(&m).unwrap_err().code, "error.dia_pago_invalid");
        let mut m = base();
        m.f_alta = Some("18/11/2026".into());
        assert_eq!(validate(&m).unwrap_err().code, "error.date_invalid");
        let mut m = base();
        m.nombre = "".into();
        m.apellidos = " ".into();
        assert_eq!(validate(&m).unwrap_err().code, "error.name_required");
        let mut m = base();
        m.sexo = "X".into();
        assert_eq!(validate(&m).unwrap_err().code, "error.sexo_invalid");
        let mut m = base();
        m.email = "sin arroba".into();
        assert_eq!(validate(&m).unwrap_err().code, "error.email_invalid");
    }

    #[test]
    fn the_reader_user_cannot_be_sent_by_the_interface() {
        // Whatever a form or a tool sends in this field is dropped on the way in.
        let card: Member = serde_json::from_str(r#"{"nombre":"Ana","device_user_id":"999","rfid_card":"77"}"#).unwrap();
        assert_eq!(card.device_user_id, "");
        assert_eq!(card.rfid_card, "77");
    }

    #[test]
    fn a_new_member_can_keep_the_number_from_the_old_program() {
        let conn = database();
        let mut m = validate(&base()).unwrap();
        m.id = 1107;
        assert_eq!(create(&conn, &m, "import", "2026-11-18 10:00:00", "2026-11-18").unwrap(), 1107);
        // The next member without a number continues after the highest one.
        m.id = 0;
        assert_eq!(create(&conn, &m, "ui", "2026-11-18 10:00:00", "2026-11-18").unwrap(), 1108);
        // A taken number is refused by the database.
        m.id = 1107;
        assert!(create(&conn, &m, "import", "2026-11-18 10:00:00", "2026-11-18").is_err());
    }

    #[test]
    fn the_reader_user_follows_the_card() {
        let conn = database();
        let stored = |card: &str, user: &str| Member { rfid_card: card.into(), device_user_id: user.into(), ..Member::default() };
        let resolve = |stored: Option<&Member>, card: &str| -> String {
            let mut m = base();
            m.rfid_card = card.into();
            resolve_reader_user(&conn, stored, &mut m).unwrap();
            m.device_user_id
        };
        // A card the reader knows brings its user, for a new and an old member.
        assert_eq!(resolve(None, "3101480"), "51");
        assert_eq!(resolve(Some(&stored("777", "60")), "3101480"), "51");
        // A card the reader does not know yet: no link for a new member, the
        // old link while the card is the same, none after another unknown card.
        assert_eq!(resolve(None, "777"), "");
        assert_eq!(resolve(Some(&stored("777", "60")), "777"), "60");
        assert_eq!(resolve(Some(&stored("777", "60")), "888"), "");
        // Taking the card away removes the link; without a card there is none.
        assert_eq!(resolve(Some(&stored("777", "60")), ""), "");
        assert_eq!(resolve(None, ""), "");
    }

    #[test]
    fn changing_the_reader_user_forgets_the_confirmed_gate_state() {
        let conn = database();
        let mut m = validate(&base()).unwrap();
        m.rfid_card = "3101480".into();
        m.device_user_id = "51".into();
        let id = create(&conn, &m, "test", "2026-11-18 10:00:00", "2026-11-18").unwrap();
        conn.execute("UPDATE members SET gate_state = 'blocked', gate_synced_at = 'x' WHERE id = ?1", [id]).unwrap();
        // Saving the same link keeps the state.
        assert!(update(&conn, id, &m, "ui", "2026-11-18 11:00:00", "2026-11-18").unwrap());
        assert_eq!(get(&conn, id).unwrap().unwrap().gate_state.as_deref(), Some("blocked"));
        // Without the link the state is gone.
        m.rfid_card = String::new();
        m.device_user_id = String::new();
        assert!(update(&conn, id, &m, "ui", "2026-11-18 11:00:01", "2026-11-18").unwrap());
        let after = get(&conn, id).unwrap().unwrap();
        assert_eq!((after.gate_state, after.gate_synced_at), (None, None));
        // The audit shows the card, not the internal number.
        let entry = &audit::for_member(&conn, id, 10).unwrap()[0];
        let changed = entry.after.as_ref().unwrap();
        assert_eq!(changed["rfid_card"], "");
        assert!(changed.get("device_user_id").is_none());
    }

    #[test]
    fn a_card_the_reader_learns_later_is_linked_by_itself() {
        let conn = database();
        let add = |card: &str, user: &str| -> i64 {
            let mut m = validate(&base()).unwrap();
            m.rfid_card = card.into();
            m.device_user_id = user.into();
            create(&conn, &m, "test", "2026-11-18 10:00:00", "2026-11-18").unwrap()
        };
        let waiting = add("555", "");
        let no_card = add("", "");
        let unknown = add("999", "");
        let linked = add("3101480", "51");
        // The reader now reports user 77 with card 555 and user 78 without a card.
        conn.execute(
            "INSERT INTO device_users(device_user_id, card, name, updated_at)
             VALUES ('77', '555', 'NUEVO', 'x'), ('78', '', 'OTRO', 'x')",
            [],
        )
        .unwrap();
        assert_eq!(link_by_card(&conn, "2026-11-18 12:00:00").unwrap(), 1);
        let user = |id: i64| get(&conn, id).unwrap().unwrap().device_user_id;
        assert_eq!(user(waiting), "77");
        assert_eq!(user(no_card), "");
        assert_eq!(user(unknown), "");
        assert_eq!(user(linked), "51");
        // Nothing left to do the second time.
        assert_eq!(link_by_card(&conn, "2026-11-18 12:00:01").unwrap(), 0);
    }
}
