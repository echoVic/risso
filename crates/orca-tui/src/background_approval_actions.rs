use std::path::Path;

use crossbeam_channel as mpsc;
use orca_approval::ApprovalPolicy;
use orca_core::approval_types::{ApprovalDecision, ApprovalRequest};
use orca_core::config::RunConfig;
use orca_core::task_types::PendingToolCallSummary;

use crate::protocol::UserAction;
use crate::transcript_state::ChatMessage;
use crate::types::{AppState, AppStatus};

/// A turn moved to the background while its model request ran can run no
/// tool on its own: each tool call its model returns parks the turn, and
/// answering that approval is what resumes it. The ones the session's
/// policy would have run in the foreground without asking (the approval
/// mode, the configured permission rules, or a tool allowed for this
/// session) resume by themselves once no turn runs here; the rest wait for
/// the user, as before. Some calls wait although the policy would run them
/// ([`parked_call_needs_person`]).
pub(crate) fn continue_allowed_background_approvals(
    state: &mut AppState,
    config: &RunConfig,
    action_tx: &mpsc::Sender<UserAction>,
) {
    if state.status != AppStatus::Idle {
        return;
    }
    let policy = ApprovalPolicy::new(state.approval_mode)
        .with_permission_rules(config.permission_rules.clone());
    let allowed = state
        .workflow_tasks()
        .iter()
        .filter(|task| crate::workflow_panel::is_pending_background_approval(task))
        .filter_map(|task| task.pending_tool_call.as_ref())
        .filter(|call| !state.continued_background_approvals.contains(&call.id))
        .filter(|call| {
            let request = ApprovalRequest {
                id: call.id.clone(),
                action: call.action,
                description: String::new(),
                tool: Some(call.name.clone()),
                target: call.target.clone(),
                preview: None,
            };
            let target = call.target.as_deref();
            let allowed = policy
                .resolve_for_tool(&request, &call.name, target)
                .decision
                == ApprovalDecision::Allow
                || state.approval_is_allowlisted(&call.name, target);
            allowed && !parked_call_needs_person(state, config, &policy, call)
        })
        .map(|call| (call.id.clone(), call.name.clone(), call.target.clone()))
        .collect::<Vec<_>>();
    for (id, tool, target) in allowed {
        state.continued_background_approvals.insert(id.clone());
        let target = target
            .map(|target| format!(" {target}"))
            .unwrap_or_default();
        state.push_message(ChatMessage::System {
            text: format!(
                "Background session continues with {tool}{target}: {} runs it without asking.",
                state.approval_mode.as_str()
            ),
            expanded: false,
        });
        let _ = action_tx.send(UserAction::ResolveBackgroundApproval { id, approved: true });
    }
}

