//! Registro de tools: definiciones cargadas de `tools/*.json`, roles,
//! conjuntos activables y el trait del manejador.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jobs::ProgressReporter;

/// Mismo orden que `Role` de `libretracks-link` (Viewer < Controller < Editor).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Controller,
    Editor,
}

/// Conjuntos activables (D4).
pub const TOOL_SETS: &[&str] = &[
    "read",
    "repertoire",
    "structure",
    "mix",
    "lyrics",
    "cues",
    "transport",
];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Annotations {
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDef {
    pub name: String,
    pub title: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Annotations,
    pub role: Role,
    pub set: String,
    /// Comandos de `link-commands.json` a los que llama (se cruza en la app).
    #[serde(default)]
    pub commands: Vec<String>,
}

/// Contexto de una llamada.
#[derive(Clone)]
pub struct CallContext {
    /// Rol del cliente MCP.
    pub role: Role,
    /// Rol mínimo de la tool llamada (Editor = muta la sesión).
    pub tool_role: Role,
    pub progress: ProgressReporter,
}

/// Resultado de negocio de una tool. Un fallo de negocio no es un error
/// JSON-RPC: lleva `is_error`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub is_error: bool,
    pub value: Value,
}

impl ToolResult {
    pub fn ok(value: Value) -> Self {
        Self { is_error: false, value }
    }
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            is_error: true,
            value: Value::String(message.into()),
        }
    }
}

pub trait ToolHandler: Send + Sync + 'static {
    /// Ejecuta la tool `name` con argumentos ya validados contra su esquema.
    fn call(&self, name: &str, args: Value, ctx: CallContext) -> BoxFuture<'static, ToolResult>;
}

#[derive(Debug, PartialEq)]
pub struct RegistryError(pub String);

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RegistryError {}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Parsea y valida un fichero `tools/*.json` (`{"tools":[...]}`).
///
/// Falla si falta esquema, anotaciones, rol o conjunto, o si el nombre es
/// inválido. Un campo ausente es un error de deserialización con su nombre.
pub fn parse_tool_file(source: &str) -> Result<Vec<ToolDef>, RegistryError> {
    #[derive(Deserialize)]
    struct File {
        tools: Vec<Value>,
    }
    let file: File =
        serde_json::from_str(source).map_err(|e| RegistryError(format!("invalid tool file: {e}")))?;
    let mut defs = Vec::new();
    for raw in file.tools {
        let label = raw
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("<unnamed>")
            .to_string();
        let def: ToolDef = serde_json::from_value(raw)
            .map_err(|e| RegistryError(format!("tool '{label}': {e}")))?;
        validate_def(&def)?;
        defs.push(def);
    }
    Ok(defs)
}

fn validate_def(def: &ToolDef) -> Result<(), RegistryError> {
    let err = |msg: &str| Err(RegistryError(format!("tool '{}': {msg}", def.name)));
    if !valid_name(&def.name) {
        return err("name must be snake_case (a-z, 0-9, _)");
    }
    if def.title.trim().is_empty() || def.description.trim().is_empty() {
        return err("title and description are required");
    }
    if def.input_schema.get("type").and_then(Value::as_str) != Some("object") {
        return err("inputSchema must be an object schema");
    }
    if !TOOL_SETS.contains(&def.set.as_str()) {
        return err("unknown set");
    }
    Ok(())
}

#[derive(Default)]
pub struct ToolRegistry {
    defs: Vec<ToolDef>,
    index: HashMap<String, usize>,
    handlers: HashMap<String, Arc<dyn ToolHandler>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade tools con su manejador. Falla ante un nombre duplicado.
    pub fn add(
        &mut self,
        defs: Vec<ToolDef>,
        handler: Arc<dyn ToolHandler>,
    ) -> Result<(), RegistryError> {
        let mut seen = HashSet::new();
        for def in &defs {
            validate_def(def)?;
            if self.index.contains_key(&def.name) || !seen.insert(def.name.clone()) {
                return Err(RegistryError(format!("duplicate tool name '{}'", def.name)));
            }
        }
        for def in defs {
            self.handlers.insert(def.name.clone(), handler.clone());
            self.index.insert(def.name.clone(), self.defs.len());
            self.defs.push(def);
        }
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&ToolDef> {
        self.index.get(name).map(|i| &self.defs[*i])
    }

    pub fn handler(&self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        self.handlers.get(name).cloned()
    }

    pub fn all(&self) -> &[ToolDef] {
        &self.defs
    }

    /// Tools visibles: rol suficiente y conjunto activo (`None` = todos).
    pub fn visible<'a>(
        &'a self,
        role: Role,
        enabled_sets: Option<&'a HashSet<String>>,
    ) -> impl Iterator<Item = &'a ToolDef> {
        self.defs.iter().filter(move |def| {
            def.role <= role && enabled_sets.map(|s| s.contains(&def.set)).unwrap_or(true)
        })
    }
}
