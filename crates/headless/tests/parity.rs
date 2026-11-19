//! Parity check (docs/architecture.md §3.4): the committed
//! `ui/src/gen/tools.json` must be exactly the tool surface `Command`/`Query`
//! define — every variant is a tool, and every tool's doc-comment example is
//! a valid wire message. Run `scripts/gen-schema.sh` if this fails on
//! staleness.

use std::fs;
use std::path::PathBuf;

use rdaw_core::{Command, Query};
use serde_json::Value;

fn tools_json_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ui/src/gen/tools.json")
}

/// Variant wire names from a `schema_for!` enum schema, in declaration order.
fn variant_names(schema: &Value, tag: &str) -> Vec<String> {
    schema["oneOf"]
        .as_array()
        .expect("enum schema has oneOf")
        .iter()
        .map(|v| {
            v["properties"][tag]["const"]
                .as_str()
                .expect("variant tag is a const string")
                .to_owned()
        })
        .collect()
}

#[test]
fn every_command_and_query_is_a_valid_tool() {
    let path = tools_json_path();
    let tools_json: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "cannot read {}: {e} — run scripts/gen-schema.sh",
            path.display()
        )
    }))
    .expect("tools.json is valid JSON");
    assert_eq!(tools_json["version"], 1, "tools.json version must be 1");
    let tools = tools_json["tools"]
        .as_array()
        .expect("tools.json has a tools array");

    // The full variant set, commands first then queries, declaration order.
    let cmd_schema = serde_json::to_value(schemars::schema_for!(Command)).expect("Command schema");
    let query_schema = serde_json::to_value(schemars::schema_for!(Query)).expect("Query schema");
    let mut expected = variant_names(&cmd_schema, "cmd");
    expected.extend(variant_names(&query_schema, "query"));

    // (a) Unique names; the set equals all Command + Query variant names.
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("every tool has a name"))
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        names.len(),
        "duplicate tool names in tools.json"
    );
    assert_eq!(
        names, expected,
        "tools.json must list every Command variant then every Query variant, in declaration order"
    );

    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let kind = tool["kind"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: tool has no kind"));
        assert_eq!(
            tool["input_schema"]["type"], "object",
            "{name}: input_schema must be an object schema"
        );

        // (b) Non-empty description containing a JSON example after
        // "Example:".
        let desc = tool["description"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: tool has no description"));
        assert!(!desc.trim().is_empty(), "{name}: empty description");
        let example = desc
            .split_once("Example:")
            .unwrap_or_else(|| panic!("{name}: description has no 'Example:' JSON example"))
            .1
            .trim()
            .trim_matches('`')
            .trim();
        assert!(
            !example.is_empty(),
            "{name}: empty example after 'Example:'"
        );

        // (c) The example deserializes into Command/Query and its wire name
        // matches the tool name.
        match kind {
            "command" => {
                let cmd: Command = serde_json::from_str(example).unwrap_or_else(|e| {
                    panic!("{name}: example does not deserialize into Command: {e}")
                });
                assert_eq!(
                    cmd.name(),
                    name,
                    "{name}: example deserializes to a different command"
                );
            }
            "query" => {
                let query: Query = serde_json::from_str(example).unwrap_or_else(|e| {
                    panic!("{name}: example does not deserialize into Query: {e}")
                });
                assert_eq!(
                    query.name(),
                    name,
                    "{name}: example deserializes to a different query"
                );
            }
            other => panic!("{name}: unknown tool kind '{other}' (expected command|query)"),
        }
    }
}
