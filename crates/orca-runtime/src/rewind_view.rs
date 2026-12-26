//! Which surface items a conversation rewind takes out of view.
//!
//! The terminal UI, a switch back to a conversation and a conversation
//! reopened later all show the surface's items, so a rewind cuts them there:
//! one `ItemPatch::Removed` with `ItemRemovalReason::Backtracked` per item, in
//! one batch when they fit (the reducer takes at most
//! `SURFACE_COMMIT_BATCH_EVENT_LIMIT` events in a batch, so a larger cut is
//! committed in several, in order).
//!
//! The rule, given the surface state and what the saved transcript keeps
//! after its rewinds ([`RewoundTurns`]):
//!
//! - Turns are joined by id. A saved message carries the id of the turn it
//!   was saved in, and every surface item but a system message carries the
//!   id of the turn that showed it.
//! - A turn a truncate removed whole loses all its items. A truncate is a
//!   `/rewind` of the conversation or Esc. This covers the person's turns,
//!   the turns Risso started (an alarm, finished agents, a workflow's
//!   result) and each turn of a goal: the goal's prompt and each
//!   continuation are turns of their own, so a rewind to a continuation
//!   keeps the turns before it.
//! - A rewind to a message given while a turn ran (a steer) cuts inside that
//!   turn: what the turn showed before the message was saved stays, the rest
//!   goes. The cut is the surface's sequence number when the message was
//!   saved. The turn's user messages on the surface beyond the ones the
//!   transcript keeps go wherever they sit: a client that shows a steer as it
//!   is sent (`risso serve`) places it before tool results the turn saved
//!   first. Only where the file does not say when the message was saved does
//!   the first of those user messages start the cut.
//! - A summarize removes nothing: its summary stands for the turns it
//!   replaced. A later truncate that removes the summary removes them too.
//! - What the join cannot place stays in view: a turn no saved message names
//!   (saved before messages carried turn ids, or never saved), a turn that
//!   showed nothing (a workflow's turn that never started), system messages,
//!   and items of a cut turn whose position is unknown. When in doubt, show;
//!   never hide something the conversation keeps.
//!
//! The rule only reads the file and the surface, so running it again changes
//! nothing. It runs after each saved rewind and Esc, and when a recorded
//! conversation that holds a rewind record opens. The second run mends a
//! crash between the rewind record and the batch, and a file rewound by an
//! older version.
//!
//! A main conversation with history off saves no file and has no surface:
//! its only view is the terminal UI's, which cuts itself.
//!
//! The removal is a short `Backtrack` maintenance operation, as the surface
//! contract prescribes for backtrack: item patches belong to a live
//! generation, and the turns the rewind cut have ended. The operation runs
//! no tools and adds no items; it only removes them. The plan stays as it
//! is, as a rewind left it before.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::Path;

use orca_core::thread_identity::TurnId;

use crate::runtime_surface as surface;
use crate::thread_store::RewoundTurns;

/// The items of `snapshot` the rewinds in `rewound` took out of view, in
/// surface order. See the module comment for the rule.
pub(crate) fn items_cut_by_rewinds(
    snapshot: &surface::SurfaceSnapshot,
    rewound: &RewoundTurns,
) -> Vec<surface::SurfaceItemId> {
    items_cut(&snapshot.items, &snapshot.transcript_positions, rewound)
}

/// [`items_cut_by_rewinds`] on the surface's items and their positions.
fn items_cut(
    items: &[surface::SurfaceItem],
    positions: &BTreeMap<String, surface::SequenceNumber>,
    rewound: &RewoundTurns,
) -> Vec<surface::SurfaceItemId> {
    if rewound.is_empty() {
        return Vec::new();
    }
    let position = |id: &surface::SurfaceItemId| {
        positions
            .get(&format!("item:{}", id.as_str()))
            .map(|seq| seq.get())
    };
    // Where each turn cut inside starts: the surface's sequence number when
    // the first message the rewind removed from it was saved. Where the file
    // does not say, the first of the turn's user messages on the surface
    // beyond the ones the transcript keeps.
    let mut cut_from = rewound
        .cut_inside
        .iter()
        .filter_map(|(turn, cut)| Some((turn, cut.surface_seq?)))
        .collect::<HashMap<&TurnId, u64>>();
    // Those user messages go wherever the surface placed them: a client that
    // shows a steer as it is sent places it before the tool results its turn
    // saved first, and those stay.
    let mut surplus = HashSet::new();
    let mut user_messages = HashMap::<&TurnId, usize>::new();
    for item in items {
        if let surface::SurfaceItem::UserMessage { id, turn_id, .. } = item
            && let Some(cut) = rewound.cut_inside.get(turn_id)
        {
            let seen = user_messages.entry(turn_id).or_default();
            *seen += 1;
            if *seen <= cut.kept_prompts {
                continue;
            }
            surplus.insert(id);
            if let Some(at) = position(id) {
                cut_from.entry(turn_id).or_insert(at);
            }
        }
    }
    items
        .iter()
        .filter_map(|item| {
            let (id, turn) = item_turn(item)?;
            if rewound.removed.contains(turn)
                || surplus.contains(id)
                || rewound.removed_reply_items.contains(id)
            {
                return Some(id.clone());
            }
            let from = cut_from.get(turn)?;
            (position(id)? >= *from).then(|| id.clone())
        })
        .collect()
}

