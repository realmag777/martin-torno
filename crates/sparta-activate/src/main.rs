//! Installer-side tool: prints the activation code of this computer.
//! The code goes into `settings.json`, field `activation_code`.

use sparta_core::{activation, machine};

fn main() {
    let parts = machine::read_machine_parts();
    let code = activation::make_code(&parts);

    let verbose = std::env::args().any(|a| a == "--verbose" || a == "-v");
    if verbose {
        let state = |s: &str| if s.is_empty() { "NOT FOUND" } else { "ok" };
        eprintln!("MachineGuid:       {}", state(&parts.machine_guid));
        eprintln!("Baseboard serial:  {}", state(&parts.board_serial));
        eprintln!("System disk serial: {}", state(&parts.disk_serial));
    }
    println!("{code}");

    // When started by double click the console closes at once; keep it open.
    if std::env::args().len() == 1 {
        eprintln!();
        eprintln!("Copy the code into settings.json -> \"activation_code\".");
        eprintln!("Press Enter to close.");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
}
