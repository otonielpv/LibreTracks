//! Registro de actividad en memoria (D13). Los argumentos se resumen sin
//! rutas fuera de las raíces permitidas ni secretos.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;

use crate::security::PathGuard;

const CAPACITY: usize = 500;
const MAX_SUMMARY: usize = 400;
const SECRET_KEYS: &[&str] = &["token", "authorization", "password", "secret", "apikey", "api_key"];

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    pub at_ms: u64,
    pub tool: String,
    pub summary: String,
    pub ok: bool,
    pub message: Option<String>,
    pub duration_ms: u64,
    /// An editing tool (Editor role): the app warns about these changes.
    pub edit: bool,
}

type Observer = Arc<dyn Fn(&ActivityEntry) + Send + Sync>;

#[derive(Clone, Default)]
pub struct ActivityLog {
    entries: Arc<Mutex<VecDeque<ActivityEntry>>>,
    observer: Arc<Mutex<Option<Observer>>>,
}

impl ActivityLog {
    /// Called with every new entry (the app turns it into a live event).
    pub fn set_observer(&self, observer: impl Fn(&ActivityEntry) + Send + Sync + 'static) {
        if let Ok(mut slot) = self.observer.lock() {
            *slot = Some(Arc::new(observer));
        }
    }

    pub fn push(&self, entry: ActivityEntry) {
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() == CAPACITY {
                entries.pop_front();
            }
            entries.push_back(entry.clone());
        }
        // Outside the entries lock: the observer may take its time.
        let observer = self.observer.lock().ok().and_then(|slot| slot.clone());
        if let Some(observer) = observer {
            observer(&entry);
        }
    }

    /// Los más recientes primero.
    pub fn recent(&self, limit: usize) -> Vec<ActivityEntry> {
        self.entries
            .lock()
            .map(|e| e.iter().rev().take(limit).cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Resume argumentos para el registro: oculta secretos y rutas externas.
pub fn summarize_args(args: &Value, guard: &PathGuard, secrets: &[String]) -> String {
    let mut text = scrub(args, guard).to_string();
    for secret in secrets.iter().filter(|s| s.len() >= 8) {
        text = text.replace(secret.as_str(), "<redacted>");
    }
    if text.len() > MAX_SUMMARY {
        let mut cut = MAX_SUMMARY;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push('…');
    }
    text
}

fn looks_like_path(s: &str) -> bool {
    s.contains('/') && s.len() > 3 || s.contains('\\') || s.as_bytes().get(1) == Some(&b':')
}

fn scrub(value: &Value, guard: &PathGuard) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let lower = k.to_ascii_lowercase();
                    if SECRET_KEYS.iter().any(|s| lower.contains(s)) {
                        (k.clone(), Value::String("<redacted>".into()))
                    } else {
                        (k.clone(), scrub(v, guard))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|v| scrub(v, guard)).collect()),
        Value::String(s) if looks_like_path(s) && guard.check(s).is_err() => {
            Value::String("<path outside allowed folders>".into())
        }
        other => other.clone(),
    }
}

#[cfg(test)]
mod observer_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn entry(tool: &str) -> ActivityEntry {
        ActivityEntry {
            at_ms: 1,
            tool: tool.into(),
            summary: String::new(),
            ok: true,
            message: None,
            duration_ms: 0,
            edit: true,
        }
    }

    // Plan mcp-server step 10, C4: the log tells the app about each new row,
    // keeps the cap and can be cleared.
    #[test]
    fn the_observer_sees_each_row_and_clear_empties_the_log() {
        let log = ActivityLog::default();
        let seen = Arc::new(AtomicUsize::new(0));
        let counter = seen.clone();
        log.set_observer(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        for i in 0..(CAPACITY + 5) {
            log.push(entry(&format!("t{i}")));
        }
        assert_eq!(seen.load(Ordering::SeqCst), CAPACITY + 5);
        assert_eq!(log.recent(1000).len(), CAPACITY);
        assert_eq!(log.recent(1)[0].tool, format!("t{}", CAPACITY + 4));
        log.clear();
        assert!(log.recent(10).is_empty());
    }
}
