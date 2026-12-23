//! The tool catalogue shipped with the app: `tools/*.json`, embedded.

use crate::registry::{parse_tool_file, RegistryError, ToolDef};

/// Every tool file, in catalogue order. Add new groups here.
pub const TOOL_FILES: &[(&str, &str)] = &[
    ("read", include_str!("../tools/read.json")),
    ("session", include_str!("../tools/session.json")),
    ("structure", include_str!("../tools/structure.json")),
    ("mix", include_str!("../tools/mix.json")),
    ("charts", include_str!("../tools/charts.json")),
    ("cues", include_str!("../tools/cues.json")),
    ("cloud", include_str!("../tools/cloud.json")),
    ("transport", include_str!("../tools/transport.json")),
];

/// All tools of the catalogue, validated.
pub fn builtin_tools() -> Result<Vec<ToolDef>, RegistryError> {
    let mut all = Vec::new();
    for (file, source) in TOOL_FILES {
        let defs = parse_tool_file(source)
            .map_err(|error| RegistryError(format!("tools/{file}.json: {error}")))?;
        all.extend(defs);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn the_shipped_catalogue_is_valid_and_has_unique_names() {
        let tools = builtin_tools().expect("catalogue parses");
        let mut seen = HashSet::new();
        for tool in &tools {
            assert!(seen.insert(tool.name.clone()), "duplicate {}", tool.name);
            assert!(tool.description.len() <= 700, "{} description is long", tool.name);
        }
        assert!(tools.iter().any(|t| t.name == "get_session_overview"));
    }
}
