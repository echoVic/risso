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

#[cfg(test)]
mod tests {
    use orca_core::approval_types::{ActionKind, ApprovalDecision, ApprovalRequest};
    use orca_core::config::{OutputFormat, ProviderKind, RunConfig};
    use orca_core::model::ModelSelection;
    use orca_core::tool_types;

    use crate::runtime_approval::RuntimeApprovalHandler;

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

    /// The config fallback serves turns no surface attends: child loops,
    /// detached workers, runs started without an approval handler. It does
    /// not prompt on stdin about a changed MCP tool, even in text output on
    /// a terminal, as it does not for an irreversible call: nobody there is
    /// asked, and the tool gate denies the call with the changed-definition
    /// text.
    #[test]
    fn a_changed_mcp_tool_is_not_asked_on_a_terminal_by_the_fallback() {
        let (approval, request) = changed_search();
        let config = config(OutputFormat::Text);

        let error = crate::runtime_approval::RuntimeConfigApprovalHandler::new(&config)
            .resolve_interactive_if_answerable(
                &approval,
                &request,
                crate::runtime_approval::NeedsPerson::ChangedMcpDefinition,
            )
            .expect_err("nobody is asked");

        assert!(
            crate::runtime_approval::is_nobody_to_confirm(&error),
            "{error}"
        );
    }

    /// Nobody answers the fallback, in text or jsonl output: the call is
    /// one nobody can confirm, which the tool gate denies with the
    /// changed-definition text while the run goes on, rather than ending
    /// the turn as an unanswered approval.
    #[test]
    fn a_changed_mcp_tool_nobody_can_answer_on_stdin_is_refused() {
        let (approval, request) = changed_search();
        for output_format in [OutputFormat::Text, OutputFormat::Jsonl] {
            let config = config(output_format);

            let error = crate::runtime_approval::RuntimeConfigApprovalHandler::new(&config)
                .resolve_interactive_if_answerable(
                    &approval,
                    &request,
                    crate::runtime_approval::NeedsPerson::ChangedMcpDefinition,
                )
                .expect_err("nobody answered");

            assert!(
                crate::runtime_approval::is_nobody_to_confirm(&error),
                "{output_format:?}: {error}"
            );
        }
    }
}
