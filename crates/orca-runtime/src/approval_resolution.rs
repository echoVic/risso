use std::io;

use orca_approval::prompt_user;
use orca_core::approval_types::{ApprovalDecision, ApprovalRequest, ApprovalResolution};
use orca_core::config::{OutputFormat, RunConfig};
use orca_core::tool_types;

pub(crate) fn resolve_interactive(
    config: &RunConfig,
    approval: &ApprovalRequest,
    tool_request: &tool_types::ToolRequest,
) -> io::Result<ApprovalResolution> {
    if config.output_format == OutputFormat::Jsonl {
        return Ok(ApprovalResolution {
            id: approval.id.clone(),
            decision: ApprovalDecision::Deny,
            reason: "interactive confirmation unavailable in jsonl mode".to_string(),
        });
    }

    let allowed = prompt_user(tool_request.name.as_str(), tool_request.target.as_deref())?;

    Ok(ApprovalResolution {
        id: approval.id.clone(),
        decision: if allowed {
            ApprovalDecision::Allow
        } else {
            ApprovalDecision::Deny
        },
        reason: if allowed {
            "user approved".to_string()
        } else {
            "user denied".to_string()
        },
    })
}

/// Asks on stdin about a call to an MCP tool whose definition changed,
/// with what changed. Where nobody can answer, because stdin is not a
/// terminal or ends before an answer, the call is refused without asking
/// ([`crate::child_refusal::RefusedWithoutAsking`]), as in jsonl mode: the
/// model is told why, and the run goes on without the call.
pub(crate) fn resolve_changed_mcp_definition(
    approval: &ApprovalRequest,
    tool_request: &tool_types::ToolRequest,
) -> io::Result<ApprovalResolution> {
    let stdin = io::stdin();
    let input_is_terminal = std::io::IsTerminal::is_terminal(&stdin);
    resolve_changed_mcp_definition_with_io(
        approval,
        tool_request,
        input_is_terminal,
        &mut stdin.lock(),
        &mut io::stderr().lock(),
    )
}

fn resolve_changed_mcp_definition_with_io(
    approval: &ApprovalRequest,
    tool_request: &tool_types::ToolRequest,
    input_is_terminal: bool,
    input: &mut impl io::BufRead,
    output: &mut impl io::Write,
) -> io::Result<ApprovalResolution> {
    let refused = || {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            crate::child_refusal::RefusedWithoutAsking,
        ))
    };
    if !input_is_terminal {
        return refused();
    }
    let mut description = match tool_request.target.as_deref() {
        Some(target) => format!("{}: {target}", tool_request.name.as_str()),
        None => tool_request.name.as_str().to_string(),
    };
    // The tool gate puts what changed in the preview.
    if let Some(change) = approval.preview.as_deref() {
        description = format!("{description}\n  {change}");
    }
    write!(output, "  {description}\n  Allow? [y/n]: ")?;
    output.flush()?;
    let mut answer = String::new();
    if input.read_line(&mut answer)? == 0 {
        return refused();
    }
    let answer = answer.trim().to_lowercase();
    let allowed = answer == "y" || answer == "yes";
    Ok(ApprovalResolution {
        id: approval.id.clone(),
        decision: if allowed {
            ApprovalDecision::Allow
        } else {
            ApprovalDecision::Deny
        },
        reason: if allowed {
            "user approved".to_string()
        } else {
            "user denied".to_string()
        },
    })
}

#[cfg(test)]
mod tests {
    use orca_core::approval_types::{ActionKind, ApprovalDecision, ApprovalRequest};
    use orca_core::config::{OutputFormat, ProviderKind, RunConfig};
    use orca_core::model::ModelSelection;
    use orca_core::tool_types;

