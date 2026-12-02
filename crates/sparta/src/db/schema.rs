//! Database schema. The schema version lives in `PRAGMA user_version`.
//!
//! A new database is created at the baseline version in one step. Later
//! changes are added as migrations, each running once, inside a transaction,
//! in order. Databases of the development builds made before the first
//! delivery (versions 1 to 5) had another layout and are not opened.

use rusqlite::{Connection, Transaction};

type Migration = fn(&Transaction) -> rusqlite::Result<()>;

/// Version of the schema created by `baseline`.
const BASELINE_VERSION: i64 = 6;

/// Changes made after the baseline; the first one brings version 7.
const MIGRATIONS: &[Migration] = &[cards_only];

/// Version 7: members enter by card only. The list of reader users comes
/// from the terminal alone, so its origin is no longer stored, and a member
/// without a card has no reader user.
fn cards_only(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE device_users DROP COLUMN source;
         UPDATE members SET device_user_id = '', gate_state = NULL, gate_synced_at = NULL, gate_error = NULL
         WHERE rfid_card = '' AND device_user_id <> '';",
    )
}

pub const LATEST_VERSION: i64 = BASELINE_VERSION + MIGRATIONS.len() as i64;

pub fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let mut current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current > LATEST_VERSION {
        // A newer program wrote this database; refuse to guess its layout.
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "database schema version {current} is newer than this program ({LATEST_VERSION})"
        )));
    }
    if current == 0 {
        let tx = conn.transaction()?;
        baseline(&tx)?;
        tx.pragma_update(None, "user_version", BASELINE_VERSION)?;
        tx.commit()?;
        log::info!("database created at schema version {BASELINE_VERSION}");
        current = BASELINE_VERSION;
    }
    if current < BASELINE_VERSION {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "database schema version {current} belongs to a development build and is not supported"
        )));
    }
    for (index, migration) in MIGRATIONS.iter().enumerate() {
        let version = BASELINE_VERSION + index as i64 + 1;
        if version <= current {
            continue;
        }
        let tx = conn.transaction()?;
        migration(&tx)?;
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
        log::info!("database migrated to schema version {version}");
    }
    Ok(())
}

