use orca_core::approval_types::ActionKind;
use orca_core::external_config::ExternalToolConfig;
use orca_core::mcp_types::McpTool;
use orca_core::subagent_types::SubagentType;
use orca_mcp::McpRegistry;
use orca_tools::schema::{ToolPolicy, canonical_tool_definitions};

#[test]
fn tool_schema_preserves_canonical_definitions_across_agent_policies() {
    let mcp = McpRegistry::from_tools_for_test(vec![McpTool {
        server: "local".to_string(),
        name: "inspect".to_string(),
        schema_name: "mcp__local__inspect".to_string(),
        description: Some("Inspect with MCP".to_string()),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"],
            "additionalProperties": false
        }),
        read_only: false,
    }]);
    let external = ExternalToolConfig {
        name: "external_lookup".to_string(),
        description: "External lookup".to_string(),
        action_kind: ActionKind::Read,
        command: "true".to_string(),
        schema: serde_json::json!({
            "type": "object",
            "properties": { "query": { "type": "string" } },
            "required": ["query"],
            "additionalProperties": false
        }),
    };
    let registry = orca_tools::registry::tool_registry_with_mcp_and_external(
        Some(&mcp),
        std::slice::from_ref(&external),
    );

    let root = canonical_tool_definitions(&ToolPolicy::base(), &registry);
    let read_file = definition(&root, "read_file");
    assert!(
        read_file
            .description
            .contains("Read a file relative to the workspace root")
    );
    assert_eq!(
        read_file.input_schema["required"],
        serde_json::json!(["path"])
    );
    assert!(!read_file.strict_capable);
    assert!(definition(&root, "update_plan").strict_capable);
    assert!(!root.iter().any(|tool| tool.name == "update_goal"));

    let goal = canonical_tool_definitions(&ToolPolicy::goal(), &registry);
    assert!(goal.iter().any(|tool| tool.name == "get_goal"));
    assert!(goal.iter().any(|tool| tool.name == "create_goal"));
    assert!(goal.iter().any(|tool| tool.name == "update_goal"));

    let child = canonical_tool_definitions(
        &ToolPolicy::for_subagent(&SubagentType::CodeReviewer),
        &registry,
    );
    assert_eq!(definition(&child, "read_file"), read_file);
    assert!(child.iter().any(|tool| tool.name == "glob"));
    assert!(!child.iter().any(|tool| tool.name == "subagent"));
    assert!(!child.iter().any(|tool| tool.name == "mcp__local__inspect"));
    assert!(!child.iter().any(|tool| tool.name == "external_lookup"));
}

fn definition<'a>(
    definitions: &'a [orca_tools::schema::CanonicalToolDefinition],
    name: &str,
) -> &'a orca_tools::schema::CanonicalToolDefinition {
    definitions
        .iter()
        .find(|definition| definition.name == name)
        .unwrap_or_else(|| panic!("missing canonical definition {name}"))
}
