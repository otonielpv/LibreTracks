//! Native texts (file dialog titles and filters) in the language on screen.
//!
//! They come from the frontend's own translation files, embedded at build
//! time by `build.rs` (`apps/desktop/src/locales/*.json`, edited on Weblate),
//! so there is one set of strings for the whole app. The language is the one
//! the frontend reports (`set_ui_language`); English is the fallback for a
//! missing language or string.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

include!(concat!(env!("OUT_DIR"), "/ui_locales.rs"));

const SOURCE_LANGUAGE: &str = "en";

/// Parsed locale files, keyed by lowercase code (`en`, `es`, `pt-br`).
fn locales() -> &'static HashMap<String, Value> {
    static LOCALES: OnceLock<HashMap<String, Value>> = OnceLock::new();
    LOCALES.get_or_init(|| {
        UI_LOCALES
            .iter()
            .filter_map(|(code, json)| {
                let value = serde_json::from_str(json).ok()?;
                Some((code.to_ascii_lowercase(), value))
            })
            .collect()
    })
}

/// The available code that best matches `language`: exact (`pt-br`), else
/// the same base language (`pt-pt` → `pt-br`, `es-mx` → `es`).
fn resolve_language(language: &str) -> Option<&'static str> {
    let wanted = language.trim().to_ascii_lowercase().replace('_', "-");
    if wanted.is_empty() {
        return None;
    }
    let locales = locales();
    if let Some((code, _)) = locales.get_key_value(&wanted) {
        return Some(code.as_str());
    }
    let base = wanted.split('-').next().unwrap_or_default();
    if let Some((code, _)) = locales.get_key_value(base) {
        return Some(code.as_str());
    }
    locales
        .keys()
        .find(|code| code.split('-').next() == Some(base))
        .map(String::as_str)
}

fn lookup(language: &str, key: &str) -> Option<&'static str> {
    let mut node = locales().get(language)?;
    for part in key.split('.') {
        node = node.get(part)?;
    }
    node.as_str().filter(|text| !text.is_empty())
}

/// `key` in `language`, falling back to English and then to the key itself.
pub fn ui_text_in(language: Option<&str>, key: &str) -> String {
    language
        .and_then(resolve_language)
        .and_then(|code| lookup(code, key))
        .or_else(|| lookup(SOURCE_LANGUAGE, key))
        .unwrap_or(key)
        .to_string()
}

/// `key` in the language the frontend is showing.
pub fn ui_text(key: &str) -> String {
    ui_text_in(crate::infra::settings::displayed_ui_language().as_deref(), key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embeds_the_english_and_spanish_files() {
        assert!(locales().contains_key("en"));
        assert!(locales().contains_key("es"));
    }

    #[test]
    fn looks_up_nested_keys_in_the_requested_language() {
        assert_eq!(
            ui_text_in(Some("es"), "nativeDialogs.saveProjectAs"),
            "Guardar proyecto como"
        );
        assert_eq!(
            ui_text_in(Some("en"), "nativeDialogs.saveProjectAs"),
            "Save project as"
        );
    }

    #[test]
    fn matches_regional_variants_by_base_language() {
        assert_eq!(
            ui_text_in(Some("ES-mx"), "nativeDialogs.saveProjectAs"),
            "Guardar proyecto como"
        );
    }

    #[test]
    fn falls_back_to_english_then_to_the_key() {
        assert_eq!(
            ui_text_in(Some("xx"), "nativeDialogs.saveProjectAs"),
            "Save project as"
        );
        assert_eq!(ui_text_in(None, "nativeDialogs.saveProjectAs"), "Save project as");
        assert_eq!(ui_text_in(Some("es"), "nativeDialogs.nope"), "nativeDialogs.nope");
    }

    #[test]
    fn every_dialog_key_used_in_the_code_exists_in_english() {
        let source_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing = Vec::new();
        let mut stack = vec![source_dir];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().map_or(true, |ext| ext != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for chunk in text.split("ui_text(\"").skip(1) {
                    let key = chunk.split('"').next().unwrap_or_default();
                    if key.contains('.') && lookup(SOURCE_LANGUAGE, key).is_none() {
                        missing.push(format!("{}: {key}", path.display()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "keys missing from en.json: {missing:?}");
    }
}