/// An item's id and the turn that showed it; system messages have no turn.
fn item_turn(item: &surface::SurfaceItem) -> Option<(&surface::SurfaceItemId, &TurnId)> {
    match item {
        surface::SurfaceItem::UserMessage { id, turn_id, .. }
        | surface::SurfaceItem::AssistantMessage { id, turn_id, .. }
        | surface::SurfaceItem::AssistantReasoning { id, turn_id, .. }
        | surface::SurfaceItem::AssistantPlan { id, turn_id, .. }
        | surface::SurfaceItem::ToolResultMessage { id, turn_id, .. } => Some((id, turn_id)),
        surface::SurfaceItem::SystemMessage { .. } => None,
    }
}

/// Removes from the surface what the saved rewinds in `path` took out of
/// view, and returns how many items it removed. See [`cut_items`].
pub(crate) fn cut_rewound_items<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    path: &Path,
    host_incarnation: &surface::HostIncarnation,
) -> Result<usize, CutFailure> {
    let rewound = crate::thread_store::read_rewound_turns(path).map_err(CutFailure::from)?;
    let items = items_cut_by_rewinds(coordinator.state().snapshot(), &rewound);
    cut_items(coordinator, items, host_incarnation)
}

/// Why rewound items stay in view.
#[derive(Debug)]
pub(crate) struct CutFailure {
    pub(crate) error: io::Error,
    /// The Backtrack operation's end, when it did not commit in its tries:
    /// whoever can try again later takes it, or the operation stays open
    /// until the conversation opens again.
    pub(crate) unended: Option<Box<UnendedBacktrack>>,
}

impl std::fmt::Debug for UnendedBacktrack {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UnendedBacktrack")
            .field("operation_id", &self.fence.operation_id)
            .field("terminal", &self.terminal)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

impl From<io::Error> for CutFailure {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            unended: None,
        }
    }
}

/// The end of a Backtrack operation that did not commit in its tries.
pub(crate) struct UnendedBacktrack {
    pub(crate) fence: surface::SurfaceOperationFence,
    pub(crate) request_id: surface::SurfaceRequestId,
    pub(crate) finalize_intent_id: surface::SurfaceFinalizeIntentId,
    pub(crate) terminal_commit_id: surface::SurfaceCommitId,
    pub(crate) terminal: surface::OperationTerminal,
    /// The batch that did not commit: the generation's stop with the start
    /// of the finalization or, when that committed, the terminal.
    pub(crate) batch: surface::SurfaceCommitBatch,
    /// Whether the stop committed, so only the terminal is left.
    pub(crate) stopped: bool,
}

/// Removes `items` from the surface and returns how many it removed.
///
/// The reducer takes item patches only in the scope of a live generation, and
/// the turns a rewind removes have ended. So the cut runs as the contract's
/// short Backtrack maintenance operation: it is requested and admitted with a
/// turn of its own, its generation starts, the removals are committed in its
/// scope, and it ends with one terminal. Nothing to remove commits nothing. A
/// turn that runs or waits leaves the rows in view; the next open of the
/// conversation cuts them.
///
/// Each commit gets the tries the other commit sites give theirs. When the
/// generation cannot start or a removal cannot commit, the operation still
/// ends, as failed, so the next turn can start; what stays in view goes at
/// the next cut, the next open at the latest. A batch that reached the
/// ledger in part holds every later commit, so it is completed before the
/// end, which is built on the surface as it is then. When the end itself
/// does not commit, or that batch cannot be completed, the failure carries
/// the end (see [`CutFailure::unended`] and [`retry_backtrack_end`]).
pub(crate) fn cut_items<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    items: Vec<surface::SurfaceItemId>,
    host_incarnation: &surface::HostIncarnation,
) -> Result<usize, CutFailure> {
    if items.is_empty() {
        return Ok(0);
    }
    let snapshot = coordinator.state().snapshot().clone();
    if snapshot
        .foreground_operation
        .as_ref()
        .is_some_and(|operation| operation.terminal.is_none())
        || !snapshot.queued_operations.is_empty()
    {
        return Err(io::Error::other(
            "a turn is running, so the rewound messages stay in view until the conversation opens again",
        )
        .into());
    }
    let failed = |step: &str, error: surface::SurfaceCommitError| {
        io::Error::other(format!(
            "the rewound messages could not be removed from view ({step}): {error:?}"
        ))
    };
    let (fence, request_id, admitted) = admit_backtrack(coordinator, &snapshot, host_incarnation);
    let outcome = match admitted {
        // A start that reached the ledger in part may still commit: the
        // operation is then there, and is ended as not started. Another
        // operation's batch that is still in part refused this one whole.
        Err(error) if is_backtrack(coordinator, &fence.operation_id) => {
            Err((Unfinished::NotStarted, failed("start", error)))
        }
        Err(error) => return Err(failed("start", error).into()),
        Ok(()) => match start_generation(coordinator, &snapshot, &fence) {
            Ok(()) => remove_items(coordinator, &fence, &items)
                .map_err(|error| (Unfinished::RemovalFailed, failed("remove", error))),
            Err(error) => Err((Unfinished::NotStarted, failed("start", error))),
        },
    };
    let unfinished = outcome.as_ref().err().map(|(unfinished, _)| *unfinished);
    let ended = finish_backtrack(coordinator, &fence, request_id, unfinished);
    match (outcome, ended) {
        (Ok(()), Ok(())) => Ok(items.len()),
        (Err((_, error)), Ok(())) => Err(error.into()),
        (outcome, Err(failure)) => {
            let (error, unended) = *failure;
            Err(CutFailure {
                error: outcome
                    .err()
                    .map_or_else(|| failed("finish", error), |(_, error)| error),
                unended: Some(Box::new(unended)),
            })
        }
    }
}

