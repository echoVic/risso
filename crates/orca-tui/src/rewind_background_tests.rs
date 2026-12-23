//! Esc and `/rewind` while a turn runs in the background: they take back
//! nothing of that turn, and say so in one line. The turn goes on writing
//! into the conversation, so a cut through it would leave its reply without
//! its prompt.

use std::cell::RefCell;

use orca_core::approval_types::ApprovalMode;
use orca_core::rewind::RewindMode;
use orca_core::task_types::{TaskStatus, TaskType};

use crate::protocol::{TuiEvent, UserAction};
use crate::test_support::hosted_tui::{HeldModel, Tui, config};
use crate::transcript_state::ChatMessage;
use crate::types::AppState;

/// What the line says, in part.
const IN_THE_BACKGROUND: &str = "still runs in the background";

pub(crate) fn rows(state: &AppState) -> Vec<String> {
    rows_of(&state.transcript.messages)
}

pub(crate) fn rows_of(messages: &[ChatMessage]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|row| match row {
            ChatMessage::User(text) => Some(format!("user: {text}")),
            ChatMessage::Assistant(text) | ChatMessage::AssistantChunk { text, .. } => {
                Some(format!("assistant: {}", text.trim()))
            }
            ChatMessage::Error(text) => Some(format!("error: {text}")),
            ChatMessage::Image(image) => Some(format!("image: {}", image.label)),
            _ => None,
        })
        .collect()
}

