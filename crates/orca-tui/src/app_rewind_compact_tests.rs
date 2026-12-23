//! The view after Esc and `/rewind` in a conversation `/compact` shortened.
//! A compaction keeps some messages of the conversation without their ids
//! or turns; they are still the messages the turns saved, so a rewind that
//! removes one removes its turn's rows, and a turn the compaction keeps or
//! summarizes keeps its rows, in the live view, a switch back and the
//! conversation reopened.

use super::*;

/// A conversation that `/compact` shortens: its limits are low enough that
/// a few turns are worth compacting.
fn compact_config(home: &std::path::Path, history: HistoryMode) -> RunConfig {
    let mut config = rewind_config(home, history);
    config.model_runtime.auto_compact_token_limit = Some(600);
    config.model_runtime.soft_compact_token_limit = Some(300);
    config
}

impl AttachedHostedTuiHarness {
    /// `/compact`, which must shorten the conversation.
    fn compacts(&mut self) {
        self.send(UserAction::Compact);
        match self.recv_until_timeout(TURN, |event| {
            matches!(event, TuiEvent::Compacted { .. } | TuiEvent::Error(_))
        }) {
            TuiEvent::Compacted {
                before_messages,
                after_messages,
                ..
            } => assert!(
                after_messages < before_messages,
                "/compact kept {after_messages} of {before_messages} messages"
            ),
            other => panic!("/compact failed: {other:?}"),
        }
        self.settle();
    }
}

/// The rows a compaction notice adds, which only some views show.
fn without_compaction_notices(rows: Vec<String>) -> Vec<String> {
    rows.into_iter()
        .filter(|row| !row.starts_with("notice: Compacted") && !row.contains("compact"))
        .collect()
}

/// The three views, without compaction notices, show `expected`; returns
/// the reopened conversation.
fn assert_three_views_after_compact(
    harness: AttachedHostedTuiHarness,
    home: &std::path::Path,
    expected: &[String],
) -> AttachedHostedTuiHarness {
    assert_eq!(
        without_compaction_notices(harness.live()),
        expected,
        "the live view"
    );
    assert_eq!(
        without_compaction_notices(harness.switched_back()),
        expected,
        "a switch back"
    );
    let reopened = reopen(harness, home);
    assert_eq!(
        without_compaction_notices(reopened.live()),
        expected,
        "the reopened conversation"
    );
    reopened
}

/// Esc right after `/compact` takes back the last message, which the
/// compaction kept; it and its reply go from the view. Before, they stayed:
/// the compaction's copy of the message names no turn.
#[test]
fn esc_after_compact_removes_the_rows_of_the_message_it_takes_back() {
    with_orca_home(|home| {
        let mut harness =
            AttachedHostedTuiHarness::start(compact_config(home, HistoryMode::Record));
        for prompt in ["first prompt", "second prompt", "third prompt"] {
            harness.typed_turn(prompt);
        }
        let expected = before(&harness.switched_back(), "user: third prompt");
        harness.compacts();

        assert_eq!(harness.escapes(), "third prompt");

        assert_three_views_after_compact(harness, home, &expected);
    });
}

/// `/compact`, two more turns and Esc three times: the third Esc takes
/// back the message the compaction kept, and its rows go too. Before, the
/// first two went and the third stayed.
#[test]
fn a_third_esc_after_compact_and_two_turns_removes_the_kept_messages_rows() {
    with_orca_home(|home| {
        let mut harness =
            AttachedHostedTuiHarness::start(compact_config(home, HistoryMode::Record));
        for prompt in ["first prompt", "second prompt", "third prompt"] {
            harness.typed_turn(prompt);
        }
        let expected = before(&harness.switched_back(), "user: third prompt");
        harness.compacts();
        harness.typed_turn("fourth prompt");
        harness.typed_turn("fifth prompt");

        for prompt in ["fifth prompt", "fourth prompt", "third prompt"] {
            assert_eq!(harness.escapes(), prompt);
        }

        assert_three_views_after_compact(harness, home, &expected);
    });
}