/// Why the Backtrack operation ends without removing everything.
#[derive(Clone, Copy)]
enum Unfinished {
    /// Its generation's start did not commit.
    NotStarted,
    /// A removal did not commit.
    RemovalFailed,
}

/// Commits with the tries the other commit sites give a batch: a ledger
/// failure that may pass is tried again, up to
/// [`crate::runtime_host::SURFACE_SEMANTIC_COMMIT_RETRY_ATTEMPTS`] tries in
/// all. Trying the same batch again completes one that reached the ledger in
/// part, which otherwise refuses every later batch.
fn retried<T>(
    mut commit: impl FnMut() -> Result<T, surface::SurfaceCommitError>,
) -> Result<(), surface::SurfaceCommitError> {
    let mut tries = 0;
    loop {
        tries += 1;
        match commit() {
            Ok(_) => return Ok(()),
            Err(surface::SurfaceCommitError::Ledger(
                surface::SurfaceLedgerError::AppendFailed
                | surface::SurfaceLedgerError::PartialAppend
                | surface::SurfaceLedgerError::CheckpointFailed,
            )) if tries < crate::runtime_host::SURFACE_SEMANTIC_COMMIT_RETRY_ATTEMPTS => {}
            Err(error) => return Err(error),
        }
    }
}

/// Requests and admits the Backtrack operation the removals are scoped to,
/// in one batch, and returns its generation's fence and its request. If
/// the batch does not commit, there is no operation to end, unless it
/// reached the ledger in part.
fn admit_backtrack<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    snapshot: &surface::SurfaceSnapshot,
    host_incarnation: &surface::HostIncarnation,
) -> (
    surface::SurfaceOperationFence,
    surface::SurfaceRequestId,
    Result<(), surface::SurfaceCommitError>,
) {
    let new_id = || *uuid::Uuid::now_v7().as_bytes();
    let operation_id =
        surface::SurfaceOperationId::try_from_bytes(new_id()).expect("generated UUID is v7");
    let lease = surface::ReservationLease::new(
        surface::SurfaceAdmissionLeaseId::try_from_bytes(new_id()).expect("generated UUID is v7"),
        operation_id.clone(),
        surface::SequenceNumber::new(snapshot.queued_operations.len() as u64 + 1),
        host_incarnation.clone(),
        surface::MonotonicInstant {
            clock_id: surface::HostMonotonicClockId::try_from_bytes(new_id())
                .expect("generated UUID is v7"),
            tick: surface::MonotonicTick::new(0),
        },
    );
    let replayability = backtrack_replayability(snapshot);
    let capability_fingerprint = crate::runtime_host::surface_capability_fingerprint(
        &snapshot.settings.effective,
        &snapshot.tools,
    );
    let request_id = surface::SurfaceRequestId::new();
    let operation = surface::OperationRecord {
        operation_id: operation_id.clone(),
        request_id: request_id.clone(),
        intent: surface::OperationIntent {
            origin: surface::OperationOrigin::TuiUser,
            kind: surface::OperationKind::Backtrack {
                target: surface::LastUserTurn::MostRecent,
            },
            initial_replayability: replayability.clone(),
            busy_disposition: surface::BusyDisposition::Queue,
            interrupt_settlement: surface::InterruptSettlement::SuspendUntilExplicitControl,
            legacy_visibility: surface::LegacyVisibility::PublishAfterAdmitted,
            settings_revision: snapshot.settings.thread_revision,
            policy_epoch: snapshot.settings.effective.policy_epoch,
            required_capabilities: Default::default(),
            capability_fingerprint,
            settings_receipt: surface::OperationSettingsPreparationReceipt::Current {
                settings_revision: snapshot.settings.thread_revision,
                policy_epoch: snapshot.settings.effective.policy_epoch,
            },
        },
        phase: surface::OperationPhase::Requested,
        reservation: lease,
        ready_for_admission: false,
        initial_logical_turn_id: None,
        initial_input_item_id: None,
        generations: Vec::new(),
        agent_loop_turns: Vec::new(),
        pending_control: None,
        finalization: None,
        terminal: None,
    };
    let fence = surface::SurfaceOperationFence {
        thread_id: snapshot.thread.thread_id.clone(),
        thread_owner_epoch: snapshot.thread.owner_epoch,
        operation_id: operation_id.clone(),
        generation_id: surface::SurfaceGenerationId::new(0),
    };
    let logical_turn_id = TurnId::new();
    let operation_scope = || surface::SurfaceScope::Operation {
        operation_id: operation_id.clone(),
    };
    let admitted = crate::runtime_host::runtime_surface_event_batch(
        coordinator.state().snapshot(),
        vec![
            (
                operation_scope(),
                surface::SurfaceEvent::Operation(surface::OperationPatch::Requested { operation }),
            ),
            (
                operation_scope(),
                surface::SurfaceEvent::Operation(surface::OperationPatch::Admitted {
                    operation_id: operation_id.clone(),
                    logical_turn_id: logical_turn_id.clone(),
                    input: surface::AdmittedInput::NotApplicable,
                    first_generation: surface::GenerationRecord {
                        fence: fence.clone(),
                        logical_turn_id,
                        input: surface::GenerationInputState::NotApplicable,
                        predecessor: None,
                        attempt: surface::GenerationAttempt::Initial,
                        goal_identity: None,
                        replayability,
                        required_capabilities: Default::default(),
                        capability_fingerprint,
                        phase: surface::GenerationPhase::Reserved,
                        started_witness: None,
                        stop_reason: None,
                    },
                }),
            ),
        ],
        None,
    );
    let admitted = retried(|| coordinator.commit_actor_batch(&admitted));
    (fence, request_id, admitted)
}

