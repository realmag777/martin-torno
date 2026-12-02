//! File logger with size-based rotation: at most 10 files of 5 MB each
//! (`sparta.log`, `sparta.1.log` ... `sparta.9.log`).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use log::{Level, LevelFilter, Log, Metadata, Record};

const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
const MAX_FILES: usize = 10;

struct Sink {
    dir: PathBuf,
    /// File name without extension: "sparta", or "mcp" for the MCP process.
    stem: &'static str,
    file: Option<File>,
    written: u64,
}

struct FileLogger {
    sink: Mutex<Sink>,
}

fn current_path(dir: &Path, stem: &str) -> PathBuf {
    dir.join(format!("{stem}.log"))
}

fn rotated_path(dir: &Path, stem: &str, index: usize) -> PathBuf {
    dir.join(format!("{stem}.{index}.log"))
}

impl Sink {
    fn open(&mut self) {
        let path = current_path(&self.dir, self.stem);
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => {
                self.written = file.metadata().map(|m| m.len()).unwrap_or(0);
                self.file = Some(file);
            }
            Err(_) => {
                self.file = None;
                self.written = 0;
            }
        }
    }

    /// Shift `sparta.N.log` to `sparta.N+1.log`, dropping the oldest file.
    fn rotate(&mut self) {
        self.file = None;
        let _ = fs::remove_file(rotated_path(&self.dir, self.stem, MAX_FILES - 1));
        for index in (1..MAX_FILES - 1).rev() {
            let from = rotated_path(&self.dir, self.stem, index);
            if from.exists() {
                let _ = fs::rename(&from, rotated_path(&self.dir, self.stem, index + 1));
            }
        }
        let _ = fs::rename(current_path(&self.dir, self.stem), rotated_path(&self.dir, self.stem, 1));
        self.open();
    }

    fn write_line(&mut self, line: &str) {
        if self.file.is_none() {
            self.open();
        }
        if self.written + line.len() as u64 > MAX_FILE_BYTES {
            self.rotate();
        }
        if let Some(file) = self.file.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                self.written += line.len() as u64;
            }
        }
    }
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // Only this program's own messages are interesting in the client log.
        let target = record.target();
        if !target.starts_with("sparta") {
            return;
        }
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let line = format!(
            "{now} {:<5} [{}] {}\r\n",
            record.level(),
            target.trim_start_matches("sparta::"),
            record.args()
        );
        if let Ok(mut sink) = self.sink.lock() {
            sink.write_line(&line);
        }
    }

    fn flush(&self) {
        if let Ok(mut sink) = self.sink.lock() {
            if let Some(file) = sink.file.as_mut() {
                let _ = file.flush();
            }
        }
    }
}

/// Install the logger. Safe to call once at start-up; failures to open the
/// log file never stop the program.
pub fn init(dir: &Path, stem: &'static str) {
    let logger = FileLogger {
        sink: Mutex::new(Sink {
            dir: dir.to_path_buf(),
            stem,
            file: None,
            written: 0,
        }),
    };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_keeps_at_most_ten_files() {
        let dir = std::env::temp_dir().join(format!("sparta-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut sink = Sink {
            dir: dir.clone(),
            stem: "sparta",
            file: None,
            written: 0,
        };
        // Each line is 1 MB, so every 5 lines force a rotation.
        let line = "x".repeat(1024 * 1024);
        for _ in 0..80 {
            sink.write_line(&line);
        }
        drop(sink);
        let files: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(files.len(), MAX_FILES);
        for entry in &files {
            assert!(entry.metadata().unwrap().len() <= MAX_FILE_BYTES);
        }
        assert!(current_path(&dir, "sparta").exists());
        assert!(rotated_path(&dir, "sparta", MAX_FILES - 1).exists());
        assert!(!rotated_path(&dir, "sparta", MAX_FILES).exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
