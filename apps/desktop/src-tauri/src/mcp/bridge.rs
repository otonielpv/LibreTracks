//! Ask the app window to run a lyrics and chords operation. The chart logic
//! (ChordPro parser, section vocabulary, matcher) exists once, in TypeScript
//! (`packages/shared/src/charts`); the assistant reuses it instead of getting
//! a second copy here. Rust emits `mcp:chart-op`, the window computes and
//! answers through `mcp_chart_reply`, and Rust saves the result with the
//! editor's own command.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;

const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Default)]
pub struct UiBridge {
    next: AtomicU64,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
}

impl UiBridge {
    fn register(&self) -> (String, oneshot::Receiver<Result<Value, String>>) {
        let id = format!("op{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(id.clone(), tx);
        }
        (id, rx)
    }

    fn forget(&self, id: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(id);
        }
    }

    /// Complete a request; `false` when nobody waits for it (late or unknown).
    pub fn reply(&self, id: &str, answer: Result<Value, String>) -> bool {
        let sender = self.pending.lock().ok().and_then(|mut p| p.remove(id));
        sender.is_some_and(|tx| tx.send(answer).is_ok())
    }

    pub async fn call(&self, app: &AppHandle, op: &str, input: Value) -> Result<Value, String> {
        let (id, rx) = self.register();
        if app
            .emit("mcp:chart-op", json!({"id": id, "op": op, "input": input}))
            .is_err()
        {
            self.forget(&id);
            return Err("The app window is not available".to_string());
        }
        match tokio::time::timeout(ANSWER_TIMEOUT, rx).await {
            Ok(Ok(answer)) => answer,
            _ => {
                self.forget(&id);
                Err("The app window did not answer. Keep LibreTracks open on its main screen and try again.".to_string())
            }
        }
    }
}

/// The window's answer to a request. Local: a network guest cannot call it.
#[tauri::command]
pub fn mcp_chart_reply(
    id: String,
    ok: bool,
    value: Option<Value>,
    error: Option<String>,
    bridge: State<'_, UiBridge>,
) -> bool {
    let answer = if ok {
        Ok(value.unwrap_or(Value::Null))
    } else {
        Err(error.unwrap_or_else(|| "the operation failed".to_string()))
    };
    bridge.reply(&id, answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_reaches_only_the_request_it_answers_and_only_once() {
        let bridge = UiBridge::default();
        let (first, mut rx_first) = bridge.register();
        let (second, mut rx_second) = bridge.register();
        assert_ne!(first, second);
        assert!(bridge.reply(&second, Ok(json!({"n": 2}))));
        assert_eq!(rx_second.try_recv().unwrap().unwrap(), json!({"n": 2}));
        assert!(rx_first.try_recv().is_err(), "the other request keeps waiting");
        // A second answer, or one for an unknown id, is dropped.
        assert!(!bridge.reply(&second, Ok(Value::Null)));
        assert!(!bridge.reply("nope", Ok(Value::Null)));
        assert!(bridge.reply(&first, Err("boom".into())));
        assert_eq!(rx_first.try_recv().unwrap().unwrap_err(), "boom");
    }

    #[test]
    fn a_forgotten_request_cannot_be_answered() {
        let bridge = UiBridge::default();
        let (id, _rx) = bridge.register();
        bridge.forget(&id);
        assert!(!bridge.reply(&id, Ok(Value::Null)));
    }
}