/// The Backtrack operation's replayability: it runs live only.
fn backtrack_replayability(snapshot: &surface::SurfaceSnapshot) -> surface::Replayability {
    surface::Replayability::NonReplayable {
        reason: surface::NonReplayableReason::Missing,
        live_capsule: surface::LiveOperationCapsule::Available {
            incarnation: snapshot.cursor.incarnation.clone(),
        },
    }
}

/// Starts the Backtrack operation's generation.
fn start_generation<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    snapshot: &surface::SurfaceSnapshot,
    fence: &surface::SurfaceOperationFence,
) -> Result<(), surface::SurfaceCommitError> {
    let started_commit_id =
        surface::SurfaceCommitId::try_from_bytes(*uuid::Uuid::now_v7().as_bytes())
            .expect("generated UUID is v7");
    let started = crate::runtime_host::runtime_surface_event_batch(
        coordinator.state().snapshot(),
        vec![(
            surface::SurfaceScope::Generation {
                fence: fence.clone(),
            },
            surface::SurfaceEvent::Operation(surface::OperationPatch::GenerationStarted {
                fence: fence.clone(),
                witness: surface::GenerationStartedWitness {
                    started_commit_id: started_commit_id.clone(),
                    settings_revision: snapshot.settings.thread_revision,
                    policy_epoch: snapshot.settings.effective.policy_epoch,
                    durable_replayability_digest: surface::canonical_replayability_digest(
                        &backtrack_replayability(snapshot),
                    ),
                    capability_fingerprint: crate::runtime_host::surface_capability_fingerprint(
                        &snapshot.settings.effective,
                        &snapshot.tools,
                    ),
                },
            }),
        )],
        Some(started_commit_id),
    );
    retried(|| coordinator.commit_generation_batch(fence.clone(), &started))
}

/// Commits one Removed patch (Backtracked) per item, in the scope of the
/// Backtrack operation's generation.
fn remove_items<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    fence: &surface::SurfaceOperationFence,
    items: &[surface::SurfaceItemId],
) -> Result<(), surface::SurfaceCommitError> {
    let limit = usize::try_from(surface::SURFACE_COMMIT_BATCH_EVENT_LIMIT).unwrap_or(usize::MAX);
    for chunk in items.chunks(limit) {
        let events = chunk
            .iter()
            .map(|item_id| {
                (
                    surface::SurfaceScope::Generation {
                        fence: fence.clone(),
                    },
                    surface::SurfaceEvent::Item(surface::ItemPatch::Removed {
                        item_id: item_id.clone(),
                        reason: surface::ItemRemovalReason::Backtracked,
                    }),
                )
            })
            .collect();
        let batch = crate::runtime_host::runtime_surface_event_batch(
            coordinator.state().snapshot(),
            events,
            None,
        );
        retried(|| coordinator.commit_generation_batch(fence.clone(), &batch))?;
    }
    Ok(())
}

