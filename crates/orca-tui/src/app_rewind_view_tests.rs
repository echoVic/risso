//! The view after `/rewind` of the conversation and after Esc, through the
//! real runtime: the live view, a switch back to the conversation and the
//! conversation reopened later show the same rows, all read from the
//! surface.

use super::*;
use orca_core::rewind::{RewindMode, RewindOutcome};

const TURN: Duration = Duration::from_secs(30);

/// A notice only one view adds: the rule a rewind or Esc leaves, the files
/// report, the note a reopened conversation ends with and the workspace's
/// trust notice.
fn decoration(text: &str) -> bool {
    text.starts_with("── Rewound to message #")
        || text.starts_with("Backtracked to previous prompt: ")
        || text.starts_with("Restored ")
        || text.starts_with("Workspace ")
        || text == "Resumed saved conversation."
        || text == "Conversation summarized (Ctrl+O for history)"
}

/// The rows the views compare.
fn shown(rows: &[ChatMessage]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| match row {
            ChatMessage::User(text) => Some(format!("user: {text}")),
            ChatMessage::Assistant(text) | ChatMessage::AssistantChunk { text, .. } => {
                Some(format!("assistant: {}", text.trim()))
            }
            ChatMessage::Reasoning { text, .. } => Some(format!("reasoning: {}", text.trim())),
            ChatMessage::ToolCall { name, .. } => Some(format!("tool: {name}")),
            ChatMessage::Delivery(delivery) => Some(format!("delivery: {}", delivery.label)),
            ChatMessage::System { text, .. } if !decoration(text) => {
                Some(format!("notice: {text}"))
            }
            ChatMessage::Error(text) => Some(format!("error: {text}")),
            _ => None,
        })
        .collect()
}

/// The last decoration the live view shows: the rule a rewind or Esc left.
fn last_rule(rows: &[ChatMessage]) -> Option<String> {
    rows.iter().rev().find_map(|row| match row {
        ChatMessage::System { text, .. }
            if text.starts_with("── Rewound to message #")
                || text.starts_with("Backtracked to previous prompt: ") =>
        {
            Some(text.clone())
        }
        _ => None,
    })
}

fn rewind_config(home: &std::path::Path, history: HistoryMode) -> RunConfig {
    let workspace = home.join("ws");
    std::fs::create_dir_all(&workspace).unwrap();
    let mut config = test_config(history);
    config.approval_mode = ApprovalMode::FullAuto;
    config.cwd = Some(workspace);
    config
}

impl AttachedHostedTuiHarness {
    /// The person types `prompt`, and its turn ends.
    fn typed_turn(&mut self, prompt: &str) {
        self.state
            .push_message(ChatMessage::User(prompt.to_string()));
        self.send(UserAction::Submit(prompt.to_string(), Default::default()));
        self.recv_until_timeout(TURN, |event| {
            matches!(event, TuiEvent::SessionCompleted { .. })
        });
    }

    /// Applies what is still on its way, until nothing comes for a while.
    fn settle(&mut self) {
        while let Ok(event) = self.event_rx.recv_timeout(Duration::from_millis(300)) {
            if let Ok(Some(event)) = accept_attached_tui_event(&mut self.state, event) {
                self.state.update(event);
            }
        }
    }

    fn checkpoints(&mut self) -> Vec<orca_core::rewind::RewindCheckpointView> {
        self.send(UserAction::ListRewindCheckpoints);
        match self.recv_until_timeout(TURN, |event| {
            matches!(
                event,
                TuiEvent::RewindCheckpoints(_) | TuiEvent::RewindDisabled | TuiEvent::Error(_)
            )
        }) {
            TuiEvent::RewindCheckpoints(checkpoints) => checkpoints,
            other => panic!("no checkpoints: {other:?}"),
        }
    }

