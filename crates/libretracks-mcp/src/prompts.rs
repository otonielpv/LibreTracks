//! MCP prompts (D17): ready-made starts for the usual jobs, so the model does
//! not have to guess the flow. Each one lists the tools it uses; a test makes
//! sure none of them is a tool that does not exist.

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
pub struct PromptArg {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Deserialize)]
pub struct PromptDef {
    pub name: String,
    pub title: String,
    pub description: String,
    pub arguments: Vec<PromptArg>,
    /// The tools the text tells the model to use (checked against the catalogue).
    pub tools: Vec<String>,
    pub text: String,
}

#[derive(Deserialize)]
struct PromptFile {
    prompts: Vec<PromptDef>,
}

pub fn builtin_prompts() -> &'static [PromptDef] {
    static PROMPTS: OnceLock<Vec<PromptDef>> = OnceLock::new();
    PROMPTS.get_or_init(|| {
        serde_json::from_str::<PromptFile>(include_str!("../prompts/prompts.json"))
            .map(|f| f.prompts)
            .unwrap_or_default()
    })
}

pub fn list() -> Value {
    json!({"prompts": builtin_prompts().iter().map(|p| json!({
        "name": p.name, "title": p.title, "description": p.description,
        "arguments": p.arguments.iter().map(|a| json!({
            "name": a.name, "description": a.description, "required": a.required,
        })).collect::<Vec<_>>(),
    })).collect::<Vec<_>>()})
}

/// `prompts/get`: the messages for a prompt with the user's arguments in.
/// Arguments are text the user typed: they go in as data.
pub fn get(params: &Value) -> Result<Value, String> {
    let name = params.get("name").and_then(Value::as_str).ok_or("prompts/get needs params.name")?;
    let prompt = builtin_prompts()
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| format!("Unknown prompt '{name}'"))?;
    let given = params.get("arguments").and_then(Value::as_object);
    let mut text = prompt.text.clone();
    for arg in &prompt.arguments {
        let value = given
            .and_then(|g| g.get(&arg.name))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let value = match (value, arg.required) {
            (Some(v), _) => v.to_string(),
            (None, true) => return Err(format!("Missing required argument '{}'", arg.name)),
            (None, false) => "(not given)".to_string(),
        };
        text = text.replace(&format!("{{{{{}}}}}", arg.name), &value);
    }
    Ok(json!({
        "description": prompt.description,
        "messages": [{"role": "user", "content": {"type": "text", "text": text}}],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_tools;

    // Plan mcp-server step 11, C5: no prompt points at a tool that is not there.
    #[test]
    fn every_tool_a_prompt_names_exists() {
        let tools: Vec<String> = builtin_tools().unwrap().into_iter().map(|t| t.name).collect();
        assert!(builtin_prompts().len() >= 6);
        for prompt in builtin_prompts() {
            for tool in &prompt.tools {
                assert!(tools.contains(tool), "prompt {} names a missing tool {tool}", prompt.name);
            }
            // The text really mentions the tools it lists.
            for tool in &prompt.tools {
                assert!(prompt.text.contains(tool.as_str()), "{} never uses {tool}", prompt.name);
            }
            // And every placeholder is an argument it declares.
            for placeholder in prompt.text.split("{{").skip(1).filter_map(|s| s.split("}}").next()) {
                assert!(prompt.arguments.iter().any(|a| a.name == placeholder), "{}: {placeholder}", prompt.name);
            }
        }
    }

    #[test]
    fn a_prompt_fills_its_arguments_and_asks_for_the_required_ones() {
        let got = get(&json!({"name": "prepare_song_from_stems", "arguments": {"song": "Way Maker", "folder": "D:/Stems"}})).unwrap();
        let text = got["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("Way Maker") && text.contains("D:/Stems") && !text.contains("{{"));
        assert!(get(&json!({"name": "prepare_song_from_stems", "arguments": {"song": "x"}})).is_err());
        let optional = get(&json!({"name": "prepare_rehearsal_setlist"})).unwrap();
        assert!(optional["messages"][0]["content"]["text"].as_str().unwrap().contains("(not given)"));
        assert!(get(&json!({"name": "nope"})).is_err());
        assert!(get(&json!({})).is_err());
    }

    #[test]
    fn the_list_has_titles_and_argument_descriptions() {
        let listed = list();
        let first = &listed["prompts"][0];
        assert!(first["title"].is_string() && first["arguments"][0]["description"].is_string());
    }
}