/// Stops the Backtrack operation's generation and commits its terminal:
/// success, or a failure when its generation did not start or a removal did
/// not commit. A batch that a failed step left in part on the ledger holds
/// every later commit, so it is completed first. What did not commit in its
/// tries comes back as the operation's end to try later.
fn finish_backtrack<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    fence: &surface::SurfaceOperationFence,
    request_id: surface::SurfaceRequestId,
    unfinished: Option<Unfinished>,
) -> Result<(), Box<(surface::SurfaceCommitError, UnendedBacktrack)>> {
    let new_id = || *uuid::Uuid::now_v7().as_bytes();
    let finalize_intent_id =
        surface::SurfaceFinalizeIntentId::try_from_bytes(new_id()).expect("generated UUID is v7");
    let terminal_commit_id =
        surface::SurfaceCommitId::try_from_bytes(new_id()).expect("generated UUID is v7");
    let usage = surface::UsageTotals::default();
    let message = backtrack_failure();
    let terminal = match unfinished {
        None => surface::OperationTerminal::Succeeded {
            usage: usage.clone(),
        },
        Some(Unfinished::NotStarted) => surface::OperationTerminal::Failed {
            class: surface::FailureClass::Persistence,
            message,
        },
        Some(Unfinished::RemovalFailed) => surface::OperationTerminal::Failed {
            class: surface::FailureClass::RuntimeInvariant,
            message,
        },
    };
    let unended = |batch: surface::SurfaceCommitBatch, stopped: bool| UnendedBacktrack {
        fence: fence.clone(),
        request_id: request_id.clone(),
        finalize_intent_id: finalize_intent_id.clone(),
        terminal_commit_id: terminal_commit_id.clone(),
        terminal: terminal.clone(),
        batch,
        stopped,
    };
    if coordinator.has_incomplete_batch()
        && let Err(error) = retried(|| coordinator.retry_incomplete_batch())
    {
        // The stop is built again on the surface as it is once that batch
        // is complete (see [`retry_backtrack_end`]).
        let snapshot = coordinator.state().snapshot();
        let reason = stop_reason(generation_started(snapshot, fence), &terminal);
        let stop = stop_events(
            snapshot,
            fence,
            &finalize_intent_id,
            &terminal_commit_id,
            reason,
        );
        return Err(Box::new((error, unended(stop, false))));
    }
    let terminal = match stop_batch(
        coordinator.state().snapshot(),
        fence,
        &finalize_intent_id,
        &terminal_commit_id,
        &terminal,
    ) {
        // The operation never reached the ledger: there is nothing to end.
        BacktrackStop::Missing => return Ok(()),
        BacktrackStop::Stopped(reason) => terminal_after(&reason, &terminal),
        BacktrackStop::Stop(stop, reason) => {
            let terminal = terminal_after(&reason, &terminal);
            if let Err(error) = retried(|| {
                coordinator.commit_live_generation_stop_disposition_batch(
                    fence.clone(),
                    fence.operation_id.clone(),
                    finalize_intent_id.clone(),
                    &stop,
                )
            }) {
                return Err(Box::new((
                    error,
                    UnendedBacktrack {
                        terminal,
                        ..unended(*stop, false)
                    },
                )));
            }
            terminal
        }
    };
    let unended = |batch: surface::SurfaceCommitBatch, stopped: bool| UnendedBacktrack {
        fence: fence.clone(),
        request_id: request_id.clone(),
        finalize_intent_id: finalize_intent_id.clone(),
        terminal_commit_id: terminal_commit_id.clone(),
        terminal: terminal.clone(),
        batch,
        stopped,
    };
    let terminal_batch = crate::runtime_host::runtime_surface_event_batch(
        coordinator.state().snapshot(),
        vec![(
            surface::SurfaceScope::Operation {
                operation_id: fence.operation_id.clone(),
            },
            surface::SurfaceEvent::Operation(surface::OperationPatch::Terminal {
                record: surface::OperationTerminalRecord {
                    operation_id: fence.operation_id.clone(),
                    finalize_intent_id: finalize_intent_id.clone(),
                    terminal: terminal.clone(),
                    usage,
                    source_diagnostic_digest: None,
                    settlement_receipts: Vec::new(),
                    completion_proof: surface::SurfaceOperationCompletionProof::unverified(
                        "a backtrack runs no tools and has no verifier",
                    ),
                    committed_at: surface::UnixMillis::new(chrono::Utc::now().timestamp_millis()),
                },
            }),
        )],
        Some(terminal_commit_id.clone()),
    );
    retried(|| {
        coordinator.commit_finalizer_batch(
            fence.operation_id.clone(),
            finalize_intent_id.clone(),
            &terminal_batch,
        )
    })
    .map_err(|error| Box::new((error, unended(terminal_batch.clone(), true))))
}

fn backtrack_failure() -> surface::SafeDiagnosticText {
    surface::SafeDiagnosticText::try_new("the rewound messages could not be removed from view")
        .expect("backtrack diagnostic is bounded")
}

