use libretracks_mcp::builtin_tools;

// Plan mcp-server step 12, C2 (size and language of every tool description).
// Usage examples live in the prompts and workflows resources, not in each tool.
#[test]
fn tool_descriptions_are_short_english_and_named_consistently() {
    let tools = builtin_tools().unwrap();
    assert!(tools.len() >= 80);
    for tool in tools {
        assert!(
            tool.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "{} is not snake_case",
            tool.name
        );
        assert!(!tool.description.trim().is_empty(), "{} has no description", tool.name);
        assert!(tool.description.len() <= 500, "{} description is {} bytes", tool.name, tool.description.len());
        assert!(tool.description.is_ascii(), "{} description is not plain English/ASCII", tool.name);
        assert!(!tool.description.contains('\u{2014}'), "{} has a long dash", tool.name);
    }
}
