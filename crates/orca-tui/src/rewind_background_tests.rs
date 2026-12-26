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

/// Every row the view shows, with its kind.
pub(crate) fn every_row(messages: &[ChatMessage]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|row| match row {
            ChatMessage::System { text, .. } => Some(format!("note: {text}")),
            ChatMessage::Delivery(delivery) => Some(format!("delivery: {}", delivery.label)),
            ChatMessage::Diagnostic(shown) => Some(format!("diagnostic: {}", shown.title())),
            ChatMessage::ToolCall { name, .. } => Some(format!("tool: {name}")),
            other => rows_of(std::slice::from_ref(other)).pop(),
        })
        .collect()
}

fn turn_ends(tui: &mut Tui) {
    tui.until_event("the turn to end", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });
}

/// What the person and Risso said in a model request, in order.
fn said(body: &serde_json::Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"] == "user" || message["role"] == "assistant")
        .filter_map(|message| {
            let content = message["content"].as_str()?;
            Some(format!("{}: {}", message["role"].as_str()?, content))
        })
        .collect()
}

/// `orca` in a folder it trusts, with a saved workflow, `notes`, whose one
/// agent asks the model to inspect the repo.
fn start_with_a_workflow() -> (crate::test_support::OrcaHomeGuard, HeldModel, Tui) {
    assert!(
        orca_runtime::workflow::host::WorkflowHost::node_available(),
        "a workflow needs node"
    );
    let home = crate::test_support::isolate_orca_home();
    let workflows = home.path().join(".orca/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    std::fs::write(
        workflows.join("notes.js"),
        "export const meta = { name: 'notes', description: 'Read the notes', phases: ['main'] };\nexport default await phase('main', async () => agent('inspect repo'));",
    )
    .unwrap();
    orca_core::config::folder_trust::set_trust_with_config_dir(
        home.path(),
        home.path(),
        orca_core::config::folder_trust::TrustLevel::Trusted,
    )
    .unwrap();
    let (model, tui) = start_in(home.path(), |config| config.workflows.enabled = true);
    (home, model, tui)
}

/// Starts the workflow from the terminal UI and returns its agent's request
/// to the model, held: the workflow runs in the background until the test
/// answers it.
fn run_the_workflow(
    tui: &mut Tui,
    model: &HeldModel,
) -> crate::test_support::hosted_tui::HeldRequest {
    tui.state
        .event_tx
        .send(UserAction::RunWorkflow {
            name: "notes".to_owned(),
            args: None,
        })
        .unwrap();
    let agent = model.next();
    assert!(
        agent.body.to_string().contains("inspect repo"),
        "{}",
        agent.body
    );
    tui.until("the workflow to run in the background", |state| {
        state.status == crate::types::AppStatus::Idle
            && state.workflow_tasks().iter().any(|task| {
                task.task_type == TaskType::Workflow && task.status == TaskStatus::Running
            })
    });
    agent
}

/// Answers the workflow's agent, and starts the turn that reads the
/// workflow's result, as the terminal UI does once it is idle.
fn finish_the_workflow(tui: &mut Tui, agent: crate::test_support::hosted_tui::HeldRequest) {
    agent.say("the repo is fine", 5);
    tui.until("the workflow to report", |state| {
        !state.pending_workflow_notifications.is_empty()
            && state.status == crate::types::AppStatus::Idle
    });
    let action_tx = tui.state.event_tx.clone();
    crate::workflow_notifications::submit_pending_workflow_notification(
        &mut tui.state,
        &action_tx,
        true,
    );
}

/// The turn that reads the workflow's result: what its request holds of
/// the conversation, and the rows once it ended.
fn the_result_turn(tui: &mut Tui, model: &HeldModel) -> Vec<String> {
    let request = model.next();
    let held = said(&request.body);
    request.say("reply to the result", 30);
    turn_ends(tui);
    held
}

/// A workflow started from the terminal UI runs in the background, but has
/// no prompt in this conversation: Esc takes back a turn that ended while
/// it runs. The workflow's result then comes as a turn of its own, after
/// what the conversation still holds.
#[test]
fn esc_takes_back_a_turn_that_ended_while_a_workflow_runs() {
    let (home, model, mut tui) = start_with_a_workflow();
    tui.send("first message");
    model.next().say("reply one", 10);
    turn_ends(&mut tui);
    let agent = run_the_workflow(&mut tui, &model);
    let before = every_row(&tui.state.transcript.messages);
    tui.send("second message");
    model.next().say("reply two", 20);
    turn_ends(&mut tui);

    let taken_back = esc(&mut tui);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "second message"),
        "{taken_back:?}"
    );
    let backtracked = [
        before.clone(),
        vec!["note: Backtracked to previous prompt: second message".to_string()],
    ]
    .concat();
    assert_eq!(every_row(&tui.state.transcript.messages), backtracked);

    finish_the_workflow(&mut tui, agent);
    let held = the_result_turn(&mut tui, &model);
    assert!(
        !held
            .iter()
            .any(|said| said.contains("second message") || said.contains("reply two")),
        "{held:?}"
    );
    assert_eq!(
        held.first().map(String::as_str),
        Some("user: first message")
    );
    assert_eq!(
        held.last().map(String::as_str),
        Some(
            format!(
                "user: {}",
                orca_runtime::workflow_notice::WORKFLOW_RESULT_PROMPT
            )
            .as_str()
        )
    );
    let after = every_row(&tui.state.transcript.messages);
    assert_eq!(
        after.get(..backtracked.len()),
        Some(&backtracked[..]),
        "{after:?}"
    );
    assert_eq!(
        after.last().map(String::as_str),
        Some("assistant: reply to the result")
    );
    let said_after = rows(&tui.state);
    assert!(
        !said_after.iter().any(|row| row.contains("second message")),
        "{said_after:?}"
    );
    let read_back = crate::rewound_rows_tests::read_back_rows(&tui);
    assert_eq!(
        rows_of(&read_back),
        said_after,
        "{:?}",
        every_row(&read_back)
    );
    let id = crate::rewound_rows_tests::session_id(&tui);
    tui.quit();
    drop(model);
    let reopened = crate::rewound_rows_tests::reopened_rows(home.path(), id);
    assert_eq!(rows_of(&reopened), said_after, "{:?}", every_row(&reopened));
}

