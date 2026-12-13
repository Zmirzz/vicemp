//! A plain append-only log file with timestamps since load. No logging framework inside the
//! game process: nothing to configure, nothing that can block on a console.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

pub struct Log {
    start: Instant,
    file: Mutex<Option<File>>,
}

impl Log {
    /// Opens (truncates) `path`. A log that cannot be opened silently discards lines.
    pub fn open(path: &Path) -> Self {
        Self { start: Instant::now(), file: Mutex::new(File::create(path).ok()) }
    }

    pub fn line(&self, msg: &str) {
        let mut f = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = f.as_mut() {
            let _ = writeln!(f, "[{:9.3}] {msg}", self.start.elapsed().as_secs_f64());
            let _ = f.flush();
        }
    }
}
