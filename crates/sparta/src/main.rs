//! Sparta Gym: members, payments and door access in one local program.
//!
//! One executable; the interface is served to the default browser from
//! `127.0.0.1`. All data lives in folders next to the exe.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod access;
mod app;
mod backup;
mod billing;
mod db;
mod export;
mod fsbrowse;
mod dbkey;
mod gate;
mod i18n;
mod import;
mod intake;
mod logger;
mod logo;
mod mcp;
mod media;
mod paths;
mod pdf;
mod seed;
mod settings;
mod stats;
mod web;
mod winutil;

use std::sync::Arc;

use sha2::{Digest, Sha256};
use sparta_core::{activation, machine};

use crate::app::App;
use crate::db::{Db, OpenError};
use crate::i18n::Dict;
use crate::paths::Paths;
use crate::settings::Settings;
use crate::winutil::Instance;

/// Command line switches.
#[derive(Debug, Default)]
struct Args {
    /// Use the demo database instead of the real one.
    demo: bool,
    /// Create the demo database with fictional members and exit.
    seed_demo: bool,
    /// How many members `--seed-demo` creates.
    seed_members: usize,
    /// Do not open the browser (used by automated checks).
    no_browser: bool,
    /// Connect to the reader, write logs\\gate-report.txt and exit.
    gate_test: bool,
    /// Run the built-in terminal simulator on this port (development aid).
    gate_sim: Option<u16>,
    /// Serve the Model Context Protocol on stdin/stdout.
    mcp: bool,
    unknown: Vec<String>,
}

fn parse_args() -> Args {
    let mut args = Args::default();
    args.seed_members = seed::DEFAULT_MEMBERS;
    let mut raw = std::env::args().skip(1).peekable();
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "--gate-test" => args.gate_test = true,
            "--mcp" => args.mcp = true,
            "--gate-sim" => args.gate_sim = Some(raw.next().and_then(|p| p.parse().ok()).unwrap_or(5010)),
            "--demo" => args.demo = true,
            "--seed-demo" => {
                args.seed_demo = true;
                // An optional number of members follows: --seed-demo 2000
                if let Some(count) = raw.peek().and_then(|next| next.parse::<usize>().ok()) {
                    args.seed_members = count;
                    raw.next();
                }
            }
            "--no-browser" => args.no_browser = true,
            _ => args.unknown.push(arg),
        }
    }
    args
}

