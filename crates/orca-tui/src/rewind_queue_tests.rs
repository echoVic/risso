//! A rewind or Esc changes nothing in the queue. The messages waiting in it
//! stay in the preview and are sent, and a queue an interrupt paused starts
//! again with the next message, so finished agents wake the thread again.

use std::cell::Cell;

use crate::protocol::TuiEvent;
use crate::rewind_background_tests::{esc, rewind_to, start};
use crate::shortcuts::RunningShortcut;
use crate::test_support::hosted_tui::{HeldModel, Tui};

/// Queues `text` while a turn runs, as Enter in the composer does.
fn queue(tui: &mut Tui, text: &'static str) {
    use crate::{composer_textarea::make_textarea_with_text, theme::Theme, vim::VimState};
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = VimState::new(false);
    let mut textarea = make_textarea_with_text(text, &vim, &theme);
    let action_tx = tui.state.event_tx.clone();
    assert!(
        crate::queued_input_actions::enqueue_composer_follow_up_to_runtime(
            &mut tui.state,
            &action_tx,
            &mut textarea,
            &mut vim,
            &theme,
        )
    );
    tui.until("the message to wait in the queue", |state| {
        state.queued_pending_visible_text() == [text]
    });
}

/// Interrupts the running turn, as Ctrl+C does, and waits until it ended
/// and the queue is paused.
fn interrupt(tui: &mut Tui) {
    let action_tx = tui.state.event_tx.clone();
    crate::running_actions::handle_running_shortcut(
        RunningShortcut::Interrupt,
        &mut tui.state,
        &action_tx,
    );
    let paused = Cell::new(false);
    let ended = Cell::new(false);
    tui.until_event("the turn to end with the queue paused", |event| {
        match event {
            TuiEvent::PromptQueueUpdated(snapshot) => paused.set(snapshot.paused),
            TuiEvent::SessionCompleted { .. } => ended.set(true),
            _ => {}
        }
        paused.get() && ended.get()
    });
}

/// What the person last said in a model request.
fn last_user(body: &serde_json::Value) -> String {
    let message = body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|message| message["role"] == "user")
        .expect("a message of the person");
    match message["content"].as_str() {
        Some(text) => text.to_owned(),
        None => message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect(),
    }
}

/// A turn that holds "queued message" in the queue is interrupted.
fn interrupted_with_a_message_queued() -> (crate::test_support::OrcaHomeGuard, HeldModel, Tui) {
    let (home, model, mut tui) = start();
    tui.send("first message");
    let first = model.next();
    queue(&mut tui, "queued message");
    interrupt(&mut tui);
    drop(first);
    (home, model, tui)
}

/// The queued message is still shown, and the next message sends both.
fn the_queue_is_kept_and_sent(tui: &mut Tui, model: &HeldModel) {
    assert_eq!(tui.state.queued_pending_visible_text(), ["queued message"]);
    tui.send("another message");
    let mut sent = Vec::new();
    for reply in ["reply one", "reply two"] {
        let request = model.next();
        sent.push(last_user(&request.body));
        request.say(reply, 10);
    }
    sent.sort();
    assert_eq!(sent, ["another message", "queued message"]);
    tui.until("the queue to be empty", |state| {
        state.queued_pending_visible_text().is_empty()
    });
}

#[test]
fn esc_after_an_interrupt_keeps_the_queued_message() {
    let (_home, model, mut tui) = interrupted_with_a_message_queued();
    let taken_back = esc(&mut tui);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "first message"),
        "{taken_back:?}"
    );
    the_queue_is_kept_and_sent(&mut tui, &model);
    tui.quit();
}

#[test]
fn rewind_after_an_interrupt_keeps_the_queued_message() {
    let (_home, model, mut tui) = interrupted_with_a_message_queued();
    let rewound = rewind_to(&mut tui, "first message");
    assert!(
        matches!(rewound, TuiEvent::RewindCompleted(_)),
        "{rewound:?}"
    );
    the_queue_is_kept_and_sent(&mut tui, &model);
    tui.quit();
}

#[test]
fn a_finished_agent_wakes_the_thread_after_an_interrupt_esc_and_a_message() {
    let (_home, model, mut tui) = start();
    tui.send("first message");
    let first = model.next();
    interrupt(&mut tui);
    drop(first);
    let taken_back = esc(&mut tui);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "first message"),
        "{taken_back:?}"
    );
    tui.send("another message");
    model.next().say("reply", 10);
    tui.until_event("the turn ends", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });

    let thread = tui.control().runtime_thread().expect("the conversation");
    let registry = thread.task_registry();
    let agent = registry.create_subagent("survey the crate".to_string(), None);
    registry.mark_subagent_result_pending(&agent.id);
    registry
        .complete(&agent.id, "survey the crate: done".to_string())
        .expect("finish the agent");
    let woken = model.next();
    let prompt = last_user(&woken.body);
    assert!(
        prompt.starts_with("[Background agents finished"),
        "{prompt}"
    );
    woken.say("noted", 10);
    tui.quit();
}
