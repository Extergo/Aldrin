//! A file logger. Andril has no console in release builds, so this is the
//! only record of what it did.
//!
//! Logs go to `%LOCALAPPDATA%\Andril\andril.log`. The previous run's log is
//! kept alongside as `andril.previous.log`, so a crash can still be read
//! after restarting.

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use log::{LevelFilter, Log, Metadata, Record};

struct FileLogger {
    file: Mutex<File>,
    started: Instant,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "{:>10.3} {:<5} {}: {}\n",
            self.started.elapsed().as_secs_f64(),
            record.level(),
            record.target(),
            record.args()
        );
        if cfg!(debug_assertions) {
            eprint!("{line}");
        }
        if let Ok(mut file) = self.file.lock() {
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.flush();
        }
    }
}

pub fn directory() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Andril")
}

/// Starts logging. Failing to open the log file is not fatal: the program
/// simply runs without one.
pub fn init() {
    let directory = directory();
    let current = directory.join("andril.log");
    let _ = fs::create_dir_all(&directory);
    // Some redirected or virtualised profile folders refuse renames; a copy
    // preserves the previous run's log there too.
    let previous = directory.join("andril.previous.log");
    if fs::rename(&current, &previous).is_err() {
        let _ = fs::copy(&current, &previous);
    }

    let Ok(file) = File::create(&current) else {
        return;
    };
    let logger = FileLogger {
        file: Mutex::new(file),
        started: Instant::now(),
    };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(if cfg!(debug_assertions) {
            LevelFilter::Debug
        } else {
            LevelFilter::Info
        });
    }
}
