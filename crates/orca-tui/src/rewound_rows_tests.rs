//! The rows the view reads again, after a rewind or on a switch back, from
//! the surface and the saved conversation, joined by turn id: an image
//! under the prompt it was sent with, wherever /compact left the saved
//! messages.

use orca_core::conversation::{ImageDetail, ImageInput, ImageSource};

use crate::composer_images::ComposerImageState;
use crate::protocol::TuiEvent;
use orca_core::config::HistoryMode;

use crate::rewind_background_tests::{esc, rewind_to, rows_of, start_in, start_with};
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
fn read_back(tui: &Tui) -> Vec<String> {
    rows_of(&read_back_rows(tui))
}

/// The rows a switch back reads, from the surface and the saved file.
pub(crate) fn read_back_rows(tui: &Tui) -> Vec<crate::transcript_state::ChatMessage> {
    let thread = tui.control().runtime_thread().expect("the conversation");
    let (_, conversation) = crate::hosted_session::read_hosted_projection_batch(
        &thread,
        crate::hosted_session::HistoryTarget::Conversation,
    )
    .expect("the conversation read again");
    conversation.messages
}

/// [`read_back`] from the person's first message on, each reply cut to its
/// first words.
fn read_again(tui: &Tui) -> Vec<String> {
    rows_from(read_back(tui))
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

/// The person's turns of the conversation a fork takes over.
const INHERITED: [&str; 4] = [
    "user: first message",
    "assistant: reply one",
    "user: second message",
    "assistant: reply two",
];

fn turn(tui: &mut Tui, model: &HeldModel, prompt: &str, reply: &str) {
    tui.send(prompt);
    answer(tui, model, reply, 10);
}

pub(crate) fn session_id(tui: &Tui) -> String {
    tui.control()
        .runtime_thread()
        .expect("the conversation")
        .session_id()
        .expect("a saved conversation")
        .to_owned()
}

/// `orca --resume`/`--fork` of `session`, once it showed the saved rows.
fn open(home: &std::path::Path, mode: HistoryMode) -> (HeldModel, Tui) {
    let (model, mut tui) = start_in(home, |config| config.history_mode = mode);
    tui.until_event("the saved conversation", |event| {
        matches!(event, TuiEvent::HistoryLoaded { .. })
    });
    (model, tui)
}

/// A fork, made with `/fork`, of a conversation of two turns, with one
/// turn of its own.
fn a_fork_with_a_turn(home: &std::path::Path) -> (HeldModel, Tui) {
    let (model, mut tui) = start_in(home, |_| {});
    turn(&mut tui, &model, "first message", "reply one");
    turn(&mut tui, &model, "second message", "reply two");
    let parent_id = session_id(&tui);
    tui.command("/fork");
    // The fork takes messages once its thread is announced and its
    // settings are in view, after its history.
    tui.until_event("the fork", |event| {
        matches!(event, TuiEvent::MentionRuntimeReady(_))
    });
    tui.until_event("the fork's settings", |event| {
        matches!(event, TuiEvent::SettingsUpdated { .. })
    });
    assert_ne!(session_id(&tui), parent_id);
    assert_eq!(rows_of(&tui.state.transcript.messages), INHERITED);
    turn(&mut tui, &model, "third message", "reply three");
    let mut both = INHERITED.to_vec();
    both.extend(["user: third message", "assistant: reply three"]);
    assert_eq!(rows_of(&tui.state.transcript.messages), both);
    (model, tui)
}

/// The rows of a reopened conversation.
fn reopened(home: &std::path::Path, session: String) -> Vec<String> {
    rows_of(&reopened_rows(home, session))
}

/// The rows of a reopened conversation, of every kind.
pub(crate) fn reopened_rows(
    home: &std::path::Path,
    session: String,
) -> Vec<crate::transcript_state::ChatMessage> {
    let (_model, mut tui) = open(home, HistoryMode::Resume(session));
    let shown = tui.state.transcript.messages.clone();
    tui.quit();
    shown
}

#[test]
fn esc_in_a_fork_keeps_the_rows_it_took_over() {
    let home = crate::test_support::isolate_orca_home();
    let (_model, mut fork) = a_fork_with_a_turn(home.path());
    let taken_back = esc(&mut fork);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "third message"),
        "{taken_back:?}"
    );
    assert_eq!(rows_of(&fork.state.transcript.messages), INHERITED);
    assert_eq!(read_back(&fork), INHERITED);
    let fork_id = session_id(&fork);
    fork.quit();
    assert_eq!(reopened(home.path(), fork_id), INHERITED);
}