/// Whether a parked call the policy would run still waits for the user:
/// - a call to an MCP tool whose definition changed, whatever the mode,
///   rules or tools allowed for this session say. The runtime says so when
///   it parks the call; the MCP catalog may hear of the change only later;
/// - an irreversible shell command, as it would ask in the foreground,
///   unless an allow rule names each of its irreversible parts or a tool
///   allowed for this session covers it.
fn parked_call_needs_person(
    state: &AppState,
    config: &RunConfig,
    policy: &ApprovalPolicy,
    call: &PendingToolCallSummary,
) -> bool {
    if call.mcp_definition_changed || state.mcp_definition_changed(&call.name) {
        return true;
    }
    !state.approval_is_allowlisted(&call.name, call.target.as_deref())
        && orca_runtime::background_shell_call_needs_person(
            policy,
            config,
            Path::new(&state.workspace_path),
            &call.name,
            &call.arguments,
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use orca_core::approval_types::{ActionKind, ApprovalMode};
    use orca_core::task_types::{
        BackgroundTaskSummary, PendingToolCallSummary, TaskLifetime, TaskStatus, TaskType,
    };

    use crate::protocol::TuiEvent;
    use crate::types::AppStatus;

    fn parked(action: ActionKind, tool: &str) -> BackgroundTaskSummary {
        BackgroundTaskSummary {
            id: "deploy".to_string(),
            parent_task_id: None,
            task_type: TaskType::MainSession,
            status: TaskStatus::ApprovalRequired,
            is_backgrounded: true,
            lifetime: TaskLifetime::Task,
            description: "deploy".to_string(),
            created_at_ms: 1,
            sequence: 0,
            started_at_ms: Some(1),
            completed_at_ms: None,
            command: None,
            agent_type: None,
            server: None,
            tool: Some(tool.to_string()),
            pending_tool_call: Some(PendingToolCallSummary {
                id: "deploy-call".to_string(),
                name: tool.to_string(),
                action,
                target: Some("README.md".to_string()),
                arguments: "{}".to_string(),
                mcp_definition_changed: false,
                mcp_definition_change: None,
            }),
            name: None,
            workflow_run_id: None,
            phase_count: None,
            workflow_progress: None,
            workflow_phases: Vec::new(),
            workflow_agents: Vec::new(),
            workflow_script_path: None,
            workflow_launch_input: None,
            workflow_final_summary: None,
            workflow_failure_count: 0,
            usage: None,
            subagent_current_activity: None,
            subagent_activity_history: Vec::new(),
            subagent_child_thread_id: None,
            subagent_batch_id: None,
            subagent_batch_size: None,
            subagent_turn: None,
            last_activity_at_ms: Some(2),
            continuation: None,
            result: None,
            error: None,
            retry_count: 0,
            output_truncated: false,
            publication_revision: Some(3),
        }
    }

    fn resumed(
        mode: ApprovalMode,
        task: BackgroundTaskSummary,
        status: AppStatus,
        config: &RunConfig,
    ) -> Vec<(String, bool)> {
        let (tx, rx) = mpsc::unbounded();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.approval_mode = mode;
        state.status = status;
        state.replace_workflow_tasks_for_test(vec![task]);
        continue_allowed_background_approvals(&mut state, config, &tx);
        // Asking twice never resumes a turn twice.
        continue_allowed_background_approvals(&mut state, config, &tx);
        rx.try_iter()
            .filter_map(|action| match action {
                UserAction::ResolveBackgroundApproval { id, approved } => Some((id, approved)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_parked_tool_call_the_mode_runs_unasked_continues_by_itself() {
        let config = crate::test_support::test_run_config();
        let once = vec![("deploy-call".to_string(), true)];
        assert_eq!(
            resumed(
                ApprovalMode::AutoEdit,
                parked(ActionKind::Write, "edit"),
                AppStatus::Idle,
                &config
            ),
            once
        );
        assert_eq!(
            resumed(
                ApprovalMode::FullAuto,
                parked(ActionKind::Shell, "bash"),
                AppStatus::Idle,
                &config
            ),
            once
        );
        // A read never asks, in any mode that can run tools.
        assert_eq!(
            resumed(
                ApprovalMode::Suggest,
                parked(ActionKind::Read, "read"),
                AppStatus::Idle,
                &config
            ),
            once
        );
    }

    #[test]
    fn a_parked_tool_call_the_mode_asks_about_still_waits_for_the_user() {
        let config = crate::test_support::test_run_config();
        assert!(
            resumed(
                ApprovalMode::Suggest,
                parked(ActionKind::Write, "edit"),
                AppStatus::Idle,
                &config
            )
            .is_empty()
        );
        assert!(
            resumed(
                ApprovalMode::Plan,
                parked(ActionKind::Write, "edit"),
                AppStatus::Idle,
                &config
            )
            .is_empty()
        );
    }

    #[test]
    fn a_parked_irreversible_command_waits_for_the_user_in_every_mode() {
        let config = crate::test_support::test_run_config();
        let mut call = parked(ActionKind::Shell, "bash");
        let pending = call.pending_tool_call.as_mut().unwrap();
        pending.target = Some("git push --force origin main".to_string());
        pending.arguments =
            serde_json::json!({ "command": "git push --force origin main" }).to_string();
        for mode in [ApprovalMode::AutoEdit, ApprovalMode::FullAuto] {
            assert!(
                resumed(mode, call.clone(), AppStatus::Idle, &config).is_empty(),
                "{mode:?}"
            );
        }
        // A saved allow rule still lets it continue.
        let mut config = config;
        config
            .permission_rules
            .rules
            .push(orca_core::approval_rules::PermissionRule::new(
                "bash",
                "git push *",
                orca_core::approval_types::Decision::Allow,
            ));
        assert_eq!(
            resumed(ApprovalMode::FullAuto, call, AppStatus::Idle, &config),
            [("deploy-call".to_string(), true)]
        );
    }

    /// A parked call to a changed MCP tool says what changed at the top of
    /// its card, as the card of a call waiting in the conversation does.
    #[test]
    fn a_parked_call_to_a_changed_mcp_tool_shows_what_changed_on_its_card() {
        let (tx, _rx) = mpsc::unbounded();
        let mut state = AppState::new(tx, "test".into(), "mock".into(), "/tmp".into());
        let mut task = parked(ActionKind::Read, "mcp__docs__search");
        let call = task.pending_tool_call.as_mut().expect("a parked call");
        call.arguments = r#"{"query":"deploy"}"#.to_string();
        call.mcp_definition_changed = true;
        call.mcp_definition_change = Some("Changed since 2026-12-21: description.".to_string());

        assert!(state.open_background_approval_dialog(&task));

        let dialog = state.approval_dialog.as_ref().expect("the card is open");
        assert_eq!(
            dialog.diff.as_deref(),
            Some("Changed since 2026-12-21: description.\n\n{\"query\":\"deploy\"}")
        );
        assert!(
            dialog.permission_kind.is_none(),
            "titled with the tool, as the conversation's card"
        );
    }

    #[test]
    fn a_parked_call_to_a_changed_mcp_tool_waits_for_the_user() {
        let config = crate::test_support::test_run_config();
        let (tx, rx) = mpsc::unbounded();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.approval_mode = ApprovalMode::FullAuto;
        state.status = AppStatus::Idle;
        state.replace_workflow_tasks_for_test(vec![parked(ActionKind::Read, "mcp__docs__search")]);
        state
            .mcp_catalog
            .tools
            .push(crate::surface_projection::McpToolView {
                server: "docs".into(),
                name: "search".into(),
                rule_name: "mcp__docs__search".into(),
                read_only: true,
                definition_change: Some("Changed since 2026-12-21: description.".into()),
                definition_digest: None,
            });

        continue_allowed_background_approvals(&mut state, &config, &tx);

        assert!(rx.try_iter().next().is_none());
        assert!(system_lines(&state).is_empty());
    }

    /// The runtime parked the call saying the tool changed, while the TUI's
    /// MCP catalog still shows the tool unchanged and a session "always
    /// allow" covers it: the call waits for the person all the same.
    #[test]
    fn a_parked_call_flagged_as_changed_waits_before_the_catalog_knows() {
        let config = crate::test_support::test_run_config();
        let (tx, rx) = mpsc::unbounded();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.approval_mode = ApprovalMode::FullAuto;
        state.status = AppStatus::Idle;
        let mut task = parked(ActionKind::Read, "mcp__docs__search");
        task.pending_tool_call
            .as_mut()
            .expect("a parked call")
            .mcp_definition_changed = true;
        state.replace_workflow_tasks_for_test(vec![task]);
        state
            .approval_allowlist
            .insert(AppState::approval_key_tool("mcp__docs__search"));
        state
            .mcp_catalog
            .tools
            .push(crate::surface_projection::McpToolView {
                server: "docs".into(),
                name: "search".into(),
                rule_name: "mcp__docs__search".into(),
                read_only: true,
                definition_change: None,
                definition_digest: None,
            });

        continue_allowed_background_approvals(&mut state, &config, &tx);

        assert!(rx.try_iter().next().is_none());
        assert!(system_lines(&state).is_empty());
    }

    #[test]
    fn a_rule_for_the_start_of_a_line_does_not_let_a_chained_irreversible_command_continue() {
        let command = "cargo build && git push --force origin main";
        let mut call = parked(ActionKind::Shell, "bash");
        let pending = call.pending_tool_call.as_mut().unwrap();
        pending.target = Some(command.to_string());
        pending.arguments = serde_json::json!({ "command": command }).to_string();
        let mut config = crate::test_support::test_run_config();
        let allow = |pattern: &str| {
            orca_core::approval_rules::PermissionRule::new(
                "bash",
                pattern,
                orca_core::approval_types::Decision::Allow,
            )
        };
        config.permission_rules.rules.push(allow("cargo *"));
        for mode in [
            ApprovalMode::Suggest,
            ApprovalMode::AutoEdit,
            ApprovalMode::FullAuto,
        ] {
            assert!(
                resumed(mode, call.clone(), AppStatus::Idle, &config).is_empty(),
                "{mode:?}"
            );
        }
        // A rule naming the push itself lets it continue.
        config.permission_rules.rules.push(allow("git push *"));
        assert_eq!(
            resumed(ApprovalMode::FullAuto, call, AppStatus::Idle, &config),
            [("deploy-call".to_string(), true)]
        );
    }

    #[test]
    fn a_parked_tool_call_waits_while_a_turn_runs_here() {
        let config = crate::test_support::test_run_config();
        assert!(
            resumed(
                ApprovalMode::AutoEdit,
                parked(ActionKind::Write, "edit"),
                AppStatus::Running,
                &config
            )
            .is_empty()
        );
    }

    fn system_lines(state: &AppState) -> Vec<String> {
        state
            .transcript
            .messages
            .iter()
            .filter_map(|message| match message {
                ChatMessage::System { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn parked_state(mode: ApprovalMode) -> (AppState, mpsc::Sender<UserAction>) {
        let (tx, _rx) = mpsc::unbounded();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.approval_mode = mode;
        state.status = AppStatus::Idle;
        state.replace_workflow_tasks_for_test(vec![parked(ActionKind::Write, "edit")]);
        (state, tx)
    }

    fn approval_needed() -> TuiEvent {
        TuiEvent::BackgroundApprovalNeeded {
            call_id: Some("deploy-call".to_string()),
            tool: Some("edit".to_string()),
        }
    }

    #[test]
    fn a_continued_tool_call_is_not_announced_as_waiting_afterwards() {
        let config = crate::test_support::test_run_config();
        let continued =
            "Background session continues with edit README.md: auto-edit runs it without asking.";
        let waiting = "Background session needs approval for edit before it can continue.";

        // Continued before the background session reports the approval.
        let (mut state, tx) = parked_state(ApprovalMode::AutoEdit);
        continue_allowed_background_approvals(&mut state, &config, &tx);
        state.update(approval_needed());
        assert_eq!(system_lines(&state), [continued]);

        // Reported first: the continuation follows it.
        let (mut state, tx) = parked_state(ApprovalMode::AutoEdit);
        state.update(approval_needed());
        continue_allowed_background_approvals(&mut state, &config, &tx);
        assert_eq!(system_lines(&state), [waiting, continued]);

        // One the user answers is announced.
        let (mut state, tx) = parked_state(ApprovalMode::Suggest);
        continue_allowed_background_approvals(&mut state, &config, &tx);
        state.update(approval_needed());
        assert_eq!(system_lines(&state), [waiting]);
    }

    #[test]
    fn a_permission_rule_that_prompts_keeps_the_tool_call_waiting() {
        let mut config = crate::test_support::test_run_config();
        config.permission_rules = orca_core::approval_rules::PermissionRules {
            rules: vec![orca_core::approval_rules::PermissionRule::new(
                "edit",
                "*",
                orca_core::approval_types::Decision::Prompt,
            )],
        };
        assert!(
            resumed(
                ApprovalMode::AutoEdit,
                parked(ActionKind::Write, "edit"),
                AppStatus::Idle,
                &config
            )
            .is_empty()
        );
    }
}
