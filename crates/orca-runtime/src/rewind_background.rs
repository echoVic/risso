//! A rewind takes back nothing of a turn that still runs in the background.
//!
//! A turn sent to the background (Ctrl+B) goes on writing into the
//! conversation: its reply is saved when it ends. A cut through it would
//! leave that reply without its prompt, in the saved conversation and in the
//! next model request, and a cut before it would take away what the turn
//! was given. So Esc and a `/rewind` of the conversation are refused while
//! a message they would take back belongs to such a turn, or comes before
//! one. A `/rewind` of the code only changes no message and goes ahead.
//!
//! Turns are joined by id: the surface names the turns of each background
//! operation, and each saved message the turn it was saved in. A background
//! turn that has saved nothing yet saves after every message there is. Only
//! an operation with a prompt of its own here counts: a workflow started
//! from the terminal UI saves nothing here, and its result comes back later
//! as a turn of its own.

use std::collections::HashSet;
use std::io;
use std::path::Path;

use orca_core::rewind::RewindMode;
use orca_core::thread_identity::TurnId;

use crate::runtime_surface as surface;
use crate::thread_store::{HydrateImages, SessionRecord, SessionRecordSnapshot};

/// The line a refused rewind gives, after "rewind failed: ".
pub(crate) const A_TURN_STILL_RUNS: &str =
    "a turn it would take back still runs in the background. Wait for it to end, or stop it.";

/// Where a rewind cuts.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RewindTarget<'a> {
    /// Esc: the last message the person sent.
    LastSentByPerson,
    /// `/rewind`: a saved message.
    Message(&'a str),
}

/// Whether the rewind would take back, or cut before, a message of a turn
/// that runs in the background. `saved` is the conversation's file, if it
/// is recorded.
pub(crate) fn cuts_a_background_turn<'a>(
    snapshot: &'a surface::SurfaceSnapshot,
    replies_waiting_for_history: impl Iterator<Item = &'a surface::SurfaceOperationId>,
    saved: Option<&Path>,
    target: RewindTarget<'_>,
    mode: RewindMode,
) -> io::Result<bool> {
    if !mode.includes_conversation() {
        return Ok(false);
    }
    let turns = background_turns(snapshot, replies_waiting_for_history);
    if turns.is_empty() {
        return Ok(false);
    }
    match saved {
        Some(path) => cuts_saved(path, &turns, target, mode),
        // Without a file only Esc takes back, and from the conversation in
        // memory; the surface tells where the turns are.
        None => Ok(cuts_shown(&snapshot.items, &turns)),
    }
}

/// Whether a rewind of a conversation that has no surface could cut a turn
/// in the background. Nothing names such a turn there: sending a turn to
/// the background and starting a workflow are commands of the surface, so
/// none runs today. Should one ever run, the rewind is refused rather than
/// let through unchecked.
pub(crate) fn cuts_without_a_surface(runs_in_background: bool, mode: RewindMode) -> bool {
    mode.includes_conversation() && runs_in_background
}

/// The turns of the operations that run in the background and have a
/// prompt of their own in this conversation.
fn background_turns<'a>(
    snapshot: &'a surface::SurfaceSnapshot,
    replies_waiting_for_history: impl Iterator<Item = &'a surface::SurfaceOperationId>,
) -> Vec<HashSet<TurnId>> {
    snapshot
        .background_operations
        .iter()
        .map(|background| &background.operation_id)
        .chain(replies_waiting_for_history)
        .filter_map(|id| {
            snapshot
                .operation_history
                .iter()
                .find(|operation| &operation.operation_id == id)
        })
        .filter(|operation| has_a_prompt_here(&operation.intent.kind))
        .map(|operation| {
            operation
                .initial_logical_turn_id
                .iter()
                .cloned()
                .chain(
                    operation
                        .agent_loop_turns
                        .iter()
                        .map(|turn| turn.turn_id.clone()),
                )
                .collect::<HashSet<_>>()
        })
        .filter(|turns| !turns.is_empty())
        .collect()
}

/// Whether an operation of this kind has a prompt of its own in this
/// conversation, so that a rewind could take back part of it. Only such an
/// operation saves messages here as it runs.
fn has_a_prompt_here(kind: &surface::OperationKind) -> bool {
    match kind {
        // The person's message, the goal's continuation, and the prompt that
        // hands a finished workflow's result to the model.
        surface::OperationKind::UserTurn
        | surface::OperationKind::GoalRun { .. }
        | surface::OperationKind::WorkflowResultFollowup { .. } => true,
        // A workflow started from the terminal UI runs outside the
        // conversation: its result comes back later as its own turn. A
        // compaction and a backtrack have no prompt.
        surface::OperationKind::StandaloneWorkflow { .. }
        | surface::OperationKind::ManualCompaction { .. }
        | surface::OperationKind::Backtrack { .. } => false,
    }
}