/// Where the Backtrack operation's generation is, for its stop.
enum BacktrackStop {
    /// The operation is not on the surface.
    Missing,
    /// The generation stopped already, so: only the terminal is left.
    Stopped(surface::GenerationStopReason),
    /// The generation's stop, with the start of the finalization.
    Stop(
        Box<surface::SurfaceCommitBatch>,
        surface::GenerationStopReason,
    ),
}

/// The stop of the Backtrack operation's generation, built on the surface
/// as it is (see [`stop_reason`]).
fn stop_batch(
    snapshot: &surface::SurfaceSnapshot,
    fence: &surface::SurfaceOperationFence,
    finalize_intent_id: &surface::SurfaceFinalizeIntentId,
    terminal_commit_id: &surface::SurfaceCommitId,
    terminal: &surface::OperationTerminal,
) -> BacktrackStop {
    let Some(generation) = generation(snapshot, fence) else {
        return BacktrackStop::Missing;
    };
    if let Some(reason) = generation
        .stop_reason
        .as_ref()
        .filter(|_| generation.phase == surface::GenerationPhase::Stopped)
    {
        return BacktrackStop::Stopped(reason.clone());
    }
    let reason = stop_reason(
        generation.phase != surface::GenerationPhase::Reserved,
        terminal,
    );
    BacktrackStop::Stop(
        Box::new(stop_events(
            snapshot,
            fence,
            finalize_intent_id,
            terminal_commit_id,
            reason.clone(),
        )),
        reason,
    )
}

fn generation<'a>(
    snapshot: &'a surface::SurfaceSnapshot,
    fence: &surface::SurfaceOperationFence,
) -> Option<&'a surface::GenerationRecord> {
    snapshot
        .foreground_operation
        .iter()
        .chain(&snapshot.queued_operations)
        .chain(&snapshot.operation_history)
        .find(|operation| operation.operation_id == fence.operation_id)
        .and_then(|operation| {
            operation
                .generations
                .iter()
                .find(|generation| generation.fence == *fence)
        })
}

fn generation_started(
    snapshot: &surface::SurfaceSnapshot,
    fence: &surface::SurfaceOperationFence,
) -> bool {
    generation(snapshot, fence)
        .is_some_and(|generation| generation.phase != surface::GenerationPhase::Reserved)
}

/// How the generation stops: one that did not start stops `NotStarted`, one
/// that started stops as the terminal the operation chose says. The start
/// may have committed late, when a batch it left in part was completed.
fn stop_reason(
    started: bool,
    terminal: &surface::OperationTerminal,
) -> surface::GenerationStopReason {
    let message = match terminal {
        surface::OperationTerminal::Failed { message, .. } => message.clone(),
        _ => backtrack_failure(),
    };
    match (started, terminal) {
        (false, _) => surface::GenerationStopReason::NotStarted {
            reason: surface::NotStartedReason::StartCommitFailure { message },
        },
        (true, surface::OperationTerminal::Succeeded { .. }) => {
            surface::GenerationStopReason::Completed {
                status: surface::GenerationCompletionStatus::Success,
            }
        }
        (true, _) => surface::GenerationStopReason::ExecutionFailed {
            class: surface::GenerationExecutionFailureClass::RuntimeInvariant,
            message,
        },
    }
}

/// The terminal that goes with the generation's stop: the reducer takes
/// only a terminal that matches it.
fn terminal_after(
    reason: &surface::GenerationStopReason,
    chosen: &surface::OperationTerminal,
) -> surface::OperationTerminal {
    match reason {
        surface::GenerationStopReason::NotStarted {
            reason: surface::NotStartedReason::StartCommitFailure { message },
        } => surface::OperationTerminal::Failed {
            class: surface::FailureClass::Persistence,
            message: message.clone(),
        },
        surface::GenerationStopReason::ExecutionFailed { class: _, message } => {
            surface::OperationTerminal::Failed {
                class: surface::FailureClass::RuntimeInvariant,
                message: message.clone(),
            }
        }
        _ => chosen.clone(),
    }
}

fn stop_events(
    snapshot: &surface::SurfaceSnapshot,
    fence: &surface::SurfaceOperationFence,
    finalize_intent_id: &surface::SurfaceFinalizeIntentId,
    terminal_commit_id: &surface::SurfaceCommitId,
    stop_reason: surface::GenerationStopReason,
) -> surface::SurfaceCommitBatch {
    crate::runtime_host::runtime_surface_event_batch(
        snapshot,
        vec![
            (
                surface::SurfaceScope::Generation {
                    fence: fence.clone(),
                },
                surface::SurfaceEvent::Operation(surface::OperationPatch::GenerationStopped {
                    fence: fence.clone(),
                    reason: stop_reason.clone(),
                    usage_delta: surface::UsageTotals::default(),
                }),
            ),
            (
                surface::SurfaceScope::Operation {
                    operation_id: fence.operation_id.clone(),
                },
                surface::SurfaceEvent::Operation(surface::OperationPatch::FinalizationStarted {
                    operation_id: fence.operation_id.clone(),
                    finalize_intent_id: finalize_intent_id.clone(),
                    terminal_commit_id: terminal_commit_id.clone(),
                    selected_cause: surface::OperationFinalizationCause::GenerationStop(
                        stop_reason,
                    ),
                    suspended_cause: None,
                    expected_settlements: Vec::new(),
                }),
            ),
        ],
        None,
    )
}

