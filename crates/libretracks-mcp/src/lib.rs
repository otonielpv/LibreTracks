//! Servidor MCP de LibreTracks: protocolo, registro de tools y transporte.
//!
//! Crate puro: no conoce Tauri ni la sesión. La app registra aquí sus tools
//! y un [`ToolHandler`] que las ejecuta.

pub mod activity;
pub mod builtin;
pub mod http;
pub mod jobs;
pub mod prompts;
pub mod resources;
pub mod registry;
pub mod runtime;
pub mod schema;
pub mod security;
pub mod serve;
pub mod server;

pub use activity::{summarize_args, ActivityEntry, ActivityLog};
pub use builtin::builtin_tools;
pub use http::{router, HttpGuard};
pub use jobs::{JobTable, ProgressReporter};
pub use resources::MANUAL;
pub use registry::{
    parse_tool_file, Annotations, CallContext, RegistryError, Role, ToolDef, ToolHandler,
    ToolRegistry, ToolResult, TOOL_SETS,
};
pub use runtime::{GuardedHandler, McpRuntime, PAUSED_MESSAGE, PLAYING_MESSAGE};
pub use security::{generate_token, PathGuard, TokenStore};
pub use serve::{spawn, RunningServer};
pub use server::{McpServer, ServerConfig, SUPPORTED_PROTOCOL_VERSIONS};