/// Every table of the program, with the starter catalog values.
fn baseline(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        r#"
        CREATE TABLE meta (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        -- Fee catalog ("Cuota"): name and monthly price in cents.
        CREATE TABLE tariffs (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            name        TEXT NOT NULL UNIQUE,
            price_cents INTEGER NOT NULL DEFAULT 0
        );

        -- Editable drop-down values: kind is 'profesion' or 'motivo_alta'.
        CREATE TABLE lookups (
            id    INTEGER PRIMARY KEY AUTOINCREMENT,
            kind  TEXT NOT NULL,
            value TEXT NOT NULL,
            UNIQUE (kind, value)
        );

        CREATE TABLE members (
            -- "Código": the one number of a member, shown everywhere.
            id                     INTEGER PRIMARY KEY AUTOINCREMENT,
            activo                 INTEGER NOT NULL DEFAULT 1,
            acceso_denegado        INTEGER NOT NULL DEFAULT 0,
            nif                    TEXT NOT NULL DEFAULT '',
            f_alta                 TEXT,                              -- YYYY-MM-DD
            nombre                 TEXT NOT NULL DEFAULT '',
            apellidos              TEXT NOT NULL DEFAULT '',
            tlf                    TEXT NOT NULL DEFAULT '',
            telefono2              TEXT NOT NULL DEFAULT '',
            email                  TEXT NOT NULL DEFAULT '',
            observaciones          TEXT NOT NULL DEFAULT '',
            f_nac                  TEXT,                              -- YYYY-MM-DD
            sexo                   TEXT NOT NULL DEFAULT '',          -- 'M' | 'F' | ''
            profesion              TEXT NOT NULL DEFAULT '',
            direccion              TEXT NOT NULL DEFAULT '',
            poblacion              TEXT NOT NULL DEFAULT '',
            provincia              TEXT NOT NULL DEFAULT '',
            cp                     TEXT NOT NULL DEFAULT '',
            motivo_alta            TEXT NOT NULL DEFAULT '',
            -- Fee
            tariff_id              INTEGER REFERENCES tariffs(id) ON DELETE SET NULL,
            dia_pago               INTEGER NOT NULL DEFAULT 1,
            precios_personalizados INTEGER NOT NULL DEFAULT 0,
            precio_personal_cents  INTEGER,
            -- Access reader: the card the operator types, and the reader's own
            -- user number that the program finds for it. The number is an
            -- internal link and is never shown or typed.
            rfid_card              TEXT NOT NULL DEFAULT '',
            device_user_id         TEXT NOT NULL DEFAULT '',
            -- Housekeeping
            f_baja                 TEXT,                              -- set when "Activo" is cleared
            f_bloqueo              TEXT,                              -- set when "Acceso denegado" is ticked
            photo_version          INTEGER NOT NULL DEFAULT 0,        -- 0 = no photo
            -- Wanted access state, recomputed by the program
            access_allowed         INTEGER NOT NULL DEFAULT 1,
            access_reason          TEXT NOT NULL DEFAULT '',
            access_changed_at      TEXT,
            -- State last confirmed on the reader
            gate_state             TEXT,                              -- 'allowed' | 'blocked' | 'error'
            gate_synced_at         TEXT,
            gate_error             TEXT,
            created_at             TEXT NOT NULL,
            updated_at             TEXT NOT NULL
        );
        CREATE INDEX idx_members_apellidos ON members(apellidos, nombre);
        CREATE INDEX idx_members_rfid ON members(rfid_card);

        -- The fee paid by a member for a month. History of edits is in audit_log.
        CREATE TABLE payments (
            id           INTEGER PRIMARY KEY AUTOINCREMENT,
            member_id    INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
            year         INTEGER NOT NULL,
            month        INTEGER NOT NULL CHECK (month BETWEEN 1 AND 12),
            amount_cents INTEGER NOT NULL DEFAULT 0,
            created_at   TEXT NOT NULL,
            updated_at   TEXT NOT NULL,
            UNIQUE (member_id, year, month)
        );
        CREATE INDEX idx_payments_period ON payments(year, month);

        -- Who / when / what was / what became.
        CREATE TABLE audit_log (
            id        INTEGER PRIMARY KEY AUTOINCREMENT,
            at        TEXT NOT NULL,
            actor     TEXT NOT NULL,
            entity    TEXT NOT NULL,
            entity_id INTEGER,
            action    TEXT NOT NULL,
            before    TEXT,
            after     TEXT
        );
        CREATE INDEX idx_audit_entity ON audit_log(entity, entity_id);

        -- Users known on the access reader, as read from the terminal, with
        -- their access group (current, and the one to restore when the user
        -- is enabled again).
        CREATE TABLE device_users (
            device_user_id TEXT PRIMARY KEY,
            card           TEXT NOT NULL DEFAULT '',
            name           TEXT NOT NULL DEFAULT '',
            enabled        INTEGER,
            source         TEXT NOT NULL,      -- dropped in version 7
            updated_at     TEXT NOT NULL,
            group_code     INTEGER,
            restore_group  INTEGER
        );
        CREATE INDEX idx_device_users_card ON device_users(card);

        -- Log of the commands sent to the reader.
        CREATE TABLE gate_events (
            id             INTEGER PRIMARY KEY AUTOINCREMENT,
            at             TEXT NOT NULL,
            member_id      INTEGER,
            device_user_id TEXT NOT NULL DEFAULT '',
            command        TEXT NOT NULL,      -- enable | disable | snapshot | list | check
            result         TEXT NOT NULL,      -- ok | error | offline | dry_run
            detail         TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX idx_gate_events_member ON gate_events(member_id);

        -- Intakes sent from a phone, waiting to become members.
        CREATE TABLE intakes (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            created_at TEXT NOT NULL,
            status     TEXT NOT NULL DEFAULT 'pending',   -- pending | done | discarded
            has_photo  INTEGER NOT NULL DEFAULT 0,
            has_form   INTEGER NOT NULL DEFAULT 0,
            member_id  INTEGER,
            closed_at  TEXT
        );
        "#,
    )?;

    let now = chrono::Local::now();
    tx.execute(
        "INSERT INTO meta(key, value) VALUES ('created_at', ?1)",
        [now.format("%Y-%m-%d %H:%M:%S").to_string()],
    )?;

    // Starter catalog values; all of them are editable in the settings window.
    for (name, cents) in [("Sala Fitness", 3500i64), ("Cuota menor", 2500)] {
        tx.execute(
            "INSERT INTO tariffs(name, price_cents) VALUES (?1, ?2)",
            rusqlite::params![name, cents],
        )?;
    }
    for value in ["Recomendación", "Cercanía", "Internet", "Publicidad"] {
        tx.execute(
            "INSERT INTO lookups(kind, value) VALUES ('motivo_alta', ?1)",
            [value],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_database_gets_the_latest_schema_once() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, LATEST_VERSION);
        // Running it again changes nothing.
        migrate(&mut conn).unwrap();
        let tariffs: i64 = conn.query_row("SELECT count(*) FROM tariffs", [], |row| row.get(0)).unwrap();
        assert_eq!(tariffs, 2);
    }

    #[test]
    fn members_hold_only_the_fields_the_gym_uses() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('members')").unwrap();
        let columns: Vec<String> = stmt.query_map([], |row| row.get(0)).unwrap().flatten().collect();
        for gone in [
            "n_tarjeta", "id_doc", "forma_pago", "domiciliado", "titular_id", "texto_recibo", "iban", "ent_recep",
            "cuota_pendiente",
        ] {
            assert!(!columns.iter().any(|c| c == gone), "{gone} is back");
        }
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('payments')").unwrap();
        let columns: Vec<String> = stmt.query_map([], |row| row.get(0)).unwrap().flatten().collect();
        assert_eq!(columns, ["id", "member_id", "year", "month", "amount_cents", "created_at", "updated_at"]);
    }

    #[test]
    fn a_version_6_database_becomes_cards_only() {
        let mut conn = Connection::open_in_memory().unwrap();
        let tx = conn.transaction().unwrap();
        baseline(&tx).unwrap();
        tx.pragma_update(None, "user_version", BASELINE_VERSION).unwrap();
        tx.commit().unwrap();
        conn.execute_batch(
            "INSERT INTO device_users(device_user_id, card, name, source, updated_at)
             VALUES ('51', '777', 'ANA', 'device', 'x');
             INSERT INTO members(nombre, apellidos, rfid_card, device_user_id, gate_state, created_at, updated_at)
             VALUES ('Ana', 'Roma', '777', '51', 'allowed', 'x', 'x'), ('Luis', 'Perez', '', '52', 'blocked', 'x', 'x');",
        )
        .unwrap();
        migrate(&mut conn).unwrap();

        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('device_users')").unwrap();
        let columns: Vec<String> = stmt.query_map([], |row| row.get(0)).unwrap().flatten().collect();
        assert!(!columns.iter().any(|c| c == "source"));
        let card: String = conn.query_row("SELECT card FROM device_users WHERE device_user_id = '51'", [], |r| r.get(0)).unwrap();
        assert_eq!(card, "777");
        // The member with a card keeps the link; the one without loses it.
        let mut stmt = conn.prepare("SELECT device_user_id, gate_state FROM members ORDER BY id").unwrap();
        let links: Vec<(String, Option<String>)> =
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().flatten().collect();
        assert_eq!(links, [("51".to_string(), Some("allowed".to_string())), (String::new(), None)]);
    }

    #[test]
    fn databases_of_other_versions_are_refused() {
        for version in [3, LATEST_VERSION + 1] {
            let mut conn = Connection::open_in_memory().unwrap();
            conn.pragma_update(None, "user_version", version).unwrap();
            assert!(migrate(&mut conn).is_err(), "version {version} was accepted");
        }
    }
}