fn main() {
    let args = parse_args();
    let demo = args.demo || args.seed_demo;
    let paths = match Paths::from_exe(demo) {
        Ok(paths) => paths,
        Err(err) => fail("startup.error_folder", &format!("cannot locate the exe folder: {err}"), None),
    };
    if let Err(err) = paths.ensure_dirs() {
        // Without the log folder there is nowhere to write; show the reason.
        let text = Dict::load(&paths.base).t("startup.error_dirs");
        winutil::error_box(&format!("{text}\n{err}"));
        std::process::exit(1);
    }
    logger::init(&paths.logs, if args.mcp { "mcp" } else { "sparta" });
    log::info!(
        "starting Sparta Gym {} in {}",
        env!("CARGO_PKG_VERSION"),
        paths.base.display()
    );
    for unknown in &args.unknown {
        log::warn!("unknown argument ignored: {unknown}");
    }
    let dict = Dict::load(&paths.base);

    let settings = match Settings::load_or_create(&paths.settings) {
        Ok(settings) => settings,
        Err(err) => fail("startup.error_settings", &err.to_string(), Some(&dict)),
    };

    if args.mcp {
        // A thin bridge to the running program: no database, no activation
        // check of its own (the running program has passed it).
        log::info!("MCP server started for port {}", settings.port);
        mcp::run(settings.port);
        return;
    }

    // Activation: the code must belong to this computer.
    let verdict = activation::verify(&settings.activation_code, &machine::read_machine_parts());
    if !verdict.is_valid() {
        fail("startup.error_activation", &format!("activation rejected: {verdict:?}"), Some(&dict));
    }

    if args.gate_test {
        // Works without the database: only settings.json is needed.
        match gate::sync::write_gate_report(&settings.gate, &paths.logs) {
            Ok(path) => log::info!("gate report written to {}", path.display()),
            Err(err) => log::error!("cannot write the gate report: {err}"),
        }
        return;
    }

    if let Some(port) = args.gate_sim {
        // Stand-in terminal with the cards of the demo database.
        let users = gate::sim::demo_users(gate::protocol::Layout::Ext30, 60);
        match gate::sim::Simulator::start(port, gate::protocol::Layout::Ext30, users) {
            Ok(simulator) => {
                log::info!("terminal simulator listening on {}", simulator.address);
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(3600));
                }
            }
            Err(err) => fail("startup.error_server", &format!("simulator: {err}"), Some(&dict)),
        }
    }

    if args.seed_demo {
        match seed::seed_demo(&paths, &settings, app::today(), args.seed_members) {
            Ok(count) => {
                log::info!("demo database created with {count} members: {}", paths.db.display());
                return;
            }
            Err(err) => fail("startup.error_database", &format!("seeding failed: {err:#}"), Some(&dict)),
        }
    }

    // The logo is a file the gym may replace; create the default one once.
    match logo::ensure_default(&paths.base, &settings.logo_path) {
        Ok(true) => log::info!("default logo written to {}", logo::resolve(&paths.base, &settings.logo_path).display()),
        Ok(false) => {}
        Err(err) => log::warn!("cannot write the default logo: {err}"),
    }

    // Single instance: a second start only brings the interface up.
    let url = format!("http://localhost:{}", settings.port);
    let _instance = match winutil::claim_single_instance(&instance_name(&paths)) {
        Instance::First(guard) => guard,
        Instance::AlreadyRunning => {
            log::info!("already running; opening the browser and leaving");
            if !args.no_browser {
                winutil::open_browser(&url);
            }
            return;
        }
    };

    if let Ok(exe) = std::env::current_exe() {
        winutil::apply_autostart(settings.autostart, &exe);
    }

    let db = match Db::open(&paths.db, &dbkey::db_key()) {
        Ok(db) => db,
        Err(OpenError::CannotDecrypt(detail)) => {
            fail("startup.error_database", &format!("database rejected: {detail}"), Some(&dict))
        }
        Err(OpenError::Other(detail)) => {
            fail("startup.error_database", &format!("database failure: {detail}"), Some(&dict))
        }
    };

    // The interface language chosen in the settings screen.
    dict.apply_saved(&db.lock());

    let state = Arc::new(App {
        paths,
        settings,
        db,
        dict,
        demo: args.demo,
        access_notify: tokio::sync::Notify::new(),
        backup: backup::BackupState::default(),
        import_session: std::sync::Mutex::new(None),
        gate: gate::sync::GateShared::default(),
        intake: intake::IntakeState::default(),
    });

    // Catch up on everything that changed while the computer was off.
    access::recompute_all(&state, "startup");

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => fail("startup.error_server", &format!("runtime: {err}"), Some(&state.dict)),
    };

    runtime.block_on(async move {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], state.settings.port));
        let listener = match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => listener,
            Err(err) => {
                let text = state
                    .dict
                    .tf("startup.error_port", &[("port", &state.settings.port.to_string())]);
                log::error!("cannot listen on {address}: {err}");
                winutil::error_box(&text);
                std::process::exit(1);
            }
        };
        log::info!("listening on http://{address}");

        tokio::spawn(access::ticker(state.clone()));
        tokio::spawn(backup::scheduler(state.clone()));
        tokio::spawn(gate::sync::worker(state.clone()));

        // Phone intake: a second listener that serves only the upload page.
        if state.settings.intake.lan_upload_enabled && !state.demo {
            let bind_ip: std::net::IpAddr = state
                .settings
                .intake
                .lan_bind
                .trim()
                .parse()
                .unwrap_or(std::net::IpAddr::from([0, 0, 0, 0]));
            let lan = std::net::SocketAddr::new(bind_ip, state.settings.intake.lan_port);
            match tokio::net::TcpListener::bind(lan).await {
                Ok(lan_listener) => {
                    log::info!("phone intake page listening on port {}", state.settings.intake.lan_port);
                    let lan_router = web::lan_router(state.clone());
                    tokio::spawn(async move {
                        if let Err(err) = axum::serve(lan_listener, lan_router).await {
                            log::error!("phone intake server stopped: {err}");
                        }
                    });
                }
                Err(err) => log::error!("cannot listen on port {} for phone intake: {err}", state.settings.intake.lan_port),
            }
        }

        if state.settings.open_browser_on_start && !args.no_browser {
            winutil::open_browser(&url);
        }

        let router = web::router(state.clone());
        if let Err(err) = axum::serve(listener, router).await {
            log::error!("server stopped: {err}");
        }
    });
}

/// Name of the single-instance mutex: one per installation folder.
fn instance_name(paths: &Paths) -> String {
    let mut hasher = Sha256::new();
    hasher.update(paths.base.to_string_lossy().to_lowercase().as_bytes());
    let digest = hasher.finalize();
    format!(
        "SpartaGym-{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

/// Log the technical reason, show the user-facing text and exit.
fn fail(text_key: &str, detail: &str, dict: Option<&Dict>) -> ! {
    log::error!("{detail}");
    let text = match dict {
        Some(dict) => dict.t(text_key),
        // The exe folder is unknown: only the built-in texts are available.
        None => Dict::load(std::path::Path::new("")).t(text_key),
    };
    winutil::error_box(&text);
    std::process::exit(1);
}
