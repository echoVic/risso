//! Which tool results came from outside the workspace, and from where.
//!
//! The runtime marks the text of these results as data when the model reads
//! it. Shell output and workspace files are not covered: a command or a file
//! can hold anything, and marking them would mark everything.

use orca_core::external_content::ExternalSource;
use orca_core::tool_types::{ToolName, ToolRequest, ToolResult, ToolStatus};
use serde_json::Value;

/// Where `result` of the tool `name` came from, when it came from outside the
/// workspace: a web page or search, or anything an MCP server answered. Not
/// asked of a tool whose reply Risso writes itself (the registry knows which).
pub(crate) fn source_of(
    name: &ToolName,
    request: &ToolRequest,
    result: &ToolResult,
) -> Option<ExternalSource> {
    let arguments = request
        .raw_arguments
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .unwrap_or(Value::Null);
    let argument = |key: &str| arguments.get(key).and_then(Value::as_str);
    // A page or search results came back only with an output. Anything else
    // an MCP server answers counts, its errors included.
    let read = result.output.is_some();
    let answered = result.status != ToolStatus::Cancelled;
    let from_server = |server: Option<&str>| match server {
        Some(server) => format!("from MCP server {server}"),
        None => "from MCP servers".to_string(),
    };
    match name {
        ToolName::WebFetch if read => Some(ExternalSource::new("web_fetch", argument("url"))),
        ToolName::WebSearch if read => Some(ExternalSource::new("web_search", None)),
        ToolName::Mcp(tool) if answered => Some(ExternalSource::new(
            tool,
            Some(&from_server(orca_core::mcp_types::mcp_tool_server(tool))),
        )),
        ToolName::ListMcpResources | ToolName::ListMcpResourceTemplates if answered => Some(
            ExternalSource::new(name.as_str(), Some(&from_server(argument("server")))),
        ),
        ToolName::ReadMcpResource if answered => {
            let detail = match argument("uri") {
                Some(uri) => format!("{uri} {}", from_server(argument("server"))),
                None => from_server(argument("server")),
            };
            Some(ExternalSource::new(name.as_str(), Some(&detail)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orca_core::approval_types::ActionKind;

    fn request(name: ToolName, arguments: &str) -> ToolRequest {
        ToolRequest {
            id: "call".to_string(),
            name,
            action: ActionKind::Read,
            target: None,
            raw_arguments: Some(arguments.to_string()),
        }
    }

    fn label(name: ToolName, arguments: &str, result: fn(&ToolRequest) -> ToolResult) -> String {
        let request = request(name.clone(), arguments);
        source_of(&name, &request, &result(&request))
            .map(|source| source.label().to_string())
            .unwrap_or_default()
    }

    fn completed(request: &ToolRequest) -> ToolResult {
        ToolResult::completed(request, "text".to_string(), false)
    }

    fn failed(request: &ToolRequest) -> ToolResult {
        ToolResult::failed(request, "the server said no", None)
    }

    fn cancelled(request: &ToolRequest) -> ToolResult {
        ToolResult::cancelled(request, "cancelled", None)
    }

    #[test]
    fn anything_an_mcp_server_answers_names_the_server() {
        let tool = || ToolName::Mcp("mcp__github__search_issues".to_string());
        let expected = "mcp__github__search_issues from MCP server github";
        assert_eq!(label(tool(), "{}", completed), expected);
        assert_eq!(label(tool(), "{}", failed), expected);
        assert_eq!(label(tool(), "{}", cancelled), "");
        assert_eq!(
            label(
                ToolName::ReadMcpResource,
                r#"{"server":"notes","uri":"memo://a"}"#,
                completed
            ),
            "read_mcp_resource memo://a from MCP server notes"
        );
        assert_eq!(
            label(
                ToolName::ListMcpResources,
                r#"{"server":"notes"}"#,
                completed
            ),
            "list_mcp_resources from MCP server notes"
        );
        assert_eq!(
            label(ToolName::ListMcpResourceTemplates, "{}", completed),
            "list_mcp_resource_templates from MCP servers"
        );
    }

    #[test]
    fn a_tool_is_not_judged_by_a_name_like_risso_s_loader() {
        // Risso reserves load_tools only for a server it loads on demand; a
        // server loaded eagerly can have a tool of that name. The registry,
        // not the name, tells Risso's loader apart.
        let tool = ToolName::Mcp("mcp__catalog__load_tools".to_string());
        let expected = "mcp__catalog__load_tools from MCP server catalog";
        assert_eq!(label(tool.clone(), "{}", completed), expected);
        assert_eq!(label(tool, "{}", failed), expected);
    }
}
