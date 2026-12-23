//! One cloud transfer at a time, the rest in line.
//!
//! Two uploads at once would share the connection and make the progress bar
//! jump between them, so transfers run one after another, in the order they
//! were asked for. Whoever asks simply waits for its turn: the window, and the
//! assistant uploading a whole set.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveTransfer {
    pub id: u64,
    pub name: String,
    pub direction: Direction,
}

/// What the window shows: the transfer that is moving and how many wait.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueState {
    pub active: Option<ActiveTransfer>,
    pub waiting: usize,
}

#[derive(Default)]
struct Inner {
    state: QueueState,
    next_id: u64,
    cancel_active: Option<Arc<AtomicBool>>,
}

pub struct TransferQueue {
    /// Tokio's mutex is fair: waiters get it in the order they asked.
    turn: tokio::sync::Mutex<()>,
    inner: Mutex<Inner>,
}

type Notify = Arc<dyn Fn(QueueState) + Send + Sync>;

impl TransferQueue {
    pub fn new() -> Self {
        Self {
            turn: tokio::sync::Mutex::new(()),
            inner: Mutex::new(Inner::default()),
        }
    }

    fn change(&self, notify: &Notify, change: impl FnOnce(&mut Inner)) {
        let state = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            change(&mut inner);
            inner.state.clone()
        };
        notify(state);
    }

    /// Wait for this transfer's turn. It keeps it until the result is dropped,
    /// on every success and error path.
    pub async fn turn(&'static self, name: &str, direction: Direction, notify: Notify) -> Turn {
        let waiting = Waiting::enter(self, notify.clone());
        let permit = self.turn.lock().await;
        let cancelled = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&cancelled);
        waiting.leave_as(|inner| {
            inner.next_id += 1;
            inner.state.active = Some(ActiveTransfer {
                id: inner.next_id,
                name: name.to_string(),
                direction,
            });
            inner.cancel_active = Some(token);
        });
        Turn {
            queue: self,
            notify,
            cancelled,
            _permit: permit,
        }
    }

    /// Stop that transfer if it is the one moving; the next in line starts.
    /// Harmless when it already ended.
    pub fn cancel(&self, id: u64) {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(active), Some(cancelled)) = (&inner.state.active, &inner.cancel_active) {
            if active.id == id {
                cancelled.store(true, Ordering::Release);
            }
        }
    }
}

/// Counts one waiter, also when whoever waits gives up (its future is dropped).
struct Waiting {
    queue: &'static TransferQueue,
    notify: Notify,
    left: bool,
}

impl Waiting {
    fn enter(queue: &'static TransferQueue, notify: Notify) -> Self {
        queue.change(&notify, |inner| inner.state.waiting += 1);
        Self {
            queue,
            notify,
            left: false,
        }
    }

    fn leave_as(mut self, change: impl FnOnce(&mut Inner)) {
        self.left = true;
        self.queue.change(&self.notify, |inner| {
            inner.state.waiting -= 1;
            change(inner);
        });
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if !self.left {
            self.queue.change(&self.notify, |inner| inner.state.waiting -= 1);
        }
    }
}

pub struct Turn {
    queue: &'static TransferQueue,
    notify: Notify,
    cancelled: Arc<AtomicBool>,
    /// Released after `drop` below has cleared the active transfer.
    _permit: tokio::sync::MutexGuard<'static, ()>,
}

impl Turn {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.queue.change(&self.notify, |inner| {
            inner.state.active = None;
            inner.cancel_active = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn queue() -> &'static TransferQueue {
        Box::leak(Box::new(TransferQueue::new()))
    }

    fn silent() -> Notify {
        Arc::new(|_| {})
    }

    fn state(queue: &TransferQueue) -> (Option<String>, usize) {
        let inner = queue.inner.lock().unwrap();
        (inner.state.active.as_ref().map(|a| a.name.clone()), inner.state.waiting)
    }

    async fn until(queue: &TransferQueue, waiting: usize) {
        while state(queue).1 != waiting {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    #[tokio::test]
    async fn a_second_transfer_waits_and_runs_in_order() {
        let queue = queue();
        let order = Arc::new(Mutex::new(Vec::new()));
        let first = queue.turn("a", Direction::Upload, silent()).await;
        let mut tasks = Vec::new();
        for (position, name) in ["b", "c", "d"].into_iter().enumerate() {
            let order = Arc::clone(&order);
            tasks.push(tokio::spawn(async move {
                let _turn = queue.turn(name, Direction::Upload, silent()).await;
                order.lock().unwrap().push(name);
            }));
            until(queue, position + 1).await;
        }
        assert_eq!(state(queue), (Some("a".into()), 3));
        assert!(order.lock().unwrap().is_empty(), "nobody jumps the line");
        drop(first);
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), ["b", "c", "d"]);
        assert_eq!(state(queue), (None, 0));
    }

    #[tokio::test]
    async fn cancelling_stops_only_the_one_that_is_moving() {
        let queue = queue();
        queue.cancel(1); // Nothing to cancel: harmless, and not kept for later.
        let first = queue.turn("a", Direction::Upload, silent()).await;
        assert!(!first.is_cancelled());
        let next = tokio::spawn(queue.turn("b", Direction::Download, silent()));
        until(queue, 1).await;
        queue.cancel(1);
        assert!(first.is_cancelled());
        drop(first);
        let next = next.await.unwrap();
        queue.cancel(1); // A late second click on the one that just ended.
        assert!(!next.is_cancelled());
    }

    #[tokio::test]
    async fn whoever_gives_up_waiting_leaves_the_line() {
        let queue = queue();
        let first = queue.turn("a", Direction::Upload, silent()).await;
        let waiting = tokio::spawn(queue.turn("b", Direction::Upload, silent()));
        until(queue, 1).await;
        waiting.abort();
        assert!(waiting.await.is_err());
        assert_eq!(state(queue), (Some("a".into()), 0));
        drop(first);
        let _next = queue.turn("c", Direction::Upload, silent()).await;
        assert_eq!(state(queue).0.as_deref(), Some("c"));
    }

    #[tokio::test]
    async fn the_window_is_told_every_change() {
        let queue = queue();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let notify: Notify = Arc::new(move |s| sink.lock().unwrap().push((s.active.map(|a| a.id), s.waiting)));
        drop(queue.turn("a", Direction::Upload, notify).await);
        assert_eq!(*seen.lock().unwrap(), [(None, 1), (Some(1), 0), (None, 0)]);
    }
}
