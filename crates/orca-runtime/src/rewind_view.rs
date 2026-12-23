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
            if rewound.removed.contains(turn) || surplus.contains(id) {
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
) -> io::Result<usize> {
    let rewound = crate::thread_store::read_rewound_turns(path)?;
    let items = items_cut_by_rewinds(coordinator.state().snapshot(), &rewound);
    cut_items(coordinator, items, host_incarnation)
}

/// Removes `items` from the surface and returns how many it removed.
///
/// The reducer takes item patches only in the scope of a live generation, and
/// the turns a rewind removes have ended. So the cut runs as the contract's
/// short Backtrack maintenance operation: it is requested and admitted with a
/// turn of its own, its generation starts, the removals are committed in its
/// scope, and it ends with one successful terminal. Nothing to remove commits
/// nothing. A turn that runs or waits leaves the rows in view; the next open
/// of the conversation cuts them.
fn cut_items<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    items: Vec<surface::SurfaceItemId>,
    host_incarnation: &surface::HostIncarnation,
) -> io::Result<usize> {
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
        ));
    }
    let failed = |step: &str, error: surface::SurfaceCommitError| {
        io::Error::other(format!(
            "the rewound messages could not be removed from view ({step}): {error:?}"
        ))
    };
    let fence = start_backtrack(coordinator, &snapshot, host_incarnation)
        .map_err(|error| failed("start", error))?;
    let limit = usize::try_from(surface::SURFACE_COMMIT_BATCH_EVENT_LIMIT).unwrap_or(usize::MAX);
    let mut removed = Ok(());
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
        if let Err(error) = coordinator.commit_generation_batch(fence.clone(), &batch) {
            removed = Err(failed("remove", error));
            break;
        }
    }
    let ended = finish_backtrack(coordinator, &fence, removed.as_ref().err())
        .map_err(|error| failed("finish", error));
    removed.and(ended).map(|()| items.len())
}

/// Requests, admits and starts the Backtrack operation the removals are
/// scoped to, and returns its generation's fence.
fn start_backtrack<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    snapshot: &surface::SurfaceSnapshot,
    host_incarnation: &surface::HostIncarnation,
) -> Result<surface::SurfaceOperationFence, surface::SurfaceCommitError> {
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
    let replayability = surface::Replayability::NonReplayable {
        reason: surface::NonReplayableReason::Missing,
        live_capsule: surface::LiveOperationCapsule::Available {
            incarnation: snapshot.cursor.incarnation.clone(),
        },
    };
    let capability_fingerprint = crate::runtime_host::surface_capability_fingerprint(
        &snapshot.settings.effective,
        &snapshot.tools,
    );
    let operation = surface::OperationRecord {
        operation_id: operation_id.clone(),
        request_id: surface::SurfaceRequestId::new(),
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
    let operation_scope = || surface::SurfaceScope::Operation {
        operation_id: operation_id.clone(),
    };
    let requested = crate::runtime_host::runtime_surface_event_batch(
        coordinator.state().snapshot(),
        vec![(
            operation_scope(),
            surface::SurfaceEvent::Operation(surface::OperationPatch::Requested { operation }),
        )],
        None,
    );
    coordinator.commit_actor_batch(&requested)?;

    let fence = surface::SurfaceOperationFence {
        thread_id: snapshot.thread.thread_id.clone(),
        thread_owner_epoch: coordinator.state().snapshot().thread.owner_epoch,
        operation_id: operation_id.clone(),
        generation_id: surface::SurfaceGenerationId::new(0),
    };
    let logical_turn_id = TurnId::new();
    let admitted = crate::runtime_host::runtime_surface_event_batch(
        coordinator.state().snapshot(),
        vec![(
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
                    replayability: replayability.clone(),
                    required_capabilities: Default::default(),
                    capability_fingerprint,
                    phase: surface::GenerationPhase::Reserved,
                    started_witness: None,
                    stop_reason: None,
                },
            }),
        )],
        None,
    );
    coordinator.commit_actor_batch(&admitted)?;

    let started_commit_id =
        surface::SurfaceCommitId::try_from_bytes(new_id()).expect("generated UUID is v7");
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
                        &replayability,
                    ),
                    capability_fingerprint,
                },
            }),
        )],
        Some(started_commit_id),
    );
    coordinator.commit_generation_batch(fence.clone(), &started)?;
    Ok(fence)
}

/// Stops the Backtrack operation's generation and commits its terminal:
/// success, or a runtime failure when a removal did not commit.
fn finish_backtrack<L: surface::SurfaceCommitLedger>(
    coordinator: &mut surface::RuntimeCommitCoordinator<'_, L>,
    fence: &surface::SurfaceOperationFence,
    failure: Option<&io::Error>,
) -> Result<(), surface::SurfaceCommitError> {
    let new_id = || *uuid::Uuid::now_v7().as_bytes();
    let finalize_intent_id =
        surface::SurfaceFinalizeIntentId::try_from_bytes(new_id()).expect("generated UUID is v7");
    let terminal_commit_id =
        surface::SurfaceCommitId::try_from_bytes(new_id()).expect("generated UUID is v7");
    let usage = surface::UsageTotals::default();
    let (stop_reason, terminal) = match failure {
        None => (
            surface::GenerationStopReason::Completed {
                status: surface::GenerationCompletionStatus::Success,
            },
            surface::OperationTerminal::Succeeded {
                usage: usage.clone(),
            },
        ),
        Some(_) => {
            let message = surface::SafeDiagnosticText::try_new(
                "the rewound messages could not be removed from view",
            )
            .expect("backtrack diagnostic is bounded");
            (
                surface::GenerationStopReason::ExecutionFailed {
                    class: surface::GenerationExecutionFailureClass::RuntimeInvariant,
                    message: message.clone(),
                },
                surface::OperationTerminal::Failed {
                    class: surface::FailureClass::RuntimeInvariant,
                    message,
                },
            )
        }
    };
    let operation_scope = surface::SurfaceScope::Operation {
        operation_id: fence.operation_id.clone(),
    };
    let stop = crate::runtime_host::runtime_surface_event_batch(
        coordinator.state().snapshot(),
        vec![
            (
                surface::SurfaceScope::Generation {
                    fence: fence.clone(),
                },
                surface::SurfaceEvent::Operation(surface::OperationPatch::GenerationStopped {
                    fence: fence.clone(),
                    reason: stop_reason.clone(),
                    usage_delta: usage.clone(),
                }),
            ),
            (
                operation_scope.clone(),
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
    );
    coordinator.commit_live_generation_stop_disposition_batch(
        fence.clone(),
        fence.operation_id.clone(),
        finalize_intent_id.clone(),
        &stop,
    )?;
    let terminal = crate::runtime_host::runtime_surface_event_batch(
        coordinator.state().snapshot(),
        vec![(
            operation_scope,
            surface::SurfaceEvent::Operation(surface::OperationPatch::Terminal {
                record: surface::OperationTerminalRecord {
                    operation_id: fence.operation_id.clone(),
                    finalize_intent_id: finalize_intent_id.clone(),
                    terminal,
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
        Some(terminal_commit_id),
    );
    coordinator.commit_finalizer_batch(
        fence.operation_id.clone(),
        finalize_intent_id,
        &terminal,
    )?;
    Ok(())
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
            cut_inside: Default::default(),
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
