//! Hands the UI what the backend writes to `errors.log`, line by line, for the
//! opt-in reliability statistics (docs/TELEMETRY.md).
//!
//! Many failures never fail a command: a background job, a track that plays
//! silence, a driver that opened at another rate. They all end in
//! [`write_error`](super::error_log::write_error), so that is the one place to
//! listen. Nothing is sent from here and nothing is classified here: the UI
//! drains the queue with `take_backend_diagnostics` and reduces each line to
//! closed codes, or throws it away when the user has not opted in.

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

const CAPACITY: usize = 100;
const MAX_MESSAGE_CHARS: usize = 600;
/// A panic can take the process with it, so it also goes to disk and is
/// handed over on the next start.
const PANIC_FILE: &str = "panics.pending";
const MAX_PANIC_FILE_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub message: String,
    /// `file.rs:line` or `file.cpp:line` in this repository.
    pub site: String,
}

static QUEUE: Mutex<VecDeque<Diagnostic>> = Mutex::new(VecDeque::new());
static PANIC_PATH: OnceLock<PathBuf> = OnceLock::new();

/// Call once, after the logs folder exists: recovers the panics the previous
/// run could not hand over.
pub fn init(logs_dir: &std::path::Path) {
    let path = logs_dir.join(PANIC_FILE);
    let recovered = fs::read_to_string(&path).unwrap_or_default();
    let _ = fs::remove_file(&path);
    for line in recovered.lines() {
        if let Ok(diagnostic) = serde_json::from_str(line) {
            push(diagnostic);
        }
    }
    let _ = PANIC_PATH.set(path);
}

pub fn site(file: &str, line: u32) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    format!("{name}:{line}")
}

/// Never blocks and never panics: it also runs inside the panic hook, where
/// this very thread may be holding the lock.
fn push(diagnostic: Diagnostic) {
    let Ok(mut queue) = QUEUE.try_lock() else {
        return;
    };
    if queue.len() == CAPACITY {
        queue.pop_front();
    }
    queue.push_back(diagnostic);
}

pub fn note(message: &str, site: String) {
    push(Diagnostic {
        message: message.chars().take(MAX_MESSAGE_CHARS).collect(),
        site,
    });
}

pub fn note_panic(message: &str, site: String) {
    let diagnostic = Diagnostic {
        message: message.chars().take(MAX_MESSAGE_CHARS).collect(),
        site,
    };
    if let (Some(path), Ok(line)) = (PANIC_PATH.get(), serde_json::to_string(&diagnostic)) {
        let size = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        if size < MAX_PANIC_FILE_BYTES {
            use std::io::Write;
            if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(file, "{line}");
            }
        }
    }
    push(diagnostic);
}

/// Everything since the last call. The panics on disk are in the queue too.
pub fn take() -> Vec<Diagnostic> {
    let mut queue = match QUEUE.lock() {
        Ok(queue) => queue,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(path) = PANIC_PATH.get() {
        let _ = fs::remove_file(path);
    }
    queue.drain(..).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test: the queue and the panic file are process-wide, and other tests
    // of this crate write errors too, so it only looks for its own lines.
    #[test]
    fn keeps_lines_and_recovers_the_panics_of_the_previous_run() {
        let dir = tempfile::tempdir().expect("temp dir");
        let previous = Diagnostic {
            message: "PANIC at x: previous run".into(),
            site: "engine.rs:7".into(),
        };
        fs::write(
            dir.path().join(PANIC_FILE),
            format!("not json\n{}\n", serde_json::to_string(&previous).unwrap()),
        )
        .unwrap();
        init(dir.path());
        let long = "ñ".repeat(5_000);
        note(&long, site("src\\state\\session.rs", 12));
        note_panic("PANIC at y: this run", site("/ci/src/audio/engine.rs", 3));
        assert!(dir.path().join(PANIC_FILE).exists());

        let taken = take();
        assert!(taken.contains(&previous));
        assert!(taken.iter().any(|entry| entry.site == "session.rs:12"
            && entry.message.chars().count() == MAX_MESSAGE_CHARS));
        assert!(taken.iter().any(|entry| entry.site == "engine.rs:3"));
        assert!(!dir.path().join(PANIC_FILE).exists());
        assert!(!take().contains(&previous));
    }
}
