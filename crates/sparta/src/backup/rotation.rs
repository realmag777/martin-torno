//! Backup file names and the retention rule. Pure functions, no file system.
//!
//! Names: `sparta-backup-YYYY-MM-DD.zip`, or `sparta-backup-YYYY-MM-DD-HHMM.zip`
//! for further copies on the same day. Only files that match this pattern are
//! ever considered for deletion.

use chrono::{Datelike, NaiveDate};

const PREFIX: &str = "sparta-backup-";
const SUFFIX: &str = ".zip";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BackupStamp {
    pub date: NaiveDate,
    /// Minutes since midnight; `None` for the first copy of the day, which
    /// sorts before any timed copy.
    pub minute: Option<u32>,
}

pub fn file_name(date: NaiveDate, time: Option<(u32, u32)>) -> String {
    match time {
        Some((hour, minute)) => format!(
            "{PREFIX}{}-{:02}{:02}{SUFFIX}",
            date.format("%Y-%m-%d"),
            hour,
            minute
        ),
        None => format!("{PREFIX}{}{SUFFIX}", date.format("%Y-%m-%d")),
    }
}

/// Parse one of our backup file names; anything else gives `None`.
pub fn parse_name(name: &str) -> Option<BackupStamp> {
    let body = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let (date_part, time_part) = match body.len() {
        10 => (body, None),
        15 => {
            let (date, rest) = body.split_at(10);
            (date, Some(rest.strip_prefix('-')?))
        }
        _ => return None,
    };
    if !date_part.is_ascii() {
        return None;
    }
    let date = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()?;
    let minute = match time_part {
        None => None,
        Some(text) => {
            if text.len() != 4 || !text.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let hour: u32 = text[..2].parse().ok()?;
            let minute: u32 = text[2..].parse().ok()?;
            if hour > 23 || minute > 59 {
                return None;
            }
            Some(hour * 60 + minute)
        }
    };
    Some(BackupStamp { date, minute })
}