    /// `/rewind` with `mode` to the checkpoint whose prompt starts with
    /// `prompt`.
    fn rewinds(&mut self, prompt: &str, mode: RewindMode) -> RewindOutcome {
        let checkpoints = self.checkpoints();
        let target = checkpoints
            .iter()
            .find(|checkpoint| checkpoint.prompt_preview.starts_with(prompt))
            .unwrap_or_else(|| panic!("no checkpoint for {prompt:?}: {checkpoints:?}"));
        let ordinal = target.ordinal;
        self.send(UserAction::RewindToCheckpoint {
            target: target.message_id.clone(),
            mode,
            dry_run: false,
        });
        let outcome = match self.recv_until_timeout(TURN, |event| {
            matches!(
                event,
                TuiEvent::RewindCompleted(_) | TuiEvent::RewindFailed(_)
            )
        }) {
            TuiEvent::RewindCompleted(outcome) => outcome,
            other => panic!("the rewind failed: {other:?}"),
        };
        assert_eq!(
            outcome.user_ordinal, ordinal,
            "the rule names the message as /rewind lists it"
        );
        self.settle();
        outcome
    }

    /// Esc: takes the person's last message back.
    fn escapes(&mut self) -> String {
        self.send(UserAction::Backtrack);
        let prompt = match self.recv_until_timeout(TURN, |event| {
            matches!(
                event,
                TuiEvent::Backtracked { .. } | TuiEvent::NothingToBacktrack | TuiEvent::Error(_)
            )
        }) {
            TuiEvent::Backtracked { prompt, .. } => prompt,
            other => panic!("Esc took nothing back: {other:?}"),
        };
        self.settle();
        prompt
    }

    fn main(&self) -> orca_runtime::runtime_host::RuntimeThreadHandle {
        self.runtime.controller().main_runtime().unwrap()
    }

    /// The rows a switch to another conversation and back shows.
    fn switched_back(&self) -> Vec<String> {
        let (_, conversation) = crate::hosted_session::read_hosted_projection_batch(
            &self.main(),
            crate::hosted_session::HistoryTarget::Conversation,
        )
        .unwrap();
        let (mut state, _actions) = test_state();
        state.update(conversation.into_event(None));
        shown(&state.transcript.messages)
    }

    fn live(&self) -> Vec<String> {
        shown(&self.state.transcript.messages)
    }
}

/// Closes the conversation and opens it again, as `risso --resume` does.
fn reopen(harness: AttachedHostedTuiHarness, home: &std::path::Path) -> AttachedHostedTuiHarness {
    let session_id = harness.main().session_id().unwrap().to_string();
    drop(harness);
    let mut reopened =
        AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Resume(session_id)));
    reopened.recv_until_timeout(TURN, |event| {
        matches!(event, TuiEvent::HistoryLoaded { .. })
    });
    reopened.settle();
    reopened
}

/// The rows before the first row `line`.
fn before(rows: &[String], line: &str) -> Vec<String> {
    let end = rows
        .iter()
        .position(|row| row == line)
        .unwrap_or_else(|| panic!("{line:?} is not shown: {rows:?}"));
    rows[..end].to_vec()
}

/// The live view and a switch back show `expected`.
fn assert_live_and_switched(harness: &AttachedHostedTuiHarness, expected: &[String]) {
    assert_eq!(harness.live(), expected, "the live view");
    assert_eq!(harness.switched_back(), expected, "a switch back");
}

/// The live view, a switch back and the conversation reopened show
/// `expected`; returns the reopened conversation.
fn assert_three_views(
    harness: AttachedHostedTuiHarness,
    home: &std::path::Path,
    expected: &[String],
) -> AttachedHostedTuiHarness {
    assert_live_and_switched(&harness, expected);
    let reopened = reopen(harness, home);
    assert_eq!(reopened.live(), expected, "the reopened conversation");
    reopened
}

