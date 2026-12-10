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
}

#[derive(Clone, Default)]
pub struct ActivityLog {
    entries: Arc<Mutex<VecDeque<ActivityEntry>>>,
}

impl ActivityLog {
    pub fn push(&self, entry: ActivityEntry) {
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() == CAPACITY {
                entries.pop_front();
            }
            entries.push_back(entry);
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