/// What the thread's actor commits when it tries again the end of an
/// operation (see [`retry_backtrack_end`]).
pub(crate) enum BacktrackRetry {
    /// Not a Backtrack operation: its end is tried as it was handed over.
    NotABacktrack,
    /// The end, built on the surface as it is now: the generation's stop,
    /// unless it stopped already, and the terminal that goes with it.
    End {
        stop: Option<Box<surface::SurfaceCommitBatch>>,
        terminal: surface::OperationTerminal,
    },
    /// The operation never reached the ledger: there is nothing to end.
    Missing,
}

/// One more try at the start of a Backtrack operation's end, for the
/// thread's actor: it completes the batch a failed step left in part on the
/// ledger, which holds every later commit, and builds the stop on the
/// surface as it is then. A stop built before that batch was complete
/// would follow a cursor that has moved on.
pub(crate) fn retry_backtrack_end<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    fence: &surface::SurfaceOperationFence,
    finalize_intent_id: &surface::SurfaceFinalizeIntentId,
    terminal_commit_id: &surface::SurfaceCommitId,
    terminal: &surface::OperationTerminal,
) -> Result<BacktrackRetry, surface::SurfaceCommitError> {
    if !is_backtrack(coordinator, &fence.operation_id) {
        return Ok(BacktrackRetry::NotABacktrack);
    }
    // The stop itself, left in part: it is committed again as it was.
    if let Some((stop, reason)) = coordinator.incomplete_batch().and_then(|batch| {
        batch
            .events
            .as_slice()
            .iter()
            .find_map(|event| match &event.event {
                surface::SurfaceEvent::Operation(surface::OperationPatch::GenerationStopped {
                    fence: stopped,
                    reason,
                    ..
                }) if stopped == fence => Some((batch.clone(), reason.clone())),
                _ => None,
            })
    }) {
        return Ok(BacktrackRetry::End {
            stop: Some(Box::new(stop)),
            terminal: terminal_after(&reason, terminal),
        });
    }
    coordinator.retry_incomplete_batch()?;
    Ok(
        match stop_batch(
            coordinator.state().snapshot(),
            fence,
            finalize_intent_id,
            terminal_commit_id,
            terminal,
        ) {
            BacktrackStop::Missing => BacktrackRetry::Missing,
            BacktrackStop::Stopped(reason) => BacktrackRetry::End {
                stop: None,
                terminal: terminal_after(&reason, terminal),
            },
            BacktrackStop::Stop(stop, reason) => BacktrackRetry::End {
                stop: Some(stop),
                terminal: terminal_after(&reason, terminal),
            },
        },
    )
}