#[test]
fn rewind_in_a_fork_keeps_the_rows_it_took_over() {
    let home = crate::test_support::isolate_orca_home();
    let (_model, mut fork) = a_fork_with_a_turn(home.path());
    let rewound = rewind_to(&mut fork, "third message");
    assert!(
        matches!(rewound, TuiEvent::RewindCompleted(_)),
        "{rewound:?}"
    );
    assert_eq!(rows_of(&fork.state.transcript.messages), INHERITED);
    assert_eq!(read_back(&fork), INHERITED);
}

#[test]
fn a_fork_seen_again_or_reopened_shows_the_rows_it_took_over_once() {
    let home = crate::test_support::isolate_orca_home();
    let (_model, mut fork) = a_fork_with_a_turn(home.path());
    let mut both = INHERITED.to_vec();
    both.extend(["user: third message", "assistant: reply three"]);
    assert_eq!(read_back(&fork), both);
    let fork_id = session_id(&fork);
    fork.quit();
    assert_eq!(reopened(home.path(), fork_id), both);
}

/// A conversation saved before turns were committed to the surface: its
/// messages have turns, but no surface item stands for them.
#[test]
fn esc_in_a_conversation_saved_without_a_surface_keeps_its_old_rows() {
    let home = crate::test_support::isolate_orca_home();
    let mut writer =
        orca_runtime::history::SessionWriter::start(home.path(), "mock", None, "old").unwrap();
    for message in [
        orca_core::conversation::Message::user("old question".into()),
        orca_core::conversation::Message::Assistant {
            cut_short: None,
            content: Some("old answer".into()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            pinned: false,
        },
    ] {
        writer.enter_turn(orca_core::thread_identity::TurnId::new());
        writer.append_message(&message).unwrap();
    }
    drop(writer);
    let saved = orca_runtime::history::list_sessions(1).unwrap().remove(0);
    let old = ["user: old question", "assistant: old answer"];

    let (model, mut tui) = open(home.path(), HistoryMode::Resume(saved.session_id));
    assert_eq!(rows_of(&tui.state.transcript.messages), old);
    turn(&mut tui, &model, "new message", "new reply");
    let mut both = old.to_vec();
    both.extend(["user: new message", "assistant: new reply"]);
    assert_eq!(rows_of(&tui.state.transcript.messages), both);
    assert_eq!(read_back(&tui), both);
    let taken_back = esc(&mut tui);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "new message"),
        "{taken_back:?}"
    );
    assert_eq!(rows_of(&tui.state.transcript.messages), old);
    assert_eq!(read_back(&tui), old);
    let id = session_id(&tui);
    tui.quit();
    drop(model);
    assert_eq!(reopened(home.path(), id), old);
}

/// `/remember use tabs`: the note is saved and pinned to the conversation,
/// and the view says so in a notice.
fn remember(tui: &mut Tui) {
    tui.command("/remember use tabs");
    tui.until_event(
        "the note to be remembered",
        |event| matches!(event, TuiEvent::Notice(text) if text.starts_with("Remembered in ")),
    );
}

/// A note remembered before the first message shows no row of the person's,
/// live or read again: Risso pinned it, nobody sent it.
#[test]
fn a_note_remembered_before_the_first_message_shows_no_row_when_read_again() {
    let home = crate::test_support::isolate_orca_home();
    let (model, mut tui) = start_in(home.path(), |_| {});
    remember(&mut tui);
    turn(&mut tui, &model, "first message", "reply one");
    let first = ["user: first message", "assistant: reply one"];
    assert_eq!(rows_of(&tui.state.transcript.messages), first);
    assert_eq!(read_back(&tui), first, "a switch back");

    turn(&mut tui, &model, "second message", "reply two");
    let taken_back = esc(&mut tui);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "second message"),
        "{taken_back:?}"
    );
    assert_eq!(rows_of(&tui.state.transcript.messages), first, "after Esc");
    assert_eq!(read_back(&tui), first, "a switch back after Esc");
    let id = session_id(&tui);
    tui.quit();
    drop(model);
    assert_eq!(reopened(home.path(), id), first, "a reopen");
}