#[test]
fn the_three_views_show_the_kept_conversation_after_a_rewind() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        for prompt in ["first prompt", "second prompt", "third prompt"] {
            harness.typed_turn(prompt);
        }
        let all = harness.switched_back();
        let expected = before(&all, "user: second prompt");
        assert!(
            expected.contains(&"user: first prompt".to_string()),
            "{all:?}"
        );

        let outcome = harness.rewinds("second prompt", RewindMode::Conversation);

        assert_eq!(outcome.prompt.as_deref(), Some("second prompt"));
        assert_eq!(
            last_rule(&harness.state.transcript.messages).as_deref(),
            Some("── Rewound to message #2 ──")
        );
        assert_eq!(harness.state.status, AppStatus::Idle);
        let reopened = assert_three_views(harness, home, &expected);
        assert!(
            !reopened
                .live()
                .iter()
                .any(|row| row.contains("second prompt") || row.contains("third prompt")),
            "{:?}",
            reopened.live()
        );
    });
}

#[test]
fn the_three_views_show_the_kept_conversation_after_esc() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        for prompt in ["first prompt", "second prompt", "third prompt"] {
            harness.typed_turn(prompt);
        }
        let expected = before(&harness.switched_back(), "user: third prompt");

        assert_eq!(harness.escapes(), "third prompt");

        assert_eq!(
            last_rule(&harness.state.transcript.messages).as_deref(),
            Some("Backtracked to previous prompt: third prompt")
        );
        assert_three_views(harness, home, &expected);
    });
}

/// With history off the conversation has no surface to read again: Esc
/// cuts its only view, the live one, where the person's last message began.
/// With a surface the rows are left to the conversation read again.
#[test]
fn esc_without_a_surface_cuts_the_live_view_where_the_last_message_began() {
    for cut_in_view in [true, false] {
        let (mut state, _actions) = test_state();
        for row in [
            ChatMessage::User("first prompt".to_string()),
            ChatMessage::Assistant("answer one".to_string()),
            ChatMessage::User("second prompt".to_string()),
            ChatMessage::Assistant("answer two".to_string()),
        ] {
            state.push_message(row);
        }
        let before = shown(&state.transcript.messages);

        state.update(TuiEvent::Backtracked {
            prompt: "second prompt".to_string(),
            untyped: false,
            cut_in_view,
        });

        let expected = if cut_in_view {
            before[..2].to_vec()
        } else {
            before
        };
        assert_eq!(shown(&state.transcript.messages), expected);
        assert_eq!(
            last_rule(&state.transcript.messages).as_deref(),
            Some("Backtracked to previous prompt: second prompt")
        );
    }
}

/// A rewind, a new turn and another rewind: each cut stays cut.
#[test]
fn a_rewind_a_new_turn_and_another_rewind_keep_both_cuts() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        for prompt in ["first prompt", "second prompt", "third prompt"] {
            harness.typed_turn(prompt);
        }
        harness.rewinds("third prompt", RewindMode::Conversation);
        harness.typed_turn("fourth prompt");
        harness.typed_turn("fifth prompt");
        let all = harness.switched_back();
        assert!(
            !all.iter().any(|row| row.contains("third prompt")),
            "{all:?}"
        );
        let expected = before(&all, "user: fifth prompt");

        harness.rewinds("fifth prompt", RewindMode::Conversation);

        assert_eq!(
            last_rule(&harness.state.transcript.messages).as_deref(),
            Some("── Rewound to message #4 ──")
        );
        assert_three_views(harness, home, &expected);
    });
}