pub(crate) fn cuts_saved(
    path: &Path,
    turns: &[HashSet<TurnId>],
    target: RewindTarget<'_>,
    mode: RewindMode,
) -> io::Result<bool> {
    let target = match target {
        RewindTarget::Message(id) => id.to_owned(),
        RewindTarget::LastSentByPerson => {
            match crate::thread_store::read_last_message_sent_by_person(
                path,
                crate::runtime_host::written_by_risso,
            )? {
                // A compaction's copy is placed by the message it copies.
                Some(last) => match last.message_id.or(last.copy_of) {
                    Some(id) => id,
                    // Saved without an id, by an earlier version, or a copy
                    // of such a message: before every turn of this run, so
                    // Esc would cut before them.
                    None => return Ok(true),
                },
                None => return Ok(false),
            }
        }
    };
    let mut target_at = None;
    // Where each background turn saved its first and last message.
    let mut saved_at: Vec<Option<(usize, usize)>> = vec![None; turns.len()];
    let snapshot = SessionRecordSnapshot::open(path)?;
    for (at, record) in snapshot.records(HydrateImages::None)?.enumerate() {
        let SessionRecord::Message { id, turn_id, .. } = record? else {
            continue;
        };
        if id.as_ref().is_some_and(|id| id.as_str() == target) {
            target_at = Some(at);
        }
        let Some(turn_id) = turn_id else {
            continue;
        };
        for (turn, span) in turns.iter().zip(saved_at.iter_mut()) {
            if turn.contains(&turn_id) {
                let (first, _) = span.unwrap_or((at, at));
                *span = Some((first, at));
            }
        }
    }
    // A target the file does not hold fails as it does without this check.
    let Some(target_at) = target_at else {
        return Ok(false);
    };
    Ok(saved_at.iter().any(|span| match (mode, span) {
        // The summary replaces what comes before the target.
        (RewindMode::SummarizeUpTo, Some((first, _))) => *first < target_at,
        (RewindMode::SummarizeUpTo, None) => false,
        // The rest replace or remove the target and what follows it.
        (_, Some((_, last))) => *last >= target_at,
        (_, None) => true,
    }))
}

/// Esc without a file: the person's last message on the surface is taken
/// back, so a background turn whose items come at or after it is cut. One
/// that shows nothing yet shows after every item there is.
fn cuts_shown(items: &[surface::SurfaceItem], turns: &[HashSet<TurnId>]) -> bool {
    let target_at = items
        .iter()
        .rposition(|item| {
            matches!(
                item,
                surface::SurfaceItem::UserMessage {
                    origin: surface::SurfaceItemOrigin::UserInput,
                    ..
                }
            )
        })
        .unwrap_or(0);
    turns.iter().any(|turn| {
        let shown = items
            .iter()
            .enumerate()
            .filter(|(_, item)| item_turn(item).is_some_and(|id| turn.contains(id)))
            .map(|(at, _)| at)
            .max();
        shown.is_none_or(|last| last >= target_at)
    })
}

