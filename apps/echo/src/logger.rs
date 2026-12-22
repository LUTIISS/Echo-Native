//! Writes the log to a file, so that a problem can be looked into after it happened.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use log::{Level, LevelFilter, Log, Metadata, Record};

struct FileLogger(Mutex<File>);

/// Old messages move to `echo.old.log` when the file grows beyond this.
const LIMIT: u64 = 2 * 1024 * 1024;

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        // Libraries talk a lot. Their warnings are enough.
        metadata.level() <= if metadata.target().starts_with("echo") { Level::Info } else { Level::Warn }
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let time = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S%.3f").to_string();
        let line = format!("{time} {:5} {}: {}\n", record.level(), record.target(), record.args());
        eprint!("{line}");
        if let Ok(mut file) = self.0.lock() {
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Where the log is, once it has been started.
pub fn file() -> Option<&'static Path> {
    FILE.get().map(PathBuf::as_path)
}

/// Starts logging into `dir`. Echo works without a log if the folder cannot be written.
pub fn start(dir: &Path) {
    let path = dir.join("echo.log");
    let _ = std::fs::create_dir_all(dir);
    if std::fs::metadata(&path).is_ok_and(|file| file.len() > LIMIT) {
        let _ = std::fs::rename(&path, dir.join("echo.old.log"));
    }
    if let Ok(file) = File::options().create(true).append(true).open(&path)
        && log::set_boxed_logger(Box::new(FileLogger(Mutex::new(file)))).is_ok()
    {
        log::set_max_level(LevelFilter::Info);
        let _ = FILE.set(path);
    }
}
