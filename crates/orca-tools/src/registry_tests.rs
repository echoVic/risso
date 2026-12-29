fn spill_session_context<'a>(workspace: &'a Path, spill: &'a Path) -> ToolContext<'a> {
    ToolContext::new(workspace).with_spill_directory(Some(spill))
}

fn spill_request(id: &str, name: ToolName, args: Value) -> ToolRequest {
    ToolRequest {
        id: id.to_owned(),
        name,
        action: ActionKind::Read,
        target: None,
        raw_arguments: Some(args.to_string()),
    }
}

fn mcp_spill_result(ctx: ToolContext<'_>, text: &str) -> ToolResult {
    use orca_core::mcp_types::{McpResource, McpResourceContent, ReadResourceResult};
    let uri = "memo://orca/result";
    let server = "notes";
    let mcp = McpRegistry::from_static_resources_for_test(
        vec![McpResource {
            server: server.into(),
            uri: uri.into(),
            name: "Result".into(),
            description: None,
            mime_type: None,
        }],
        std::collections::HashMap::from([(
            (server.into(), uri.into()),
            ReadResourceResult {
                contents: vec![McpResourceContent {
                    uri: uri.into(),
                    mime_type: None,
                    text: Some(text.into()),
                    blob: None,
                }],
            },
        )]),
    );
    default_tool_registry().execute(
        &spill_request(
            "mcp-result",
            ToolName::ReadMcpResource,
            json!({"server": server, "uri": uri}),
        ),
        &ctx.with_mcp(&mcp),
    )
}

