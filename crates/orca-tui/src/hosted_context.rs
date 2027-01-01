//! Hosted TUI context-mutation transaction ownership.

use std::sync::{Arc, Mutex};

use crossbeam_channel as mpsc;
use orca_core::config::{HistoryMode, RunConfig};
use orca_runtime::history;
use orca_runtime::runtime_host::{RuntimeHostHandle, RuntimeThreadHandle};

use crate::hosted_session::announce_runtime_ready;
use crate::hosted_session_lifecycle::ensure_hosted_thread;
use crate::operation_controller::TuiSurfaceTaskControl;
use crate::protocol::TuiEvent;
use crate::protocol::TuiMemoryScope;
use crate::surface_actions::TuiSurfaceActions;

pub(crate) enum HostedContextAction {
    Remember {
        scope: TuiMemoryScope,
        note: String,
    },
    Compact,
    Backtrack,
    /// `/rewind`: the conversation's rewindable checkpoints, which come back
    /// as `TuiEvent::RewindCheckpoints`.
    ListRewindCheckpoints,
    /// `/rewind`: apply `mode` to the checkpoint `target`, or with `dry_run`
    /// report what applying it would do.
    RewindCheckpoint {
        target: String,
        mode: orca_core::rewind::RewindMode,
        dry_run: bool,
    },
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_hosted_context_action(
    action: HostedContextAction,
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    event_tx: &mpsc::Sender<TuiEvent>,
    control: &TuiSurfaceTaskControl,
) {
    match action {
        HostedContextAction::Remember { scope, note } => {
            let context = format!(
                "{}{}",
                orca_runtime::runtime_host::REMEMBERED_NOTE_HEADER,
                note.trim()
            );
            let thread_was_missing = thread.is_none();
            if thread.is_none()
                && let Err(error) = ensure_hosted_thread(
                    thread,
                    host,
                    config,
                    preloaded,
                    "Remembered context",
                    event_tx,
                    control,
                )
            {
                let _ = event_tx.send(TuiEvent::Error(error));
                return;
            }
            if thread_was_missing {
                announce_runtime_ready(
                    thread.as_ref().expect("remember thread"),
                    event_tx,
                    control,
                );
            }
            let cfg = config.lock().unwrap().clone();
            if let Some(runtime_thread) = thread.as_ref() {
                let actions = TuiSurfaceActions::new(runtime_thread.typed_surface());
                let cwd = cfg
                    .cwd
                    .clone()
                    .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                match actions.remember(scope, &cwd, &note) {
                    Ok(result) => {
                        use orca_runtime::surface::RememberedNote;
                        let (verb, path) = match result {
                            RememberedNote::Saved(path) => ("Remembered", path),
                            RememberedNote::Already(path) => ("Already remembered", path),
                        };
                        // Pin first so the notice only claims this conversation has the
                        // note when it does; pinning is refused while a turn is running.
                        let pinned = actions.add_pinned_context(&context);
                        let mut notice = format!("{verb} in {}.", path.display());
                        if !cfg.agent_memory {
                            notice.push_str(memory_off_notice(pinned.is_ok()));
                        }
                        let _ = event_tx.send(TuiEvent::Notice(
                            crate::command_surface::single_line(&notice),
                        ));
                        if let Err(error) = pinned {
                            let _ = event_tx.send(TuiEvent::Error(format!(
                                "memory was saved but could not be pinned: {error}"
                            )));
                        }
                    }
                    Err(error) => {
                        let _ =
                            event_tx.send(TuiEvent::Error(format!("failed to remember: {error}")));
                    }
                }
            }
        }
        HostedContextAction::Compact => {
            let Some(runtime_thread) = thread.as_ref() else {
                let _ = event_tx.send(TuiEvent::Compacted {
                    before_messages: 0,
                    after_messages: 0,
                    reason: "manual".into(),
                    strategy: "none".into(),
                    collapsed_messages: 0,
                    status_text: String::new(),
                });
                return;
            };
            let actions = TuiSurfaceActions::new(runtime_thread.typed_surface());
            if let Err(error) = actions.manual_compact(control, event_tx) {
                let _ = event_tx.send(TuiEvent::OperationRejected(format!(
                    "manual compaction failed: {error}"
                )));
            }
        }
        HostedContextAction::Backtrack => {
            let result = thread
                .as_ref()
                .map(|runtime_thread| {
                    TuiSurfaceActions::new(runtime_thread.typed_surface()).backtrack_last_user()
                })
                .transpose();
            match result {
                Ok(Some(Some(prompt))) => {
                    let history_off = matches!(
                        config.lock().expect("run config").history_mode,
                        HistoryMode::Disabled
                    );
                    let cut_in_view = match read_rewound_conversation(thread.as_ref()) {
                        Some(Ok(event)) => {
                            let _ = event_tx.send(event);
                            false
                        }
                        // With history off the surface may not be readable:
                        // the live view is the conversation's only view.
                        Some(Err(_)) if history_off => true,
                        Some(Err(error)) => {
                            let _ = event_tx.send(TuiEvent::Error(error));
                            false
                        }
                        None => false,
                    };
                    let _ = event_tx.send(TuiEvent::Backtracked {
                        prompt: prompt.text,
                        untyped: prompt.untyped,
                        cut_in_view,
                    });
                }
                Ok(Some(None)) | Ok(None) => {
                    let _ = event_tx.send(TuiEvent::NothingToBacktrack);
                }
                Err(error) => {
                    let _ = event_tx.send(TuiEvent::Error(error.to_string()));
                }
            }
        }
        HostedContextAction::ListRewindCheckpoints => {
            let cwd = config
                .lock()
                .expect("run config")
                .cwd
                .clone()
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
            if !orca_runtime::is_rewind_enabled(&cwd) {
                let _ = event_tx.send(TuiEvent::RewindDisabled);
                return;
            }
            if thread.is_none() && preloaded.lock().expect("preloaded history").is_none() {
                let _ = event_tx.send(TuiEvent::RewindCheckpoints(Vec::new()));
                return;
            }
            // A conversation resumed at launch has its history, but no thread
            // yet; the checkpoints belong to that history, so start it first.
            let thread_was_missing = thread.is_none();
            if thread.is_none()
                && let Err(error) = ensure_hosted_thread(
                    thread,
                    host,
                    config,
                    preloaded,
                    "Rewind checkpoints",
                    event_tx,
                    control,
                )
            {
                let _ = event_tx.send(TuiEvent::Error(error));
                return;
            }
            if thread_was_missing {
                announce_runtime_ready(thread.as_ref().expect("rewind thread"), event_tx, control);
            }
            let result = thread
                .as_ref()
                .map(|runtime_thread| {
                    TuiSurfaceActions::new(runtime_thread.typed_surface()).list_rewind_checkpoints()
                })
                .transpose();
            match result {
                Ok(Some(checkpoints)) => {
                    let _ = event_tx.send(TuiEvent::RewindCheckpoints(checkpoints));
                }
                Ok(None) => {
                    let _ = event_tx.send(TuiEvent::RewindCheckpoints(Vec::new()));
                }
                Err(error) => {
                    let _ = event_tx.send(TuiEvent::Error(format!(
                        "failed to list rewind checkpoints: {error}"
                    )));
                }
            }
        }
        HostedContextAction::RewindCheckpoint {
            target,
            mode,
            dry_run,
        } => {
            let result = thread
                .as_ref()
                .map(|runtime_thread| {
                    TuiSurfaceActions::new(runtime_thread.typed_surface())
                        .rewind_checkpoint(&target, mode, dry_run)
                })
                .transpose();
            match result {
                Ok(Some(outcome)) if dry_run => {
                    let _ = event_tx.send(TuiEvent::RewindPreviewed(outcome));
                }
                Ok(Some(outcome)) => {
                    if crate::rewound_view::cuts_conversation(&outcome)
                        && let Some(event) = read_rewound_conversation(thread.as_ref())
                    {
                        let _ = event_tx.send(event.unwrap_or_else(TuiEvent::Error));
                    }
                    let _ = event_tx.send(TuiEvent::RewindCompleted(outcome));
                }
                failure => {
                    let message = failure
                        .err()
                        .unwrap_or_else(|| "no active conversation to rewind".into());
                    let event = if dry_run {
                        TuiEvent::RewindPreviewFailed {
                            target,
                            mode,
                            message,
                        }
                    } else {
                        TuiEvent::RewindFailed(message)
                    };
                    let _ = event_tx.send(event);
                }
            }
        }
    }
}

/// The conversation a rewind or Esc kept, read again from the surface the
/// runtime cut, as a switch back reads it; or why it could not be read, in
/// which case the view stays as it was.
fn read_rewound_conversation(
    thread: Option<&RuntimeThreadHandle>,
) -> Option<Result<TuiEvent, String>> {
    let thread = thread?;
    Some(
        crate::hosted_session::read_hosted_projection_batch(
            thread,
            crate::hosted_session::HistoryTarget::Conversation,
        )
        .map(|(projection, conversation)| conversation.into_rewound_event(projection.cursor))
        .map_err(|error| {
            format!("the conversation could not be read again after the rewind: {error}")
        }),
    )
}

/// The sentence `/remember` adds while agent memory is off. It says this conversation has the
/// note only when pinning it succeeded.
fn memory_off_notice(pinned: bool) -> &'static str {
    if pinned {
        " Agent memory is off; this conversation has the note, but new conversations will not see it until agent_memory is on."
    } else {
        " Agent memory is off; new conversations will not see it until agent_memory is on."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orca_core::config::HistoryMode;

    #[test]
    fn memory_off_notice_claims_this_conversation_only_when_pinned() {
        assert!(memory_off_notice(true).contains("this conversation has the note"));
        assert_eq!(
            memory_off_notice(false),
            " Agent memory is off; new conversations will not see it until agent_memory is on."
        );
    }

    #[test]
    fn runtime_with_nothing_to_backtrack_shows_the_composer_hint() {
        let _home = crate::test_support::isolate_orca_home();
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let cfg = crate::test_support::test_run_config();
        let mut thread = Some(
            host.start_thread(cfg.clone(), "empty conversation")
                .unwrap(),
        );
        let config = Arc::new(Mutex::new(cfg));
        let (event_tx, event_rx) = mpsc::unbounded();
        handle_hosted_context_action(
            HostedContextAction::Backtrack,
            &mut thread,
            &host,
            &config,
            &Arc::new(Mutex::new(None)),
            &event_tx,
            &TuiSurfaceTaskControl::isolated_for_test(),
        );
        let event = event_rx.try_recv().unwrap();
        thread.unwrap().shutdown().unwrap();
        runtime.shutdown().unwrap();

        let (actions, _) = mpsc::unbounded();
        let mut state = crate::types::AppState::new(
            actions.clone(),
            "test".into(),
            "mock".into(),
            "/tmp".into(),
        );
        state.status = crate::types::AppStatus::Idle;
        state.push_message(crate::transcript_state::ChatMessage::User(
            "earlier prompt".into(),
        ));
        let theme = crate::theme::Theme::named(orca_core::config::ThemeName::Dark);
        let mut vim = crate::vim::VimState::new(false);
        let mut textarea = crate::composer_textarea::make_textarea(&vim, &theme);
        let mut presentation = crate::terminal_presentation::TerminalPresentation::new(
            false,
            crate::terminal_presentation::TerminalPresentationProfile {
                osc9_supported: false,
                tmux_passthrough: false,
            },
        );
        crate::runtime_event_actions::handle_runtime_event(
            event,
            &mut state,
            &actions,
            &Default::default(),
            &mut textarea,
            &mut vim,
            &theme,
            &mut presentation,
        );

        assert_eq!(
            textarea.placeholder_text(),
            "Nothing earlier to go back to."
        );
        assert_eq!(state.transcript.messages.len(), 1);
    }

    #[test]
    fn empty_context_actions_preserve_state() {
        let mut run_config = crate::test_support::test_run_config();
        run_config.history_mode = HistoryMode::Record;
        let config = Arc::new(Mutex::new(run_config));
        let initial_model = config.lock().unwrap().model.display_name().to_string();
        let preloaded = Arc::new(Mutex::new(None));
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let mut thread = None;

        handle_hosted_context_action(
            HostedContextAction::Compact,
            &mut thread,
            &host,
            &config,
            &preloaded,
            &event_tx,
            &control,
        );
        handle_hosted_context_action(
            HostedContextAction::Backtrack,
            &mut thread,
            &host,
            &config,
            &preloaded,
            &event_tx,
            &control,
        );

        assert!(matches!(
            event_rx.try_recv(),
            Ok(TuiEvent::Compacted {
                before_messages: 0,
                after_messages: 0,
                ..
            })
        ));
        assert!(matches!(
            event_rx.try_recv(),
            Ok(TuiEvent::NothingToBacktrack)
        ));
        assert!(event_rx.try_recv().is_err());
        assert!(thread.is_none());
        assert_eq!(config.lock().unwrap().model.display_name(), initial_model);
        assert!(preloaded.lock().unwrap().is_none());

        runtime.shutdown().unwrap();
    }

    #[test]
    fn first_project_remember_uses_recovered_workspace() {
        let home = crate::test_support::isolate_orca_home();
        let saved_root = tempfile::tempdir().unwrap();
        let saved_root = saved_root.path().canonicalize().unwrap();
        let launch_root = tempfile::tempdir().unwrap();
        // Give both workspaces their own identity even inside a parent Git repository.
        for root in [saved_root.as_path(), launch_root.path()] {
            std::fs::create_dir(root.join(".git")).unwrap();
            std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        }
        let mut cfg = crate::test_support::test_run_config();
        cfg.history_mode = HistoryMode::Record;
        cfg.cwd = Some(saved_root.clone());
        let source_host = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let source = source_host
            .handle()
            .start_thread(cfg, "saved workspace")
            .unwrap();
        let session_id = source.session_id().unwrap().to_string();
        TuiSurfaceActions::new(source.typed_surface())
            .update_settings(
                orca_runtime::surface::NonEmptyVec::try_new(vec![
                    orca_runtime::surface::RuntimeSettingsPatch::SetModel {
                        model: orca_runtime::surface::NonEmptyText::try_new(
                            orca_core::model::FLASH_MODEL.to_string(),
                        )
                        .unwrap(),
                    },
                ])
                .unwrap(),
            )
            .unwrap();
        source.shutdown().unwrap();
        source_host.shutdown().unwrap();
        let mut cfg = crate::test_support::test_run_config();
        cfg.history_mode = HistoryMode::Resume(session_id.clone());
        cfg.cwd = Some(launch_root.path().canonicalize().unwrap());
        let config = Arc::new(Mutex::new(cfg));
        let preloaded = Arc::new(Mutex::new(Some(
            history::load_session(&session_id).unwrap(),
        )));
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let host = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let mut thread = None;
        handle_hosted_context_action(
            HostedContextAction::Remember {
                scope: TuiMemoryScope::Project,
                note: "persist in the recovered project".to_string(),
            },
            &mut thread,
            &host.handle(),
            &config,
            &preloaded,
            &event_tx,
            &control,
        );
        let events = event_rx.try_iter().collect::<Vec<_>>();
        thread.take().unwrap().shutdown().unwrap();
        host.shutdown().unwrap();
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TuiEvent::Error(_))),
            "{events:?}"
        );
        let path = home
            .path()
            .join("memory/agents/default/entries/note-9331ba37.md");
        let text = std::fs::read_to_string(&path).unwrap();
        let (header, body) = orca_core::frontmatter::split(&text).unwrap();
        let fields: serde_json::Value = orca_core::frontmatter::parse(header).unwrap();
        assert_eq!(fields["type"], "project");
        assert_eq!(fields["author"], "person");
        assert_eq!(
            fields["project"],
            format!("git-root:{}", saved_root.display())
        );
        assert_eq!(body, "persist in the recovered project\n");
    }

    #[test]
    fn remember_without_thread_announces_ready_before_success_and_commits_memory_and_pin() {
        let home = crate::test_support::isolate_orca_home();
        let mut run_config = crate::test_support::test_run_config();
        run_config.history_mode = HistoryMode::Record;
        run_config.agent_memory = false;
        run_config.cwd = Some(home.path().to_path_buf());
        let config = Arc::new(Mutex::new(run_config));
        let preloaded = Arc::new(Mutex::new(None));
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let mut thread = None;

        handle_hosted_context_action(
            HostedContextAction::Remember {
                scope: TuiMemoryScope::User,
                note: "prefer durable runtime ownership".to_string(),
            },
            &mut thread,
            &host,
            &config,
            &preloaded,
            &event_tx,
            &control,
        );

        let events: Vec<_> = event_rx.try_iter().collect();
        let ready_index = events
            .iter()
            .position(|event| matches!(event, TuiEvent::MentionRuntimeReady(_)))
            .expect("runtime ready before remember result");
        let notice_index = events
            .iter()
            .position(|event| {
                matches!(event, TuiEvent::Notice(message)
                    if message.starts_with("Remembered in "))
            })
            .expect("remember success notice");
        assert!(ready_index < notice_index);
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, TuiEvent::Error(_)))
        );
        let path = home
            .path()
            .join("memory")
            .join("agents")
            .join("default")
            .join("entries")
            .join("note-a1cfd4b9.md");
        assert!(matches!(&events[notice_index], TuiEvent::Notice(message)
            if message == &format!("Remembered in {}. Agent memory is off; this conversation has the note, but new conversations will not see it until agent_memory is on.", path.display())));
        let text = std::fs::read_to_string(path).unwrap();
        let (header, body) = orca_core::frontmatter::split(&text).unwrap();
        let fields: serde_json::Value = orca_core::frontmatter::parse(header).unwrap();
        assert_eq!(fields["type"], "user");
        assert_eq!(fields["author"], "person");
        assert!(fields.get("project").is_none());
        assert_eq!(body, "prefer durable runtime ownership\n");

        let runtime_thread = thread.as_ref().expect("thread is initialized");
        let typed_thread = runtime_thread.typed_surface();
        let attachment =
            match typed_thread
                .surface()
                .attach_fresh(orca_runtime::surface::FreshAttachRequest {
                    request_id: orca_runtime::surface::SurfaceRequestId::new(),
                    role: orca_runtime::surface::SurfaceAttachmentRole::Tui,
                    requested_capabilities: std::collections::BTreeSet::from([
                        orca_runtime::surface::SurfaceCapability::ReadSnapshot,
                    ]),
                    interaction_capabilities: std::collections::BTreeSet::new(),
                }) {
                orca_runtime::surface::AttachResult::FreshAttached { attachment } => attachment,
                _ => panic!("typed pinned context attach failed"),
            };
        assert!(
            attachment
                .baseline
                .snapshot
                .pinned_context
                .entries
                .iter()
                .any(|entry| entry.content.as_str()
                    == "[Pinned remembered note]\nprefer durable runtime ownership")
        );
        typed_thread.surface().detach(
            &attachment.client,
            orca_runtime::surface::DetachRequest {
                request_id: orca_runtime::surface::SurfaceRequestId::new(),
            },
        );

        thread.unwrap().shutdown().unwrap();
        runtime.shutdown().unwrap();
    }
    #[test]
    fn remember_reports_saved_and_already_with_the_effective_switch_and_rejects_empty_notes() {
        let home = crate::test_support::isolate_orca_home();
        let mut cfg = crate::test_support::test_run_config();
        cfg.history_mode = HistoryMode::Record;
        cfg.cwd = Some(home.path().to_owned());
        cfg.agent_memory = false;
        let config = Arc::new(Mutex::new(cfg));
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let preloaded = Arc::new(Mutex::new(None));
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let mut thread = None;
        let path = home
            .path()
            .join("memory")
            .join("agents")
            .join("default")
            .join("entries")
            .join("note-2d711642.md");
        let off = " Agent memory is off; this conversation has the note, but new conversations will not see it until agent_memory is on.";
        for (note, enabled, expected) in [
            (
                "x",
                false,
                format!("Remembered in {}.{off}", path.display()),
            ),
            (
                "x",
                false,
                format!("Already remembered in {}.{off}", path.display()),
            ),
            (
                "x",
                true,
                format!("Already remembered in {}.", path.display()),
            ),
            (
                "  ",
                true,
                "failed to remember: memory note cannot be empty".into(),
            ),
        ] {
            config.lock().unwrap().agent_memory = enabled;
            handle_hosted_context_action(
                HostedContextAction::Remember {
                    scope: TuiMemoryScope::User,
                    note: note.into(),
                },
                &mut thread,
                &host,
                &config,
                &preloaded,
                &event_tx,
                &control,
            );
            let messages: Vec<_> = event_rx
                .try_iter()
                .filter_map(|event| match event {
                    TuiEvent::Notice(message) | TuiEvent::Error(message) => Some(message),
                    _ => None,
                })
                .collect();
            assert_eq!(messages, [expected]);
        }
        thread.unwrap().shutdown().unwrap();
        runtime.shutdown().unwrap();
    }
}