/// A goal's prompt and each continuation are turns of their own: a rewind
/// to the second continuation keeps the goal's first turns, and a rewind to
/// the first continuation keeps only the goal's prompt.
#[test]
fn a_rewind_into_a_goal_keeps_the_goal_turns_before_its_target() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        harness.typed_turn("first prompt");
        harness.send(UserAction::GoalSet("goal objective".to_string().into()));
        harness.recv_until_timeout(Duration::from_secs(60), |event| {
            matches!(event, TuiEvent::Notice(message) if message.contains("no measurable progress"))
        });
        harness.settle();
        let all = harness.switched_back();
        let third = all
            .iter()
            .find(|row| row.starts_with("user: [Goal continuation #3]"))
            .unwrap_or_else(|| panic!("{all:?}"))
            .clone();
        let second = all
            .iter()
            .find(|row| row.starts_with("user: [Goal continuation #2]"))
            .unwrap_or_else(|| panic!("{all:?}"))
            .clone();

        harness.rewinds("[Goal continuation #3]", RewindMode::Conversation);
        assert_live_and_switched(&harness, &before(&all, &third));

        harness.rewinds("[Goal continuation #2]", RewindMode::Conversation);
        let expected = before(&all, &second);
        assert!(
            expected.contains(&"user: goal objective".to_string()),
            "{expected:?}"
        );
        assert_three_views(harness, home, &expected);
    });
}

/// After a goal, Esc takes back the goal's prompt with the goal's turns, and
/// every view shows what came before it.
#[test]
fn esc_after_a_goal_takes_back_the_goal_in_every_view() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        harness.typed_turn("first prompt");
        harness.send(UserAction::GoalSet("goal objective".to_string().into()));
        harness.recv_until_timeout(Duration::from_secs(60), |event| {
            matches!(event, TuiEvent::Notice(message) if message.contains("no measurable progress"))
        });
        harness.settle();
        let all = harness.switched_back();
        assert!(
            all.iter()
                .any(|row| row.starts_with("user: [Goal continuation #2]")),
            "{all:?}"
        );

        assert_eq!(harness.escapes(), "goal objective");

        assert_three_views(harness, home, &before(&all, "user: goal objective"));
    });
}

/// A summarize removes nothing from view, and a later truncate cuts as a
/// truncate does: what the summary stands for goes when the truncate takes
/// the summary. (A summarize up to a message, then a truncate that keeps its
/// summary, is covered by the runtime's rule tests: with the mock provider a
/// summarize up to a message gets no summary, as its range starts with the
/// saved system prompt.)
#[test]
fn a_truncate_after_a_summarize_cuts_what_it_removes() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        for prompt in [
            "first prompt",
            "second prompt",
            "third prompt",
            "fourth prompt",
        ] {
            harness.typed_turn(prompt);
        }
        let all = harness.switched_back();

        harness.rewinds("third prompt", RewindMode::SummarizeFrom);
        assert_live_and_switched(&harness, &all);

        harness.rewinds("second prompt", RewindMode::Conversation);
        let expected = before(&all, "user: second prompt");
        assert_three_views(harness, home, &expected);
    });
}

/// The turn an alarm started is a message of its own. A rewind to it keeps
/// the alarm's row, saved before the turn began; a rewind to the message
/// before it takes the alarm's row too.
#[test]
fn a_rewind_to_an_alarms_turn_keeps_its_row_and_one_before_it_does_not() {
    use orca_runtime::runtime_host::ALARM_WAKE_PROMPT;

    with_orca_home(|home| {
        let mut config = rewind_config(home, HistoryMode::Record);
        config.alarms.interactive = true;
        let mut harness = AttachedHostedTuiHarness::start(config);
        harness.typed_turn("first prompt");
        let store = harness.main().alarms().unwrap();
        let now = Arc::new(Mutex::new(0_i64));
        let clock = Arc::clone(&now);
        store.set_clock(Arc::new(move || *clock.lock().unwrap()));
        store.set(60_000, "check CI").unwrap();
        *now.lock().unwrap() = 60_000;
        harness.recv_until_timeout(TURN, |event| {
            matches!(event, TuiEvent::SessionCompleted { .. })
        });
        harness.typed_turn("second prompt");
        let all = harness.switched_back();
        let alarm = all
            .iter()
            .position(|row| row == "delivery: Alarm due: check CI")
            .unwrap_or_else(|| panic!("the alarm shows: {all:?}"));
        let preview: String = ALARM_WAKE_PROMPT.chars().take(20).collect();

        harness.rewinds(&preview, RewindMode::Conversation);
        let expected = all[..=alarm].to_vec();
        assert_live_and_switched(&harness, &expected);

        harness.rewinds("first prompt", RewindMode::Conversation);
        assert_three_views(harness, home, &[]);
    });
}

