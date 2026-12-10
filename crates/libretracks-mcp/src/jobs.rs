//! Trabajos largos (D12): una llamada que pasa del tope devuelve un `jobId`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::registry::ToolResult;

#[derive(Clone, Debug, Default)]
struct Progress {
    fraction: Option<f64>,
    message: Option<String>,
}

/// Lo recibe el manejador para informar de progreso.
#[derive(Clone, Default)]
pub struct ProgressReporter(Arc<Mutex<Progress>>);

impl ProgressReporter {
    pub fn report(&self, fraction: f64, message: impl Into<String>) {
        if let Ok(mut p) = self.0.lock() {
            p.fraction = Some(fraction.clamp(0.0, 1.0));
            p.message = Some(message.into());
        }
    }
    fn snapshot(&self) -> Progress {
        self.0.lock().map(|p| p.clone()).unwrap_or_default()
    }
}

enum JobState {
    Running(ProgressReporter),
    Done(ToolResult),
}

#[derive(Clone, Default)]
pub struct JobTable {
    jobs: Arc<Mutex<HashMap<String, JobState>>>,
}

impl JobTable {
    pub fn start(&self, progress: ProgressReporter) -> String {
        let id = format!("job-{}", uuid::Uuid::new_v4().simple());
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.insert(id.clone(), JobState::Running(progress));
        }
        id
    }

    pub fn finish(&self, id: &str, result: ToolResult) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.insert(id.to_string(), JobState::Done(result));
        }
    }

    /// Estado de un trabajo: `Err` si no existe.
    pub fn status(&self, id: &str) -> Result<Value, String> {
        let jobs = self.jobs.lock().map_err(|_| "job table poisoned".to_string())?;
        match jobs.get(id) {
            None => Err(format!("unknown jobId '{id}'")),
            Some(JobState::Running(progress)) => {
                let p = progress.snapshot();
                Ok(json!({
                    "jobId": id,
                    "state": "running",
                    "progress": p.fraction,
                    "message": p.message,
                }))
            }
            Some(JobState::Done(result)) => Ok(json!({
                "jobId": id,
                "state": if result.is_error { "failed" } else { "done" },
                "isError": result.is_error,
                "result": result.value,
            })),
        }
    }
}