#[test]
fn a_large_mcp_result_is_saved_and_pointed_to() {
    let cwd = crate::workspace_tempdir().unwrap();
    let session = crate::workspace_tempdir().unwrap();
    let spill = session.path().join("spill");
    let text = format!("FIRST\n{}\nLAST", " hello".repeat(34_000));
    let original = mcp_spill_result(ToolContext::new(cwd.path()), &text)
        .output
        .unwrap();
    let result = mcp_spill_result(spill_session_context(cwd.path(), &spill), &text);
    let output = result.output.unwrap();
    let file = spill.join("mcp-result.txt");
    assert!(file.is_file());
    let (preview, notice) = output.rsplit_once("\n\n").unwrap();
    let (head, tail) = preview.split_once("\n\n").unwrap();
    assert!(head.contains("FIRST"));
    assert!(tail.contains("LAST"));
    assert_eq!(
        notice,
        format!(
            "[{} bytes omitted. The full result is saved at {}; read it with read_file using unit=bytes, offset and limit, or search it with grep.]",
            original.len() - head.len() - tail.len(),
            file.display()
        )
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn a_storage_failure_keeps_the_original_result() {
    let cwd = crate::workspace_tempdir().unwrap();
    let session = crate::workspace_tempdir().unwrap();
    let blocked = session.path().join("blocked");
    std::fs::write(&blocked, "occupied").unwrap();
    let text = " word".repeat(13_000);
    let normal = mcp_spill_result(ToolContext::new(cwd.path()), &text);
    let failed = mcp_spill_result(
        spill_session_context(cwd.path(), &blocked.join("spill")),
        &text,
    );
    assert_eq!(failed.output, normal.output);
    assert_eq!(failed.truncated, normal.truncated);
    let stored = mcp_spill_result(
        spill_session_context(cwd.path(), &session.path().join("spill")),
        &text,
    );
    assert!(stored.truncated);
}

#[cfg(unix)]
fn spill_read(name: ToolName, args: Value, cwd: &Path, spill: &Path) -> ToolResult {
    default_tool_registry().execute(
        &spill_request("read", name, args),
        &spill_session_context(cwd, spill),
    )
}

#[cfg(unix)]
#[test]
fn a_symlink_in_the_spill_dir_is_refused() {
    let cwd = crate::workspace_tempdir().unwrap();
    let spill = crate::workspace_tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    let link = spill.path().join("link.txt");
    let regular = spill.path().join("regular.txt");
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    std::fs::write(&regular, "needle").unwrap();
    for (name, refused_args, allowed_args) in [
        (
            ToolName::ReadFile,
            json!({"path": link}),
            json!({"path": regular}),
        ),
        (
            ToolName::Grep,
            json!({"path": link, "pattern": "needle"}),
            json!({"path": regular, "pattern": "needle"}),
        ),
    ] {
        let refused = spill_read(name.clone(), refused_args, cwd.path(), spill.path());
        assert_eq!(refused.status, ToolStatus::Failed, "{refused:?}");
        assert!(
            refused
                .error
                .as_deref()
                .unwrap()
                .contains("escapes workspace")
        );
        let allowed = spill_read(name, allowed_args, cwd.path(), spill.path());
        assert_eq!(allowed.status, ToolStatus::Completed, "{allowed:?}");
    }
}

#[cfg(unix)]
#[test]
fn spill_reads_and_writes_refuse_a_linked_ancestor() {
    let cwd = crate::workspace_tempdir().unwrap();
    let root = crate::workspace_tempdir().unwrap();
    let outside = root.path().join("outside");
    let outside_spill = outside.join("session/spill");
    std::fs::create_dir_all(&outside_spill).unwrap();
    std::fs::write(outside_spill.join("call.txt"), "needle").unwrap();
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&outside, &alias).unwrap();
    let spill = alias.join("session/spill");
    let file = spill.join("call.txt");
    for (name, args) in [
        (ToolName::ReadFile, json!({"path": file})),
        (ToolName::Grep, json!({"path": file, "pattern": "needle"})),
    ] {
        let result = spill_read(name, args, cwd.path(), &spill);
        assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
    }
    mcp_spill_result(
        spill_session_context(cwd.path(), &spill),
        &" hello".repeat(34_000),
    );
    assert!(!outside_spill.join("mcp-result.txt").exists());
}

#[test]
fn computer_description_keeps_named_apps_in_the_gui_and_stays_short() {
    let registry = default_tool_registry();
    let spec = registry.get("computer").expect("computer").spec();
    let description = spec.description.as_str();
    for phrase in [
        "when the user names an app, do the work in that app",
        "cannot reach apps from Risso's sandbox; use launch_app",
        "If actions on an app keep failing, stop and tell the user",
        "Windows the user already had open are theirs",
    ] {
        assert!(description.contains(phrase), "{phrase}");
    }
    // The previous description was 728 characters; the reliability work
    // allowed about 300 more and the user's-windows sentence about 200.
    assert!(
        description.chars().count() <= 1_210,
        "{}",
        description.chars().count()
    );
    let parameters = serde_json::to_value(&spec.input_schema).unwrap();
    let keys = parameters["properties"]["keys"]["description"]
        .as_str()
        .unwrap();
    assert!(keys.contains(r#"["shift", "right"]"#), "{keys}");
}

fn memory_tool_description(name: &str) -> String {
    let registry = tool_registry_with_memory(None, &[], false, Default::default(), true);
    let spec = registry.get(name).expect("memory tool").spec();
    spec.description.clone()
}

#[test]
fn memory_read_description_explains_keywords_separated_by_spaces() {
    let description = memory_tool_description("memory_read");
    for phrase in [
        "query is keywords separated by spaces",
        "entries whose name, description or body contains any of the keywords, ignoring case, those with more of them first",
        "Separate keywords with spaces in Chinese too: a run of characters without spaces is matched as one string.",
    ] {
        assert!(description.contains(phrase), "{phrase}");
    }
    // The description was 313 characters before query took several words.
    assert!(
        description.chars().count() <= 520,
        "{}",
        description.chars().count()
    );
}

#[test]
fn history_search_is_a_read_only_tool_offered_with_memory() {
    let registry = tool_registry_with_memory(None, &[], false, Default::default(), true);
    let spec = registry
        .get("history_search")
        .expect("history_search")
        .spec();
    assert_eq!(spec.name, ToolName::HistorySearch);
    assert!(spec.capabilities.is_read_only());
    assert_eq!(spec.capabilities.action_kind(), ActionKind::Read);
    assert_eq!(
        spec.input_schema,
        json!({"type":"object","properties":{
            "query":{"type":"string","minLength":1},
            "scope":{"type":"string","enum":["project","all"]},
            "session_id":{"type":"string","minLength":1}},
            "required":["query"],"additionalProperties":false})
    );
    let description = memory_tool_description("history_search");
    for phrase in [
        "Search your earlier conversations with the person",
        "query is keywords separated by spaces",
        "those with more of them first, then the newest",
        "Separate keywords with spaces in Chinese too: a run of characters without spaces is matched as one string.",
        r#"scope "project" (the default)"#,
        "pass its session_id",
        "Tool results and the current conversation are not searched.",
    ] {
        assert!(description.contains(phrase), "{phrase}");
    }
    assert!(
        description.chars().count() <= 820,
        "{}",
        description.chars().count()
    );
    let without_memory = tool_registry_with_memory(None, &[], false, Default::default(), false);
    assert!(without_memory.get("history_search").is_none());
    let external = ExternalTool::new(ExternalToolConfig {
        name: "history_search".to_string(),
        description: "a user tool".to_string(),
        action_kind: ActionKind::Read,
        command: "printf found".to_string(),
        schema: json!({}),
    });
    assert_eq!(
        external.spec.name,
        ToolName::External("history_search".into())
    );
}

#[test]
fn memory_write_description_asks_for_the_rule_in_the_description() {
    let description = memory_tool_description("memory_write");
    for phrase in [
        "description (one line, at most 120 characters)",
        "Later conversations see only the description unless they read the entry, so make it the fact or rule itself (what to do or not do), not its topic.",
        "After a change, say in one short sentence of your reply what you remembered and how it helps next time.",
    ] {
        assert!(description.contains(phrase), "{phrase}");
    }
    // The description was 1,546 characters before that sentence; keep it about as long.
    assert!(
        description.chars().count() <= 1_660,
        "{}",
        description.chars().count()
    );
}

#[test]
fn computer_type_schema_exposes_literal_input_rules_to_the_model() {
    let registry = default_tool_registry();
    let spec = registry.get("computer").expect("computer").spec();
    let parameters = serde_json::to_value(&spec.input_schema).unwrap();
    assert_eq!(
        parameters["properties"]["text"]["description"],
        "Insert text only at the target or current focus. An already-focused element target keeps its selection, so selected text is replaced; an element that was not focused receives text at the end of its content. Tab, newline and return are inserted only in multi-line text areas, otherwise use key. Other control characters, including macOS function-key characters, are refused."
    );
}

#[test]
fn computer_tool_has_the_direct_conservative_contract() {
    let registry = default_tool_registry();
    let resolved = registry.resolve("computer").expect("computer tool");
    let spec = resolved.tool.spec();
    assert_eq!(
        spec.capabilities,
        CapabilitySet::new(vec![ToolCapability::ComputerUse])
    );
    assert_eq!(spec.exposure, ToolExposure::Direct);
    assert_eq!(spec.renderer, RendererHint::State);
    assert!(
        !resolved
            .tool
            .is_concurrent_safe(&request(ToolName::Computer, "{}"))
    );
    assert_eq!(spec.interrupt_semantics, CONSERVATIVE_WAIT.interrupt);
    assert_eq!(spec.replay_semantics, CONSERVATIVE_WAIT.replay);
    assert_eq!(
        spec.input_schema["properties"]["action"]["enum"],
        json!([
            "list_apps",
            "launch_app",
            "observe",
            "click",
            "type",
            "key",
            "scroll"
        ])
    );
    let result = registry.execute(
        &request(ToolName::Computer, r#"{"action":"list_apps"}"#),
        &ToolContext::new(Path::new("/")),
    );
    assert_eq!(
        result.error.as_deref(),
        Some("computer is handled by the runtime")
    );
}

use super::*;
use orca_core::tool_types::ToolStatus;
use orca_mcp::transport::McpTransport;

#[test]
fn mcp_cancellation_mapping_requires_exact_error_and_observation() {
    let request = request(ToolName::Mcp("mcp__docs__search".to_string()), "{}");

    let cancelled =
        mcp_call_result_to_tool_result(&request, Err(MCP_TOOL_CALL_CANCELLED.to_string()), true);
    assert_eq!(
        cancelled.status,
        orca_core::tool_types::ToolStatus::Cancelled
    );
    assert_eq!(
        cancelled.kind,
        orca_core::tool_types::ToolResultKind::Cancelled
    );

    for (error, cancellation_observed) in [
        (MCP_TOOL_CALL_CANCELLED, false),
        ("remote error: MCP tool call cancelled", true),
        ("MCP tool call cancelled after response", true),
    ] {
        let result =
            mcp_call_result_to_tool_result(&request, Err(error.to_string()), cancellation_observed);
        assert_eq!(
            result.status,
            orca_core::tool_types::ToolStatus::Failed,
            "error={error:?}, cancellation_observed={cancellation_observed}"
        );
    }
}

/// A tiny, valid 1x1 PNG (base64-encoded). Per `orca_core::tool_images`'s
/// own note, each module that needs a sample image defines its own
/// constant rather than reuse one across crates.
const BASE64_1X1_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

#[test]
fn an_mcp_result_with_images_completes_with_them() {
    let request = request(ToolName::Mcp("mcp__screen__capture".to_string()), "{}");
    let image = orca_core::tool_images::tool_image("image/png", BASE64_1X1_PNG.to_string())
        .expect("sample image");

    let success = mcp_call_result_to_tool_result(
        &request,
        Ok(McpCallOutput {
            output: "screenshot taken\n[1 image attached]".to_string(),
            images: vec![image.clone()],
            is_error: false,
        }),
        false,
    );
    assert_eq!(success.status, orca_core::tool_types::ToolStatus::Completed);
    assert_eq!(success.images.len(), 1);

    let failed = mcp_call_result_to_tool_result(
        &request,
        Ok(McpCallOutput {
            output: "boom\n[1 image attached]".to_string(),
            images: vec![image],
            is_error: true,
        }),
        false,
    );
    assert_eq!(failed.status, orca_core::tool_types::ToolStatus::Failed);
    assert_eq!(failed.images.len(), 1);
}

#[test]
fn a_read_only_mcp_tool_is_a_read_action() {
    let read_only = McpProxyTool::new(McpTool {
        server: "docs".to_string(),
        name: "search".to_string(),
        schema_name: "mcp__docs__search".to_string(),
        description: Some("search docs".to_string()),
        input_schema: json!({"type": "object", "properties": {}}),
        read_only: true,
    });
    assert_eq!(read_only.action_kind(), ActionKind::Read);

    let write = McpProxyTool::new(McpTool {
        server: "docs".to_string(),
        name: "search".to_string(),
        schema_name: "mcp__docs__search".to_string(),
        description: Some("search docs".to_string()),
        input_schema: json!({"type": "object", "properties": {}}),
        read_only: false,
    });
    assert_eq!(write.action_kind(), ActionKind::Write);
}

#[test]
fn billed_tools_stay_outside_the_read_batch() {
    for (name, arguments) in [
        (ToolName::WebSearch, r#"{"query":"rust"}"#),
        (ToolName::WebFetch, r#"{"url":"https://example.com/"}"#),
        (ToolName::ReadDocument, r#"{"path":"report.pdf"}"#),
    ] {
        let request = ToolRequest {
            id: "billed".to_string(),
            name: name.clone(),
            action: ActionKind::Read,
            target: None,
            raw_arguments: Some(arguments.to_string()),
        };

        assert!(
            !crate::tool_is_available_readonly_concurrent(&request),
            "{}: the runtime charges tool fees only on the normal dispatch path; charge the read batch before batching this tool",
            name.as_str()
        );
    }
}

#[test]
fn read_document_is_a_network_tool_outside_the_read_batch() {
    // Network is what makes plan mode refuse it and suggest mode ask, as
    // for web_search's DeepSeek backend.
    let request = ToolRequest {
        id: "read-1".to_string(),
        name: ToolName::ReadDocument,
        action: ActionKind::Read,
        target: None,
        raw_arguments: Some(r#"{"path":"report.pdf"}"#.to_string()),
    };
    let registry = default_tool_registry();
    let tool = registry
        .resolve("read_document")
        .expect("read_document tool");

    assert_eq!(crate::canonical_action_kind(&request), ActionKind::Network);
    assert!(!crate::tool_is_available_readonly_concurrent(&request));
    assert_eq!(
        tool.spec.interrupt_semantics,
        InterruptSemantics::CooperativeCancel
    );
    let normalized =
        crate::schema::normalize_tool_request(&registry, &request).expect("normalized request");
    assert_eq!(normalized.action, ActionKind::Network);
    assert_eq!(normalized.target.as_deref(), Some("report.pdf"));
}

#[test]
fn web_search_schema_exposes_fresh_days() {
    let registry = default_tool_registry();
    let web_search = registry.resolve("web_search").expect("web search tool");
    let properties = &web_search.spec.input_schema["properties"];

    assert_eq!(properties["fresh_days"]["type"], "integer");
    assert!(properties.get("freshness").is_none());
}

#[test]
fn registry_control_semantics_are_conservative_by_resolved_identity() {
    let registry = default_tool_registry();

    let bash = registry.resolve("bash").expect("bash tool");
    assert_eq!(
        bash.spec.interrupt_semantics,
        InterruptSemantics::CooperativeCancel
    );
    assert_eq!(
        bash.spec.replay_semantics,
        ReplaySemantics::IndeterminateAfterStart
    );

    for name in [
        "read_file",
        "list_files",
        "glob",
        "grep",
        "git_status",
        "task_list",
        "workflow_read_messages",
        "workflow_list_tasks",
        "get_goal",
        "list_skills",
        "read_skill",
    ] {
        let resolved = registry.resolve(name).expect("local read tool");
        assert_eq!(
            resolved.spec.interrupt_semantics,
            InterruptSemantics::WaitForTerminal,
            "{name} interrupt policy"
        );
        assert_eq!(
            resolved.spec.replay_semantics,
            ReplaySemantics::SafeToRetry,
            "{name} replay policy"
        );
    }

    let web_search = registry.resolve("web_search").expect("web search tool");
    assert_eq!(
        web_search.spec.interrupt_semantics,
        InterruptSemantics::CooperativeCancel
    );
    assert_eq!(
        web_search.spec.replay_semantics,
        ReplaySemantics::IndeterminateAfterStart
    );

    for name in [
        "write_file",
        "subagent",
        "request_permissions",
        "ask_user_question",
        "list_mcp_resources",
        "read_mcp_resource",
    ] {
        let resolved = registry.resolve(name).expect("conservative tool");
        assert_eq!(
            resolved.spec.replay_semantics,
            ReplaySemantics::IndeterminateAfterStart,
            "{name} replay policy"
        );
    }

    let external = ExternalTool::new(ExternalToolConfig {
        name: "inspect_remote".to_string(),
        description: "external read-like tool".to_string(),
        action_kind: ActionKind::Read,
        command: "printf inspected".to_string(),
        schema: json!({}),
    });
    assert_eq!(
        external.spec.interrupt_semantics,
        InterruptSemantics::CooperativeCancel
    );
    assert_eq!(
        external.spec.replay_semantics,
        ReplaySemantics::IndeterminateAfterStart
    );

    let mcp = McpProxyTool::new(McpTool {
        server: "docs".to_string(),
        name: "search".to_string(),
        schema_name: "mcp__docs__search".to_string(),
        description: Some("search docs".to_string()),
        input_schema: json!({"type": "object", "properties": {}}),
        read_only: false,
    });
    assert_eq!(
        mcp.spec.interrupt_semantics,
        InterruptSemantics::CooperativeCancel
    );
    assert_eq!(
        mcp.spec.replay_semantics,
        ReplaySemantics::IndeterminateAfterStart
    );

    assert!(
        registry.iter().all(|tool| {
            tool.spec().interrupt_semantics != InterruptSemantics::DetachAndObserve
        })
    );
    assert!(registry.iter().all(|tool| {
        tool.spec().replay_semantics != ReplaySemantics::SafeToRetry
            || tool.spec().capabilities.is_read_only()
    }));

    let mut safe_to_retry = registry
        .iter()
        .filter(|tool| tool.spec().replay_semantics == ReplaySemantics::SafeToRetry)
        .map(|tool| tool.name())
        .collect::<Vec<_>>();
    safe_to_retry.sort_unstable();
    assert_eq!(
        safe_to_retry,
        [
            "get_goal",
            "git_status",
            "glob",
            "grep",
            "list_skills",
            "read_file",
            "read_skill",
            "task_list",
            "task_read_output",
            "task_wait",
            "workflow_list_tasks",
            "workflow_read_messages",
        ]
    );
}

fn request(name: ToolName, raw_arguments: &str) -> ToolRequest {
    ToolRequest {
        id: "call-1".to_string(),
        name,
        action: ActionKind::Read,
        target: None,
        raw_arguments: Some(raw_arguments.to_string()),
    }
}

/// `git_status` runs where the runtime decides: in the session's sandbox
/// when its commands get one. A caller that bypassed the runtime gets a
/// refusal, as for `bash`, instead of git run on the host.
#[test]
fn git_status_is_refused_outside_the_runtime() {
    let repo = tempfile::tempdir().unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo.path())
        .status()
        .expect("git init");
    assert!(init.success());

    let result = default_tool_registry().execute(
        &request(ToolName::GitStatus, "{}"),
        &ToolContext::new(repo.path()),
    );

    assert_eq!(result.status, orca_core::tool_types::ToolStatus::Failed);
    assert_eq!(
        result.error.as_deref(),
        Some("git_status must be executed by the runtime")
    );
}

#[test]
fn registry_rejects_arguments_that_do_not_match_tool_schema() {
    let registry = default_tool_registry();
    let result = registry.execute(
        &request(
            ToolName::UpdatePlan,
            r#"{"plan":[{"completed":"Inspect references"}]}"#,
        ),
        &ToolContext::new(Path::new(".")),
    );

    assert_eq!(result.status, orca_core::tool_types::ToolStatus::Failed);
    assert!(
        result
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("tool arguments failed schema validation"),
        "error={:?}",
        result.error
    );
}

#[test]
fn update_goal_schema_accepts_structured_evidence_and_blocker() {
    validate_tool_request(
        default_tool_registry(),
        &request(
            ToolName::UpdateGoal,
            r#"{
                    "status":"blocked",
                    "reason":"waiting for a credential",
                    "evidence":[{
                        "kind":"observation",
                        "summary":"credential lookup returned no value",
                        "target":"DEEPSEEK_API_KEY"
                    }],
                    "blocker":{
                        "kind":"missing_authority",
                        "summary":"the user must provide a credential"
                    }
                }"#,
        ),
    )
    .expect("structured terminal evidence must match advertised schema");
}

#[test]
fn list_files_accepts_a_path_without_a_pattern_in_validation_and_execution() {
    let registry = default_tool_registry();
    let workspace = crate::workspace_tempdir().unwrap();
    let dir = workspace.path().join("dir");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("notes.txt"), "").unwrap();
    let ctx = ToolContext::new(workspace.path());

    for args in [r#"{"path":"dir"}"#, r#"{"path":"dir","pattern":"*"}"#] {
        let mut list = request(ToolName::ListFiles, args);
        list.target = Some("dir".into());
        let validation = validate_tool_request(registry, &list);
        let result = registry.execute(&list, &ctx);
        assert_eq!(validation, Ok(()), "{args}: {result:?}");
        assert_eq!(
            result.output.as_deref(),
            Some("notes.txt"),
            "{args}: {result:?}"
        );
    }

    for args in [r#"{"path":42}"#, r#"{"path":"dir","extra":true}"#] {
        let list = request(ToolName::ListFiles, args);
        assert!(validate_tool_request(registry, &list).is_err(), "{args}");
        assert_eq!(
            registry.execute(&list, &ctx).kind,
            orca_core::tool_types::ToolResultKind::InvalidInput,
            "{args}"
        );
    }
    let glob = request(ToolName::Glob, r#"{"path":"dir"}"#);
    assert!(validate_tool_request(registry, &glob).is_err());
}

#[test]
fn registry_rejects_glob_arguments_that_match_no_any_of_branch() {
    let registry = default_tool_registry();
    let result = validate_tool_request(registry, &request(ToolName::Glob, r#"{"mode":"fuzzy"}"#));

    assert!(
        result
            .expect_err("anyOf should reject missing query")
            .contains("expected at least one anyOf schema to match"),
    );
}

#[test]
fn update_plan_accepts_null_explanation() {
    // DeepSeek strict mode forces `explanation` to always be emitted,
    // sometimes as null; the base schema must accept that shape too.
    let registry = default_tool_registry();
    validate_tool_request(
        registry,
        &request(
            ToolName::UpdatePlan,
            r#"{"explanation":null,"plan":[{"step":"a","status":"pending"}]}"#,
        ),
    )
    .expect("null explanation must validate");
}

#[test]
fn validation_errors_teach_allowed_and_required_properties() {
    let registry = default_tool_registry();

    let unexpected = validate_tool_request(
        registry,
        &request(
            ToolName::UpdatePlan,
            r#"{"plan":[{"status":"completed","step":"a","extra":true}]}"#,
        ),
    )
    .expect_err("unexpected property must be rejected");
    assert!(
        unexpected.contains(r#"unexpected property "extra" (allowed: "status", "step")"#),
        "error should list allowed properties: {unexpected}"
    );

    let missing = validate_tool_request(
        registry,
        &request(ToolName::UpdatePlan, r#"{"plan":[{"step":"a"}]}"#),
    )
    .expect_err("missing status must be rejected");
    assert!(
        missing.contains(r#"missing required property "status" (required: "status", "step")"#),
        "error should list required properties: {missing}"
    );
}

#[test]
fn optional_nulls_are_omitted_only_for_builtin_arguments_that_reject_null() {
    let mut registry = tool_registry_for_session(
        None,
        &[],
        false,
        orca_core::config::AlarmsConfig {
            interactive: true,
            ..Default::default()
        },
    );
    let schema = json!({"type":"object", "properties":{"offset":{"type":"integer"}}});
    registry.register(McpProxyTool::new(McpTool {
        server: "docs".into(),
        name: "search".into(),
        schema_name: "mcp__docs__search".into(),
        description: None,
        input_schema: schema.clone(),
        read_only: true,
    }));
    // apply_patch is off here. request_user_input maps to a built-in
    // ToolName even though this session registers an external executor.
    for name in ["lookup", "apply_patch", "request_user_input"] {
        registry.register(ExternalTool::new(ExternalToolConfig {
            name: name.into(),
            description: "Check an offset".into(),
            action_kind: ActionKind::Read,
            command: "lookup".into(),
            schema: schema.clone(),
        }));
    }
    let normalize = |name, args| {
        crate::schema::normalize_tool_request(&registry, &request(name, args)).unwrap()
    };

    // An explicit null removes a schedule's model pin. The optional mode
    // has no such meaning, and its enum accepts only strings.
    let schedule = normalize(
        ToolName::Schedule,
        r#"{"action":"update","model":null,"mode":null}"#,
    );
    assert_eq!(
        parse_arguments(&schedule).unwrap(),
        json!({"action":"update", "model":null})
    );
    validate_tool_request(&registry, &schedule).unwrap();

    for name in [
        ToolName::Mcp("mcp__docs__search".into()),
        ToolName::External("lookup".into()),
        ToolName::plain("apply_patch"),
        ToolName::RequestUserInput,
    ] {
        let args = r#"{ "offset": null }"#;
        let call = normalize(name, args);
        assert_eq!(call.raw_arguments.as_deref(), Some(args), "{:?}", call.name);
        assert_eq!(
            validate_tool_request(&registry, &call).unwrap_err(),
            "$.offset: expected integer, got null"
        );
    }

    let bad_path = normalize(
        ToolName::ReadFile,
        r#"{"path":null,"offset":null,"unknown":null}"#,
    );
    assert_eq!(
        parse_arguments(&bad_path).unwrap(),
        json!({"path":null,"unknown":null})
    );
    assert!(
        validate_tool_request(&registry, &bad_path)
            .unwrap_err()
            .contains("unexpected property")
    );
    let required = normalize(ToolName::ReadFile, r#"{"path":null}"#);
    assert_eq!(
        validate_tool_request(&registry, &required).unwrap_err(),
        "$.path: expected string, got null"
    );
    let nested = normalize(
        ToolName::Schedule,
        r#"{"action":"update","at":{"time":"09:30","days":null}}"#,
    );
    assert!(
        validate_tool_request(&registry, &nested)
            .unwrap_err()
            .contains("$.at.days")
    );
}

#[test]
fn registry_omits_null_read_options_even_for_direct_calls() {
    let registry = default_tool_registry();
    let workspace = crate::workspace_tempdir().unwrap();
    std::fs::write(workspace.path().join("note"), "line one\nline two").unwrap();
    let read = request(
        ToolName::ReadFile,
        r#"{"path":"note","offset":null,"limit":null,"unit":null}"#,
    );
    validate_tool_request(registry, &read).unwrap();
    let result = registry.execute(&read, &ToolContext::new(workspace.path()));
    assert_eq!(
        result.output.as_deref(),
        Some("line one\nline two"),
        "{result:?}"
    );
}

#[test]
fn glob_accepts_null_mode_with_a_pattern_including_all_strict_fields() {
    let registry = default_tool_registry();
    let glob = request(
        ToolName::Glob,
        r#"{"mode":null,"pattern":"*","query":null,"path":null,"offset":null,"head_limit":null}"#,
    );
    validate_tool_request(registry, &glob).unwrap();
    let missing = request(ToolName::Glob, r#"{"mode":null,"query":"file"}"#);
    assert!(validate_tool_request(registry, &missing).is_err());
}

#[test]
fn validator_null_branch_only_accepts_null() {
    let registry = default_tool_registry();
    let check = |args| validate_tool_request(registry, &request(ToolName::Glob, args));
    let error = check(r#"{"pattern":"*","path":5}"#).unwrap_err();
    assert!(
        error.contains("$.path: expected null, got number"),
        "{error}"
    );
    check(r#"{"pattern":"*","head_limit":null}"#).unwrap();
    check(r#"{"pattern":"*","head_limit":10}"#).unwrap();
    let error = check(r#"{"pattern":"*","head_limit":"abc"}"#).unwrap_err();
    assert!(
        error.contains("$.head_limit: expected integer, got string"),
        "{error}"
    );
    assert!(
        error.contains("$.head_limit: expected null, got string"),
        "{error}"
    );
}

#[test]
fn validator_ignores_unknown_type_names_including_in_type_lists() {
    for (kind, value) in [
        (json!("OBJECT"), json!({})),
        (json!("int"), json!(5)),
        (json!(["string", "any"]), json!(false)),
    ] {
        let schema = json!({"type": kind});
        assert_eq!(validate_value("$", &value, &schema), Ok(()), "{schema}");
    }
}

#[test]
fn validator_type_lists_without_names_leave_the_value_unconstrained() {
    for types in [json!([]), json!([null, 7, {"type": "string"}])] {
        let schema = json!({"type": types});
        assert_eq!(
            validate_value("$.q", &json!("text"), &schema),
            Ok(()),
            "{schema}"
        );
    }
    let mixed = json!({"type": [null, "integer"]});
    assert_eq!(
        validate_value("$.q", &json!("text"), &mixed).unwrap_err(),
        "$.q: expected integer, got string"
    );
}

#[test]
fn validator_checks_structure_under_unknown_types() {
    let schema = json!({
        "type": "OBJECT",
        "required": ["lines"],
        "additionalProperties": false,
        "properties": {"lines": {"type": "list", "items": {"type": "string"}}}
    });
    validate_value("$", &json!({"lines": ["text"]}), &schema).unwrap();
    for (value, reason) in [
        (json!({}), r#"missing required property "lines""#),
        (
            json!({"lines": [], "extra": 1}),
            r#"unexpected property "extra""#,
        ),
        (
            json!({"lines": [1]}),
            "$.lines[0]: expected string, got number",
        ),
    ] {
        let error = validate_value("$", &value, &schema).unwrap_err();
        assert!(error.contains(reason), "{value}: {error}");
    }
}

#[test]
fn validator_type_lists_check_the_value_and_its_children() {
    let model = json!({"type": ["string", "null"]});
    validate_value("$.model", &json!("flash"), &model).unwrap();
    validate_value("$.model", &Value::Null, &model).unwrap();
    assert_eq!(
        validate_value("$.model", &json!(false), &model).unwrap_err(),
        "$.model: expected string or null, got boolean"
    );

    let section = json!({
        "type": ["object", "null"],
        "properties": {"read": {"type": ["array", "null"], "items": {"type": "string"}}}
    });
    for value in [Value::Null, json!({"read": null}), json!({"read": ["dir"]})] {
        validate_value("$.section", &value, &section).unwrap();
    }
    assert_eq!(
        validate_value("$.section", &json!({"read": [1]}), &section).unwrap_err(),
        "$.section.read[0]: expected string, got number"
    );
}

#[test]
fn validator_rejects_arguments_that_match_multiple_one_of_branches() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string" },
            "id": { "type": "integer" }
        },
        "oneOf": [
            { "required": ["path"] },
            { "required": ["id"] }
        ],
        "additionalProperties": false
    });
    let result = validate_value("$", &json!({"path":"README.md","id":1}), &schema);

    assert!(
        result
            .expect_err("oneOf should reject ambiguous branch match")
            .contains("expected exactly one oneOf schema to match"),
    );
}

#[test]
fn validator_accepts_arguments_that_match_any_of_branch() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string" },
            "id": { "type": "integer" }
        },
        "anyOf": [
            { "required": ["path"] },
            { "required": ["id"] }
        ],
        "additionalProperties": false
    });

    let result = validate_value("$", &json!({"path":"README.md"}), &schema);

    assert!(result.is_ok(), "result={result:?}");
}

#[test]
fn validator_rejects_arguments_that_match_no_any_of_branch() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string" },
            "id": { "type": "integer" }
        },
        "anyOf": [
            { "required": ["path"] },
            { "required": ["id"] }
        ],
        "additionalProperties": false
    });

    let result = validate_value("$", &json!({}), &schema);

    assert!(
        result
            .expect_err("anyOf should reject missing branch")
            .contains("expected at least one anyOf schema to match")
    );
}

#[test]
fn run_script_is_a_read_only_tool_the_read_batch_never_takes() {
    let registry = default_tool_registry();
    let resolved = registry.resolve("run_script").expect("run_script tool");

    assert_eq!(ToolName::from_str("run_script"), Some(ToolName::RunScript));
    assert_eq!(ToolName::RunScript.as_str(), "run_script");
    assert!(resolved.spec.capabilities.is_read_only());
    assert_eq!(resolved.spec.capabilities.action_kind(), ActionKind::Read);
    // It runs calls and hooks of its own, so it must not be dispatched
    // as one of a batch of plain reads.
    assert!(!resolved.spec.concurrent_safe);
    assert!(!crate::tool_is_available_readonly_concurrent(&request(
        ToolName::RunScript,
        r#"{"script":"return 1;"}"#,
    )));
}

#[test]
fn run_script_outside_the_runtime_says_so() {
    let cwd = crate::workspace_tempdir().unwrap();

    let result =
        crate::execute_with_mcp_external_roots_policy_or_cancel_and_elicitation_with_profile(
            &request(ToolName::RunScript, r#"{"script":"return 1;"}"#),
            cwd.path(),
            &[],
            &orca_mcp::McpRegistry::default(),
            &[],
            ToolOutputTruncation::default(),
            0,
            None,
            orca_core::capability::ExecutionProfile::ReadOnly,
            None,
            || false,
        );

    assert_eq!(
        result.error.as_deref(),
        Some("run_script must be executed by the runtime")
    );
}

#[test]
fn workflow_mailbox_tools_have_autoedit_safe_action_kinds() {
    let registry = default_tool_registry();

    assert_eq!(
        registry
            .get("Workflow")
            .expect("workflow tool")
            .action_kind(),
        ActionKind::Agent
    );
    assert_eq!(
        registry
            .get("workflow_send_message")
            .expect("workflow_send_message tool")
            .action_kind(),
        ActionKind::Write
    );
    assert_eq!(
        registry
            .get("workflow_read_messages")
            .expect("workflow_read_messages tool")
            .action_kind(),
        ActionKind::Read
    );
    assert_eq!(
        registry
            .get("workflow_clear_messages")
            .expect("workflow_clear_messages tool")
            .action_kind(),
        ActionKind::Write
    );
}

#[test]
fn workflow_task_list_tools_have_autoedit_safe_action_kinds() {
    let registry = default_tool_registry();

    assert_eq!(
        registry
            .get("workflow_create_task_list")
            .expect("workflow_create_task_list tool")
            .action_kind(),
        ActionKind::Write
    );
    assert_eq!(
        registry
            .get("workflow_claim_task")
            .expect("workflow_claim_task tool")
            .action_kind(),
        ActionKind::Write
    );
    assert_eq!(
        registry
            .get("workflow_complete_task")
            .expect("workflow_complete_task tool")
            .action_kind(),
        ActionKind::Write
    );
    assert_eq!(
        registry
            .get("workflow_list_tasks")
            .expect("workflow_list_tasks tool")
            .action_kind(),
        ActionKind::Read
    );
}

#[test]
fn package3_task_tools_are_model_visible_with_safe_action_kinds() {
    let registry = default_tool_registry();

    let task_list = registry.get("task_list").expect("task_list tool");
    assert_eq!(task_list.action_kind(), ActionKind::Read);
    assert!(task_list.spec().exposure.is_model_visible());
    assert!(task_list.is_concurrent_safe(&request(ToolName::TaskList, "{}")));

    let task_stop = registry.get("task_stop").expect("task_stop tool");
    assert_eq!(task_stop.action_kind(), ActionKind::Write);
    assert!(task_stop.spec().exposure.is_model_visible());
    assert!(!task_stop.is_concurrent_safe(&request(ToolName::TaskStop, r#"{"task_id":"task-1"}"#)));
    assert!(
        task_stop
            .spec()
            .input_schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("properties")
            .contains_key("shell_id"),
        "task_stop should accept package 3's deprecated shell_id alias"
    );
}

#[test]
fn bash_is_the_only_model_visible_command_entry_point() {
    let registry = default_tool_registry();

    assert!(
        registry.resolve("exec_command").is_none(),
        "exec_command must not survive as a second start entry point"
    );
    assert!(
        registry.resolve("write_stdin").is_none(),
        "write_stdin mixed writing with reading and waiting"
    );

    let bash = registry.resolve("bash").expect("bash");
    assert!(bash.tool.spec().exposure.is_model_visible());
    assert_eq!(bash.tool.action_kind(), ActionKind::Shell);
    assert!(
        !bash
            .tool
            .is_concurrent_safe(&request(ToolName::Bash, r#"{"command":"sleep 1"}"#,))
    );

    let command_starters = registry
        .model_visible_tools()
        .filter(|tool| tool.action_kind() == ActionKind::Shell)
        .map(|tool| tool.name().to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        command_starters,
        vec!["bash".to_string()],
        "exactly one model-visible tool may start a process"
    );
}

#[test]
fn bash_schema_separates_waiting_from_the_execution_deadline() {
    let registry = default_tool_registry();
    let bash = registry.get("bash").expect("bash");
    let properties = bash.spec().input_schema["properties"]
        .as_object()
        .expect("bash properties");

    for field in [
        "command",
        "workdir",
        "terminal",
        "yield_time_ms",
        "timeout_ms",
        "lifetime",
        "max_output_tokens",
    ] {
        assert!(properties.contains_key(field), "bash is missing {field}");
    }
    assert!(
        !properties.contains_key("run_in_background"),
        "every command can outlive the call; a background flag would imply otherwise"
    );
    assert_eq!(
        bash.spec().input_schema["required"],
        json!(["command"]),
        "only the command itself is required"
    );
    let yield_description = properties["yield_time_ms"]["description"]
        .as_str()
        .expect("yield_time_ms description");
    assert!(
        yield_description.contains("pipe") && yield_description.contains("10000"),
        "ordinary pipe commands should advertise the longer inline wait: {yield_description}"
    );
    assert!(
        yield_description.contains("pty") && yield_description.contains("1000"),
        "interactive pty commands should preserve the short default: {yield_description}"
    );
    assert!(
        yield_description.contains("0 returns"),
        "explicit immediate yielding should remain documented: {yield_description}"
    );
}

#[test]
fn workflow_and_subagent_schemas_document_runtime_contracts() {
    let registry = default_tool_registry();

    let workflow = registry.get("Workflow").expect("workflow tool");
    let workflow_script_description =
        workflow.spec().input_schema["properties"]["script"]["description"]
            .as_str()
            .expect("workflow script description");
    assert!(workflow_script_description.contains("Do not export `run`"));
    assert!(workflow_script_description.contains("tasks: [{ prompt:"));
    assert!(workflow.spec().input_schema["properties"]["tokenBudget"].is_object());

    let subagent = registry.get("subagent").expect("subagent tool");
    let properties = subagent.spec().input_schema["properties"]
        .as_object()
        .expect("subagent properties");
    assert!(
        !properties.contains_key("mode"),
        "submission has one protocol; sync and async are not a model choice"
    );
    assert!(
        properties.contains_key("deadline_ms"),
        "a caller-set execution deadline is part of the submission contract"
    );
    let deadline = properties["deadline_ms"]["description"]
        .as_str()
        .expect("deadline description");
    assert!(deadline.contains("queueing"), "{deadline}");
    assert!(deadline.contains("never reset by a resume"), "{deadline}");
}

#[test]
fn subagent_schema_offers_a_reasoning_effort_for_the_child() {
    let registry = default_tool_registry();
    let subagent = registry.get("subagent").expect("subagent tool");
    let effort = &subagent.spec().input_schema["properties"]["reasoning_effort"];

    assert_eq!(effort["type"], "string");
    assert_eq!(effort["enum"], json!(["low", "high", "max"]));
    let description = effort["description"]
        .as_str()
        .expect("reasoning_effort description");
    assert!(description.contains("low"), "{description}");
    assert_eq!(
        description.matches(". ").count(),
        0,
        "one short sentence: {description}"
    );
    assert!(description.len() <= 100, "{description}");
    assert!(
        !subagent.spec().input_schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("reasoning_effort")),
        "omitting the effort inherits the parent's"
    );
}

#[test]
fn workflow_draft_save_scope_names_the_orca_homes_workflows_directory() {
    let registry = default_tool_registry();
    let action = registry
        .get("WorkflowDraftAction")
        .expect("workflow draft action tool");
    let scope = action.spec().input_schema["properties"]["scope"]["description"]
        .as_str()
        .expect("scope description");

    // A user-scope save goes where the rest of the Orca home is, which
    // ORCA_HOME moves.
    assert!(scope.contains("Risso home"), "{scope}");
    assert!(scope.contains("ORCA_HOME"), "{scope}");
    assert!(scope.contains("RISSO_HOME"), "{scope}");
    assert!(scope.contains(".risso/workflows"), "{scope}");
}

#[test]
fn request_permissions_tool_is_model_visible_runtime_special() {
    let registry = default_tool_registry();

    let tool = registry
        .get("request_permissions")
        .expect("request_permissions tool");
    assert_eq!(tool.action_kind(), ActionKind::Write);
    assert!(tool.spec().exposure.is_model_visible());
    assert!(!tool.is_concurrent_safe(&request(
        ToolName::RequestPermissions,
        r#"{"reason":"write generated files","permissions":{"fileSystem":{"write":["/tmp/orca-extra"]}}}"#
    )));
    assert!(
        tool.spec()
            .input_schema
            .pointer("/properties/permissions/properties/fileSystem/properties/write")
            .is_some(),
        "schema should expose Codex-style fileSystem.write permission requests"
    );
    assert_eq!(
        tool.spec()
            .input_schema
            .pointer("/properties/permissions/properties/fileSystem/properties/entries/items/properties/access/enum")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default(),
        vec![json!("read"), json!("write"), json!("readWrite")],
        "schema should expose Codex-style fileSystem.entries access modes"
    );
    assert_eq!(
        tool.spec()
            .input_schema
            .pointer("/properties/permissions/properties/network/properties/domains/additionalProperties/enum")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default(),
        vec![json!("allow"), json!("deny")],
        "schema should expose permission-profile network domain requests"
    );
}

#[test]
fn mcp_resource_tools_are_model_visible_readonly_tools() {
    let registry = default_tool_registry();

    let list = registry
        .get("list_mcp_resources")
        .expect("list_mcp_resources tool");
    assert_eq!(list.action_kind(), ActionKind::Read);
    assert!(list.spec().exposure.is_model_visible());
    assert!(list.is_concurrent_safe(&request(ToolName::ListMcpResources, r#"{"server":"docs"}"#)));
    assert!(
        list.spec()
            .input_schema
            .pointer("/properties/server")
            .is_some(),
        "list_mcp_resources should accept an optional server filter"
    );

    let templates = registry
        .get("list_mcp_resource_templates")
        .expect("list_mcp_resource_templates tool");
    assert_eq!(templates.action_kind(), ActionKind::Read);
    assert!(templates.spec().exposure.is_model_visible());
    assert!(templates.is_concurrent_safe(&request(
        ToolName::ListMcpResourceTemplates,
        r#"{"server":"docs"}"#
    )));
    assert!(
        templates
            .spec()
            .input_schema
            .pointer("/properties/server")
            .is_some(),
        "list_mcp_resource_templates should accept an optional server filter"
    );

    let read = registry
        .get("read_mcp_resource")
        .expect("read_mcp_resource tool");
    assert_eq!(read.action_kind(), ActionKind::Read);
    assert!(read.spec().exposure.is_model_visible());
    assert!(read.is_concurrent_safe(&request(
        ToolName::ReadMcpResource,
        r#"{"server":"docs","uri":"memo://one"}"#
    )));
    let required = read
        .spec()
        .input_schema
        .pointer("/required")
        .and_then(Value::as_array)
        .expect("required fields");
    assert!(required.contains(&Value::String("server".to_string())));
    assert!(required.contains(&Value::String("uri".to_string())));
}

/// How a server serves its lists in the tests below: a resource and a
/// resource template on every page.
#[derive(Clone, Copy)]
enum Lists {
    /// One page, the last.
    Complete,
    /// Every page names the same next cursor.
    RepeatedCursor,
    /// Every page names a new next cursor, so the list has no end.
    NewCursors,
    /// Every request fails.
    Failing,
}

impl Lists {
    /// The cursor of the page after the one that starts at `cursor`.
    fn next_cursor(self, cursor: Option<&str>) -> Result<Option<String>, String> {
        match self {
            Self::Complete => Ok(None),
            Self::RepeatedCursor => Ok(Some("again".to_string())),
            Self::NewCursors => {
                let page: usize = cursor.map_or(0, |cursor| {
                    cursor.parse().expect("a cursor this server named")
                });
                Ok(Some((page + 1).to_string()))
            }
            Self::Failing => Err("the list timed out".to_string()),
        }
    }
}

impl McpTransport for Lists {
    fn initialize(&self) -> Result<Value, String> {
        Ok(json!({"capabilities": {"resources": {}}}))
    }

    fn list_tools(&self, _cursor: Option<&str>) -> Result<Value, String> {
        Ok(json!({"tools": []}))
    }

    fn call_tool(&self, _name: &str, _arguments: Value) -> Result<Value, String> {
        Err("not asked for".to_string())
    }

    fn list_resources(&self, cursor: Option<&str>) -> Result<Value, String> {
        Ok(json!({
            "resources": [{"uri": "memo://orca/one", "name": "memo one"}],
            "nextCursor": self.next_cursor(cursor)?,
        }))
    }

    fn list_resource_templates(&self, cursor: Option<&str>) -> Result<Value, String> {
        Ok(json!({
            "resourceTemplates": [{"uriTemplate": "memo://orca/{id}", "name": "memo"}],
            "nextCursor": self.next_cursor(cursor)?,
        }))
    }

    fn read_resource(&self, _uri: &str) -> Result<Value, String> {
        Err("not asked for".to_string())
    }
}

/// A registry of one server, `server`, that serves its lists as `lists`
/// has it.
fn registry_serving(server: &str, lists: Lists) -> McpRegistry {
    McpRegistry::from_resource_transports_for_test([(
        server.to_string(),
        Box::new(lists) as Box<dyn McpTransport>,
    )])
}

/// What the list tool `name` makes of `arguments` over `mcp`.
fn list_tool_result(mcp: &McpRegistry, name: ToolName, arguments: &str) -> ToolResult {
    default_tool_registry().execute(
        &request(name, arguments),
        &ToolContext::new(Path::new(".")).with_mcp(mcp),
    )
}

#[test]
fn mcp_resource_tools_use_risso_in_login_errors_on_an_orca_launch() {
    use orca_mcp::oauth::test_server::{OAuthTestBehavior, OAuthTestServer};

    const HINT: &str = "MCP server requires login: run 'risso mcp login docs', or log in from /mcp";
    let fixture = tempfile::tempdir().unwrap();
    let (_server, mcp) =
        OAuthTestServer::registry_with_revoked_login("orca", &fixture.path().join("creds.json"));
    let read = list_tool_result(
        &mcp,
        ToolName::ReadMcpResource,
        r#"{"server":"docs","uri":"memo://readme"}"#,
    );
    assert_eq!(read.error.as_deref(), Some(HINT));
    for tool in [
        ToolName::ListMcpResources,
        ToolName::ListMcpResourceTemplates,
    ] {
        let named = list_tool_result(&mcp, tool.clone(), r#"{"server":"docs"}"#);
        assert_eq!(named.error.as_deref(), Some(HINT));
        assert_eq!(
            completed_listing(&list_tool_result(&mcp, tool, "{}"))["errors"],
            json!([format!("docs: {HINT}")])
        );
    }
    let echo = mcp.resolve_tool("mcp__docs__echo").unwrap();
    assert_eq!(mcp.call_tool(&echo, json!({})).unwrap_err(), HINT);

    let startup = OAuthTestServer::start(OAuthTestBehavior::default());
    let credentials = tempfile::tempdir().unwrap();
    let mcp = orca_mcp::initialize_registry_for_test(
        &[startup.config("docs")],
        Some(credentials.path().join("creds.json")),
        "orca",
    );
    assert!(mcp.wait_for_startup(&|| false));
    for tool in [
        ToolName::ListMcpResources,
        ToolName::ListMcpResourceTemplates,
    ] {
        assert_eq!(
            completed_listing(&list_tool_result(&mcp, tool, "{}"))["errors"],
            json!([HINT])
        );
    }
}

/// The JSON a list tool completed with.
fn completed_listing(result: &ToolResult) -> Value {
    assert_eq!(result.status, ToolStatus::Completed, "{:?}", result.error);
    serde_json::from_str(result.output.as_deref().expect("tool output")).expect("listing JSON")
}

/// The output of the list tool `name`, over a server that cuts its list
/// short, keeps what was read (under `items`) and ends with `errors`,
/// which has the line the server's own errors have for a list cut short
/// on `method`: that the list is incomplete, whose, and why. The server
/// is asked for by name, and among every server, of which it is the one.
fn assert_cut_short_list_tells_the_model(name: ToolName, items: &str, method: &str) {
    for (lists, pages_read, reason) in [
        (
            Lists::RepeatedCursor,
            2,
            "MCP server repeated a list cursor",
        ),
        (Lists::NewCursors, 100, "MCP list stopped after 100 pages"),
    ] {
        let mcp = registry_serving("paged", lists);

        for arguments in [r#"{"server":"paged"}"#, "{}"] {
            let result = list_tool_result(&mcp, name.clone(), arguments);

            let output = completed_listing(&result);
            assert_eq!(
                output[items].as_array().map(Vec::len),
                Some(pages_read),
                "what the server gave stays in the list: {arguments} {output}"
            );
            assert_eq!(
                output["errors"],
                json!([format!("incomplete {method} result for 'paged': {reason}")]),
                "{arguments}"
            );
            let text = result.output.as_deref().expect("tool output");
            let entries_at = text.find(&format!("\"{items}\":")).expect("the entries");
            let errors_at = text.find("\"errors\":").expect("the errors");
            assert!(
                entries_at < errors_at,
                "the errors come after the entries: {arguments} {text}"
            );
        }
    }
}

#[test]
fn a_cut_short_resource_list_of_one_server_tells_the_model() {
    assert_cut_short_list_tells_the_model(
        ToolName::ListMcpResources,
        "resources",
        "resources/list",
    );
}

#[test]
fn a_cut_short_template_list_of_one_server_tells_the_model() {
    assert_cut_short_list_tells_the_model(
        ToolName::ListMcpResourceTemplates,
        "resourceTemplates",
        "resources/templates/list",
    );
}

#[test]
fn the_list_of_one_server_has_the_shape_of_the_list_of_all_servers() {
    let mcp = registry_serving("notes", Lists::Complete);

    // The entries come first and the errors last, and an entry keeps the
    // keys it has always had.
    for (name, expected) in [
        (
            ToolName::ListMcpResources,
            r#"{"resources":[{"description":null,"name":"memo one","server":"notes","uri":"memo://orca/one"}],"errors":[]}"#,
        ),
        (
            ToolName::ListMcpResourceTemplates,
            r#"{"resourceTemplates":[{"description":null,"name":"memo","server":"notes","uriTemplate":"memo://orca/{id}"}],"errors":[]}"#,
        ),
    ] {
        let all = list_tool_result(&mcp, name.clone(), "{}");
        let one = list_tool_result(&mcp, name, r#"{"server":"notes"}"#);

        assert_eq!(one.output.as_deref(), Some(expected));
        assert_eq!(all.output, one.output);
    }
}

#[test]
fn a_list_of_one_server_that_cannot_be_read_still_fails_the_call() {
    let mcp = registry_serving("broken", Lists::Failing);

    for name in [
        ToolName::ListMcpResources,
        ToolName::ListMcpResourceTemplates,
    ] {
        // Asked for by name, a server that cannot be listed fails the
        // call with its error, and is not an entry in `errors`.
        let failed = list_tool_result(&mcp, name.clone(), r#"{"server":"broken"}"#);
        assert_eq!(failed.status, ToolStatus::Failed, "{name:?}");
        assert_eq!(failed.error.as_deref(), Some("the list timed out"));

        let missing = list_tool_result(&mcp, name, r#"{"server":"gone"}"#);
        assert_eq!(missing.status, ToolStatus::Failed);
        assert_eq!(
            missing.error.as_deref(),
            Some("MCP server 'gone' is not connected")
        );
    }
}

#[test]
fn a_cancelled_list_is_cancelled_with_or_without_a_server() {
    let mcp = registry_serving("notes", Lists::Complete);
    let cancelled = || true;

    for name in [
        ToolName::ListMcpResources,
        ToolName::ListMcpResourceTemplates,
    ] {
        for arguments in ["{}", r#"{"server":"notes"}"#] {
            let result = default_tool_registry().execute(
                &request(name.clone(), arguments),
                &ToolContext::new(Path::new("."))
                    .with_mcp(&mcp)
                    .with_cancel(&cancelled),
            );

            assert_eq!(result.status, ToolStatus::Cancelled, "{name:?} {arguments}");
            assert_eq!(result.error.as_deref(), Some(MCP_TOOL_CALL_CANCELLED));
        }
    }
}

#[test]
fn request_permissions_schema_accepts_null_overlay_sections() {
    let registry = default_tool_registry();
    let result = registry.execute(
        &request(
            ToolName::RequestPermissions,
            r#"{"reason":"temporary write","permissions":{"fileSystem":{"read":null,"write":["/tmp/orca-extra"]},"network":null}}"#,
        ),
        &ToolContext::new(Path::new(".")),
    );

    assert!(
        !result
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("tool arguments failed schema validation"),
        "schema should accept Codex-style null overlay sections: {:?}",
        result.error
    );
}