/// Which files of a folder to delete.
///
/// Kept: the latest copy of each of the newest `keep_daily` days that have a
/// backup, plus the latest copy of each of the newest `keep_monthly` months
/// that have one. Files with other names are never returned.
pub fn victims(names: &[String], keep_daily: u32, keep_monthly: u32) -> Vec<String> {
    let mut ours: Vec<(BackupStamp, &String)> = names
        .iter()
        .filter_map(|name| parse_name(name).map(|stamp| (stamp, name)))
        .collect();
    // Newest first.
    ours.sort_by(|a, b| b.0.cmp(&a.0));

    let mut keep: Vec<&String> = Vec::new();
    let mut days_seen: Vec<NaiveDate> = Vec::new();
    let mut months_seen: Vec<(i32, u32)> = Vec::new();
    for (stamp, name) in &ours {
        let month = (stamp.date.year(), stamp.date.month());
        let mut wanted = false;
        if !days_seen.contains(&stamp.date) {
            // The first file met for a day is that day's latest copy.
            if (days_seen.len() as u32) < keep_daily {
                wanted = true;
            }
            days_seen.push(stamp.date);
        }
        if !months_seen.contains(&month) {
            if (months_seen.len() as u32) < keep_monthly {
                wanted = true;
            }
            months_seen.push(month);
        }
        if wanted {
            keep.push(name);
        }
    }
    ours.iter()
        .map(|(_, name)| *name)
        .filter(|name| !keep.contains(name))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn names_round_trip() {
        assert_eq!(file_name(d(2026, 11, 18), None), "sparta-backup-2026-11-18.zip");
        assert_eq!(file_name(d(2026, 11, 18), Some((3, 5))), "sparta-backup-2026-11-18-0305.zip");
        assert_eq!(
            parse_name("sparta-backup-2026-11-18.zip"),
            Some(BackupStamp { date: d(2026, 11, 18), minute: None })
        );
        assert_eq!(
            parse_name("sparta-backup-2026-11-18-0305.zip"),
            Some(BackupStamp { date: d(2026, 11, 18), minute: Some(185) })
        );
    }

    #[test]
    fn foreign_names_are_not_ours() {
        for name in [
            "sparta-backup-2026-11-18.zip.tmp",
            "sparta-backup-2026-11-18.tmp",
            "sparta-backup-2026-13-01.zip",
            "sparta-backup-2026-11-18-2460.zip",
            "sparta-backup-2026-11-18-12.zip",
            "sparta-backup-2026-11-18 (1).zip",
            "Sparta-Backup-2026-11-18.zip",
            "backup-2026-11-18.zip",
            "fotos.zip",
            "sparta-backup-.zip",
        ] {
            assert_eq!(parse_name(name), None, "{name}");
        }
    }

    #[test]
    fn keeps_the_newest_daily_copies() {
        let files: Vec<String> = (1..=10).map(|day| file_name(d(2026, 11, day), None)).collect();
        let gone = victims(&files, 3, 0);
        // Days 8, 9 and 10 stay.
        assert_eq!(gone.len(), 7);
        for day in 8..=10 {
            assert!(!gone.contains(&file_name(d(2026, 11, day), None)));
        }
    }

    #[test]
    fn keeps_the_latest_copy_of_each_month() {
        let mut files = Vec::new();
        for month in 1..=6 {
            for day in [1, 15, 28] {
                files.push(file_name(d(2026, month, day), None));
            }
        }
        let gone = victims(&files, 2, 4);
        let kept: Vec<&String> = files.iter().filter(|f| !gone.contains(f)).collect();
        // Daily: June 28 and June 15. Monthly: the 28th of June, May, April, March.
        let expected = names(&[
            "sparta-backup-2026-03-28.zip",
            "sparta-backup-2026-04-28.zip",
            "sparta-backup-2026-05-28.zip",
            "sparta-backup-2026-06-15.zip",
            "sparta-backup-2026-06-28.zip",
        ]);
        let mut kept_sorted: Vec<String> = kept.into_iter().cloned().collect();
        kept_sorted.sort();
        assert_eq!(kept_sorted, expected);
    }

    #[test]
    fn several_copies_on_one_day_keep_only_the_latest() {
        let files = names(&[
            "sparta-backup-2026-11-18.zip",
            "sparta-backup-2026-11-18-0930.zip",
            "sparta-backup-2026-11-18-1745.zip",
            "sparta-backup-2026-11-17.zip",
        ]);
        let gone = victims(&files, 30, 12);
        let mut gone_sorted = gone.clone();
        gone_sorted.sort();
        assert_eq!(
            gone_sorted,
            names(&["sparta-backup-2026-11-18-0930.zip", "sparta-backup-2026-11-18.zip"])
        );
    }

    #[test]
    fn foreign_files_are_never_deleted() {
        let files = names(&[
            "sparta-backup-2026-11-18.zip",
            "sparta-backup-2026-11-17.zip",
            "sparta-backup-2026-11-16.zip",
            "contabilidad.zip",
            "sparta-backup-2026-11-15.zip.tmp",
            "desktop.ini",
            "sparta-backup-old.zip",
        ]);
        let gone = victims(&files, 1, 0);
        let mut gone_sorted = gone.clone();
        gone_sorted.sort();
        assert_eq!(
            gone_sorted,
            names(&["sparta-backup-2026-11-16.zip", "sparta-backup-2026-11-17.zip"])
        );
    }

    #[test]
    fn default_policy_over_two_years_of_daily_backups() {
        let mut files = Vec::new();
        let mut day = d(2025, 1, 1);
        let last = d(2026, 11, 18);
        while day <= last {
            files.push(file_name(day, None));
            day = day.succ_opt().unwrap();
        }
        let gone = victims(&files, 30, 12);
        let kept = files.len() - gone.len();
        // 30 daily copies (Oct 20 .. Nov 18) plus the month-end copies of the
        // 10 months before October; the latest copies of November and October
        // are already among the daily ones.
        assert_eq!(kept, 30 + 10);
        assert!(!gone.contains(&file_name(last, None)));
        assert!(!gone.contains(&file_name(d(2026, 10, 20), None)));
        assert!(gone.contains(&file_name(d(2026, 10, 19), None)));
        assert!(!gone.contains(&file_name(d(2025, 12, 31), None)));
        assert!(gone.contains(&file_name(d(2025, 11, 30), None)));
    }

    #[test]
    fn nothing_to_delete_in_an_empty_or_small_folder() {
        assert!(victims(&[], 30, 12).is_empty());
        assert!(victims(&names(&["sparta-backup-2026-11-18.zip"]), 30, 12).is_empty());
        // keep_daily = 0 and keep_monthly = 0 would delete everything; that is
        // the caller's explicit choice.
        assert_eq!(victims(&names(&["sparta-backup-2026-11-18.zip"]), 0, 0).len(), 1);
    }
}
