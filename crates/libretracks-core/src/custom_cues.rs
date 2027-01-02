//! Anuncios personalizados de la voz guía: cualquier WAV que el usuario meta
//! en una carpeta de cues aparece como una instrucción nueva, con el nombre
//! del archivo («subir_intensidad_fuerte.wav» → «Subir intensidad fuerte»).
//!
//! Dos carpetas:
//!   - la del usuario (`custom-cues` en los datos de la app), que sobrevive a
//!     las actualizaciones y vale para cualquier idioma;
//!   - la de cues del idioma activo dentro del paquete de voces
//!     (`voices/<idioma>/cues`): ahí cuenta todo WAV cuyo nombre NO sea el de
//!     un cue de serie («build.wav» sigue siendo «Sube intensidad»).
//!
//! Con el mismo nombre en las dos, gana la del usuario. Una marca guarda solo
//! el nombre (`Marker::cue_name`); el motor recibe la lista de archivos.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::model::MarkerKind;

/// Nombre de la carpeta del usuario dentro de los datos de la app.
pub const CUSTOM_CUES_DIR_NAME: &str = "custom-cues";

/// Nombres puestos a mano, en la carpeta del usuario: `{ archivo: nombre }`.
/// Renombrar un anuncio cambia esto y no el archivo, porque las marcas de
/// todas las sesiones lo buscan por el nombre del archivo.
const LABELS_FILE: &str = "labels.json";

fn read_labels(user_dir: &Path) -> BTreeMap<String, String> {
    std::fs::read(user_dir.join(LABELS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Cambia cómo se enseña un anuncio de la carpeta del usuario. Un nombre vacío
/// (o el que ya sale del archivo) quita el cambio.
pub fn set_custom_cue_label(user_dir: &Path, name: &str, label: &str) -> std::io::Result<()> {
    let mut labels = read_labels(user_dir);
    let label = label.trim();
    let changed = if label.is_empty() || label == custom_cue_label(name) {
        labels.remove(name).is_some()
    } else {
        labels.insert(name.to_string(), label.to_string()).as_deref() != Some(label)
    };
    if !changed {
        return Ok(());
    }
    // Escribir aparte y renombrar: un corte a medias no deja el archivo roto.
    let target = user_dir.join(LABELS_FILE);
    let partial = user_dir.join(format!("{LABELS_FILE}.tmp"));
    std::fs::write(&partial, serde_json::to_vec_pretty(&labels)?)?;
    std::fs::rename(&partial, &target)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomCueFile {
    /// Identidad del anuncio: el nombre del archivo sin `.wav`.
    pub name: String,
    /// Cómo se enseña: el nombre con espacios y la primera letra en mayúscula.
    pub label: String,
    pub path: PathBuf,
}

/// «subir_intensidad-fuerte» → «Subir intensidad fuerte».
pub fn custom_cue_label(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| c == '_' || c == '-' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect();
    let joined = words.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => name.to_string(),
    }
}

/// Si ese nombre es el de un cue de serie (su `MarkerKind` tiene grabación
/// propia): no es un anuncio personalizado.
fn is_builtin_cue_name(name: &str) -> bool {
    match serde_json::from_value::<MarkerKind>(serde_json::Value::String(name.to_string())) {
        Ok(MarkerKind::Custom | MarkerKind::CustomCue) | Err(_) => false,
        Ok(_) => true,
    }
}

fn wav_stem(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?;
    if !extension.eq_ignore_ascii_case("wav") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?.trim();
    (!stem.is_empty() && !stem.starts_with('.')).then(|| stem.to_string())
}

fn scan_dir(dir: &Path, skip_builtin: bool, out: &mut Vec<CustomCueFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = wav_stem(&path) else {
            continue;
        };
        if skip_builtin && is_builtin_cue_name(&name) {
            continue;
        }
        if out.iter().any(|cue| cue.name == name) {
            continue;
        }
        out.push(CustomCueFile {
            label: custom_cue_label(&name),
            name,
            path,
        });
    }
}

/// Los anuncios personalizados disponibles, ordenados por nombre. `user_dir`
/// primero (gana con el mismo nombre); luego los WAV desconocidos de
/// `<voices_dir>/<lang>/cues`.
pub fn scan_custom_cues(
    user_dir: Option<&Path>,
    voices_dir: Option<&Path>,
    lang: &str,
) -> Vec<CustomCueFile> {
    let mut cues = Vec::new();
    if let Some(dir) = user_dir {
        scan_dir(dir, false, &mut cues);
        let labels = read_labels(dir);
        for cue in &mut cues {
            if let Some(label) = labels.get(&cue.name) {
                cue.label = label.clone();
            }
        }
    }
    if let Some(voices) = voices_dir {
        if !lang.trim().is_empty() {
            scan_dir(&voices.join(lang).join("cues"), true, &mut cues);
        }
    }
    cues.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    cues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_name_becomes_the_instruction() {
        assert_eq!(custom_cue_label("subir_intensidad_fuerte"), "Subir intensidad fuerte");
        assert_eq!(custom_cue_label("todos-arriba"), "Todos arriba");
        assert_eq!(custom_cue_label("Ya"), "Ya");
        assert_eq!(custom_cue_label("ñandú_suave"), "Ñandú suave");
    }

    #[test]
    fn builtin_cue_files_are_not_custom() {
        assert!(is_builtin_cue_name("build"));
        assert!(is_builtin_cue_name("tempo_up"));
        assert!(!is_builtin_cue_name("subir_intensidad_fuerte"));
        assert!(!is_builtin_cue_name("custom"));
    }

    #[test]
    fn scans_the_user_folder_and_unknown_files_of_the_pack() {
        let root = std::env::temp_dir().join(format!(
            "lt-custom-cues-{}",
            std::process::id()
        ));
        let user = root.join("user");
        let pack_cues = root.join("voices").join("es").join("cues");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&pack_cues).unwrap();
        for (dir, file) in [
            (&user, "Todos_arriba.WAV"),
            (&user, "notas.txt"),
            (&pack_cues, "build.wav"),
            (&pack_cues, "subir_intensidad_fuerte.wav"),
            (&pack_cues, "Todos_arriba.wav"),
        ] {
            std::fs::write(dir.join(file), b"RIFF").unwrap();
        }

        let cues = scan_custom_cues(Some(&user), Some(&root.join("voices")), "es");
        let names: Vec<&str> = cues.iter().map(|cue| cue.name.as_str()).collect();
        assert_eq!(names, vec!["subir_intensidad_fuerte", "Todos_arriba"]);
        // Con el mismo nombre gana la carpeta del usuario.
        assert!(cues[1].path.starts_with(&user));
        assert_eq!(cues[0].label, "Subir intensidad fuerte");

        // Renombrar cambia cómo se enseña, nunca el nombre que busca la marca.
        set_custom_cue_label(&user, "Todos_arriba", "  Brazos arriba ").unwrap();
        let renamed = |label: &str| {
            scan_custom_cues(Some(&user), None, "")
                .iter()
                .any(|cue| cue.name == "Todos_arriba" && cue.label == label)
        };
        assert!(renamed("Brazos arriba"));
        set_custom_cue_label(&user, "Todos_arriba", "").unwrap();
        assert!(renamed("Todos arriba"));

        // Sin carpetas, ninguno.
        assert!(scan_custom_cues(None, None, "es").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
