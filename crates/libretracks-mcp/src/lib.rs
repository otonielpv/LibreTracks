//! Servidor MCP de LibreTracks: protocolo, registro de tools y transporte.
//!
//! Crate puro: no conoce Tauri ni la sesión. La app registra aquí sus tools
//! y un [`ToolHandler`] que las ejecuta.

pub mod http;
pub mod jobs;
pub mod registry;
pub mod schema;
pub mod server;

pub use http::{router, HttpGuard};
pub use jobs::{JobTable, ProgressReporter};
pub use registry::{
    parse_tool_file, Annotations, CallContext, RegistryError, Role, ToolDef, ToolHandler,
    ToolRegistry, ToolResult, TOOL_SETS,
};
pub use server::{McpServer, ServerConfig, SUPPORTED_PROTOCOL_VERSIONS};