fn item_turn(item: &surface::SurfaceItem) -> Option<&TurnId> {
    match item {
        surface::SurfaceItem::UserMessage { turn_id, .. }
        | surface::SurfaceItem::AssistantMessage { turn_id, .. }
        | surface::SurfaceItem::AssistantReasoning { turn_id, .. }
        | surface::SurfaceItem::AssistantPlan { turn_id, .. }
        | surface::SurfaceItem::ToolResultMessage { turn_id, .. } => Some(turn_id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;

    use orca_core::conversation::Message;
    use orca_core::rewind::RewindMode;
    use orca_core::thread_identity::TurnId;

    use super::{RewindTarget, cuts_saved, cuts_shown, cuts_without_a_surface};
    use crate::runtime_surface as surface;
    use crate::thread_store::SessionWriter;

    /// A saved conversation of turns, each a prompt and its reply.
    struct Saved {
        _cwd: tempfile::TempDir,
        writer: SessionWriter,
    }

    impl Saved {
        fn new() -> Self {
            let cwd = tempfile::tempdir().expect("temporary cwd");
            let meta = crate::history::create_meta(cwd.path(), "mock", None, "background");
            let writer = SessionWriter::start_from_meta(meta).expect("start the file");
            Self { _cwd: cwd, writer }
        }

        fn turn(&mut self, turn: &TurnId, prompt: &str, reply: &str) {
            self.writer.enter_turn(turn.clone());
            self.writer
                .append_message(&Message::user(prompt.to_string()))
                .expect("save the prompt");
            self.writer
                .append_message(&Message::Assistant {
                    cut_short: None,
                    content: Some(reply.to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    pinned: false,
                })
                .expect("save the reply");
        }

        fn path(&self) -> &Path {
            self.writer.path()
        }

        /// The id the file gave the message with this text.
        fn id(&self, text: &str) -> String {
            crate::saved_view::read_saved_messages(self.path())
                .expect("read the file")
                .into_iter()
                .find(|saved| match &saved.message {
                    Message::User { content, .. } => content == text,
                    Message::Assistant { content, .. } => content.as_deref() == Some(text),
                    _ => false,
                })
                .and_then(|saved| saved.id)
                .expect("a saved message with an id")
        }

        fn cuts(&self, turn: &TurnId, at: &str, mode: RewindMode) -> bool {
            let turns = [HashSet::from([turn.clone()])];
            cuts_saved(
                self.path(),
                &turns,
                RewindTarget::Message(&self.id(at)),
                mode,
            )
            .expect("read the file")
        }
    }

    /// A summary up to a message replaces what comes before it: it cuts a
    /// background turn that saved something there, and none that saved
    /// only at or after it, or nothing yet.
    #[test]
    fn a_summary_up_to_a_message_cuts_a_background_turn_saved_before_it() {
        let (one, two, three) = (TurnId::new(), TurnId::new(), TurnId::new());
        let mut saved = Saved::new();
        saved.turn(&one, "first message", "reply one");
        saved.turn(&two, "second message", "reply two");
        saved.turn(&three, "third message", "reply three");

        assert!(saved.cuts(&two, "third message", RewindMode::SummarizeUpTo));
        assert!(saved.cuts(&two, "reply two", RewindMode::SummarizeUpTo));
        assert!(!saved.cuts(&two, "second message", RewindMode::SummarizeUpTo));
        assert!(!saved.cuts(&two, "first message", RewindMode::SummarizeUpTo));
        let nothing_saved = TurnId::new();
        assert!(!saved.cuts(&nothing_saved, "third message", RewindMode::SummarizeUpTo));

        // The other modes take back the target and what follows it.
        assert!(saved.cuts(&two, "first message", RewindMode::SummarizeFrom));
        assert!(!saved.cuts(&two, "third message", RewindMode::Conversation));
        assert!(saved.cuts(&nothing_saved, "third message", RewindMode::Conversation));
    }

    fn user(turn: &TurnId, text: &str) -> surface::SurfaceItem {
        surface::SurfaceItem::UserMessage {
            id: surface::SurfaceItemId::new(),
            turn_id: turn.clone(),
            input: surface::SurfaceUserInputState::Resolved {
                fact: surface::SurfaceResolvedInputFact::NonReplayable {
                    presentation: surface::SurfaceInputPresentation::Visible {
                        text: surface::DisplayText::new(text),
                    },
                    live_capsule_incarnation: surface::SurfaceIncarnation::try_from_bytes(
                        *uuid::Uuid::now_v7().as_bytes(),
                    )
                    .expect("a v7 id"),
                },
            },
            pinned: false,
            origin: surface::SurfaceItemOrigin::UserInput,
        }
    }

    fn reply(turn: &TurnId, text: &str) -> surface::SurfaceItem {
        surface::SurfaceItem::AssistantMessage {
            id: surface::SurfaceItemId::new(),
            turn_id: turn.clone(),
            text: surface::DisplayText::new(text),
            cut_short: None,
            pinned: false,
        }
    }

    /// Without a file, Esc takes back the person's last message on the
    /// surface: it cuts a background turn shown at or after that message,
    /// or one that shows nothing yet, and none shown only before it.
    #[test]
    fn without_a_file_esc_cuts_a_background_turn_shown_at_or_after_the_last_message() {
        let (one, two) = (TurnId::new(), TurnId::new());
        let items = [
            user(&one, "first message"),
            reply(&one, "reply one"),
            user(&two, "second message"),
            reply(&two, "reply two"),
        ];
        let cuts = |turn: &TurnId, items: &[surface::SurfaceItem]| {
            cuts_shown(items, &[HashSet::from([turn.clone()])])
        };

        assert!(cuts(&two, &items));
        assert!(!cuts(&one, &items));
        assert!(cuts(&TurnId::new(), &items));
        // The background turn shows only its prompt so far.
        assert!(cuts(&two, &items[..3]));
        // Esc takes back the second message; the first turn ended before it.
        assert!(!cuts(&one, &items[..3]));
    }

    /// A conversation without a surface has nothing that names a background
    /// turn: while a turn runs in the background, a rewind of the
    /// conversation is refused, and one of the code only goes ahead.
    #[test]
    fn without_a_surface_a_rewind_is_refused_while_a_turn_runs_in_the_background() {
        assert!(cuts_without_a_surface(true, RewindMode::Conversation));
        assert!(cuts_without_a_surface(true, RewindMode::SummarizeUpTo));
        assert!(!cuts_without_a_surface(true, RewindMode::Code));
        assert!(!cuts_without_a_surface(false, RewindMode::Conversation));
    }
}
