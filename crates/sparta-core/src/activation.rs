//! Activation code: `XXXX-XXXX-XXXX-XXXX`.
//!
//! Blocks 1..3 are short hashes of the three machine parts (MachineGuid,
//! baseboard serial, system disk serial). Block 4 is a checksum over the first
//! three, so a mistyped code is told apart from a code for another computer.
//! A code is accepted when at least two of the three machine blocks match:
//! replacing a single component (typically the disk) keeps the program working.

use sha2::{Digest, Sha256};

use crate::machine::MachineParts;

/// Product constant mixed into every hash.
const PRODUCT_SALT: &str = "SpartaGym:activation:v1:7c1f0a52";

/// How many machine blocks must match for the code to be accepted.
pub const REQUIRED_MATCHES: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The code belongs to this computer; `matched` blocks out of 3 agree.
    Valid { matched: usize },
    /// Empty or not shaped like `XXXX-XXXX-XXXX-XXXX`.
    Malformed,
    /// Well formed, but the checksum block is wrong (typo).
    BadChecksum,
    /// A correct code of some other computer.
    WrongMachine { matched: usize },
}

impl Verdict {
    pub fn is_valid(&self) -> bool {
        matches!(self, Verdict::Valid { .. })
    }
}

fn short_hash(input: &str) -> String {
    let mut h = Sha256::new();
    h.update(input.as_bytes());
    h.update(PRODUCT_SALT.as_bytes());
    let digest = h.finalize();
    format!("{:02X}{:02X}", digest[0], digest[1])
}

fn normalize_part(part: &str) -> String {
    part.trim().to_ascii_uppercase()
}

/// Hash block of one machine part.
pub fn part_block(part: &str) -> String {
    short_hash(&normalize_part(part))
}

fn checksum_block(blocks: &[String; 3]) -> String {
    short_hash(&format!("check|{}|{}|{}", blocks[0], blocks[1], blocks[2]))
}

/// The three machine blocks for the given parts.
pub fn machine_blocks(parts: &MachineParts) -> [String; 3] {
    [
        part_block(&parts.machine_guid),
        part_block(&parts.board_serial),
        part_block(&parts.disk_serial),
    ]
}

/// Build the activation code of a computer.
pub fn make_code(parts: &MachineParts) -> String {
    let blocks = machine_blocks(parts);
    let check = checksum_block(&blocks);
    format!("{}-{}-{}-{}", blocks[0], blocks[1], blocks[2], check)
}

/// Split a code into its four upper-cased blocks; `None` when malformed.
fn parse_code(code: &str) -> Option<[String; 4]> {
    let cleaned = code.trim().to_ascii_uppercase();
    let pieces: Vec<&str> = cleaned.split('-').collect();
    if pieces.len() != 4 {
        return None;
    }
    for p in &pieces {
        if p.len() != 4 || !p.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
    }
    Some([
        pieces[0].to_string(),
        pieces[1].to_string(),
        pieces[2].to_string(),
        pieces[3].to_string(),
    ])
}

/// Check a stored activation code against the current computer.
pub fn verify(code: &str, parts: &MachineParts) -> Verdict {
    let Some([b1, b2, b3, check]) = parse_code(code) else {
        return Verdict::Malformed;
    };
    let stored = [b1, b2, b3];
    if checksum_block(&stored) != check {
        return Verdict::BadChecksum;
    }
    let current = machine_blocks(parts);
    let matched = stored
        .iter()
        .zip(current.iter())
        .filter(|(a, b)| a == b)
        .count();
    if matched >= REQUIRED_MATCHES {
        Verdict::Valid { matched }
    } else {
        Verdict::WrongMachine { matched }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(guid: &str, board: &str, disk: &str) -> MachineParts {
        MachineParts {
            machine_guid: guid.into(),
            board_serial: board.into(),
            disk_serial: disk.into(),
        }
    }

    #[test]
    fn code_has_expected_shape() {
        let code = make_code(&parts("guid-1", "board-1", "disk-1"));
        assert_eq!(code.len(), 19);
        assert!(parse_code(&code).is_some());
    }

    #[test]
    fn own_code_is_valid_with_three_matches() {
        let p = parts("guid-1", "board-1", "disk-1");
        assert_eq!(verify(&make_code(&p), &p), Verdict::Valid { matched: 3 });
    }

    #[test]
    fn code_is_case_and_space_insensitive() {
        let p = parts("guid-1", "board-1", "disk-1");
        let code = format!("  {}  ", make_code(&p).to_ascii_lowercase());
        assert!(verify(&code, &p).is_valid());
    }

    #[test]
    fn one_replaced_part_is_tolerated() {
        let original = parts("guid-1", "board-1", "disk-1");
        let code = make_code(&original);
        let new_disk = parts("guid-1", "board-1", "disk-2");
        assert_eq!(verify(&code, &new_disk), Verdict::Valid { matched: 2 });
        let new_board = parts("guid-1", "board-9", "disk-1");
        assert_eq!(verify(&code, &new_board), Verdict::Valid { matched: 2 });
    }

    #[test]
    fn two_replaced_parts_are_rejected() {
        let original = parts("guid-1", "board-1", "disk-1");
        let code = make_code(&original);
        let other = parts("guid-1", "board-2", "disk-2");
        assert_eq!(verify(&code, &other), Verdict::WrongMachine { matched: 1 });
    }

    #[test]
    fn empty_and_malformed_codes() {
        let p = parts("guid-1", "board-1", "disk-1");
        assert_eq!(verify("", &p), Verdict::Malformed);
        assert_eq!(verify("ABCD-ABCD-ABCD", &p), Verdict::Malformed);
        assert_eq!(verify("ABCD-ABCD-ABCD-XYZ1", &p), Verdict::Malformed);
    }

    #[test]
    fn typo_is_reported_as_bad_checksum() {
        let p = parts("guid-1", "board-1", "disk-1");
        let code = make_code(&p);
        // Flip the last hex digit of the checksum block.
        let last = code.chars().last().unwrap();
        let replacement = if last == '0' { '1' } else { '0' };
        let broken = format!("{}{}", &code[..18], replacement);
        assert_eq!(verify(&broken, &p), Verdict::BadChecksum);
    }

    #[test]
    fn parts_are_normalized_before_hashing() {
        assert_eq!(part_block("  abc-123 "), part_block("ABC-123"));
    }
}