/// A fork of a conversation whose first turn came after `/remember` takes
/// over its turns, not the note as a row of the person's.
#[test]
fn a_fork_takes_over_no_row_for_a_note_its_parent_remembered() {
    let home = crate::test_support::isolate_orca_home();
    let (model, mut tui) = start_in(home.path(), |_| {});
    remember(&mut tui);
    turn(&mut tui, &model, "first message", "reply one");
    turn(&mut tui, &model, "second message", "reply two");
    assert_eq!(rows_of(&tui.state.transcript.messages), INHERITED);
    let parent_id = session_id(&tui);
    tui.command("/fork");
    tui.until_event("the fork", |event| {
        matches!(event, TuiEvent::MentionRuntimeReady(_))
    });
    tui.until_event("the fork's settings", |event| {
        matches!(event, TuiEvent::SettingsUpdated { .. })
    });
    assert_ne!(session_id(&tui), parent_id);
    assert_eq!(
        rows_of(&tui.state.transcript.messages),
        INHERITED,
        "the fork"
    );
    turn(&mut tui, &model, "third message", "reply three");
    let mut both = INHERITED.to_vec();
    both.extend(["user: third message", "assistant: reply three"]);
    assert_eq!(rows_of(&tui.state.transcript.messages), both);
    assert_eq!(read_back(&tui), both, "a switch back");
    let taken_back = esc(&mut tui);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "third message"),
        "{taken_back:?}"
    );
    assert_eq!(
        rows_of(&tui.state.transcript.messages),
        INHERITED,
        "after Esc"
    );
    assert_eq!(read_back(&tui), INHERITED, "a switch back after Esc");
    let fork_id = session_id(&tui);
    tui.quit();
    drop(model);
    assert_eq!(reopened(home.path(), fork_id), INHERITED, "a reopen");
}

/// A fork, made with `/fork`, of a conversation of two turns.
fn a_fork_of_two_turns(
    home: &std::path::Path,
    change: impl FnOnce(&mut orca_core::config::RunConfig),
) -> (HeldModel, Tui) {
    let (model, mut tui) = start_in(home, change);
    turn(&mut tui, &model, "first message", "reply one");
    turn(&mut tui, &model, "second message", "reply two");
    let parent_id = session_id(&tui);
    tui.command("/fork");
    tui.until_event("the fork", |event| {
        matches!(event, TuiEvent::MentionRuntimeReady(_))
    });
    tui.until_event("the fork's settings", |event| {
        matches!(event, TuiEvent::SettingsUpdated { .. })
    });
    assert_ne!(session_id(&tui), parent_id);
    (model, tui)
}

/// [`a_fork_of_two_turns`], with two turns of its own; the last reply is as
/// long as `last_reply`.
fn a_fork_with_two_turns(
    home: &std::path::Path,
    change: impl FnOnce(&mut orca_core::config::RunConfig),
    last_reply: &str,
) -> (HeldModel, Tui) {
    let (model, mut tui) = a_fork_of_two_turns(home, change);
    turn(&mut tui, &model, "third message", "reply three");
    tui.send("fourth message");
    answer(&mut tui, &model, last_reply, 20);
    (model, tui)
}

/// `/rewind` with `mode` to the message `prompt`, the model summarizing
/// what the summary stands for.
pub(crate) fn summarize(
    tui: &mut Tui,
    model: &HeldModel,
    prompt: &str,
    mode: orca_core::rewind::RewindMode,
) {
    let thread = tui.control().runtime_thread().expect("the conversation");
    let checkpoints = thread.list_rewind_checkpoints().expect("the checkpoints");
    let target = checkpoints
        .iter()
        .find(|checkpoint| checkpoint.prompt_preview.starts_with(prompt))
        .unwrap_or_else(|| panic!("no checkpoint for {prompt:?}: {checkpoints:?}"))
        .message_id
        .clone();
    tui.state
        .event_tx
        .send(crate::protocol::UserAction::RewindToCheckpoint {
            target,
            mode,
            dry_run: false,
        })
        .unwrap();
    model.next().say("What was said so far.", 100);
    let failure = std::cell::RefCell::new(None);
    tui.until_event("the summary", |event| match event {
        TuiEvent::RewindCompleted(_) => true,
        TuiEvent::RewindFailed(message) => {
            *failure.borrow_mut() = Some(message.clone());
            true
        }
        _ => false,
    });
    assert_eq!(failure.into_inner(), None, "the summary failed");
}

/// Each row cut to its first words, as [`rows_from`] does, from the first.
fn short(shown: Vec<String>) -> Vec<String> {
    shown
        .iter()
        .map(|row| row.replace('\n', " ").chars().take(24).collect())
        .collect()
}

/// After `summarize` in a fork, a switch back shows the conversation the
/// live view showed right after: the rows the fork took over among them.
/// So does a switch back after a later message. With `esc`, Esc then takes
/// that message back, and the live view, a switch back and a reopen show the
/// conversation of right after the summary again; without, a reopen shows
/// the one of after the later message.
fn a_fork_keeps_its_rows_after(
    change: impl FnOnce(&mut orca_core::config::RunConfig),
    last_reply: &str,
    summarize: impl FnOnce(&mut Tui, &HeldModel),
    esc_too: bool,
) {
    let home = crate::test_support::isolate_orca_home();
    let (model, mut fork) = a_fork_with_two_turns(home.path(), change, last_reply);
    let live = |fork: &Tui| short(rows_of(&fork.state.transcript.messages));
    summarize(&mut fork, &model);
    let after = live(&fork);
    assert_eq!(
        after.get(..INHERITED.len()),
        Some(&INHERITED.map(String::from)[..]),
        "the live view right after: {after:?}"
    );
    assert_eq!(short(read_back(&fork)), after, "a switch back right after");

    turn(&mut fork, &model, "fifth message", "reply five");
    let later = live(&fork);
    assert_eq!(
        later[..after.len()],
        after[..],
        "the live view after a later message"
    );
    assert_eq!(
        short(read_back(&fork)),
        later,
        "a switch back after a later message"
    );
    let last = if esc_too {
        let taken_back = esc(&mut fork);
        assert!(
            matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "fifth message"),
            "{taken_back:?}"
        );
        assert_eq!(live(&fork), after, "the live view after Esc");
        assert_eq!(short(read_back(&fork)), after, "a switch back after Esc");
        after
    } else {
        later
    };
    let fork_id = session_id(&fork);
    fork.quit();
    drop(model);
    assert_eq!(short(reopened(home.path(), fork_id)), last, "a reopen");
}

