//! Build script:
//! 1. embeds the database key taken from the `SPARTA_DB_KEY` environment
//!    variable (masked, so it is not a plain string inside the exe);
//! 2. embeds the program icon into the Windows executable.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=SPARTA_DB_KEY");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/sparta.ico");

    let profile = env::var("PROFILE").unwrap_or_default();
    let key = match env::var("SPARTA_DB_KEY") {
        Ok(value) if !value.trim().is_empty() => value.trim().to_string(),
        _ => {
            if profile == "release" {
                eprintln!();
                eprintln!("error: SPARTA_DB_KEY is not set.");
                eprintln!("A release build must embed the database key of the client.");
                eprintln!("Set the environment variable SPARTA_DB_KEY and build again.");
                eprintln!("(Debug builds fall back to the development key.)");
                eprintln!();
                std::process::exit(1);
            }
            // Development key for debug builds only.
            "1".to_string()
        }
    };

    // Mask the key bytes; `dbkey.rs` reverses this at run time.
    let masked: Vec<String> = key
        .as_bytes()
        .iter()
        .enumerate()
        .map(|(i, b)| format!("{}", b ^ mask_byte(i)))
        .collect();
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(
        out_dir.join("db_key.rs"),
        format!("const KEY_MASKED: &[u8] = &[{}];\n", masked.join(", ")),
    )
    .expect("write db_key.rs");

    // The vendored OpenSSL objects refer to a debug database that is not
    // shipped with the static library; MSVC reports it once per object.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/IGNORE:4099");
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/sparta.ico");
        res.set("ProductName", "Sparta Gym");
        res.set("FileDescription", "Sparta Gym");
        if let Err(err) = res.compile() {
            eprintln!("error: cannot embed the icon: {err}");
            std::process::exit(1);
        }
    }
}

/// Must stay identical to `mask_byte` in `src/dbkey.rs`.
fn mask_byte(i: usize) -> u8 {
    (0xA7u32.wrapping_add((i as u32).wrapping_mul(31)) & 0xFF) as u8
}
