//! MCP resources (D17): what the assistant should know about LibreTracks
//! before touching anything. Static text kept in `resources/*.md`, so the
//! same words a person can read are the ones the model gets.

use serde_json::{json, Value};

/// The manual, also the source of the `get_manual` tool topics.
pub const MANUAL: &str = include_str!("../resources/manual.md");
const GLOSSARY: &str = include_str!("../resources/glossary.md");
const WORKFLOWS: &str = include_str!("../resources/workflows.md");

/// A resource is cut at this size: a few KB is the point, never a flood.
pub const MAX_RESOURCE_BYTES: usize = 32 * 1024;

pub struct ResourceDef {
    pub uri: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub text: &'static str,
}

pub fn builtin_resources() -> Vec<ResourceDef> {
    vec![
        ResourceDef {
            uri: "libretracks://manual",
            name: "manual",
            description: "Concepts: session, songs, sections, tracks, cues, lyrics and chords, time, what each tool set does.",
            text: MANUAL,
        },
        ResourceDef {
            uri: "libretracks://glossary",
            name: "glossary",
            description: "Short definitions of the words LibreTracks uses.",
            text: GLOSSARY,
        },
        ResourceDef {
            uri: "libretracks://workflows",
            name: "workflows",
            description: "The usual order of tools for building a set, preparing a song, lyrics, cues and mixing.",
            text: WORKFLOWS,
        },
    ]
}

pub fn list() -> Value {
    json!({"resources": builtin_resources().iter().map(|r| json!({
        "uri": r.uri, "name": r.name, "description": r.description, "mimeType": "text/markdown",
    })).collect::<Vec<_>>()})
}

fn capped(text: &str) -> String {
    if text.len() <= MAX_RESOURCE_BYTES {
        return text.to_string();
    }
    let mut cut = MAX_RESOURCE_BYTES;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}\n\n[cut: the resource is longer than {} KB]", &text[..cut], MAX_RESOURCE_BYTES / 1024)
}

/// The contents of one resource, or `None` for an unknown address.
pub fn read(uri: &str) -> Option<Value> {
    builtin_resources().into_iter().find(|r| r.uri == uri).map(|r| {
        json!({"contents": [{"uri": r.uri, "mimeType": "text/markdown", "text": capped(r.text)}]})
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Plan mcp-server step 11, C4.
    #[test]
    fn the_resources_are_listed_read_and_capped() {
        let listed = list();
        let uris: Vec<&str> = listed["resources"].as_array().unwrap().iter().filter_map(|r| r["uri"].as_str()).collect();
        assert_eq!(uris, ["libretracks://manual", "libretracks://glossary", "libretracks://workflows"]);
        for uri in uris {
            let read = read(uri).expect(uri);
            let text = read["contents"][0]["text"].as_str().unwrap();
            assert!(!text.is_empty() && text.len() <= MAX_RESOURCE_BYTES + 100, "{uri}");
        }
        assert!(read("libretracks://nope").is_none());
        // Short on purpose: a few KB each.
        for r in builtin_resources() {
            assert!(r.text.len() < 8 * 1024, "{} is {} bytes", r.uri, r.text.len());
        }
    }

    #[test]
    fn a_long_text_is_cut_on_a_character_boundary() {
        let long = "é".repeat(MAX_RESOURCE_BYTES);
        let cut = capped(&long);
        assert!(cut.len() < long.len() && cut.contains("[cut"));
        assert_eq!(capped("short"), "short");
    }
}
