//! Estado de ejecución compartido y guardas de cada llamada: pausa (D13),
//! guarda de directo (D8) y registro de actividad.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use futures::future::BoxFuture;
use serde_json::Value;

use crate::activity::{now_ms, summarize_args, ActivityEntry, ActivityLog};
use crate::registry::{CallContext, Role, ToolHandler, ToolResult};
use crate::security::{PathGuard, TokenStore};

pub const PAUSED_MESSAGE: &str = "AI assistant is paused by the user (IA en pausa). Do not retry until the user resumes it.";
pub const PLAYING_MESSAGE: &str = "The transport is playing, so editing is blocked to protect a live set. Stop playback first (the user can also allow editing while playing in settings).";

pub struct McpRuntime {
    paused: AtomicBool,
    allow_edit_while_playing: AtomicBool,
    is_playing: Box<dyn Fn() -> bool + Send + Sync>,
    pub activity: ActivityLog,
    pub token: Arc<TokenStore>,
    pub paths: PathGuard,
}

impl McpRuntime {
    pub fn new(
        token: Arc<TokenStore>,
        paths: PathGuard,
        is_playing: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            paused: AtomicBool::new(false),
            allow_edit_while_playing: AtomicBool::new(false),
            is_playing: Box::new(is_playing),
            activity: ActivityLog::default(),
            token,
            paths,
        })
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn set_allow_edit_while_playing(&self, allow: bool) {
        self.allow_edit_while_playing.store(allow, Ordering::SeqCst);
    }

    /// `Err` con el motivo si la llamada no debe ejecutarse.
    pub fn check_call(&self, tool_role: Role) -> Result<(), &'static str> {
        if self.is_paused() {
            return Err(PAUSED_MESSAGE);
        }
        if tool_role == Role::Editor
            && !self.allow_edit_while_playing.load(Ordering::SeqCst)
            && (self.is_playing)()
        {
            return Err(PLAYING_MESSAGE);
        }
        Ok(())
    }
}

/// Envuelve el manejador real con pausa, guarda de directo y registro.
pub struct GuardedHandler {
    inner: Arc<dyn ToolHandler>,
    runtime: Arc<McpRuntime>,
}

impl GuardedHandler {
    pub fn new(inner: Arc<dyn ToolHandler>, runtime: Arc<McpRuntime>) -> Self {
        Self { inner, runtime }
    }
}

impl ToolHandler for GuardedHandler {
    fn call(&self, name: &str, args: Value, ctx: CallContext) -> BoxFuture<'static, ToolResult> {
        let runtime = self.runtime.clone();
        let summary = summarize_args(&args, &runtime.paths, &[runtime.token.get()]);
        let tool = name.to_string();
        let edit = ctx.tool_role == Role::Editor;
        let blocked = runtime.check_call(ctx.tool_role);
        let future = blocked.is_ok().then(|| self.inner.call(name, args, ctx));
        Box::pin(async move {
            let started = Instant::now();
            let result = match (blocked, future) {
                (Err(reason), _) => ToolResult::error(reason),
                (Ok(()), Some(future)) => future.await,
                (Ok(()), None) => ToolResult::error("internal error"),
            };
            runtime.activity.push(ActivityEntry {
                at_ms: now_ms(),
                tool,
                summary,
                ok: !result.is_error,
                message: result
                    .is_error
                    .then(|| result.value.as_str().unwrap_or("error").chars().take(200).collect()),
                duration_ms: started.elapsed().as_millis() as u64,
                edit,
            });
            result
        })
    }
}
