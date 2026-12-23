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
pub(crate) fn cuts_a_background_turn(
    snapshot: &surface::SurfaceSnapshot,
    saved: Option<&Path>,
    target: RewindTarget<'_>,
    mode: RewindMode,
) -> io::Result<bool> {
    if !mode.includes_conversation() {
        return Ok(false);
    }
    let turns = background_turns(snapshot);
    if turns.is_empty() {
        return Ok(false);
    }
    match saved {
        Some(path) => cuts_saved(path, &turns, target, mode),
        // Without a file only Esc takes back, and from the conversation in
        // memory; the surface tells where the turns are.
        None => Ok(cuts_shown(snapshot, &turns)),
    }
}

/// The turns of the operations that run in the background and have a
/// prompt of their own in this conversation.
fn background_turns(snapshot: &surface::SurfaceSnapshot) -> Vec<HashSet<TurnId>> {
    snapshot
        .background_operations
        .iter()
        .filter_map(|background| {
            snapshot
                .operation_history
                .iter()
                .find(|operation| operation.operation_id == background.operation_id)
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

fn cuts_saved(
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
                Some(id) => id,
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
/// back, so a background turn whose items come at or after it is cut.
fn cuts_shown(snapshot: &surface::SurfaceSnapshot, turns: &[HashSet<TurnId>]) -> bool {
    let target_at = snapshot
        .items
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
        let shown = snapshot
            .items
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
