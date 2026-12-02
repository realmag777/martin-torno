//! The database key embedded at compile time (see `build.rs`).
//!
//! The key is never written to logs, settings or any file next to the exe.

use sha2::{Digest, Sha256};

include!(concat!(env!("OUT_DIR"), "/db_key.rs"));

/// Must stay identical to `mask_byte` in `build.rs`.
fn mask_byte(i: usize) -> u8 {
    (0xA7u32.wrapping_add((i as u32).wrapping_mul(31)) & 0xFF) as u8
}

/// The SQLCipher passphrase.
pub fn db_key() -> String {
    // `black_box` hides the constants from the optimizer. Without it an
    // optimized build undoes the mask at compile time and stores the plain
    // key in the executable.
    let masked: &[u8] = std::hint::black_box(KEY_MASKED);
    let bytes: Vec<u8> = masked
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ mask_byte(std::hint::black_box(i)))
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// 32-byte key derived from the database key for a given purpose
/// (for example the encrypted JSON export inside backups).
pub fn derived_key(purpose: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"sparta-derived-key:v1:");
    h.update(purpose.as_bytes());
    h.update(b":");
    h.update(db_key().as_bytes());
    h.finalize().into()
}
