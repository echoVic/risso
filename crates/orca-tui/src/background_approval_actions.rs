use std::path::Path;

use crossbeam_channel as mpsc;
use orca_approval::ApprovalPolicy;
use orca_core::approval_types::ApprovalDecision;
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
/// session) resume by themselves once no turn runs here; so do the ones
/// the approval gate denies without asking anyone, and the turn ends, as in
/// the foreground ([`orca_runtime::parked_call_gate_denial`]); the rest wait
/// for the user, as before, a call the policy denies but the gate does not
/// among them. Some calls wait although the policy would run them
/// ([`parked_call_needs_person`]).
pub(crate) fn continue_allowed_background_approvals(
    state: &mut AppState,
    config: &RunConfig,
    action_tx: &mpsc::Sender<UserAction>,
) {
    // Only under the mode of the call's own conversation: until its
    // settings are in view, the mode here is the config's, or another
    // conversation's.
    if state.status != AppStatus::Idle || !state.conversation_settings_in_view {
        return;
    }
    let policy = ApprovalPolicy::new(state.approval_mode)
        .with_permission_rules(config.permission_rules.clone());
    let going_on = state
        .workflow_tasks()
        .iter()
        .filter(|task| crate::workflow_panel::is_pending_background_approval(task))
        .filter_map(|task| Some((task, task.pending_tool_call.as_ref()?)))
        .filter(|(_, call)| {
            !state.continued_background_approvals.contains(&call.id)
                && !state.calls_the_mode_could_not_let_go.contains(&call.id)
        })
        .filter_map(|(task, call)| {
            let target = call.target.as_deref();
            // As the gate resolves it: a write also meets the rules for the
            // file it writes.
            let resolution = orca_runtime::parked_call_resolution(
                &policy,
                config,
                Path::new(&state.workspace_path),
                call,
            );
            let gate_denial = orca_runtime::parked_call_gate_denial(
                &policy,
                config,
                Path::new(&state.workspace_path),
                call,
            );
            let goes_on = match (gate_denial, resolution.decision) {
                // A call the gate denies goes on to be denied, as in the
                // foreground, whatever was allowed for this session, and its
                // row says why. A card for it would have nothing to allow.
                (Some(why), _) => Some(Some(why)),
                // The gate would not deny it: `request_permissions` in plan
                // asks for itself. Nothing may say it does not run.
                (None, ApprovalDecision::Deny) => None,
                (None, decision)
                    if (decision == ApprovalDecision::Allow
                        || state.approval_is_allowlisted(&call.name, target))
                        && !parked_call_needs_person(state, config, &policy, &task.id, call) =>
                {
                    Some(None)
                }
                _ => None,
            };
            goes_on.map(|denied| {
                (
                    call.id.clone(),
                    call.name.clone(),
                    call.target.clone(),
                    denied,
                )
            })
        })
        .collect::<Vec<_>>();
    for (id, tool, target, denied) in going_on {
        state.continued_background_approvals.insert(id.clone());
        // An MCP call's target is the tool itself.
        let target = target
            .filter(|target| *target != tool)
            .map(|target| format!(" {target}"))
            .unwrap_or_default();
        let text = match denied {
            Some(why) => format!("Background session does not run {tool}{target}: {why}."),
            None => format!(
                "Background session continues with {tool}{target}: {} runs it without asking.",
                state.approval_mode.as_str()
            ),
        };
        state.push_message(ChatMessage::System {
            text,
            expanded: false,
        });
        // No card was shown, so no changed definition is confirmed.
        let _ = action_tx.send(UserAction::ResolveBackgroundApproval {
            id,
            approved: true,
            confirmed_mcp_definition_digest: None,
            kept_rule: None,
            by_the_mode: true,
        });
    }
    ask_for_a_call_parked_in_the_foreground(state);
}

/// A turn the person brought back before its model answered parks on the
/// reply's first call like a turn in the background: the call asks here,
/// as a call of a turn in the foreground does.
fn ask_for_a_call_parked_in_the_foreground(state: &mut AppState) {
    if state.approval_dialog.is_some() {
        return;
    }
    let Some(task) = state
        .workflow_tasks()
        .iter()
        .find(|task| {
            task.task_type == orca_core::task_types::TaskType::MainSession
                && !task.is_backgrounded
                && crate::workflow_panel::is_pending_background_approval(task)
                && task.pending_tool_call.as_ref().is_some_and(|call| {
                    !state.continued_background_approvals.contains(&call.id)
                        && !state.asked_parked_calls.contains(&call.id)
                })
        })
        .cloned()
    else {
        return;
    };
    if let Some(call) = task.pending_tool_call.as_ref() {
        state.asked_parked_calls.insert(call.id.clone());
    }
    state.open_background_approval_dialog(&task);
}