/// `/rewind` with `mode` to the fork's first message.
fn summarize_from_the_forks_first(
    mode: orca_core::rewind::RewindMode,
) -> impl FnOnce(&mut Tui, &HeldModel) {
    move |fork, model| summarize(fork, model, "third message", mode)
}

#[test]
fn a_fork_keeps_its_rows_after_a_summary_from_its_first_message() {
    a_fork_keeps_its_rows_after(
        |_| {},
        "reply four",
        summarize_from_the_forks_first(orca_core::rewind::RewindMode::SummarizeFrom),
        true,
    );
}

#[test]
fn a_fork_keeps_its_rows_after_a_summary_up_to_its_first_message() {
    a_fork_keeps_its_rows_after(
        |_| {},
        "reply four",
        summarize_from_the_forks_first(orca_core::rewind::RewindMode::SummarizeUpTo),
        true,
    );
}

/// [`a_fork_keeps_its_rows_after`] /compact, with a last reply long enough
/// for /compact to shorten a conversation with a limit of 20 000 tokens.
fn compact_in(esc_too: bool) {
    let long_reply = format!("reply four {}", "and more words ".repeat(6_000));
    a_fork_keeps_its_rows_after(
        |config| config.model_runtime.soft_compact_token_limit = Some(20_000),
        &long_reply,
        |fork, model| {
            fork.command("/compact");
            model.next().say("What was said so far.", 1_000);
            fork.until_event("the compaction to end", |event| {
                matches!(event, TuiEvent::SessionCompleted { .. })
            });
        },
        esc_too,
    );
}

#[test]
fn a_fork_keeps_its_rows_after_compact() {
    compact_in(false);
}

#[test]
fn a_fork_keeps_its_rows_after_compact_and_esc() {
    compact_in(true);
}

/// A fork with one message of its own, a /compact, then Esc, which takes
/// that message back: no turn is left on the surface, and the model reads a
/// summary alone. The view still shows the rows the fork took over, live,
/// after a switch back and after a reopen, and so it does with a message
/// sent after that.
#[test]
fn a_fork_keeps_its_rows_when_esc_takes_back_its_only_message() {
    let home = crate::test_support::isolate_orca_home();
    let (model, mut fork) = a_fork_of_two_turns(home.path(), |config| {
        config.model_runtime.soft_compact_token_limit = Some(20_000);
    });
    fork.send("third message");
    let long_reply = format!("reply three {}", "and more words ".repeat(6_000));
    answer(&mut fork, &model, &long_reply, 20);
    fork.command("/compact");
    model.next().say("What was said so far.", 1_000);
    fork.until_event("the compaction to end", |event| {
        matches!(event, TuiEvent::SessionCompleted { .. })
    });

    let taken_back = esc(&mut fork);
    assert!(
        matches!(&taken_back, TuiEvent::Backtracked { prompt, .. } if prompt == "third message"),
        "{taken_back:?}"
    );
    let live = |fork: &Tui| rows_of(&fork.state.transcript.messages);
    assert_eq!(live(&fork), INHERITED, "the live view after Esc");
    assert_eq!(read_back(&fork), INHERITED, "a switch back after Esc");
    let fork_id = session_id(&fork);
    fork.quit();
    drop(model);
    assert_eq!(
        reopened(home.path(), fork_id.clone()),
        INHERITED,
        "a reopen"
    );

    let (model, mut fork) = start_in(home.path(), |config| {
        config.history_mode = HistoryMode::Resume(fork_id.clone());
    });
    turn(&mut fork, &model, "fourth message", "reply four");
    let mut later = INHERITED.to_vec();
    later.extend(["user: fourth message", "assistant: reply four"]);
    assert_eq!(read_back(&fork), later, "a switch back after one more turn");
    fork.quit();
    drop(model);
    assert_eq!(
        reopened(home.path(), fork_id),
        later,
        "a reopen after one more turn"
    );
}