/// The same with `/rewind` to the turn that ended while the workflow runs.
#[test]
fn rewind_takes_back_a_turn_that_ended_while_a_workflow_runs() {
    let (_home, model, mut tui) = start_with_a_workflow();
    tui.send("first message");
    model.next().say("reply one", 10);
    turn_ends(&mut tui);
    let agent = run_the_workflow(&mut tui, &model);
    let before = every_row(&tui.state.transcript.messages);
    tui.send("second message");
    model.next().say("reply two", 20);
    turn_ends(&mut tui);

    let rewound = rewind_to(&mut tui, "second message");
    assert!(
        matches!(rewound, TuiEvent::RewindCompleted(_)),
        "{rewound:?}"
    );
    let rewound_rows = [
        before.clone(),
        vec!["note: ── Rewound to message #2 ──".to_string()],
    ]
    .concat();
    assert_eq!(every_row(&tui.state.transcript.messages), rewound_rows);

    finish_the_workflow(&mut tui, agent);
    let held = the_result_turn(&mut tui, &model);
    assert!(
        !held
            .iter()
            .any(|said| said.contains("second message") || said.contains("reply two")),
        "{held:?}"
    );
    let after = every_row(&tui.state.transcript.messages);
    assert_eq!(
        after.get(..rewound_rows.len()),
        Some(&rewound_rows[..]),
        "{after:?}"
    );
    assert_eq!(
        after.last().map(String::as_str),
        Some("assistant: reply to the result")
    );
    let read_back = crate::rewound_rows_tests::read_back_rows(&tui);
    assert_eq!(
        rows_of(&read_back),
        rows(&tui.state),
        "{:?}",
        every_row(&read_back)
    );
    tui.quit();
}

/// A turn in the background is still refused while a workflow runs too;
/// once that turn ended, Esc takes it back though the workflow still runs.
#[test]
fn a_turn_in_the_background_is_refused_while_a_workflow_also_runs() {
    let (_home, model, mut tui) = start_with_a_workflow();
    tui.send("first message");
    model.next().say("reply one", 10);
    turn_ends(&mut tui);
    let agent = run_the_workflow(&mut tui, &model);
    tui.send("second message");
    let second = model.next();
    to_background(&mut tui);

    let refused = esc(&mut tui);
    assert!(
        matches!(&refused, TuiEvent::Error(line) if line.contains(IN_THE_BACKGROUND)),
        "{refused:?}"
    );
    let refused = rewind_to(&mut tui, "second message");
    assert!(
        matches!(&refused, TuiEvent::RewindFailed(line) if line.contains(IN_THE_BACKGROUND)),
        "{refused:?}"
    );

    second.say("reply two", 20);
    until_the_background_turn_ends(&mut tui);
    let taken_back = esc(&mut tui);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "second message"),
        "{taken_back:?}"
    );
    finish_the_workflow(&mut tui, agent);
    let held = the_result_turn(&mut tui, &model);
    assert!(
        !held
            .iter()
            .any(|said| said.contains("second message") || said.contains("reply two")),
        "{held:?}"
    );
    tui.quit();
}

/// The notice a side conversation gives for a command of the main one.
const MAIN_ONLY: &str = "this command is unavailable in a side conversation; return to main first";

/// Sends `action` and waits for the side conversation's notice that it
/// is the main conversation's.
fn refused_in_the_side_conversation(tui: &mut Tui, action: UserAction) {
    let before = tui.state.transcript.messages.len();
    tui.state.event_tx.send(action).unwrap();
    tui.until("the notice", |state| {
        state.transcript.messages[before..]
            .iter()
            .any(|row| matches!(row, ChatMessage::System { text, .. } if text == MAIN_ONLY))
    });
}

/// A side conversation is the one the terminal UI runs with history off.
/// Its turn can go to the background, and Esc and `/rewind` take back
/// nothing there: they are the main conversation's commands, so the
/// runtime is not asked. Were it asked, its rule for a conversation without
/// a file would refuse Esc as well, as the turn is shown after the message.
#[test]
fn in_a_side_conversation_esc_takes_back_nothing_of_a_turn_in_the_background() {
    let (home, model, mut tui) = start();
    tui.send("first message");
    model.next().say("reply one", 10);
    tui.until_event("the first turn ends", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });
    tui.command("/side");
    tui.until("the side conversation", |state| {
        state.side_conversation_active()
    });
    tui.until_event("its runtime", |event| {
        matches!(event, TuiEvent::MentionRuntimeReady(_))
    });
    tui.send("side message");
    let side = model.next();
    assert_eq!(user_messages(&side.body), ["first message", "side message"]);
    to_background(&mut tui);

    refused_in_the_side_conversation(&mut tui, UserAction::Backtrack);
    refused_in_the_side_conversation(&mut tui, UserAction::ListRewindCheckpoints);
    assert!(
        rows(&tui.state).contains(&"user: side message".to_string()),
        "{:?}",
        rows(&tui.state)
    );

    side.say("side reply", 10);
    until_the_background_turn_ends(&mut tui);
    tui.quit();
    drop(home);
}
