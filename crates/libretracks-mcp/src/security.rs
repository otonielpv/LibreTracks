//! Piezas de seguridad puras: token en disco, rutas permitidas (D6, D9).

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 64 caracteres hexadecimales (32 bytes) de aleatoriedad del sistema.
pub fn generate_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Token guardado en su propio fichero, nunca en `AppSettings` (se publica
/// al remote).
pub struct TokenStore {
    path: PathBuf,
    current: Mutex<String>,
}

impl TokenStore {
    pub fn load_or_create(path: PathBuf) -> io::Result<Self> {
        let existing = fs::read_to_string(&path)
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| t.len() >= 32);
        let token = match existing {
            Some(t) => t,
            None => {
                let t = generate_token();
                Self::write(&path, &t)?;
                t
            }
        };
        Ok(Self {
            path,
            current: Mutex::new(token),
        })
    }

    fn write(path: &Path, token: &str) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, token)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    pub fn get(&self) -> String {
        self.current.lock().map(|t| t.clone()).unwrap_or_default()
    }

    /// Genera uno nuevo; el anterior deja de valer al instante.
    pub fn regenerate(&self) -> io::Result<String> {
        let token = generate_token();
        Self::write(&self.path, &token)?;
        if let Ok(mut current) = self.current.lock() {
            *current = token.clone();
        }
        Ok(token)
    }
}

type RootsFn = dyn Fn() -> Vec<PathBuf> + Send + Sync;

/// Rutas que una tool puede leer o escribir: lugares de la biblioteca,
/// carpeta de la sesión y raíces extra del usuario (D9).
#[derive(Clone)]
pub struct PathGuard {
    roots: Arc<RootsFn>,
}

impl PathGuard {
    pub fn new(roots: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static) -> Self {
        Self {
            roots: Arc::new(roots),
        }
    }

    pub fn from_roots(roots: Vec<PathBuf>) -> Self {
        Self::new(move || roots.clone())
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        (self.roots)()
    }

    /// Devuelve la ruta canónica si cae dentro de alguna raíz.
    pub fn check(&self, raw: &str) -> Result<PathBuf, String> {
        let denied = || {
            let roots: Vec<String> = self
                .roots()
                .iter()
                .map(|r| r.display().to_string())
                .collect();
            format!(
                "Path not allowed: {raw}. The assistant may only use these folders: [{}]. \
Ask the user to add the folder in the AI assistant settings or to put the files in one of them.",
                roots.join("; ")
            )
        };
        if raw.trim().is_empty() {
            return Err("Empty path".into());
        }
        // UNC, rutas de dispositivo y verbatim: nunca.
        if raw.starts_with("\\\\") || raw.starts_with("//") {
            return Err(denied());
        }
        let path = Path::new(raw);
        if path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(denied());
        }
        if !path.is_absolute() {
            return Err("Path must be absolute".into());
        }
        let resolved = canonicalize_lenient(path).map_err(|_| denied())?;
        for root in self.roots() {
            if let Ok(root) = fs::canonicalize(&root) {
                if resolved.starts_with(&root) {
                    return Ok(resolved);
                }
            }
        }
        Err(denied())
    }
}

/// Canonicaliza resolviendo enlaces; si el final no existe aún, resuelve el
/// ancestro existente y le añade el resto (sin `..`, ya rechazado).
fn canonicalize_lenient(path: &Path) -> io::Result<PathBuf> {
    if let Ok(full) = fs::canonicalize(path) {
        return Ok(full);
    }
    let mut tail = Vec::new();
    let mut cursor = path;
    loop {
        match fs::canonicalize(cursor) {
            Ok(mut base) => {
                for part in tail.iter().rev() {
                    base.push(part);
                }
                return Ok(base);
            }
            Err(_) => {
                let name = cursor
                    .file_name()
                    .ok_or_else(|| io::Error::other("no existing ancestor"))?;
                tail.push(name.to_owned());
                cursor = cursor
                    .parent()
                    .ok_or_else(|| io::Error::other("no existing ancestor"))?;
            }
        }
    }
}