/// A workflow that ends while a reply streams shows its note inside that
/// reply. A rewind to the workflow's turn keeps the whole reply; a rewind to
/// the next message keeps the workflow's turn.
#[test]
fn a_workflow_note_inside_an_earlier_reply_keeps_that_reply() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        let marker = home.join("release");
        let prompt = format!("mock_stream_release_marker {}", marker.display());
        harness
            .state
            .push_message(ChatMessage::User(prompt.clone()));
        harness.send(UserAction::Submit(prompt.clone(), Default::default()));
        harness.recv_until_timeout(TURN, |event| matches!(event, TuiEvent::MessageDelta(_)));
        harness.state.update(TuiEvent::WorkflowNotification {
            id: "workflow-1".to_string(),
            notice: crate::test_support::workflow_result("Two findings."),
            status: "completed".to_string(),
            summary: "workflow: Two findings.".to_string(),
        });
        std::fs::write(&marker, "").unwrap();
        harness.recv_until_timeout(TURN, |event| {
            matches!(event, TuiEvent::SessionCompleted { .. })
        });
        let live = harness.live();
        let note = live
            .iter()
            .position(|row| row.starts_with("notice: Workflow completed."))
            .unwrap_or_else(|| panic!("the note shows inside the reply: {live:?}"));
        assert!(
            live[note + 1..]
                .iter()
                .any(|row| row.starts_with("assistant:")),
            "the reply goes on below the note: {live:?}"
        );
        harness.state.start_risso_turn_call();
        harness.send(UserAction::SubmitWorkflowNotification(
            crate::protocol::PendingWorkflowNotification {
                id: "workflow-1".to_string(),
                notice: crate::test_support::workflow_result("Two findings."),
            },
        ));
        harness.recv_until_timeout(TURN, |event| {
            matches!(event, TuiEvent::SessionCompleted { .. })
        });
        harness.typed_turn("second prompt");
        let all = harness.switched_back();
        let first_reply: Vec<_> = before(&all, &all[all.len() - 3])
            .into_iter()
            .filter(|row| row.contains("release-marker"))
            .collect();

        harness.rewinds("second prompt", RewindMode::Conversation);
        assert_live_and_switched(&harness, &before(&all, "user: second prompt"));

        let preview: String = orca_runtime::workflow_notice::WORKFLOW_RESULT_PROMPT
            .chars()
            .take(20)
            .collect();
        harness.rewinds(&preview, RewindMode::Conversation);
        let workflow_turn = all
            .iter()
            .find(|row| row.starts_with("notice: Workflow"))
            .unwrap_or_else(|| panic!("the workflow's turn shows: {all:?}"));
        let expected = before(&all, workflow_turn);
        assert!(
            first_reply.iter().all(|row| expected.contains(row)),
            "the first reply stays whole: {expected:?} {first_reply:?}"
        );
        assert_three_views(harness, home, &expected);
    });
}