/// Ctrl+B: the running turn goes on in the background.
fn to_background(tui: &mut Tui) {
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

fn until_the_background_turn_ends(tui: &mut Tui) {
    tui.until("the background turn to end", |state| {
        state.workflow_tasks().iter().any(|task| {
            task.task_type == TaskType::MainSession
                && task.is_backgrounded
                && task.status != TaskStatus::Running
        })
    });
}

/// Sends `action` and returns the first event `answers`.
fn answer(tui: &mut Tui, action: UserAction, answers: fn(&TuiEvent) -> bool) -> TuiEvent {
    let seen = RefCell::new(None);
    tui.state.event_tx.send(action).unwrap();
    tui.until_event("the answer", |event| {
        let done = answers(event);
        if done {
            *seen.borrow_mut() = Some(event.clone());
        }
        done
    });
    seen.into_inner().expect("an answer")
}

pub(crate) fn esc(tui: &mut Tui) -> TuiEvent {
    answer(tui, UserAction::Backtrack, |event| {
        matches!(
            event,
            TuiEvent::Backtracked { .. } | TuiEvent::NothingToBacktrack | TuiEvent::Error(_)
        )
    })
}

/// `/rewind` with the conversation mode to the message `prompt`.
pub(crate) fn rewind_to(tui: &mut Tui, prompt: &str) -> TuiEvent {
    let thread = tui.control().runtime_thread().expect("the conversation");
    let checkpoints = thread.list_rewind_checkpoints().expect("the checkpoints");
    let target = checkpoints
        .iter()
        .find(|checkpoint| checkpoint.prompt_preview.starts_with(prompt))
        .unwrap_or_else(|| panic!("no checkpoint for {prompt:?}: {checkpoints:?}"))
        .message_id
        .clone();
    answer(
        tui,
        UserAction::RewindToCheckpoint {
            target,
            mode: RewindMode::Conversation,
            dry_run: false,
        },
        |event| {
            matches!(
                event,
                TuiEvent::RewindCompleted(_) | TuiEvent::RewindFailed(_)
            )
        },
    )
}

/// The person's messages a model request holds.
fn user_messages(body: &serde_json::Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .filter(|content| content.ends_with("message"))
        .map(str::to_owned)
        .collect()
}

pub(crate) fn start() -> (crate::test_support::OrcaHomeGuard, HeldModel, Tui) {
    start_with(|_| {})
}

/// [`start`], with `config` changed by `change` first.
pub(crate) fn start_with(
    change: impl FnOnce(&mut orca_core::config::RunConfig),
) -> (crate::test_support::OrcaHomeGuard, HeldModel, Tui) {
    let home = crate::test_support::isolate_orca_home();
    let (model, tui) = start_in(home.path(), change);
    (home, model, tui)
}

/// `orca` in the folder `home`, whose ORCA_HOME the test set, with `config`
/// changed by `change` first.
pub(crate) fn start_in(
    home: &std::path::Path,
    change: impl FnOnce(&mut orca_core::config::RunConfig),
) -> (HeldModel, Tui) {
    let mut config = config(home, Vec::new());
    config.approval_mode = ApprovalMode::FullAuto;
    change(&mut config);
    let model = HeldModel::serve(&mut config);
    let tui = Tui::start(config);
    (model, tui)
}

#[test]
fn esc_takes_back_nothing_of_a_turn_that_runs_in_the_background() {
    let (home, model, mut tui) = start();
    tui.send("first message");
    model.next().say("reply one", 10);
    tui.until_event("the first turn ends", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });
    tui.send("second message");
    let second = model.next();
    to_background(&mut tui);

    let refused = esc(&mut tui);
    assert!(
        matches!(&refused, TuiEvent::Error(line) if line.contains(IN_THE_BACKGROUND)),
        "{refused:?}"
    );
    // The screen says why, not that Risso failed and to report it.
    let shown = tui
        .state
        .transcript
        .messages
        .iter()
        .find_map(|message| match message {
            ChatMessage::Diagnostic(shown) => Some(shown),
            _ => None,
        })
        .expect("the refusal on screen");
    assert_eq!(shown.code(), "rewind.turn_in_background");
    assert_eq!(shown.title(), "Nothing was taken back");
    assert_eq!(
        shown.detail(),
        "a turn it would take back still runs in the background. Wait for it to end, or stop it."
    );
    assert_eq!(shown.action(), None);
    assert!(
        rows(&tui.state).contains(&"user: second message".to_string()),
        "{:?}",
        rows(&tui.state)
    );

    // Once the turn ended, Esc takes its message back, and the next
    // request no longer holds it.
    second.say("reply two", 20);
    until_the_background_turn_ends(&mut tui);
    let taken_back = esc(&mut tui);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "second message"),
        "{taken_back:?}"
    );
    tui.send("third message");
    let third = model.next();
    assert_eq!(
        user_messages(&third.body),
        ["first message", "third message"]
    );
    third.say("reply three", 30);
    tui.until_event("the third turn ends", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });
    tui.quit();
    drop(home);
}

#[test]
fn rewind_to_before_a_turn_that_runs_in_the_background_takes_back_nothing() {
    let (home, model, mut tui) = start();
    tui.send("first message");
    let first = model.next();
    to_background(&mut tui);
    tui.send("second message");
    model.next().say("reply two", 20);
    tui.until_event("the second turn ends", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });

    // A rewind that keeps the background turn goes ahead.
    let kept = rewind_to(&mut tui, "second message");
    assert!(matches!(kept, TuiEvent::RewindCompleted(_)), "{kept:?}");
    // One that would take it back does nothing, and says why.
    let refused = rewind_to(&mut tui, "first message");
    assert!(
        matches!(&refused, TuiEvent::RewindFailed(line) if line.contains(IN_THE_BACKGROUND)),
        "{refused:?}"
    );
    assert!(
        rows(&tui.state).contains(&"user: first message".to_string()),
        "{:?}",
        rows(&tui.state)
    );

    // Once the turn ended, the rewind goes ahead.
    first.say("reply one", 10);
    until_the_background_turn_ends(&mut tui);
    let rewound = rewind_to(&mut tui, "first message");
    assert!(
        matches!(rewound, TuiEvent::RewindCompleted(_)),
        "{rewound:?}"
    );
    tui.quit();
    drop(home);
}
