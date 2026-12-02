//! Driver and synchronizer tests against the built-in terminal simulator,
//! over real TCP sockets on 127.0.0.1.

use super::*;
use crate::dbkey;
use crate::gate::anviz::AnvizTcp;
use crate::gate::protocol::{Layout, UserRecord, GROUP_CLOSED};
use crate::gate::sim::Simulator;

struct Bench {
    root: PathBuf,
    db: Db,
    gate: settings::Gate,
    shared: GateShared,
}

impl Bench {
    fn new(name: &str, port: u16) -> Bench {
        let root = std::env::temp_dir().join(format!("sparta-gate-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("logs")).unwrap();
        let db = Db::open(&root.join("gym.db"), &dbkey::db_key()).unwrap();
        let gate = settings::Gate {
            enabled: true,
            dry_run: false,
            ip: "127.0.0.1".to_string(),
            port,
            timeout_ms: 600,
            ..settings::Gate::default()
        };
        Bench { root, db, gate, shared: GateShared::default() }
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx { db: &self.db, gate: &self.gate, logs_dir: self.logs(), shared: &self.shared }
    }

    fn logs(&self) -> &'static Path {
        // The path lives as long as the test; leaking it keeps `ctx` simple.
        Box::leak(self.root.join("logs").into_boxed_path())
    }

    /// A member bound by card, with the wanted access state given.
    fn member(&self, apellidos: &str, card: &str, device_user_id: &str, allowed: bool) -> i64 {
        let conn = self.db.lock();
        conn.execute(
            "INSERT INTO members(nombre, apellidos, rfid_card, device_user_id, access_allowed, created_at, updated_at)
             VALUES ('Ana', ?1, ?2, ?3, ?4, '2026-11-18 10:00:00', '2026-11-18 10:00:00')",
            params![apellidos, card, device_user_id, allowed],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn set_allowed(&self, member_id: i64, allowed: bool) {
        self.db
            .lock()
            .execute("UPDATE members SET access_allowed = ?1 WHERE id = ?2", params![allowed, member_id])
            .unwrap();
    }

    fn gate_state(&self, member_id: i64) -> Option<String> {
        self.db
            .lock()
            .query_row("SELECT gate_state FROM members WHERE id = ?1", [member_id], |r| r.get(0))
            .unwrap()
    }

    fn events(&self) -> Vec<(String, String)> {
        let conn = self.db.lock();
        let mut stmt = conn.prepare("SELECT command, result FROM gate_events ORDER BY id").unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    fn snapshots(&self) -> usize {
        fs::read_dir(self.root.join("logs"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("gate-snapshot-"))
            .count()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn user(layout: Layout, id: u64, card: u64, name: &str, group: u8) -> UserRecord {
    UserRecord::new_user(layout, id, Some(card), name).with_group(group)
}

/// Six users with cards 9001..9006; user 3 sits in time-zone group 3.
fn six_users(layout: Layout) -> Vec<UserRecord> {
    (1..=6u64)
        .map(|i| user(layout, i, 9000 + i, &format!("USER {i}"), if i == 3 { 3 } else { 1 }))
        .collect()
}

fn group_of(sim: &Simulator, id: u64) -> u8 {
    sim.state().users.iter().find(|u| u.user_id() == id).unwrap().group()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

// ------------------------------------------------------------------ driver

#[test]
fn driver_reads_device_information_and_users() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let gate = settings::Gate { ip: "127.0.0.1".into(), port: sim.address.port(), timeout_ms: 600, ..settings::Gate::default() };
    let mut driver = AnvizTcp::new(&gate, HashMap::new());
    let info = driver.test_connection().unwrap();
    assert_eq!(info.model, "SIMULADO");
    assert_eq!(info.firmware, "SIM01.00");
    assert_eq!(info.serial, "SIM0000000000001");
    assert_eq!((info.users, info.cards), (Some(6), Some(6)));

    let users = driver.list_users().unwrap();
    assert_eq!(users.len(), 6);
    assert_eq!(users[2], GateUser { user_id: "3".into(), card: "9003".into(), name: "USER 3".into(), enabled: true, group: Some(3) });
}

#[test]
fn driver_downloads_many_users_in_packages() {
    // 30 users need three packages of 12; every user must arrive once.
    let many: Vec<UserRecord> = (1..=30u64).map(|i| user(Layout::Ext30, i, 5000 + i, "X", 1)).collect();
    let sim = Simulator::start(0, Layout::Ext30, many).unwrap();
    let gate = settings::Gate { ip: "127.0.0.1".into(), port: sim.address.port(), timeout_ms: 600, ..settings::Gate::default() };
    let mut driver = AnvizTcp::new(&gate, HashMap::new());
    driver.connect().unwrap();
    let users = driver.list_users().unwrap();
    let ids: Vec<u64> = users.iter().map(|u| u.user_id.parse().unwrap()).collect();
    assert_eq!(ids, (1..=30).collect::<Vec<u64>>());
    let downloads = sim.state().log.iter().filter(|c| **c == 0x72).count();
    assert_eq!(downloads, 3);
}

#[test]
fn driver_detects_the_record_layout_of_the_terminal() {
    for layout in [Layout::Ext30, Layout::Ext40, Layout::P761, Layout::Basic27] {
        let sim = Simulator::start(0, layout, six_users(layout)).unwrap();
        let gate = settings::Gate { ip: "127.0.0.1".into(), port: sim.address.port(), timeout_ms: 600, ..settings::Gate::default() };
        let mut driver = AnvizTcp::new(&gate, HashMap::new());
        driver.connect().unwrap();
        let users = driver.list_users().unwrap();
        assert_eq!(users.len(), 6, "{layout:?}");
        assert_eq!(users[0].card, "9001", "{layout:?}");
        // Disable and enable work with the commands of that layout.
        driver.set_user_enabled("3", false).unwrap();
        assert_eq!(group_of(&sim, 3), GROUP_CLOSED, "{layout:?}");
        driver.set_user_enabled("3", true).unwrap();
        assert_eq!(group_of(&sim, 3), 3, "{layout:?}");
    }
}

#[test]
fn disabling_keeps_card_name_and_fingerprints_on_the_terminal() {
    let mut users = six_users(Layout::Ext30);
    // User 2 has two fingerprints enrolled (bytes 26-27 of the record).
    users[1].raw[26] = 0x03;
    let before = users[1].clone();
    let sim = Simulator::start(0, Layout::Ext30, users).unwrap();
    let gate = settings::Gate { ip: "127.0.0.1".into(), port: sim.address.port(), timeout_ms: 600, ..settings::Gate::default() };
    let mut driver = AnvizTcp::new(&gate, HashMap::new());
    driver.connect().unwrap();
    driver.set_user_enabled("2", false).unwrap();

    let after = sim.state().users[1].clone();
    assert!(!after.enabled());
    assert_eq!(after.card(), before.card());
    assert_eq!(after.name(), before.name());
    let differing: Vec<usize> = (0..30).filter(|i| before.raw[*i] != after.raw[*i]).collect();
    assert_eq!(differing, vec![23], "only the group byte may change");
    assert_eq!(sim.state().users.len(), 6);

    // Doing it again sends nothing.
    let uploads = sim.state().uploads;
    driver.set_user_enabled("2", false).unwrap();
    assert_eq!(sim.state().uploads, uploads);
    assert_eq!(driver.set_user_enabled("999", false), Err(GateError::NoSuchUser("999".into())));
}

#[test]
fn driver_adds_a_user_with_the_next_free_id() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let gate = settings::Gate { ip: "127.0.0.1".into(), port: sim.address.port(), timeout_ms: 600, ..settings::Gate::default() };
    let mut driver = AnvizTcp::new(&gate, HashMap::new());
    assert_eq!(driver.add_user("777001", "NUEVA SOCIA").unwrap(), "7");
    let added = sim.state().users.last().unwrap().clone();
    assert_eq!((added.user_id(), added.card(), added.name().as_str(), added.enabled()), (7, Some(777_001), "NUEVA SOCI", true));
    // A card that is already on the terminal is refused.
    assert!(matches!(driver.add_user("9001", "DUPLICADA"), Err(GateError::Device(_))));
    assert!(matches!(driver.add_user("abc", "X"), Err(GateError::Config(_))));
}

#[test]
fn communication_password_is_checked() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    sim.state().password = Some("12345".to_string());
    let base = settings::Gate { ip: "127.0.0.1".into(), port: sim.address.port(), timeout_ms: 600, ..settings::Gate::default() };

    let mut wrong = AnvizTcp::new(&settings::Gate { comm_password: "000".into(), ..base.clone() }, HashMap::new());
    assert!(matches!(wrong.connect(), Err(GateError::Device(_))));
    let mut right = AnvizTcp::new(&settings::Gate { comm_password: "12345".into(), ..base.clone() }, HashMap::new());
    right.connect().unwrap();
    assert_eq!(right.list_users().unwrap().len(), 6);
}

#[test]
fn unreachable_terminal_is_reported_as_offline() {
    let gate = settings::Gate { ip: "127.0.0.1".into(), port: free_port(), timeout_ms: 300, ..settings::Gate::default() };
    let mut driver = AnvizTcp::new(&gate, HashMap::new());
    assert!(matches!(driver.test_connection(), Err(GateError::Offline(_))));
    assert!(matches!(make_driver(&settings::Gate { driver: "otro".into(), ..gate }, HashMap::new()), Err(GateError::Config(_))));
}

// ------------------------------------------------------------ synchronizer

#[test]
fn disabled_gate_does_nothing() {
    let mut bench = Bench::new("disabled", free_port());
    bench.gate.enabled = false;
    bench.member("Roma", "9001", "", false);
    let report = sync_once(&bench.ctx(), false);
    assert_eq!(report.state, "disabled");
    assert!(bench.events().is_empty());
}

#[test]
fn dry_run_records_intentions_and_sends_nothing() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let mut bench = Bench::new("dry", sim.address.port());
    bench.gate.dry_run = true;
    let blocked = bench.member("Roma", "9001", "1", false);
    let allowed = bench.member("Perez", "9002", "2", true);

    let report = sync_once(&bench.ctx(), false);
    assert_eq!((report.state.as_str(), report.applied), ("dry_run", 2));
    // Members are processed in alphabetical order: Perez, then Roma.
    assert_eq!(bench.events(), vec![("enable".into(), "dry_run".into()), ("disable".into(), "dry_run".into())]);
    assert_eq!(bench.gate_state(blocked).as_deref(), Some("dry_blocked"));
    assert_eq!(bench.gate_state(allowed).as_deref(), Some("dry_allowed"));
    // The terminal was never contacted.
    assert!(sim.state().log.is_empty());
    assert_eq!(group_of(&sim, 1), 1);
    assert_eq!(bench.snapshots(), 0);

    // The same intentions are not logged again.
    assert_eq!(sync_once(&bench.ctx(), false).applied, 0);
    assert_eq!(bench.events().len(), 2);
    // A new decision is.
    bench.set_allowed(allowed, false);
    assert_eq!(sync_once(&bench.ctx(), false).applied, 1);
    assert_eq!(bench.snapshot_status().state, "dry_run");
}

impl Bench {
    fn snapshot_status(&self) -> Status {
        self.shared.snapshot()
    }
}

#[test]
fn real_sync_applies_single_changes_and_restores_the_group() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let bench = Bench::new("real", sim.address.port());
    let roma = bench.member("Roma", "9003", "", false); // user 3, group 3
    let perez = bench.member("Perez", "9002", "", true); // already enabled

    let report = sync_once(&bench.ctx(), false);
    assert_eq!((report.state.as_str(), report.applied, report.failed, report.pending), ("connected", 1, 0, 0));
    assert_eq!(group_of(&sim, 3), GROUP_CLOSED);
    assert_eq!(group_of(&sim, 2), 1);
    assert_eq!(bench.gate_state(roma).as_deref(), Some("blocked"));
    assert_eq!(bench.gate_state(perez).as_deref(), Some("allowed"));
    // One command only: the member who was already right needed none.
    assert_eq!(sim.state().uploads, 1);
    assert_eq!(bench.events(), vec![("snapshot".into(), "ok".into()), ("disable".into(), "ok".into())]);

    // The reader's user list is saved before the first change, once.
    assert_eq!(bench.snapshots(), 1);
    let stored: i64 = bench.db.lock().query_row("SELECT count(*) FROM device_users", [], |r| r.get(0)).unwrap();
    assert_eq!(stored, 6);

    // Nothing to do on the next pass.
    assert_eq!(sync_once(&bench.ctx(), false).applied, 0);
    assert_eq!(sim.state().uploads, 1);

    // After paying, the member goes back to the group it had before, even
    // though a new driver instance does the work.
    bench.set_allowed(roma, true);
    let report = sync_once(&bench.ctx(), false);
    assert_eq!(report.applied, 1);
    assert_eq!(group_of(&sim, 3), 3);
    assert_eq!(bench.gate_state(roma).as_deref(), Some("allowed"));
    assert_eq!(bench.snapshots(), 1);
    assert_eq!(bench.snapshot_status().state, "connected");
}

#[test]
fn many_changes_wait_for_confirmation() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let bench = Bench::new("bulk", sim.address.port());
    for i in 1..=5 {
        bench.member(&format!("Socio {i}"), &format!("900{i}"), "", false);
    }
    let report = sync_once(&bench.ctx(), false);
    assert!(report.awaiting_confirmation);
    assert_eq!((report.applied, report.pending), (0, 5));
    assert_eq!(sim.state().uploads, 0);
    let status = bench.snapshot_status();
    assert!(status.awaiting_confirmation);
    assert_eq!(status.pending.len(), 5);
    assert!(status.pending.iter().all(|p| !p.enable));

    // "Aplicar" in the interface.
    let report = sync_once(&bench.ctx(), true);
    assert_eq!((report.applied, report.pending, report.awaiting_confirmation), (5, 0, false));
    assert_eq!(sim.state().uploads, 5);
    assert!((1..=5).all(|id| group_of(&sim, id) == GROUP_CLOSED));
    assert!(!bench.snapshot_status().awaiting_confirmation);
}

#[test]
fn offline_changes_stay_queued_and_are_applied_later() {
    let port = free_port();
    let bench = Bench::new("offline", port);
    let roma = bench.member("Roma", "9001", "1", false);

    let report = sync_once(&bench.ctx(), false);
    assert_eq!((report.state.as_str(), report.applied, report.pending), ("offline", 0, 1));
    assert_eq!(bench.gate_state(roma), None);
    let status = bench.snapshot_status();
    assert_eq!(status.state, "offline");
    assert_eq!(status.pending.len(), 1);
    assert!(status.last_error.is_some());

    // The terminal comes back: the queued change is applied.
    let sim = Simulator::start(port, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let report = sync_once(&bench.ctx(), false);
    assert_eq!((report.state.as_str(), report.applied, report.pending), ("connected", 1, 0));
    assert_eq!(group_of(&sim, 1), GROUP_CLOSED);
    assert_eq!(bench.gate_state(roma).as_deref(), Some("blocked"));
    assert!(bench.snapshot_status().last_error.is_none());
}

#[test]
fn refused_and_unknown_users_are_marked_as_errors() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let bench = Bench::new("errors", sim.address.port());
    let ghost = bench.member("Fantasma", "9999", "404", false);
    let roma = bench.member("Roma", "9001", "", false);
    sim.state().refuse_uploads = true;

    let report = sync_once(&bench.ctx(), false);
    assert_eq!((report.state.as_str(), report.applied, report.failed), ("connected", 0, 1));
    assert_eq!(bench.gate_state(ghost).as_deref(), Some("error"));
    assert_eq!(bench.gate_state(roma).as_deref(), Some("error"));
    assert!(bench.events().contains(&("disable".into(), "error".into())));
    assert!(bench.events().contains(&("check".into(), "error".into())));

    // Once the terminal accepts uploads again, the retry succeeds.
    sim.state().refuse_uploads = false;
    let report = sync_once(&bench.ctx(), false);
    assert_eq!((report.applied, report.failed), (1, 0));
    assert_eq!(bench.gate_state(roma).as_deref(), Some("blocked"));
}

#[test]
fn switching_from_dry_run_to_real_applies_what_was_only_simulated() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let mut bench = Bench::new("switch", sim.address.port());
    bench.gate.dry_run = true;
    let roma = bench.member("Roma", "9001", "", false);
    sync_once(&bench.ctx(), false);
    assert_eq!(group_of(&sim, 1), 1);

    bench.gate.dry_run = false;
    let report = sync_once(&bench.ctx(), false);
    assert_eq!(report.applied, 1);
    assert_eq!(group_of(&sim, 1), GROUP_CLOSED);
    assert_eq!(bench.gate_state(roma).as_deref(), Some("blocked"));
}

#[test]
fn refresh_users_only_reads() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let mut bench = Bench::new("refresh", sim.address.port());
    bench.gate.dry_run = true;
    assert_eq!(refresh_users(&bench.ctx()).unwrap(), 6);
    assert_eq!(sim.state().uploads, 0);
    let (name, enabled, group): (String, bool, i64) = bench
        .db
        .lock()
        .query_row("SELECT name, enabled, group_code FROM device_users WHERE card = '9003'", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!((name.as_str(), enabled, group), ("USER 3", true, 3));
    let info = test(&bench.ctx()).unwrap();
    assert_eq!(info.model, "SIMULADO");
}

#[test]
fn gate_report_lists_device_and_users() {
    let sim = Simulator::start(0, Layout::Ext30, six_users(Layout::Ext30)).unwrap();
    let closed = sim.state().users[4].with_group(GROUP_CLOSED);
    sim.state().users[4] = closed;
    let bench = Bench::new("report", sim.address.port());
    let path = write_gate_report(&bench.gate, &bench.root.join("logs")).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(path.ends_with("gate-report.txt"));
    assert!(text.contains("RESULT: CONNECTED"));
    assert!(text.contains("SIMULADO"));
    assert!(text.contains("Users read from the terminal: 6"));
    let line = text.lines().find(|l| l.contains("USER 5")).unwrap();
    assert!(line.contains("9005") && line.contains("disabled"));
    assert!(text.lines().find(|l| l.contains("USER 1")).unwrap().contains("enabled"));
    // The report does not change anything on the terminal.
    assert_eq!(sim.state().uploads, 0);

    let dead = settings::Gate { port: free_port(), timeout_ms: 300, ..bench.gate.clone() };
    let text = fs::read_to_string(write_gate_report(&dead, &bench.root.join("logs")).unwrap()).unwrap();
    assert!(text.contains("RESULT: FAILED"));
}