/// A message given while a turn ran (a steer) is a target of its own: a
/// rewind to it keeps what the turn showed before it.
#[test]
fn a_rewind_to_a_steer_keeps_what_its_turn_showed_before_it() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        harness.typed_turn("first prompt");
        let marker = home.join("steer-release");
        let prompt = format!("mock_stream_release_marker {}", marker.display());
        harness
            .state
            .push_message(ChatMessage::User(prompt.clone()));
        harness.send(UserAction::Submit(prompt.clone(), Default::default()));
        harness.recv_until_timeout(TURN, |event| matches!(event, TuiEvent::MessageDelta(_)));
        harness.send(UserAction::SubmitNow {
            target: Default::default(),
            prompt: "steer words".to_string(),
            bindings: Default::default(),
            images: Default::default(),
        });
        harness.recv_until_timeout(TURN, |event| {
            matches!(event, TuiEvent::PromptSteered { .. })
        });
        std::fs::write(&marker, "").unwrap();
        harness.recv_until_timeout(TURN, |event| {
            matches!(event, TuiEvent::SessionCompleted { .. })
        });
        harness.typed_turn("third prompt");
        let all = harness.switched_back();

        harness.rewinds("steer words", RewindMode::Conversation);

        // A switch back does not show the steer itself. What the turn showed
        // before the model read it stays: its prompt and the reply that was
        // streaming when the steer came.
        let reply = all
            .iter()
            .position(|row| row.starts_with("assistant: Mock release-marker stream started"))
            .unwrap_or_else(|| panic!("the reply the steer came during: {all:?}"));
        let expected = all[..=reply].to_vec();
        assert_eq!(
            expected[expected.len() - 2..],
            [
                format!("user: {prompt}"),
                "assistant: Mock release-marker stream started.Mock release-marker stream completed."
                    .to_string()
            ],
            "{all:?}"
        );
        assert!(
            all.len() > expected.len() + 2,
            "the steer's reply and the third turn go: {all:?}"
        );
        assert_three_views(harness, home, &expected);
    });
}

/// The saved conversation's lines, split after its last rewind record.
fn split_after_rewind(path: &std::path::Path) -> (Vec<String>, Vec<String>) {
    let text = std::fs::read_to_string(path).unwrap();
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let rewind = lines
        .iter()
        .rposition(|line| line.starts_with("{\"type\":\"session.rewind\""))
        .expect("a rewind record");
    let (kept, after) = lines.split_at(rewind + 1);
    (kept.to_vec(), after.to_vec())
}

fn write_lines(path: &std::path::Path, lines: &[String]) {
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::write(path, text).unwrap();
}

/// A conversation rewound by an older version, which saved the rewind
/// record and removed nothing from the surface, or by one that stopped
/// between the record and the removal: opening it removes what the rewind
/// cut, and a turn after that goes on from the kept conversation.
#[test]
fn opening_a_conversation_rewound_without_the_removal_cuts_it() {
    for stop_inside_the_removal in [false, true] {
        with_orca_home(|home| {
            let mut harness =
                AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
            for prompt in ["first prompt", "second prompt", "third prompt"] {
                harness.typed_turn(prompt);
            }
            let expected = before(&harness.switched_back(), "user: second prompt");
            harness.rewinds("second prompt", RewindMode::Conversation);
            drop(harness);
            let path = orca_runtime::history::list_sessions(1)
                .unwrap()
                .remove(0)
                .path;
            let (mut kept, after) = split_after_rewind(&path);
            let is_commit = |line: &String| line.starts_with("{\"type\":\"runtime.surface_commit.");
            let commits: Vec<_> = after.iter().filter(|line| is_commit(line)).collect();
            // The removal's operation: requested and admitted, started, the
            // removal itself, stopped and finalizing, and its terminal; each
            // batch is prepared, then committed.
            assert_eq!(commits.len(), 10, "{after:?}");
            if stop_inside_the_removal {
                // The operation was admitted and started, then the process
                // stopped before any item went.
                kept.extend(commits[..4].iter().map(|line| (*line).clone()));
            }
            kept.extend(after.iter().filter(|line| !is_commit(line)).cloned());
            write_lines(&path, &kept);

            let mut reopened = reopen_saved(home);
            assert_eq!(reopened.live(), expected, "the reopened conversation");
            assert_eq!(reopened.switched_back(), expected, "a switch back");
            reopened.typed_turn("fourth prompt");
            let after_turn = reopened.switched_back();
            assert_eq!(after_turn[..expected.len()], expected[..]);
            assert!(
                after_turn.contains(&"user: fourth prompt".to_string()),
                "{after_turn:?}"
            );
            let reopened_again = reopen(reopened, home);
            assert_eq!(reopened_again.live(), after_turn);
        });
    }
}