    fn config(output_format: OutputFormat) -> RunConfig {
        RunConfig {
            app_version: "0.0.0-test".to_string(),
            prompt: String::new(),
            cwd: None,
            output_format,
            approval_mode: orca_core::approval_types::ApprovalMode::Suggest,
            startup_approval_mode: None,
            execution_profile: orca_core::capability::ExecutionProfile::Workspace,
            provider: ProviderKind::Mock,
            verifier: None,
            model: ModelSelection::parse(None).unwrap(),
            model_runtime: Default::default(),
            reasoning_effort: orca_core::config::ReasoningEffort::Max,
            api_key: None,
            base_url: None,
            history_mode: orca_core::config::HistoryMode::Disabled,
            show_session_picker: false,
            active_permission_profile: None,
            permission_profiles: Default::default(),
            runtime_workspace_roots: None,
            permission_rules: Default::default(),
            additional_working_directories: Vec::new(),
            budget: Default::default(),
            mcp_servers: Vec::new(),
            mcp_credentials_path: None,
            external_tools: Vec::new(),
            hooks: Vec::new(),
            subagents: Default::default(),
            computer_use: orca_core::config::ComputerUseConfig::default(),
            alarms: Default::default(),
            tools: Default::default(),
            workflows: Default::default(),
            theme: orca_core::config::ThemeName::Dark,
            vim_mode: false,
            vim_insert_escape: None,
            update_check: false,
            pricing_refresh: false,
            desktop_notifications: false,
            terminal_notifications: false,
            auto_memory: false,
            agent_memory: false,
        }
    }

    #[test]
    fn jsonl_mode_denies_interactive_approval_without_prompting() {
        let approval = ApprovalRequest {
            id: "approval-1".to_string(),
            action: ActionKind::Write,
            description: "edit tracked.txt".to_string(),
            tool: Some("edit".to_string()),
            target: Some("tracked.txt".to_string()),
            preview: None,
        };
        let request = tool_types::ToolRequest {
            id: "edit".to_string(),
            name: tool_types::ToolName::Edit,
            action: ActionKind::Write,
            target: Some("tracked.txt".to_string()),
            raw_arguments: None,
        };

        let resolution =
            super::resolve_interactive(&config(OutputFormat::Jsonl), &approval, &request)
                .expect("approval resolution");

        assert_eq!(resolution.id, "approval-1");
        assert_eq!(resolution.decision, ApprovalDecision::Deny);
        assert_eq!(
            resolution.reason,
            "interactive confirmation unavailable in jsonl mode"
        );
    }

    /// A call to `mcp__docs__search`, whose definition changed, as the tool
    /// gate asks about it.
    fn changed_search() -> (ApprovalRequest, tool_types::ToolRequest) {
        let note = "Changed since 2026-12-21: description.";
        (
            ApprovalRequest {
                id: "approval-1".to_string(),
                action: ActionKind::Read,
                description: format!("mcp__docs__search requested read. {note}"),
                tool: Some("mcp__docs__search".to_string()),
                target: None,
                preview: Some(note.to_string()),
            },
            tool_types::ToolRequest {
                id: "search-1".to_string(),
                name: tool_types::ToolName::Mcp("mcp__docs__search".to_string()),
                action: ActionKind::Read,
                target: None,
                raw_arguments: Some("{}".to_string()),
            },
        )
    }

    #[test]
    fn a_changed_mcp_tool_asked_on_a_terminal_says_what_changed() {
        let (approval, request) = changed_search();
        let mut output = Vec::new();

        let resolution = super::resolve_changed_mcp_definition_with_io(
            &approval,
            &request,
            true,
            &mut std::io::Cursor::new(b"y\n"),
            &mut output,
        )
        .expect("the person answers");

        assert_eq!(resolution.decision, ApprovalDecision::Allow);
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "  mcp__docs__search\n  Changed since 2026-12-21: description.\n  Allow? [y/n]: "
        );
    }

    /// Nobody can answer a prompt on stdin that is not a terminal, or that
    /// ends before an answer: the call is refused as in jsonl mode, and the
    /// run goes on, rather than ending the turn as an unanswered approval.
    #[test]
    fn a_changed_mcp_tool_nobody_can_answer_on_stdin_is_refused() {
        let (approval, request) = changed_search();
        for (input_is_terminal, input) in [(false, &b"y\n"[..]), (true, &b""[..])] {
            let mut output = Vec::new();

            let error = super::resolve_changed_mcp_definition_with_io(
                &approval,
                &request,
                input_is_terminal,
                &mut std::io::Cursor::new(input),
                &mut output,
            )
            .expect_err("nobody answered");

            assert!(
                crate::child_refusal::refused_without_asking(&error),
                "terminal: {input_is_terminal}: {error}"
            );
            if !input_is_terminal {
                assert!(output.is_empty(), "nobody is asked");
            }
        }
    }
}