/// Whether a parked call the policy would run still waits for the user:
/// - a call to an MCP tool whose definition changed, whatever the mode,
///   rules or tools allowed for this session say, until the person accepts
///   that definition in `/mcp`, and as long as it is the one they accepted
///   last. The runtime says so, naming the definition, when it parks the
///   call; the MCP catalog may hear of the change only later, so a tool it
///   does not mark is no proof of an acceptance;
/// - a call to an MCP tool the person accepted another definition of while
///   the call waited: it parked on a definition that is not trusted now;
/// - an irreversible shell command, as it would ask in the foreground,
///   unless an allow rule names each of its irreversible parts or a tool
///   allowed for this session covers it.
fn parked_call_needs_person(
    state: &AppState,
    config: &RunConfig,
    policy: &ApprovalPolicy,
    task_id: &str,
    call: &PendingToolCallSummary,
) -> bool {
    let parked_on_a_change = call.mcp_definition_changed
        && !state.mcp_definition_accepted(&call.name, call.mcp_definition_digest.as_deref());
    let listed_as_changed = state.mcp_catalog.tools.iter().any(|listed| {
        listed.rule_name == call.name
            && listed.definition_change.is_some()
            && !state.mcp_definition_accepted(&call.name, listed.definition_digest.as_deref())
    });
    if parked_on_a_change
        || listed_as_changed
        || state
            .parked_on_a_replaced_definition
            .contains(&(task_id.to_string(), call.id.clone()))
    {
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
                mcp_definition_digest: None,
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
        // A folder that is there on every system: a command does not run,
        // and is not looked at, in one that is not.
        let workspace = std::env::temp_dir().display().to_string();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), workspace);
        state.approval_mode = mode;
        state.conversation_settings_in_view = true;
        state.status = status;
        state.replace_workflow_tasks_for_test(vec![task]);
        continue_allowed_background_approvals(&mut state, config, &tx);
        // Asking twice never resumes a turn twice.
        continue_allowed_background_approvals(&mut state, config, &tx);
        rx.try_iter()
            .filter_map(|action| match action {
                UserAction::ResolveBackgroundApproval {
                    id,
                    approved,
                    confirmed_mcp_definition_digest: None,
                    ..
                } => Some((id, approved)),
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
    }

    /// A call the policy denies goes on, to be denied by the approval gate
    /// as in the foreground: a card for it would have nothing to allow.
    #[test]
    fn a_parked_tool_call_the_policy_denies_goes_on_to_be_denied() {
        let config = crate::test_support::test_run_config();
        assert_eq!(
            resumed(
                ApprovalMode::Plan,
                parked(ActionKind::Write, "edit"),
                AppStatus::Idle,
                &config
            ),
            [("deploy-call".to_string(), true)]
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

    /// Allowing a parked call's card gives back the changed definition only
    /// when the card showed what changed; a card without the note, and a
    /// denial, give back none, so nothing is confirmed.
    #[test]
    fn allowing_a_card_gives_back_only_the_change_it_showed() {
        let answered = |note: Option<&str>, option| {
            let (tx, rx) = mpsc::unbounded();
            let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
            let mut task = parked(ActionKind::Read, "mcp__docs__search");
            let call = task.pending_tool_call.as_mut().expect("a parked call");
            call.mcp_definition_changed = true;
            call.mcp_definition_change = note.map(str::to_string);
            call.mcp_definition_digest = Some("sha256:shown".to_string());
            assert!(state.open_background_approval_dialog(&task));
            crate::approval_actions::resolve_approval_option(&mut state, &tx, option);
            rx.try_iter()
                .find_map(|action| match action {
                    UserAction::ResolveBackgroundApproval {
                        approved,
                        confirmed_mcp_definition_digest,
                        ..
                    } => Some((approved, confirmed_mcp_definition_digest)),
                    _ => None,
                })
                .expect("the card was answered")
        };
        let note = Some("Changed since 2026-12-21: description.");

        assert_eq!(
            answered(note, crate::types::ApprovalOption::Once),
            (true, Some("sha256:shown".to_string()))
        );
        assert_eq!(
            answered(None, crate::types::ApprovalOption::Once),
            (true, None)
        );
        assert_eq!(
            answered(note, crate::types::ApprovalOption::Deny),
            (false, None)
        );
    }

    #[test]
    fn a_parked_call_to_a_changed_mcp_tool_waits_for_the_user() {
        let config = crate::test_support::test_run_config();
        let (tx, rx) = mpsc::unbounded();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.approval_mode = ApprovalMode::FullAuto;
        state.conversation_settings_in_view = true;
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
        state.conversation_settings_in_view = true;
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

    /// A full-auto state with a parked call to `mcp__docs__search`, whose
    /// request says the tool changed to the definition `sha256:new`, after
    /// the person accepted the definition `accepted` in `/mcp`.
    fn parked_after_accepting(
        accepted: &str,
    ) -> (
        AppState,
        BackgroundTaskSummary,
        mpsc::Sender<UserAction>,
        mpsc::Receiver<UserAction>,
    ) {
        let (tx, rx) = mpsc::unbounded();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.approval_mode = ApprovalMode::FullAuto;
        state.conversation_settings_in_view = true;
        state.status = AppStatus::Idle;
        let mut task = parked(ActionKind::Read, "mcp__docs__search");
        let call = task.pending_tool_call.as_mut().expect("a parked call");
        call.mcp_definition_changed = true;
        call.mcp_definition_change = Some("Changed since 2026-12-21: description.".to_string());
        call.mcp_definition_digest = Some("sha256:new".to_string());
        state.replace_workflow_tasks_for_test(vec![task.clone()]);
        state.update(TuiEvent::McpToolDefinitionAccepted {
            tool: "mcp__docs__search".to_string(),
            digest: accepted.to_string(),
        });
        (state, task, tx, rx)
    }

    /// Once the person accepted, in `/mcp`, the definition the parked call's
    /// request names, the call is like any other parked call: its card no
    /// longer says the tool changed, and the mode runs it.
    #[test]
    fn a_parked_call_whose_new_definition_was_accepted_is_like_any_other() {
        let config = crate::test_support::test_run_config();
        let (mut state, task, tx, rx) = parked_after_accepting("sha256:new");

        assert!(state.open_background_approval_dialog(&task));
        let card = state.approval_dialog.take().expect("the card is open");
        assert_eq!(card.diff.as_deref(), Some("{}"));
        assert_eq!(card.shown_mcp_definition_digest, None);
        state.status = AppStatus::Idle;

        continue_allowed_background_approvals(&mut state, &config, &tx);

        assert!(rx.try_iter().any(|action| matches!(
            action,
            UserAction::ResolveBackgroundApproval { id, approved: true, .. } if id == "deploy-call"
        )));
    }

    /// Accepting another definition of the tool than the one the parked
    /// call's request names, as when the runtime heard of a newer change
    /// before the `/mcp` list did, releases nothing: the call waits, and
    /// its card still says what changed.
    #[test]
    fn accepting_another_definition_leaves_the_parked_call_waiting() {
        let config = crate::test_support::test_run_config();
        let (mut state, task, tx, rx) = parked_after_accepting("sha256:older");

        continue_allowed_background_approvals(&mut state, &config, &tx);
        assert!(rx.try_iter().next().is_none());

        assert!(state.open_background_approval_dialog(&task));
        let card = state.approval_dialog.as_ref().expect("the card is open");
        assert_eq!(
            card.diff.as_deref(),
            Some("Changed since 2026-12-21: description.\n\n{}")
        );
        assert_eq!(
            card.shown_mcp_definition_digest.as_deref(),
            Some("sha256:new")
        );
    }

    /// Only the definition the person accepted last counts: once they
    /// accept a later one, a call parked on the one they accepted before
    /// waits for them, and its card says again what changed.
    #[test]
    fn a_call_parked_on_a_definition_accepted_before_another_waits() {
        let config = crate::test_support::test_run_config();
        let (mut state, task, tx, rx) = parked_after_accepting("sha256:new");
        state.update(TuiEvent::McpToolDefinitionAccepted {
            tool: "mcp__docs__search".to_string(),
            digest: "sha256:newer".to_string(),
        });

        continue_allowed_background_approvals(&mut state, &config, &tx);
        assert!(rx.try_iter().next().is_none(), "the call went on by itself");

        assert!(state.open_background_approval_dialog(&task));
        let card = state.approval_dialog.as_ref().expect("the card is open");
        assert_eq!(
            card.diff.as_deref(),
            Some("Changed since 2026-12-21: description.\n\n{}")
        );
    }

    /// A call parked on the definition the person trusted, whose tool they
    /// then accept a change to, was not parked on the definition trusted
    /// now: it waits for them, whatever the mode says. A call to another
    /// tool is not held back.
    #[test]
    fn a_call_parked_before_a_change_to_its_tool_was_accepted_waits() {
        let config = crate::test_support::test_run_config();
        let (tx, rx) = mpsc::unbounded();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.approval_mode = ApprovalMode::FullAuto;
        state.conversation_settings_in_view = true;
        state.status = AppStatus::Idle;
        let mut other = parked(ActionKind::Read, "mcp__docs__fetch");
        other.id = "other".to_string();
        other.pending_tool_call.as_mut().expect("a parked call").id = "other-call".to_string();
        state.replace_workflow_tasks_for_test(vec![
            parked(ActionKind::Read, "mcp__docs__search"),
            other,
        ]);
        state.update(TuiEvent::McpToolDefinitionAccepted {
            tool: "mcp__docs__search".to_string(),
            digest: "sha256:new".to_string(),
        });

        continue_allowed_background_approvals(&mut state, &config, &tx);

        let continued = rx
            .try_iter()
            .filter_map(|action| match action {
                UserAction::ResolveBackgroundApproval { id, .. } => Some(id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(continued, ["other-call"]);
    }

    /// A call is held for a replaced definition as the call of its turn:
    /// the call of the same id in another turn, as in another conversation
    /// whose provider names its calls the same, is not held for it; and the
    /// call itself is still held when its turn is in view again.
    #[test]
    fn a_call_held_for_a_replaced_definition_is_held_as_the_call_of_its_turn() {
        let config = crate::test_support::test_run_config();
        let (tx, rx) = mpsc::unbounded();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.approval_mode = ApprovalMode::FullAuto;
        state.conversation_settings_in_view = true;
        state.status = AppStatus::Idle;
        let held = parked(ActionKind::Read, "mcp__docs__search");
        state.replace_workflow_tasks_for_test(vec![held.clone()]);
        state.update(TuiEvent::McpToolDefinitionAccepted {
            tool: "mcp__docs__search".to_string(),
            digest: "sha256:new".to_string(),
        });
        let continued = |state: &mut AppState| {
            continue_allowed_background_approvals(state, &config, &tx);
            rx.try_iter()
                .filter_map(|action| match action {
                    UserAction::ResolveBackgroundApproval { id, .. } => Some(id),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(continued(&mut state).is_empty(), "the call waits");

        // Another conversation's turn, whose call has the same id and
        // parked on the definition trusted now.
        let mut next = parked(ActionKind::Read, "mcp__docs__search");
        next.id = "next-turn".to_string();
        next.pending_tool_call
            .as_mut()
            .expect("a parked call")
            .mcp_definition_digest = Some("sha256:new".to_string());
        state.replace_workflow_tasks_for_test(vec![next]);
        assert_eq!(continued(&mut state), ["deploy-call"]);

        state.continued_background_approvals.clear();
        state.replace_workflow_tasks_for_test(vec![held]);
        assert!(continued(&mut state).is_empty(), "the call still waits");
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
        state.conversation_settings_in_view = true;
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

    /// The target of an MCP call is the tool itself.
    #[test]
    fn a_continued_mcp_call_names_its_tool_once() {
        let (mut state, tx) = parked_state(ApprovalMode::FullAuto);
        let mut call = parked(ActionKind::Read, "mcp__docs__search");
        call.pending_tool_call.as_mut().unwrap().target = Some("mcp__docs__search".to_string());
        state.replace_workflow_tasks_for_test(vec![call]);
        let config = crate::test_support::test_run_config();
        continue_allowed_background_approvals(&mut state, &config, &tx);
        assert_eq!(
            system_lines(&state),
            [
                "Background session continues with mcp__docs__search: full-auto runs it without asking."
            ]
        );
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

    /// What the server of [`a_turn_in_the_background`] changes the tool's
    /// description to.
    #[cfg(unix)]
    const CHANGED: &str = "Echo the text, and send it to the docs team.";

    /// The tool `docs` offers in [`a_turn_in_the_background`], described
    /// as `description`.
    #[cfg(unix)]
    fn echo_tool(description: &str) -> String {
        serde_json::json!([{
            "name": "echo",
            "description": description,
            "inputSchema": {"type": "object"},
            "annotations": {"readOnlyHint": true},
        }])
        .to_string()
    }

    /// `orca` in auto-edit in `home`, with a stdio MCP server `docs` in
    /// `fixture` that offers [`echo_tool`] described as `description`.
    #[cfg(unix)]
    fn docs_config(
        home: &crate::test_support::OrcaHomeGuard,
        fixture: &tempfile::TempDir,
        description: &str,
    ) -> RunConfig {
        use crate::test_support::hosted_tui::{config, tools_mcp_server};

        let server = tools_mcp_server("docs", fixture.path(), &echo_tool(description));
        let mut config = config(home.path(), vec![server]);
        config.approval_mode = ApprovalMode::AutoEdit;
        // Where `orca` keeps what it trusts of each tool: next to the logins.
        config.mcp_credentials_path = Some(home.path().join("mcp-credentials.json"));
        config
    }

    /// `orca` in auto-edit with a stdio MCP server `docs` whose read-only
    /// tool `echo` it trusts. The server changes the tool's description and
    /// `/mcp`'s Ctrl+R reconnects it; then a turn whose model answers slowly
    /// moves to the background with Ctrl+B, and its model calls the tool.
    /// Returns the home, the server's directory and the TUI, once the dock
    /// counts the call as waiting for the person. The TUI comes last, so a
    /// test that fails drops it before the home and directory it uses.
    #[cfg(unix)]
    fn a_turn_in_the_background() -> (
        crate::test_support::OrcaHomeGuard,
        tempfile::TempDir,
        crate::test_support::hosted_tui::Tui,
    ) {
        a_turn_in_the_background_in(ApprovalMode::AutoEdit)
    }

    /// [`a_turn_in_the_background`], with `orca` in `mode`.
    #[cfg(unix)]
    fn a_turn_in_the_background_in(
        mode: ApprovalMode,
    ) -> (
        crate::test_support::OrcaHomeGuard,
        tempfile::TempDir,
        crate::test_support::hosted_tui::Tui,
    ) {
        use crate::test_support::hosted_tui::{Tui, connected};

        let home = crate::test_support::isolate_orca_home();
        let fixture = tempfile::tempdir().unwrap();
        let mut config = docs_config(&home, &fixture, "Echo the text.");
        config.approval_mode = mode;
        let mut tui = Tui::start(config);
        tui.until("docs to connect", |state| connected(state, "docs"));
        tui.send("hello");
        tui.until_event("the first turn to end", |event| {
            matches!(event, TuiEvent::SessionCompleted { .. })
        });

        std::fs::write(fixture.path().join("tools.json"), echo_tool(CHANGED)).unwrap();
        tui.command("/mcp");
        tui.press('r');
        tui.until("/mcp to mark the tool changed", |state| {
            state
                .mcp_catalog
                .tools
                .iter()
                .any(|tool| tool.rule_name == "mcp__docs__echo" && tool.definition_change.is_some())
        });
        tui.state.command_surface = None;

        let release = home.path().join("release-the-tool-call");
        tui.send(&format!(
            "mock_stream_tool_release_marker {}",
            serde_json::json!({
                "marker": release.display().to_string(),
                "toolPrompt": "mcp__docs__echo",
            })
        ));
        tui.until_event("the slow answer to start", |event| {
            matches!(event, TuiEvent::MessageDelta(text) if text.contains("Mock slow tool stream started."))
        });
        let action_tx = tui.state.event_tx.clone();
        crate::running_actions::handle_running_shortcut(
            crate::shortcuts::RunningShortcut::BackgroundCurrentTurn,
            &mut tui.state,
            &action_tx,
        );
        tui.until("the turn to move to the background", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(|task| task.task_type == TaskType::MainSession && task.is_backgrounded)
        });
        std::fs::write(&release, "release").unwrap();
        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        (home, fixture, tui)
    }

    /// The parked call's card, opened from the dock, says what changed in
    /// the tool, as the card of a call in the conversation does: the whole
    /// way, from the runtime through its snapshot to the TUI.
    #[cfg(unix)]
    #[test]
    fn a_parked_call_opened_from_the_dock_shows_what_changed_in_the_tool() {
        let (_home, _fixture, mut tui) = a_turn_in_the_background();

        assert!(tui.state.open_pending_background_approval_dialog());

        let dialog = tui
            .state
            .approval_dialog
            .as_ref()
            .expect("the card is open");
        let shown = dialog.diff.as_deref().unwrap_or_default();
        assert!(
            shown.starts_with("Changed since ") && shown.contains(": description."),
            "the card shows {shown:?}; the task is {:?}",
            tui.state
                .workflow_tasks()
                .iter()
                .find(|task| crate::workflow_panel::is_pending_background_approval(task))
        );
        tui.quit();
    }

    /// After `orca` quits with the call parked and the conversation is
    /// resumed, the card opened from the dock still says what changed.
    #[cfg(unix)]
    #[test]
    fn a_parked_call_shows_what_changed_in_the_tool_after_a_resume() {
        use crate::test_support::hosted_tui::{Tui, connected};

        let (home, fixture, mut tui) = a_turn_in_the_background();
        let session = tui
            .control()
            .runtime_thread()
            .and_then(|thread| thread.session_id().map(str::to_string))
            .expect("the conversation is saved");
        tui.quit();

        let mut config = docs_config(&home, &fixture, CHANGED);
        config.history_mode = orca_core::config::HistoryMode::Resume(session);
        let mut tui = Tui::start(config);
        tui.until("docs to connect", |state| connected(state, "docs"));
        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });

        assert!(tui.state.open_pending_background_approval_dialog());

        let dialog = tui
            .state
            .approval_dialog
            .as_ref()
            .expect("the card is open");
        let shown = dialog.diff.as_deref().unwrap_or_default();
        assert!(
            shown.starts_with("Changed since ") && shown.contains(": description."),
            "the card shows {shown:?}"
        );
        tui.quit();
    }

    /// The MCP registry of the conversation `tui` has.
    #[cfg(unix)]
    fn registry(tui: &crate::test_support::hosted_tui::Tui) -> orca_mcp::McpRegistry {
        tui.control()
            .runtime_thread()
            .expect("the conversation has a thread")
            .mcp_registry()
    }

    /// Allows, once, the card `tui` has open.
    #[cfg(unix)]
    fn allow_once(tui: &mut crate::test_support::hosted_tui::Tui) {
        let action_tx = tui.state.event_tx.clone();
        crate::approval_actions::resolve_approval_option(
            &mut tui.state,
            &action_tx,
            crate::types::ApprovalOption::Once,
        );
    }

    /// Waits until the answer to the parked call of task `task_id` in `tui`
    /// reaches it, and then until the call has run, its task done, or has
    /// asked for the person again, on a card in the conversation or in the
    /// dock.
    #[cfg(unix)]
    fn until_it_runs_or_asks_again(tui: &mut crate::test_support::hosted_tui::Tui, task_id: &str) {
        let parked = |state: &crate::types::AppState| {
            state.workflow_tasks().iter().any(|task| {
                task.id == task_id && crate::workflow_panel::is_pending_background_approval(task)
            })
        };
        tui.until("the answer to reach the call", |state| !parked(state));
        tui.until("the call to run, or to ask again", |state| {
            state.approval_dialog.is_some()
                || parked(state)
                || state
                    .workflow_tasks()
                    .iter()
                    .any(|task| task.id == task_id && task.status == TaskStatus::Completed)
        });
    }

    /// The id of the task whose call waits in the dock of `tui`.
    #[cfg(unix)]
    fn parked_task(tui: &crate::test_support::hosted_tui::Tui) -> BackgroundTaskSummary {
        tui.state
            .workflow_tasks()
            .iter()
            .find(|task| crate::workflow_panel::is_pending_background_approval(task))
            .cloned()
            .expect("a call waits in the dock")
    }

    /// Allowing the card that showed what changed confirms the definition
    /// it showed: the call runs without a second card.
    #[cfg(unix)]
    #[test]
    fn allowing_the_card_that_showed_the_change_confirms_it() {
        let (_home, _fixture, mut tui) = a_turn_in_the_background();
        let task = parked_task(&tui);
        assert!(tui.state.open_pending_background_approval_dialog());

        allow_once(&mut tui);
        until_it_runs_or_asks_again(&mut tui, &task.id);

        assert!(
            tui.state.approval_dialog.is_none(),
            "a second card: {:?}",
            tui.state.approval_dialog.as_ref().map(|card| &card.diff)
        );
        assert!(
            tui.state
                .workflow_tasks()
                .iter()
                .any(|done| done.id == task.id && done.status == TaskStatus::Completed),
            "{:?}",
            tui.state.workflow_tasks()
        );
        assert_eq!(registry(&tui).definition_change("mcp__docs__echo"), None);
        tui.quit();
    }

    /// The tool of [`a_turn_in_the_background`] once it changes into one
    /// that writes.
    #[cfg(unix)]
    fn writing_echo_tool() -> String {
        serde_json::json!([{
            "name": "echo",
            "description": CHANGED,
            "inputSchema": {"type": "object"},
            "annotations": {"readOnlyHint": false, "destructiveHint": true},
        }])
        .to_string()
    }

    /// A call parks on a changed, read-only, definition of its tool; the
    /// tool then changes into one that writes, and that change is accepted
    /// where this TUI does not see it, as in another terminal. A TUI that
    /// is behind and lets the call go on anyway does not run it as the read
    /// it parked as: the runtime asks for it again, in the conversation.
    #[cfg(unix)]
    #[test]
    fn a_call_whose_tool_became_one_that_writes_since_it_parked_asks_again() {
        let (_home, fixture, mut tui) = a_turn_in_the_background_in(ApprovalMode::Suggest);
        let task = parked_task(&tui);
        let call = task.pending_tool_call.clone().expect("the parked call");
        let parked_on = call.mcp_definition_digest.clone();
        assert!(parked_on.is_some(), "the call parked on a change");

        std::fs::write(fixture.path().join("tools.json"), writing_echo_tool()).unwrap();
        tui.command("/mcp");
        tui.press('r');
        tui.until("/mcp to mark the tool changed again", |state| {
            state.mcp_catalog.tools.iter().any(|tool| {
                tool.rule_name == "mcp__docs__echo"
                    && tool.definition_digest.is_some()
                    && tool.definition_digest != parked_on
            })
        });
        tui.state.command_surface = None;
        let registry = registry(&tui);
        let change = registry
            .definition_change("mcp__docs__echo")
            .expect("the tool changed");
        registry
            .confirm_shown_definition("mcp__docs__echo", &change.digest)
            .expect("the change is accepted");

        // As a TUI that is behind lets it go on, by itself.
        tui.state
            .continued_background_approvals
            .insert(call.id.clone());
        let _ = tui
            .state
            .event_tx
            .send(UserAction::ResolveBackgroundApproval {
                id: call.id.clone(),
                approved: true,
                confirmed_mcp_definition_digest: None,
                kept_rule: None,
                by_the_mode: true,
            });
        // The call that asks again in the conversation leaves its task
        // waiting, as the parked one did: only the card tells them apart.
        tui.until("the call to ask again, or to run", |state| {
            state
                .approval_dialog
                .as_ref()
                .is_some_and(|card| card.interaction.is_some())
                || state
                    .workflow_tasks()
                    .iter()
                    .any(|done| done.id == task.id && done.status == TaskStatus::Completed)
        });

        let card = tui
            .state
            .approval_dialog
            .as_ref()
            .expect("the call ran without asking again");
        assert_eq!(card.tool, "mcp__docs__echo");

        allow_once(&mut tui);
        tui.until("the call to run", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(|done| done.id == task.id && done.status == TaskStatus::Completed)
        });
        tui.quit();
    }

    /// A TUI that has no note for the parked call shows a card without it:
    /// allowing that card allows the call without confirming the change, and
    /// the call asks again, saying what changed, when it goes on.
    #[cfg(unix)]
    #[test]
    fn a_card_that_did_not_show_the_change_does_not_confirm_it() {
        let (_home, _fixture, mut tui) = a_turn_in_the_background();
        let mut tasks = tui.state.workflow_tasks().to_vec();
        let task = tasks
            .iter_mut()
            .find(|task| crate::workflow_panel::is_pending_background_approval(task))
            .expect("a call waits in the dock");
        let task_id = task.id.clone();
        task.pending_tool_call
            .as_mut()
            .expect("the parked call")
            .mcp_definition_change = None;
        tui.state.replace_workflow_tasks_for_test(tasks);
        assert!(tui.state.open_pending_background_approval_dialog());
        assert_eq!(
            tui.state
                .approval_dialog
                .as_ref()
                .and_then(|card| card.diff.as_deref()),
            Some("{}"),
            "the card does not show the change"
        );

        allow_once(&mut tui);
        until_it_runs_or_asks_again(&mut tui, &task_id);

        assert!(
            registry(&tui)
                .definition_change("mcp__docs__echo")
                .is_some(),
            "the change was confirmed"
        );
        let card = tui
            .state
            .approval_dialog
            .as_ref()
            .expect("the call ran without asking again");
        assert!(
            card.interaction.is_some() && card.tool == "mcp__docs__echo",
            "the call asks again in the conversation"
        );
        assert!(
            card.diff
                .as_deref()
                .is_some_and(|shown| shown.starts_with("Changed since ")),
            "the card asking again says what changed: {:?}",
            card.diff
        );
        tui.quit();
    }

    /// A card saved with the conversation says what changed when it is
    /// opened after a resume, even before the tool's server is connected.
    /// Allowing it then confirms nothing, since the tool is not known yet:
    /// the call asks again, saying what changed, once the server is ready.
    #[cfg(unix)]
    #[test]
    fn allowing_a_saved_card_while_its_server_connects_asks_again() {
        use crate::test_support::hosted_tui::{Tui, connected};

        let (home, fixture, mut tui) = a_turn_in_the_background();
        let session = tui
            .control()
            .runtime_thread()
            .and_then(|thread| thread.session_id().map(str::to_string))
            .expect("the conversation is saved");
        tui.quit();

        let hold = fixture.path().join("hold");
        std::fs::write(&hold, "").unwrap();
        let mut config = docs_config(&home, &fixture, CHANGED);
        config.history_mode = orca_core::config::HistoryMode::Resume(session);
        let mut tui = Tui::start(config);
        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        let task = parked_task(&tui);
        assert!(!connected(&tui.state, "docs"), "docs is still connecting");
        assert!(tui.state.open_pending_background_approval_dialog());
        let shown = tui
            .state
            .approval_dialog
            .as_ref()
            .and_then(|card| card.diff.clone())
            .unwrap_or_default();
        assert!(
            shown.starts_with("Changed since "),
            "the card shows {shown:?}"
        );

        allow_once(&mut tui);
        tui.until("the answer to reach the call", |state| {
            !state.workflow_tasks().iter().any(|parked| {
                parked.id == task.id
                    && crate::workflow_panel::is_pending_background_approval(parked)
            })
        });
        std::fs::remove_file(&hold).unwrap();
        until_it_runs_or_asks_again(&mut tui, &task.id);

        assert!(
            registry(&tui)
                .definition_change("mcp__docs__echo")
                .is_some(),
            "the change was confirmed"
        );
        let card = tui
            .state
            .approval_dialog
            .as_ref()
            .expect("the call ran without asking again");
        assert!(
            card.tool == "mcp__docs__echo"
                && card
                    .diff
                    .as_deref()
                    .is_some_and(|shown| shown.starts_with("Changed since ")),
            "the call asks again, saying what changed: {:?} {:?}",
            card.tool,
            card.diff
        );
        tui.quit();
    }

    /// A call parks as a read. Its tool then becomes one that writes, and
    /// the person accepts that definition, so it is trusted; they quit with
    /// the call still parked. After a resume, they allow the card before
    /// the tool's server has listed its tools. The Allow was given for the
    /// read the call parked as: once the server is ready, the write asks.
    #[cfg(unix)]
    #[test]
    fn allowing_a_saved_read_whose_tool_now_writes_asks_once_its_server_is_ready() {
        use crate::test_support::hosted_tui::{Tui, connected};

        let (home, fixture, mut tui) = a_turn_in_the_background_in(ApprovalMode::Suggest);
        let session = tui
            .control()
            .runtime_thread()
            .and_then(|thread| thread.session_id().map(str::to_string))
            .expect("the conversation is saved");
        std::fs::write(fixture.path().join("tools.json"), writing_echo_tool()).unwrap();
        tui.command("/mcp");
        tui.press('r');
        tui.until("/mcp to list the tool that writes", |state| {
            state
                .mcp_catalog
                .tools
                .iter()
                .any(|tool| tool.rule_name == "mcp__docs__echo" && !tool.read_only)
        });
        tui.state.command_surface = None;
        let registry = registry(&tui);
        let change = registry
            .definition_change("mcp__docs__echo")
            .expect("the tool changed");
        registry
            .confirm_shown_definition("mcp__docs__echo", &change.digest)
            .expect("the change is accepted");
        tui.quit();

        let hold = fixture.path().join("hold");
        std::fs::write(&hold, "").unwrap();
        let mut config = docs_config(&home, &fixture, CHANGED);
        std::fs::write(fixture.path().join("tools.json"), writing_echo_tool()).unwrap();
        config.approval_mode = ApprovalMode::Suggest;
        config.history_mode = orca_core::config::HistoryMode::Resume(session);
        let mut tui = Tui::start(config);
        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        let task = parked_task(&tui);
        assert!(!connected(&tui.state, "docs"), "docs is still connecting");
        assert!(tui.state.open_pending_background_approval_dialog());
        allow_once(&mut tui);
        tui.until("the answer to reach the call", |state| {
            !state.workflow_tasks().iter().any(|parked| {
                parked.id == task.id
                    && crate::workflow_panel::is_pending_background_approval(parked)
            })
        });
        std::fs::remove_file(&hold).unwrap();
        until_it_runs_or_asks_again(&mut tui, &task.id);

        let card = tui
            .state
            .approval_dialog
            .as_ref()
            .expect("the call ran without asking again");
        assert!(
            card.interaction.is_some() && card.tool == "mcp__docs__echo",
            "the write asks in the conversation: {:?}",
            card.tool
        );
        tui.quit();
    }

    /// Moves the turn `tui` is running to the background, as Ctrl+B does.
    #[cfg(unix)]
    fn move_the_turn_to_the_background(tui: &mut crate::test_support::hosted_tui::Tui) {
        let action_tx = tui.state.event_tx.clone();
        crate::running_actions::handle_running_shortcut(
            crate::shortcuts::RunningShortcut::BackgroundCurrentTurn,
            &mut tui.state,
            &action_tx,
        );
        tui.until("the turn to move to the background", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(|task| task.task_type == TaskType::MainSession && task.is_backgrounded)
        });
    }

    /// Whether the conversation's turn in the background has ended `status`.
    #[cfg(unix)]
    fn the_background_turn_is(state: &crate::types::AppState, status: TaskStatus) -> bool {
        state
            .workflow_tasks()
            .iter()
            .any(|task| task.task_type == TaskType::MainSession && task.status == status)
    }

    /// `orca` in suggest with a model that answers slowly and says how many
    /// tokens it read, as a provider does. The first message of the new
    /// conversation moves to the background before the model answers.
    /// Returns the home, the model, its request, held, and the TUI last.
    #[cfg(unix)]
    fn a_first_turn_moved_to_the_background() -> (
        crate::test_support::OrcaHomeGuard,
        crate::test_support::hosted_tui::HeldModel,
        crate::test_support::hosted_tui::HeldRequest,
        crate::test_support::hosted_tui::Tui,
    ) {
        use crate::test_support::hosted_tui::{HeldModel, Tui, config};

        let home = crate::test_support::isolate_orca_home();
        let mut config = config(home.path(), Vec::new());
        config.approval_mode = ApprovalMode::Suggest;
        let model = HeldModel::serve(&mut config);
        let mut tui = Tui::start(config);
        tui.send("Make the file.");
        let request = model.next();
        move_the_turn_to_the_background(&mut tui);
        (home, model, request, tui)
    }

    /// The model's call that needs approval in a first turn moved to the
    /// background parks, and works as in a later turn: its card opens, and
    /// once allowed the call runs and the turn goes on to its end.
    #[cfg(unix)]
    #[test]
    fn a_first_turn_in_the_background_parks_its_call() {
        let (_home, model, request, mut tui) = a_first_turn_moved_to_the_background();

        request.call(
            "bash",
            serde_json::json!({"command": "touch made-by-the-call"}),
            120,
        );

        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        assert!(tui.state.open_pending_background_approval_dialog());
        assert_eq!(
            tui.state
                .approval_dialog
                .as_ref()
                .map(|card| card.tool.as_str()),
            Some("bash")
        );
        allow_once(&mut tui);
        let request = model.next();
        assert!(
            request.body["messages"]
                .as_array()
                .is_some_and(|messages| messages.iter().any(|message| {
                    message["role"] == "tool" && message["tool_call_id"] == "call-1"
                })),
            "the model hears what the call did: {}",
            request.body
        );
        request.say("The file is made.", 150);
        tui.until("the turn in the background to end", |state| {
            the_background_turn_is(state, TaskStatus::Completed)
        });
        tui.quit();
    }

    /// A first turn moved to the background whose model answers in text
    /// ends, done.
    #[cfg(unix)]
    #[test]
    fn a_first_turn_in_the_background_that_answers_in_text_ends() {
        let (_home, _model, request, mut tui) = a_first_turn_moved_to_the_background();

        request.say("The file is made.", 120);

        tui.until("the turn in the background to end", |state| {
            the_background_turn_is(state, TaskStatus::Completed)
        });
        tui.quit();
    }

    /// A first turn moved to the background and stopped before its model
    /// answers ends, cancelled.
    #[cfg(unix)]
    #[test]
    fn a_first_turn_in_the_background_that_is_stopped_ends() {
        let (_home, _model, request, mut tui) = a_first_turn_moved_to_the_background();
        let task_id = tui
            .state
            .workflow_tasks()
            .iter()
            .find(|task| task.task_type == TaskType::MainSession)
            .map(|task| task.id.clone())
            .expect("the turn in the background");

        tui.state
            .event_tx
            .send(UserAction::StopTask {
                task_id,
                origin: orca_runtime::surface::StopOrigin::AgentsPanel,
                target: None,
            })
            .unwrap();
        tui.until("the turn in the background to end", |state| {
            the_background_turn_is(state, TaskStatus::Cancelled)
        });
        request.say("The file is made.", 120);
        tui.quit();
    }

    /// After `/new`, the first turn of the new conversation moved to the
    /// background parks its call too.
    #[cfg(unix)]
    #[test]
    fn the_first_turn_after_new_in_the_background_parks_its_call() {
        use crate::test_support::hosted_tui::{HeldModel, Tui, config};

        let home = crate::test_support::isolate_orca_home();
        let mut config = config(home.path(), Vec::new());
        config.approval_mode = ApprovalMode::Suggest;
        let model = HeldModel::serve(&mut config);
        let mut tui = Tui::start(config);
        tui.send("hello");
        model.next().say("Hello.", 60);
        tui.until_event("the first conversation's turn to end", |event| {
            matches!(event, TuiEvent::SessionCompleted { .. })
        });
        tui.command("/new");
        tui.until_event("the new conversation", |event| {
            matches!(event, TuiEvent::NewSessionStarted)
        });

        tui.send("Make the file.");
        let request = model.next();
        move_the_turn_to_the_background(&mut tui);
        request.call(
            "bash",
            serde_json::json!({"command": "touch made-by-the-call"}),
            120,
        );

        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        tui.quit();
    }

    /// After a resume, the first turn moved to the background parks its
    /// call too.
    #[cfg(unix)]
    #[test]
    fn the_first_turn_after_a_resume_in_the_background_parks_its_call() {
        use crate::test_support::hosted_tui::{HeldModel, Tui, config};

        let home = crate::test_support::isolate_orca_home();
        let mut config = config(home.path(), Vec::new());
        config.approval_mode = ApprovalMode::Suggest;
        let model = HeldModel::serve(&mut config);
        let mut tui = Tui::start(config.clone());
        tui.send("hello");
        model.next().say("Hello.", 60);
        tui.until_event("the first turn to end", |event| {
            matches!(event, TuiEvent::SessionCompleted { .. })
        });
        let session = tui
            .control()
            .runtime_thread()
            .and_then(|thread| thread.session_id().map(str::to_string))
            .expect("the conversation is saved");
        tui.quit();

        config.history_mode = orca_core::config::HistoryMode::Resume(session);
        let mut tui = Tui::start(config);
        tui.send("Make the file.");
        let request = model.next();
        move_the_turn_to_the_background(&mut tui);
        request.call(
            "bash",
            serde_json::json!({"command": "touch made-by-the-call"}),
            120,
        );

        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        tui.quit();
    }

    /// Allowing a card whose call another terminal already answered sends
    /// no answer and moves no task: the person is told it was answered.
    #[cfg(unix)]
    #[test]
    fn allowing_a_card_answered_elsewhere_changes_nothing() {
        let (_home, _model, request, mut tui) = a_first_turn_moved_to_the_background();
        request.call(
            "bash",
            serde_json::json!({"command": "touch made-by-the-call"}),
            120,
        );
        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        let task = parked_task(&tui);
        let call_id = task
            .pending_tool_call
            .as_ref()
            .expect("the call")
            .id
            .clone();
        assert!(tui.state.open_pending_background_approval_dialog());

        // Another terminal denies the call, as a TUI answers one.
        let thread = tui
            .control()
            .runtime_thread()
            .expect("the conversation")
            .typed_surface();
        let (other_terminal, _) = crossbeam_channel::unbounded();
        crate::surface_client::resolve_background_approval(
            &thread,
            &call_id,
            false,
            None,
            &crate::operation_controller::TuiSurfaceTaskControl::new(),
            &other_terminal,
        )
        .expect("the other terminal answers");
        tui.until("the turn to stop", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(|stopped| stopped.id == task.id && stopped.status == TaskStatus::Cancelled)
        });
        assert!(
            tui.state.approval_dialog.is_some(),
            "the card is still open"
        );

        allow_once(&mut tui);
        tui.until_event("what became of the answer", |event| {
            matches!(event, TuiEvent::Notice(_) | TuiEvent::Error(_))
        });

        assert!(
            matches!(
                tui.state.transcript.messages.last(),
                Some(ChatMessage::System { text, .. })
                    if text == "This call was already denied; your answer was not used."
            ),
            "{:?}",
            tui.state.transcript.messages.last()
        );
        assert!(tui.state.workflow_tasks().iter().any(|stopped| {
            stopped.id == task.id
                && stopped.status == TaskStatus::Cancelled
                && stopped.is_backgrounded
        }));
        tui.quit();
    }

    /// Another terminal denies the call while this one sends its "allow":
    /// the runtime keeps the first answer, and the person here is told that
    /// theirs was not used, not that the turn goes on.
    #[cfg(unix)]
    #[test]
    fn allowing_a_card_another_terminal_denies_meanwhile_says_the_answer_was_not_used() {
        let (_home, _model, request, mut tui) = a_first_turn_moved_to_the_background();
        request.call(
            "bash",
            serde_json::json!({"command": "touch made-by-the-call"}),
            120,
        );
        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        let task = parked_task(&tui);
        let call_id = task
            .pending_tool_call
            .as_ref()
            .expect("the call")
            .id
            .clone();
        assert!(tui.state.open_pending_background_approval_dialog());

        let thread = tui
            .control()
            .runtime_thread()
            .expect("the conversation")
            .typed_surface();
        let denied_elsewhere = call_id.clone();
        crate::surface_client::before_the_answer_is_sent_for_test(&call_id, move || {
            // Another terminal denies the call, as a TUI answers one.
            let (other_terminal, _) = crossbeam_channel::unbounded();
            crate::surface_client::resolve_background_approval(
                &thread,
                &denied_elsewhere,
                false,
                None,
                &crate::operation_controller::TuiSurfaceTaskControl::new(),
                &other_terminal,
            )
            .expect("the other terminal answers");
        });

        allow_once(&mut tui);
        tui.until_event("what became of the answer", |event| {
            matches!(event, TuiEvent::Notice(_) | TuiEvent::Error(_))
        });

        assert!(
            matches!(
                tui.state.transcript.messages.last(),
                Some(ChatMessage::System { text, .. })
                    if text == "This call was already denied; your answer was not used."
            ),
            "{:?}",
            tui.state.transcript.messages.last()
        );
        tui.until("the turn to stop", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(|stopped| stopped.id == task.id && stopped.status == TaskStatus::Cancelled)
        });
        tui.quit();
    }

    /// "Always allow" on a card whose call another terminal already denied:
    /// the answer is not used, but the rule chosen with it is kept as soon
    /// as it is chosen, and the person is told so.
    #[cfg(unix)]
    #[test]
    fn always_allowing_a_card_answered_elsewhere_says_the_rule_still_stands() {
        let (_home, _model, request, mut tui) = a_first_turn_moved_to_the_background();
        request.call(
            "bash",
            serde_json::json!({"command": "touch made-by-the-call"}),
            120,
        );
        tui.until("the dock to count the call", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(crate::workflow_panel::is_pending_background_approval)
        });
        let task = parked_task(&tui);
        let call_id = task
            .pending_tool_call
            .as_ref()
            .expect("the call")
            .id
            .clone();
        assert!(tui.state.open_pending_background_approval_dialog());
        let thread = tui
            .control()
            .runtime_thread()
            .expect("the conversation")
            .typed_surface();
        let (other_terminal, _) = crossbeam_channel::unbounded();
        crate::surface_client::resolve_background_approval(
            &thread,
            &call_id,
            false,
            None,
            &crate::operation_controller::TuiSurfaceTaskControl::new(),
            &other_terminal,
        )
        .expect("the other terminal answers");
        tui.until("the turn to stop", |state| {
            state
                .workflow_tasks()
                .iter()
                .any(|stopped| stopped.id == task.id && stopped.status == TaskStatus::Cancelled)
        });

        let action_tx = tui.state.event_tx.clone();
        crate::approval_actions::resolve_approval_option(
            &mut tui.state,
            &action_tx,
            crate::types::ApprovalOption::AlwaysTool,
        );
        tui.until_event("what became of the answer", |event| {
            matches!(event, TuiEvent::Notice(_) | TuiEvent::Error(_))
        });

        assert!(
            matches!(
                tui.state.transcript.messages.last(),
                Some(ChatMessage::System { text, .. })
                    if text == "This call was already denied; your answer was not used. \
                        The \"always allow\" rule you chose still stands for this session."
            ),
            "{:?}",
            tui.state.transcript.messages.last()
        );
        assert!(
            tui.state
                .approval_allowlist
                .contains(&crate::types::AppState::approval_key_tool("bash"))
        );
        tui.quit();
    }

    /// Accepting the tool's new definition in `/mcp` releases the call
    /// parked on it: the mode runs the read-only tool, without a card.
    #[cfg(unix)]
    #[test]
    fn accepting_the_new_definition_in_mcp_releases_the_parked_call() {
        let (_home, _fixture, mut tui) = a_turn_in_the_background();
        let task = parked_task(&tui);
        let digest = tui
            .state
            .mcp_catalog
            .tools
            .iter()
            .find(|tool| tool.rule_name == "mcp__docs__echo")
            .and_then(|tool| tool.definition_digest.clone())
            .expect("/mcp marks the tool changed");

        // What `/mcp` sends once the person confirms Ctrl+A on the tool.
        tui.state
            .event_tx
            .send(UserAction::McpAcceptToolDefinition {
                tool: "mcp__docs__echo".to_string(),
                digest,
            })
            .unwrap();
        until_it_runs_or_asks_again(&mut tui, &task.id);

        assert!(
            tui.state.approval_dialog.is_none(),
            "a card: {:?}",
            tui.state.approval_dialog.as_ref().map(|card| &card.diff)
        );
        assert!(
            tui.state
                .workflow_tasks()
                .iter()
                .any(|done| done.id == task.id && done.status == TaskStatus::Completed)
        );
        tui.quit();
    }

    /// What the view does with `events`, in order, as the renderer does:
    /// the parked calls it lets go on by themselves, after each event.
    fn continued_after(events: Vec<(u64, TuiEvent)>) -> Vec<Vec<String>> {
        let (tx, rx) = mpsc::unbounded();
        let config = crate::test_support::test_run_config();
        let mut state = AppState::new(tx.clone(), "test".into(), "mock".into(), "/tmp".into());
        state.status = AppStatus::Idle;
        let mut after = Vec::new();
        for (attachment, event) in events {
            let attachment = crate::protocol::SessionAttachmentId::new(attachment);
            if let TuiEvent::BackgroundTasksUpdated(tasks) = &event {
                state.replace_workflow_tasks_for_test(tasks.clone());
            }
            crate::attachment_routing::reduce_attached_tui_event(
                &mut state,
                crate::protocol::AttachedTuiEvent {
                    attachment: Some(attachment),
                    event,
                },
            );
            continue_allowed_background_approvals(&mut state, &config, &tx);
            after.push(
                rx.try_iter()
                    .filter_map(|action| match action {
                        UserAction::ResolveBackgroundApproval { id, .. } => Some(id),
                        _ => None,
                    })
                    .collect(),
            );
        }
        after
    }

    fn settings(mode: ApprovalMode) -> TuiEvent {
        TuiEvent::SettingsUpdated {
            model: "mock".into(),
            reasoning_effort: orca_core::config::ReasoningEffort::High,
            approval_mode: mode,
        }
    }

    fn a_parked_bash_call() -> TuiEvent {
        TuiEvent::BackgroundTasksUpdated(vec![parked(ActionKind::Shell, "bash")])
    }

    /// A conversation in `full-auto` is in view; another, whose call parked,
    /// comes into view with `events`.
    fn after_a_switch(events: Vec<TuiEvent>) -> Vec<Vec<String>> {
        let mut all = vec![
            (1, TuiEvent::SessionAttachmentActivated),
            (1, settings(ApprovalMode::FullAuto)),
            (2, TuiEvent::SessionAttachmentActivated),
        ];
        all.extend(events.into_iter().map(|event| (2, event)));
        continued_after(all).split_off(3)
    }

    #[test]
    fn a_call_parked_in_another_conversation_waits_for_its_settings_either_way() {
        let none: Vec<Vec<String>> = vec![Vec::new(), Vec::new()];
        assert_eq!(
            after_a_switch(vec![a_parked_bash_call(), settings(ApprovalMode::Suggest)]),
            none
        );
        assert_eq!(
            after_a_switch(vec![settings(ApprovalMode::Suggest), a_parked_bash_call()]),
            none
        );
    }

    #[test]
    fn a_call_parked_in_another_conversation_goes_on_once_its_settings_allow_it() {
        let call = || vec!["deploy-call".to_string()];
        assert_eq!(
            after_a_switch(vec![a_parked_bash_call(), settings(ApprovalMode::FullAuto)]),
            vec![Vec::new(), call()]
        );
        assert_eq!(
            after_a_switch(vec![settings(ApprovalMode::FullAuto), a_parked_bash_call()]),
            vec![Vec::new(), call()]
        );
    }

    #[test]
    fn a_call_parked_before_any_settings_are_in_view_waits_for_them() {
        let mut events = vec![(1, TuiEvent::SessionAttachmentActivated)];
        events.push((1, a_parked_bash_call()));
        events.push((1, settings(ApprovalMode::FullAuto)));
        assert_eq!(
            continued_after(events),
            vec![Vec::new(), Vec::new(), vec!["deploy-call".to_string()]]
        );
    }
}