/// Opens the one saved conversation, as `risso --resume` does.
fn reopen_saved(home: &std::path::Path) -> AttachedHostedTuiHarness {
    let session_id = orca_runtime::history::list_sessions(1)
        .unwrap()
        .remove(0)
        .session_id;
    let mut reopened =
        AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Resume(session_id)));
    reopened.recv_until_timeout(TURN, |event| {
        matches!(event, TuiEvent::HistoryLoaded { .. })
    });
    reopened.settle();
    reopened
}

/// A rewind in a conversation resumed at launch, before any new turn.
#[test]
fn a_rewind_in_a_conversation_resumed_at_launch() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        for prompt in ["first prompt", "second prompt", "third prompt"] {
            harness.typed_turn(prompt);
        }
        let all = harness.switched_back();
        let mut resumed = reopen(harness, home);

        resumed.rewinds("third prompt", RewindMode::Conversation);

        assert_three_views(resumed, home, &before(&all, "user: third prompt"));
    });
}

/// The lines of the agents a removed turn started go with it; those of a
/// kept turn stay.
#[test]
fn agent_lines_go_with_the_turn_that_started_the_agents() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        harness.typed_turn("subagent sync look around");
        harness.typed_turn("subagent sync look again");
        harness.typed_turn("third prompt");
        harness.settle();
        let all = harness.switched_back();
        let delegating = |rows: &[String]| {
            rows.iter()
                .filter(|row| row.starts_with("notice: Delegating to"))
                .count()
        };
        assert_eq!(delegating(&all), 2, "{all:?}");

        harness.rewinds("third prompt", RewindMode::Conversation);
        assert_live_and_switched(&harness, &before(&all, "user: third prompt"));

        harness.rewinds("subagent sync look again", RewindMode::Conversation);
        let kept = harness.switched_back();
        assert_eq!(delegating(&kept), 1, "{kept:?}");
        assert_eq!(kept, before(&all, "user: subagent sync look again"));
        assert_three_views(harness, home, &kept);
    });
}

/// What only the live rows of a kept turn held stays: a tool's output and
/// diff, and whether its row was open.
#[test]
fn kept_tool_rows_keep_their_output_and_diff() {
    with_orca_home(|home| {
        let mut harness = AttachedHostedTuiHarness::start(rewind_config(home, HistoryMode::Record));
        std::fs::write(home.join("ws/witness.txt"), "before\n").unwrap();
        harness.typed_turn("edit witness.txt :: before => after");
        harness.typed_turn("bash echo hello-from-bash");
        harness.typed_turn("third prompt");
        harness.settle();
        let tools = |rows: &[ChatMessage]| {
            rows.iter()
                .filter_map(|row| match row {
                    ChatMessage::ToolCall {
                        id,
                        output,
                        diff,
                        expanded,
                        ..
                    } => Some((id.clone(), output.clone(), diff.clone(), *expanded)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for row in &mut harness.state.transcript.messages {
            if let ChatMessage::ToolCall { expanded, .. } = row {
                *expanded = true;
            }
        }
        let live_tools = tools(&harness.state.transcript.messages);
        assert_eq!(live_tools.len(), 2, "{live_tools:?}");

        harness.rewinds("third prompt", RewindMode::Conversation);

        assert_eq!(tools(&harness.state.transcript.messages), live_tools);
    });
}

#[cfg(test)]
#[path = "app_rewind_compact_tests.rs"]
mod after_compact;