/// Whether the operation is a Backtrack: on the surface, or in the batch
/// that requested it and is still not complete.
fn is_backtrack<L: surface::SurfaceCommitLedger>(
    coordinator: &surface::RuntimeCommitCoordinator<'_, L>,
    operation_id: &surface::SurfaceOperationId,
) -> bool {
    let snapshot = coordinator.state().snapshot();
    let requested = coordinator
        .incomplete_batch()
        .into_iter()
        .flat_map(|batch| batch.events.as_slice())
        .filter_map(|event| match &event.event {
            surface::SurfaceEvent::Operation(surface::OperationPatch::Requested { operation }) => {
                Some(operation)
            }
            _ => None,
        });
    snapshot
        .foreground_operation
        .iter()
        .chain(&snapshot.queued_operations)
        .chain(&snapshot.operation_history)
        .chain(requested)
        .any(|operation| {
            operation.operation_id == *operation_id
                && matches!(
                    operation.intent.kind,
                    surface::OperationKind::Backtrack { .. }
                )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread_store::TurnCut;

    /// The items of one conversation, each at its position on the surface.
    struct Items {
        items: Vec<surface::SurfaceItem>,
        positions: BTreeMap<String, surface::SequenceNumber>,
        names: HashMap<surface::SurfaceItemId, &'static str>,
    }

    impl Items {
        fn new() -> Self {
            Self {
                items: Vec::new(),
                positions: BTreeMap::new(),
                names: HashMap::new(),
            }
        }

        fn add(
            &mut self,
            name: &'static str,
            at: Option<u64>,
            item: impl FnOnce(surface::SurfaceItemId) -> surface::SurfaceItem,
        ) {
            let id = surface::SurfaceItemId::new();
            if let Some(at) = at {
                self.positions.insert(
                    format!("item:{}", id.as_str()),
                    surface::SequenceNumber::new(at),
                );
            }
            self.names.insert(id.clone(), name);
            self.items.push(item(id));
        }

        fn user(&mut self, name: &'static str, turn: &TurnId, at: Option<u64>) {
            let turn_id = turn.clone();
            self.add(name, at, |id| surface::SurfaceItem::UserMessage {
                id,
                turn_id,
                input: surface::SurfaceUserInputState::Resolved {
                    fact: surface::SurfaceResolvedInputFact::NonReplayable {
                        presentation: surface::SurfaceInputPresentation::Visible {
                            text: surface::DisplayText::new(name),
                        },
                        live_capsule_incarnation: surface::SurfaceIncarnation::try_from_bytes(
                            *uuid::Uuid::now_v7().as_bytes(),
                        )
                        .unwrap(),
                    },
                },
                pinned: false,
                origin: surface::SurfaceItemOrigin::UserInput,
            });
        }

        fn reply(&mut self, name: &'static str, turn: &TurnId, at: Option<u64>) {
            let turn_id = turn.clone();
            self.add(name, at, |id| surface::SurfaceItem::AssistantMessage {
                id,
                turn_id,
                text: surface::DisplayText::new(name),
                pinned: false,
                cut_short: None,
            });
        }

        fn note(&mut self, name: &'static str, at: Option<u64>) {
            self.add(name, at, |id| surface::SurfaceItem::SystemMessage {
                id,
                content: surface::DisplayText::new(name),
                pinned: false,
                origin: surface::SurfaceItemOrigin::HistoryMaterialization,
            });
        }

        /// The names of the items `rewound` cuts, in surface order.
        fn cut(&self, rewound: &RewoundTurns) -> Vec<&'static str> {
            items_cut(&self.items, &self.positions, rewound)
                .iter()
                .map(|id| self.names[id])
                .collect()
        }
    }

    fn cut_inside(turn: &TurnId, kept_prompts: usize, surface_seq: Option<u64>) -> RewoundTurns {
        RewoundTurns {
            removed: Default::default(),
            cut_inside: [(
                turn.clone(),
                TurnCut {
                    kept_prompts,
                    surface_seq,
                },
            )]
            .into(),
            ..Default::default()
        }
    }

    /// A turn a truncate removed whole loses every item; system messages and
    /// other turns stay.
    #[test]
    fn a_removed_turn_loses_all_its_items() {
        let (kept, gone) = (TurnId::new(), TurnId::new());
        let mut items = Items::new();
        items.user("kept prompt", &kept, Some(1));
        items.reply("kept reply", &kept, Some(2));
        items.note("a notice", Some(3));
        items.user("gone prompt", &gone, Some(4));
        items.reply("gone reply", &gone, None);
        let rewound = RewoundTurns {
            removed: [gone].into(),
            ..Default::default()
        };
        assert_eq!(items.cut(&rewound), ["gone prompt", "gone reply"]);
        assert!(items.cut(&RewoundTurns::default()).is_empty());
    }

    /// A steer a client showed as it was sent sits on the surface before
    /// the tool result its turn saved first. The cut is where the steer was
    /// saved: the tool result stays, and the steer goes on its own.
    #[test]
    fn a_steer_shown_early_cuts_where_it_was_saved() {
        let turn = TurnId::new();
        let mut items = Items::new();
        items.user("prompt", &turn, Some(1));
        items.reply("call", &turn, Some(2));
        items.user("steer", &turn, Some(3));
        items.reply("tool result", &turn, Some(4));
        items.reply("reply after the steer", &turn, Some(6));
        assert_eq!(
            items.cut(&cut_inside(&turn, 1, Some(5))),
            ["steer", "reply after the steer"]
        );
    }

    /// A steer saved before anything was committed has no saved position:
    /// the cut starts at the steer on the surface.
    #[test]
    fn without_a_saved_position_the_cut_starts_at_the_steer() {
        let turn = TurnId::new();
        let mut items = Items::new();
        items.user("prompt", &turn, Some(1));
        items.reply("reply before", &turn, Some(2));
        items.user("steer", &turn, Some(3));
        items.reply("reply after", &turn, Some(4));
        items.reply("no position", &turn, None);
        assert_eq!(
            items.cut(&cut_inside(&turn, 1, None)),
            ["steer", "reply after"]
        );
    }

    /// The messages the transcript keeps stay, the later ones go, and an item
    /// whose position is unknown stays.
    #[test]
    fn a_cut_after_two_kept_prompts_keeps_both() {
        let turn = TurnId::new();
        let mut items = Items::new();
        items.user("prompt", &turn, Some(1));
        items.user("first steer", &turn, Some(2));
        items.reply("reply", &turn, Some(3));
        items.user("second steer", &turn, Some(5));
        items.reply("no position", &turn, None);
        items.user("third steer", &turn, None);
        items.reply("last reply", &turn, Some(6));
        assert_eq!(
            items.cut(&cut_inside(&turn, 2, Some(4))),
            ["second steer", "third steer", "last reply"]
        );
    }
}
