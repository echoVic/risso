//! The rows the view reads again, after a rewind or on a switch back, from
//! the surface and the saved conversation, joined by turn id: an image
//! under the prompt it was sent with, wherever /compact left the saved
//! messages.

use orca_core::conversation::{ImageDetail, ImageInput, ImageSource};

use crate::composer_images::ComposerImageState;
use crate::protocol::TuiEvent;
use crate::rewind_background_tests::{rows_of, start_with};
use crate::test_support::hosted_tui::{HeldModel, Tui};

/// Sends `text` with one image, as the composer does with a pasted one.
fn send_with_image(tui: &mut Tui, text: &str) {
    let (visible_text, images) = ComposerImageState::restore_from_inputs(
        text,
        vec![ImageInput {
            source: ImageSource::Url {
                url: "https://example.com/plan.png".to_string(),
            },
            detail: ImageDetail::High,
        }],
    );
    let action_tx = tui.state.event_tx.clone();
    let target = tui.state.submission_target(false);
    crate::idle_submit_actions::submit_user_message(
        &mut tui.state,
        &action_tx,
        crate::idle_submit_actions::ComposerSubmission {
            prompt: visible_text.clone(),
            bindings: orca_runtime::mentions::MentionBindings::new(&visible_text),
            visible_text,
            images,
        },
        Vec::new(),
        target,
    );
}

/// Answers the turn with `reply`, and each request for a summary the
/// turn's compaction makes on the way.
fn answer(tui: &mut Tui, model: &HeldModel, reply: &str, prompt_tokens: u64) {
    loop {
        let request = model.next();
        if asks_for_a_summary(&request.body) {
            request.say("What was said so far.", 1_000);
        } else {
            request.say(reply, prompt_tokens);
            break;
        }
    }
    tui.until_event("the turn ends", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });
}

fn asks_for_a_summary(body: &serde_json::Value) -> bool {
    body["messages"][0]["content"]
        .as_str()
        .is_some_and(|system| system.starts_with("Summarize old agent conversation"))
}

/// The rows from the person's first message on, each reply cut to its
/// first words.
fn rows_from(shown: Vec<String>) -> Vec<String> {
    let from = shown
        .iter()
        .position(|row| row.starts_with("user: first message"))
        .unwrap_or_else(|| panic!("{shown:?}"));
    // The prompt read back from the surface has its image's label on a
    // line of its own.
    shown[from..]
        .iter()
        .map(|row| row.replace('\n', " ").chars().take(24).collect())
        .collect()
}

/// The conversation read again from the surface and the saved file, as a
/// switch back and the view after a rewind read it.
fn read_again(tui: &Tui) -> Vec<String> {
    let thread = tui.control().runtime_thread().expect("the conversation");
    let (_, conversation) = crate::hosted_session::read_hosted_projection_batch(
        &thread,
        crate::hosted_session::HistoryTarget::Conversation,
    )
    .expect("the conversation read again");
    rows_from(rows_of(&conversation.messages))
}

#[test]
fn after_compact_the_view_shows_an_image_under_its_prompt() {
    // A conversation of some 20 000 tokens is long enough for /compact to
    // shorten it.
    let (_home, model, mut tui) = start_with(|config| {
        config.model_runtime.soft_compact_token_limit = Some(20_000);
    });
    send_with_image(&mut tui, "first message [Image #1]");
    answer(&mut tui, &model, "reply one", 10);
    tui.send("second message");
    let long_reply = format!("reply two {}", "and more words ".repeat(6_000));
    answer(&mut tui, &model, &long_reply, 20);
    let before = read_again(&tui);
    assert_eq!(
        before,
        [
            "user: first message [Ima",
            "image: [Image #1]",
            "assistant: reply one",
            "user: second message",
            "assistant: reply two and",
        ]
    );

    // The saved conversation now starts with the summary: the first prompt
    // on screen is no longer the first one the model reads.
    tui.command("/compact");
    model.next().say("What was said so far.", 1_000);
    tui.until_event("the compaction to end", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });
    let after = read_again(&tui);
    assert_eq!(after.get(..before.len()), Some(&before[..]), "{after:?}");
    tui.quit();
}
