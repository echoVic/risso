use super::*;
use crate::runtime_surface::DurableBatchReceipt;
use crate::runtime_surface::reducer::tests::{
    digest, reducer_snapshot, started_operation, thread_id, uuid_v7_bytes,
};
use crate::tasks::{LegacyActiveTaskAdoptionRecord, TaskRegistry};

#[derive(Default)]
struct TestLedger {
    writes: usize,
    receipt: Option<SurfaceBatchReceipt>,
}

impl SurfaceCommitLedger for TestLedger {
    fn append_complete_batch(
        &mut self,
        batch: &SurfaceCommitBatch,
    ) -> Result<SurfaceBatchReceipt, SurfaceLedgerError> {
        self.writes += 1;
        let CommitClass::Recorded {
            commit_id,
            durable_revision,
            ..
        } = &batch.commit_class
        else {
            unreachable!();
        };
        let receipt = DurableBatchReceipt {
            commit_id: commit_id.clone(),
            durable_revision: *durable_revision,
            event_count: batch.event_count,
            batch_digest: batch.batch_digest.clone(),
            cursor_after: batch.cursor_after.clone(),
        };
        let receipt = SurfaceBatchReceipt::Recorded(receipt);
        self.receipt = Some(receipt.clone());
        Ok(receipt)
    }

    fn checkpoint(&mut self, _receipt: &SurfaceBatchReceipt) -> Result<(), SurfaceLedgerError> {
        self.writes += 1;
        Ok(())
    }

    fn probe_commit(
        &self,
        _id: &SurfaceCommitId,
        _digest: &super::super::Sha256Digest,
    ) -> CommitProbe {
        self.receipt
            .clone()
            .map(CommitProbe::Present)
            .unwrap_or(CommitProbe::Absent)
    }
}

struct TestClock;

impl super::super::InjectedRuntimeClock for TestClock {
    fn clock_id(&self) -> super::super::HostMonotonicClockId {
        super::super::HostMonotonicClockId::try_from_bytes(uuid_v7_bytes(90)).unwrap()
    }

    fn monotonic_tick(&self) -> u64 {
        1
    }

    fn wall_clock_ms(&self) -> i64 {
        1
    }
}

fn next_test_commit_identity(
    state: &SurfaceReducerState,
) -> (super::super::DurableRevision, SurfaceCommitId) {
    let super::super::CursorSourceRevision::Recorded { durable_revision } =
        state.snapshot().cursor.source_revision
    else {
        panic!("commit test batch requires a recorded cursor");
    };
    let next_revision =
        super::super::DurableRevision::try_new(durable_revision.get().checked_add(1).unwrap())
            .unwrap();
    let seed = 90 + u8::try_from(durable_revision.get()).unwrap();
    (
        next_revision,
        SurfaceCommitId::try_from_bytes(uuid_v7_bytes(seed)).unwrap(),
    )
}

fn test_batch(state: &SurfaceReducerState) -> SurfaceCommitBatch {
    let (durable_revision, commit_id) = next_test_commit_identity(state);
    let commit_class = CommitClass::Recorded {
        thread_owner_epoch: ThreadOwnerEpoch::new(1),
        durable_revision,
        commit_id,
    };
    let event = super::super::SurfaceEventEnvelope {
        ordinal: 0,
        event_id: super::super::SurfaceEventId::try_from_bytes(uuid_v7_bytes(
            92 + u8::try_from(state.snapshot().cursor.next_seq.get()).unwrap(),
        ))
        .unwrap(),
        commit_class: commit_class.clone(),
        scope: SurfaceScope::Thread,
        event: super::super::SurfaceEvent::Session(super::super::SessionPatch::RuntimeFault {
            class: super::super::FailureClass::Persistence,
            message: super::super::DisplayText::new("projection test"),
            causative_generation: None,
        }),
    };
    let mut batch = SurfaceCommitBatch {
        cursor_before: state.snapshot().cursor.clone(),
        cursor_after: super::super::SurfaceCursor {
            next_seq: super::super::SequenceNumber::new(
                state.snapshot().cursor.next_seq.get() + 1,
            ),
            source_revision: super::super::CursorSourceRevision::Recorded { durable_revision },
            ..state.snapshot().cursor.clone()
        },
        commit_class,
        event_count: 1,
        batch_digest: digest(0),
        events: super::super::NonEmptyVec::try_new(vec![event]).unwrap(),
    };
    batch.batch_digest = super::super::canonical_batch_digest(&batch);
    batch
}

fn test_batch_with_events(
    state: &SurfaceReducerState,
    events: Vec<(SurfaceScope, super::super::SurfaceEvent)>,
) -> SurfaceCommitBatch {
    let mut batch = test_batch(state);
    let event_count = events.len() as u32;
    batch.events = super::super::NonEmptyVec::try_new(
        events
            .into_iter()
            .enumerate()
            .map(
                |(ordinal, (scope, event))| super::super::SurfaceEventEnvelope {
                    ordinal: ordinal as u32,
                    event_id: super::super::SurfaceEventId::try_from_bytes(uuid_v7_bytes(
                        100 + u8::try_from(state.snapshot().cursor.next_seq.get()).unwrap()
                            + ordinal as u8,
                    ))
                    .unwrap(),
                    commit_class: batch.commit_class.clone(),
                    scope,
                    event,
                },
            )
            .collect(),
    )
    .unwrap();
    batch.event_count = event_count;
    batch.cursor_after.next_seq = super::super::SequenceNumber::new(
        batch.cursor_before.next_seq.get() + event_count as u64,
    );
    batch.batch_digest = super::super::canonical_batch_digest(&batch);
    batch
}

fn test_operation_fence(seed: u8) -> super::super::SurfaceOperationFence {
    super::super::SurfaceOperationFence {
        thread_id: thread_id(),
        thread_owner_epoch: ThreadOwnerEpoch::new(1),
        operation_id: super::super::SurfaceOperationId::try_from_bytes(uuid_v7_bytes(seed))
            .unwrap(),
        generation_id: super::super::SurfaceGenerationId::new(0),
    }
}

fn checkpoint_recovery_snapshot() -> (
    super::super::SurfaceSnapshot,
    super::super::SurfaceOperationId,
    super::super::SurfaceInteractionId,
) {
    let operation = started_operation();
    let operation_id = operation.operation_id.clone();
    let fence = operation.generations[0].fence.clone();
    let interaction_id =
        super::super::SurfaceInteractionId::try_from_bytes(uuid_v7_bytes(133)).unwrap();
    let request = super::super::SurfaceInteractionRequest::UserInput {
        question: super::super::NonEmptyText::try_new("continue after restart?").unwrap(),
        suggestions: Vec::new(),
    };
    let capsule = super::super::DurableInteractionContinuationCapsule::try_new(
        interaction_id.clone(),
        fence.clone(),
        request.clone(),
        digest(134),
    )
    .unwrap();
    let recovery_disposition =
        super::super::InteractionUnavailableDisposition::restartable_continuation_turn(
            &capsule,
        )
        .unwrap();
    let interaction = super::super::SurfaceInteractionView {
        interaction_id: interaction_id.clone(),
        revision: super::super::InteractionRevision::try_new(1).unwrap(),
        fence,
        kind: super::super::SurfaceInteractionKind::UserInput,
        request,
        route: super::super::SurfaceInteractionRoute::Unassigned {
            epoch: super::super::ResponseRouteEpoch::try_new(1).unwrap(),
        },
        lifecycle: super::super::SurfaceInteractionLifecycle::Requested,
        recovery_disposition,
    };
    let mut snapshot = reducer_snapshot();
    snapshot.foreground_operation = Some(operation);
    snapshot.interactions.push(interaction);
    (snapshot, operation_id, interaction_id)
}

#[test]
fn terminal_from_generation_stop_blocked_preserves_usage() {
    let operation = started_operation();
    let usage = super::super::UsageTotals {
        input_tokens: 101,
        output_tokens: 23,
        cache_tokens: 7,
        estimated_cost_usd_micros: 456,
        service: Default::default(),
    };
    let blocker = orca_core::goal_runtime::BlockerSummary {
        question: None,
        kind: orca_core::goal_runtime::BlockerKind::EnvironmentContradiction,
        summary: "workspace is read-only".to_string(),
        fingerprint: "read-only".to_string(),
        evidence: vec![],
    };
    let terminal = terminal_from_generation_stop(
        &operation,
        &super::super::GenerationStopReason::Completed {
            status: super::super::GenerationCompletionStatus::Blocked {
                blocker: blocker.clone(),
            },
        },
        &usage,
    )
    .unwrap();
    let super::super::OperationTerminal::Blocked {
        blocker: actual_blocker,
        usage: actual_usage,
    } = terminal
    else {
        panic!("expected blocked terminal");
    };
    assert_eq!(actual_blocker, blocker);
    assert_eq!(actual_usage, usage);
}

#[test]
fn generation_stop_terminal_mapping_preserves_not_started_reasons() {
    let operation = started_operation();
    let usage = super::super::UsageTotals::default();
    let message = super::super::SafeDiagnosticText::try_new("start failed").unwrap();
    let cases = [
        (
            super::super::NotStartedReason::ReservationExpired,
            super::super::OperationTerminal::NotAdmitted {
                reason: super::super::NotAdmittedReason::ReservationExpired,
            },
        ),
        (
            super::super::NotStartedReason::StartCommitFailure {
                message: message.clone(),
            },
            super::super::OperationTerminal::Failed {
                class: super::super::FailureClass::Persistence,
                message: message.clone(),
            },
        ),
        (
            super::super::NotStartedReason::AdmissionRejected {
                reason: super::super::AdmissionRejectionReason::PolicyConflict,
            },
            super::super::OperationTerminal::NotAdmitted {
                reason: super::super::NotAdmittedReason::PolicyConflict,
            },
        ),
        (
            super::super::NotStartedReason::Shutdown {
                reason: super::super::SurfaceShutdownReason::HostShutdown,
            },
            super::super::OperationTerminal::Shutdown {
                reason: super::super::SurfaceShutdownReason::HostShutdown,
            },
        ),
    ];
    for (reason, expected) in cases {
        let actual = terminal_from_generation_stop(
            &operation,
            &super::super::GenerationStopReason::NotStarted { reason },
            &usage,
        )
        .unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn checkpoint_rejection_cancels_and_terminalizes_once() {
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let (snapshot, operation_id, interaction_id) = checkpoint_recovery_snapshot();
    let materialization = super::super::MaterializationCause::SameProcessProjectionReset {
        retained_incarnation: snapshot.cursor.incarnation.clone(),
    };
    let state = SurfaceReducerState::new(snapshot);
    let mut coordinator = RuntimeCommitCoordinator::new_with_owner_lease(
        TestLedger::default(),
        state.clone(),
        &owner,
    )
    .unwrap();
    let diagnostic = super::super::SafeDiagnosticText::try_new(
        "cold recovery rejected durable interaction checkpoint: Unsafe",
    )
    .unwrap();

    assert_eq!(
        coordinator
            .recover_operation_checkpoint_rejection(
                &operation_id,
                &materialization,
                super::super::GenerationExecutionFailureClass::ExternalEffectAmbiguous,
                diagnostic.clone(),
            )
            .unwrap(),
        RecoveryAction::StopAndFinalizeRuntimeRestart
    );
    assert_eq!(coordinator.ledger().writes, 2);
    assert!(matches!(
        coordinator
            .state()
            .snapshot()
            .interactions
            .iter()
            .find(|interaction| interaction.interaction_id == interaction_id)
            .map(|interaction| &interaction.lifecycle),
        Some(super::super::SurfaceInteractionLifecycle::Cancelled {
            reason: super::super::InteractionCancelReason::CapabilityUnavailable,
        })
    ));
    let finalizing = coordinator
        .state()
        .snapshot()
        .foreground_operation
        .as_ref()
        .expect("checkpoint rejection keeps the operation visible while finalizing");
    assert!(matches!(
        finalizing.phase,
        super::super::OperationPhase::Finalizing { .. }
    ));
    assert!(matches!(
        finalizing.generations[0].stop_reason.as_ref(),
        Some(super::super::GenerationStopReason::ExecutionFailed {
            class: super::super::GenerationExecutionFailureClass::ExternalEffectAmbiguous,
            message,
        }) if message == &diagnostic && message.as_str().contains("Unsafe")
    ));

    assert_eq!(
        coordinator
            .recover_operation_checkpoint_rejection(
                &operation_id,
                &materialization,
                super::super::GenerationExecutionFailureClass::ExternalEffectAmbiguous,
                diagnostic,
            )
            .unwrap(),
        RecoveryAction::ReconcileOriginalFinalizer
    );
    assert_eq!(coordinator.ledger().writes, 4);
    let terminal = coordinator
        .state()
        .snapshot()
        .operation_history
        .iter()
        .find(|operation| operation.operation_id == operation_id)
        .expect("checkpoint rejection reaches one durable terminal");
    assert!(matches!(
        terminal.terminal.as_ref().map(|record| &record.terminal),
        Some(super::super::OperationTerminal::Failed {
            class: super::super::FailureClass::ExternalEffectAmbiguous,
            message,
        }) if message.as_str().contains("Unsafe")
    ));

    assert_eq!(
        coordinator
            .recover_operation_checkpoint_rejection(
                &operation_id,
                &materialization,
                super::super::GenerationExecutionFailureClass::ExternalEffectAmbiguous,
                super::super::SafeDiagnosticText::try_new("must not replace terminal").unwrap(),
            )
            .unwrap(),
        RecoveryAction::NoOp
    );
    assert_eq!(coordinator.ledger().writes, 4);
    assert!(matches!(
        coordinator
            .state()
            .snapshot()
            .interactions
            .iter()
            .find(|interaction| interaction.interaction_id == interaction_id)
            .map(|interaction| &interaction.lifecycle),
        Some(super::super::SurfaceInteractionLifecycle::Cancelled { .. })
    ));
}

#[test]
fn retained_checkpoint_is_not_cancelled_by_unavailable_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let (snapshot, operation_id, interaction_id) = checkpoint_recovery_snapshot();
    let materialization = super::super::MaterializationCause::SameProcessProjectionReset {
        retained_incarnation: snapshot.cursor.incarnation.clone(),
    };
    let state = SurfaceReducerState::new(snapshot);
    let mut coordinator = RuntimeCommitCoordinator::new_with_owner_lease(
        TestLedger::default(),
        state.clone(),
        &owner,
    )
    .unwrap();

    coordinator
        .recover_unavailable_interactions_except(
            &operation_id,
            &materialization,
            std::slice::from_ref(&interaction_id),
        )
        .unwrap();

    assert_eq!(coordinator.ledger().writes, 0);
    assert!(matches!(
        coordinator
            .state()
            .snapshot()
            .interactions
            .iter()
            .find(|interaction| interaction.interaction_id == interaction_id)
            .map(|interaction| &interaction.lifecycle),
        Some(super::super::SurfaceInteractionLifecycle::Requested)
    ));
}

fn finalization_started(
    operation_id: super::super::SurfaceOperationId,
    finalize_intent_id: super::super::SurfaceFinalizeIntentId,
) -> super::super::OperationPatch {
    super::super::OperationPatch::FinalizationStarted {
        operation_id,
        finalize_intent_id,
        terminal_commit_id: SurfaceCommitId::try_from_bytes(uuid_v7_bytes(110)).unwrap(),
        selected_cause: super::super::OperationFinalizationCause::Reservation(
            super::super::ReservationFinalizerReason::RuntimeRestart,
        ),
        suspended_cause: None,
        expected_settlements: Vec::new(),
    }
}

fn terminal_history_task(
    task_id: super::super::SurfaceTaskId,
    status: super::super::SurfaceTaskStatus,
) -> super::super::SurfaceTask {
    super::super::SurfaceTask {
        task_id,
        revision: super::super::TaskRevision::try_new(1).unwrap(),
        task_type: super::super::SurfaceTaskType::MainSession,
        status,
        backgrounded: false,
        description: super::super::DisplayText::new("legacy terminal history"),
        created_at: super::super::UnixMillis::new(1),
        started_at: Some(super::super::UnixMillis::new(2)),
        completed_at: Some(super::super::UnixMillis::new(3)),
        parent_operation: None,
        parent_task_id: None,
        background_fence: None,
        workflow_run_id: None,
        subagent_id: None,
        pending_interaction_id: None,
        usage: None,
        result: Some(super::super::DisplayText::new("done")),
        error: None,
        retry_count: 0,
        output_truncated: false,
    }
}

fn active_task_adoption_events(
    state: &SurfaceReducerState,
    record: &LegacyActiveTaskAdoptionRecord,
    index: u8,
) -> Vec<(SurfaceScope, super::super::SurfaceEvent)> {
    let snapshot = state.snapshot();
    let prior_reservation_sequence = snapshot
        .foreground_operation
        .iter()
        .chain(snapshot.queued_operations.iter())
        .chain(snapshot.operation_history.iter())
        .map(|operation| operation.reservation.reservation_sequence.get())
        .max()
        .unwrap_or(0);
    let prior_operation_count = snapshot.foreground_operation.iter().count()
        + snapshot.queued_operations.len()
        + snapshot.operation_history.len();
    let seed = 140 + (u8::try_from(prior_operation_count).unwrap() + index) * 6;
    let operation_id =
        super::super::SurfaceOperationId::try_from_bytes(uuid_v7_bytes(seed)).unwrap();
    let logical_turn_id = super::super::SurfaceTurnId::new();
    let replayability = super::super::Replayability::NonReplayable {
        reason: super::super::NonReplayableReason::Missing,
        live_capsule: super::super::LiveOperationCapsule::Unavailable,
    };
    let capability_fingerprint = legacy_active_task_adoption_capability_fingerprint();
    let fence = super::super::SurfaceOperationFence {
        thread_id: snapshot.thread.thread_id.clone(),
        thread_owner_epoch: snapshot.thread.owner_epoch,
        operation_id: operation_id.clone(),
        generation_id: super::super::SurfaceGenerationId::new(0),
    };
    let generation = super::super::GenerationRecord {
        fence: fence.clone(),
        logical_turn_id: logical_turn_id.clone(),
        input: super::super::GenerationInputState::NotApplicable,
        predecessor: None,
        attempt: super::super::GenerationAttempt::Initial,
        goal_identity: None,
        replayability: replayability.clone(),
        required_capabilities: Default::default(),
        capability_fingerprint: capability_fingerprint.clone(),
        phase: super::super::GenerationPhase::Reserved,
        started_witness: None,
        stop_reason: None,
    };
    let operation = super::super::OperationRecord {
        operation_id: operation_id.clone(),
        request_id: super::super::SurfaceRequestId::try_from_bytes(uuid_v7_bytes(seed + 1))
            .unwrap(),
        intent: super::super::OperationIntent {
            origin: super::super::OperationOrigin::TuiUser,
            kind: super::super::OperationKind::UserTurn,
            initial_replayability: replayability.clone(),
            busy_disposition: super::super::BusyDisposition::Queue,
            interrupt_settlement:
                super::super::InterruptSettlement::SuspendUntilExplicitControl,
            legacy_visibility: super::super::LegacyVisibility::PublishAfterAdmitted,
            settings_revision: snapshot.settings.thread_revision,
            policy_epoch: snapshot.settings.effective.policy_epoch,
            required_capabilities: Default::default(),
            capability_fingerprint: capability_fingerprint.clone(),
            settings_receipt: super::super::OperationSettingsPreparationReceipt::Current {
                settings_revision: snapshot.settings.thread_revision,
                policy_epoch: snapshot.settings.effective.policy_epoch,
            },
        },
        phase: super::super::OperationPhase::Requested,
        reservation: super::super::ReservationLease::new(
            super::super::SurfaceAdmissionLeaseId::try_from_bytes(uuid_v7_bytes(seed + 2))
                .unwrap(),
            operation_id.clone(),
            super::super::SequenceNumber::new(
                prior_reservation_sequence + u64::from(index) + 1,
            ),
            super::super::HostIncarnation::try_from_bytes(uuid_v7_bytes(seed + 3)).unwrap(),
            super::super::MonotonicInstant {
                clock_id: super::super::HostMonotonicClockId::try_from_bytes(uuid_v7_bytes(
                    seed + 4,
                ))
                .unwrap(),
                tick: super::super::MonotonicTick::new(0),
            },
        ),
        ready_for_admission: false,
        initial_logical_turn_id: None,
        initial_input_item_id: None,
        generations: Vec::new(),
        agent_loop_turns: Vec::new(),
        pending_control: None,
        finalization: None,
        terminal: None,
    };
    let background_fence = super::super::SurfaceBackgroundFence {
        operation_fence: fence.clone(),
        background_owner_token: super::super::SurfaceBackgroundOwnerToken::new([seed + 5; 32]),
    };
    let task_id = super::super::SurfaceTaskId::try_new(record.id()).unwrap();
    let task = super::super::SurfaceTask {
        task_id: task_id.clone(),
        revision: super::super::TaskRevision::try_new(1).unwrap(),
        task_type: super::super::SurfaceTaskType::MainSession,
        status: super::super::SurfaceTaskStatus::Running,
        backgrounded: true,
        description: super::super::DisplayText::new(record.description()),
        created_at: super::super::UnixMillis::new(record.created_at_ms()),
        started_at: record.started_at_ms().map(super::super::UnixMillis::new),
        completed_at: None,
        parent_operation: Some(operation_id.clone()),
        parent_task_id: None,
        background_fence: Some(background_fence.clone()),
        workflow_run_id: None,
        subagent_id: None,
        pending_interaction_id: None,
        usage: None,
        result: None,
        error: None,
        retry_count: record.retry_count(),
        output_truncated: record.output_truncated(),
    };
    vec![
        (
            SurfaceScope::Operation {
                operation_id: operation_id.clone(),
            },
            super::super::SurfaceEvent::Operation(super::super::OperationPatch::Requested {
                operation,
            }),
        ),
        (
            SurfaceScope::Operation {
                operation_id: operation_id.clone(),
            },
            super::super::SurfaceEvent::Operation(super::super::OperationPatch::Admitted {
                operation_id: operation_id.clone(),
                logical_turn_id,
                input: super::super::AdmittedInput::NotApplicable,
                first_generation: generation,
            }),
        ),
        (
            SurfaceScope::Generation {
                fence: fence.clone(),
            },
            super::super::SurfaceEvent::Operation(
                super::super::OperationPatch::GenerationStarted {
                    fence: fence.clone(),
                    witness: super::super::GenerationStartedWitness {
                        started_commit_id: next_test_commit_identity(state).1,
                        settings_revision: snapshot.settings.thread_revision,
                        policy_epoch: snapshot.settings.effective.policy_epoch,
                        durable_replayability_digest:
                            super::super::canonical_replayability_digest(&replayability),
                        capability_fingerprint,
                    },
                },
            ),
        ),
        (
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Task(super::super::TaskPatch::Upserted {
                expected_revision: None,
                task,
            }),
        ),
        (
            SurfaceScope::Generation {
                fence: fence.clone(),
            },
            super::super::SurfaceEvent::Operation(
                super::super::OperationPatch::GenerationTransferred {
                    fence,
                    background_fence,
                    task_id: Some(task_id),
                },
            ),
        ),
    ]
}

fn active_task_adoption_batch(
    state: &SurfaceReducerState,
    records: &[LegacyActiveTaskAdoptionRecord],
) -> SurfaceCommitBatch {
    let events = records
        .iter()
        .enumerate()
        .flat_map(|(index, record)| {
            active_task_adoption_events(state, record, u8::try_from(index).unwrap())
        })
        .collect();
    test_batch_with_events(state, events)
}

fn replace_batch_events(
    batch: &mut SurfaceCommitBatch,
    mut events: Vec<super::super::SurfaceEventEnvelope>,
) {
    for (ordinal, event) in events.iter_mut().enumerate() {
        event.ordinal = ordinal as u32;
    }
    batch.event_count = events.len() as u32;
    batch.cursor_after.next_seq = super::super::SequenceNumber::new(
        batch.cursor_before.next_seq.get() + events.len() as u64,
    );
    batch.events = super::super::NonEmptyVec::try_new(events).unwrap();
    batch.batch_digest = super::super::canonical_batch_digest(batch);
}

#[test]
fn active_task_receipt_authorizes_exact_operation_transfer_batch() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();
    let registry = TaskRegistry::new_persistent(
        uuid::Uuid::from_bytes(*thread_id().as_bytes()).to_string(),
        dir.path().join("tasks"),
    )
    .unwrap();
    let legacy = registry.create_main_session("legacy active".to_string());
    registry.mark_running(&legacy.id).unwrap();

    let committed = registry
        .with_active_main_session_adoption(|receipt| {
            let batch = active_task_adoption_batch(coordinator.state(), receipt.records());
            coordinator.commit_active_task_adoption_batch(receipt, &batch)
        })
        .unwrap()
        .unwrap();

    assert!(committed.is_ok());
    assert_eq!(coordinator.state().snapshot().tasks.len(), 1);
    assert_eq!(
        coordinator.state().snapshot().background_operations.len(),
        1
    );
    assert_eq!(
        coordinator.state().snapshot().tasks[0].task_id.as_str(),
        legacy.id
    );
}

#[test]
fn active_task_receipt_rejects_ambiguous_existing_operation_lineage() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();
    let registry = TaskRegistry::new_persistent(
        uuid::Uuid::from_bytes(*thread_id().as_bytes()).to_string(),
        dir.path().join("tasks"),
    )
    .unwrap();
    let first = registry.create_main_session("first legacy active".to_string());
    registry.mark_running(&first.id).unwrap();
    registry
        .with_active_main_session_adoption(|receipt| {
            let batch = active_task_adoption_batch(coordinator.state(), receipt.records());
            coordinator
                .commit_active_task_adoption_batch(receipt, &batch)
                .unwrap();
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        coordinator.state().snapshot().background_operations.len(),
        1
    );

    let ambiguous_snapshot = coordinator.state().snapshot().clone();
    assert_eq!(ambiguous_snapshot.operation_history.len(), 1);
    let ambiguous_owner_dir = tempfile::tempdir().unwrap();
    let ambiguous_owner = ExclusiveOwnerLease::acquire_thread(
        ambiguous_owner_dir.path().join("thread.lock"),
        ambiguous_owner_dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator = RuntimeCommitCoordinator::new_with_owned_lease(
        TestLedger::default(),
        SurfaceReducerState::new(ambiguous_snapshot),
        ambiguous_owner,
    )
    .unwrap();

    let second = registry.create_main_session("ambiguous legacy active".to_string());
    registry.mark_running(&second.id).unwrap();
    let rejected = registry
        .with_active_main_session_adoption(|receipt| {
            let missing = receipt
                .records()
                .iter()
                .filter(|record| record.id() == second.id)
                .cloned()
                .collect::<Vec<_>>();
            let batch = active_task_adoption_batch(coordinator.state(), &missing);
            coordinator.commit_active_task_adoption_batch(receipt, &batch)
        })
        .unwrap()
        .unwrap();

    assert_eq!(rejected, Err(SurfaceCommitError::StalePublisherPermit));
    assert_eq!(coordinator.state().snapshot().tasks.len(), 1);
}

#[test]
fn active_task_receipt_rejects_substitution_omission_and_fence_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let registry = TaskRegistry::new_persistent(
        uuid::Uuid::from_bytes(*thread_id().as_bytes()).to_string(),
        dir.path().join("tasks"),
    )
    .unwrap();
    let first = registry.create_main_session("active a".to_string());
    let second = registry.create_main_session("active z".to_string());
    registry.mark_running(&first.id).unwrap();
    registry.mark_running(&second.id).unwrap();

    registry
        .with_active_main_session_adoption(|receipt| {
            assert_eq!(receipt.records().len(), 2);
            let state = SurfaceReducerState::new(reducer_snapshot());
            let exact = active_task_adoption_batch(&state, receipt.records());
            let mut variants = Vec::new();

            let mut substituted = exact.clone();
            let mut events = substituted.events.as_slice().to_vec();
            let super::super::SurfaceEvent::Task(super::super::TaskPatch::Upserted {
                task,
                ..
            }) = &mut events[3].event
            else {
                unreachable!();
            };
            task.description = super::super::DisplayText::new("substituted");
            replace_batch_events(&mut substituted, events);
            variants.push(substituted);

            variants.push(active_task_adoption_batch(&state, &receipt.records()[..1]));

            let mut mismatched_fence = exact.clone();
            let mut events = mismatched_fence.events.as_slice().to_vec();
            let super::super::SurfaceEvent::Operation(
                super::super::OperationPatch::GenerationTransferred { task_id, .. },
            ) = &mut events[4].event
            else {
                unreachable!();
            };
            *task_id = None;
            replace_batch_events(&mut mismatched_fence, events);
            variants.push(mismatched_fence);

            let mut replayability = exact.clone();
            let mut events = replayability.events.as_slice().to_vec();
            let super::super::SurfaceEvent::Operation(
                super::super::OperationPatch::Requested { operation },
            ) = &mut events[0].event
            else {
                unreachable!();
            };
            operation.intent.initial_replayability =
                super::super::Replayability::NonReplayable {
                    reason: super::super::NonReplayableReason::Redacted,
                    live_capsule: super::super::LiveOperationCapsule::Unavailable,
                };
            replace_batch_events(&mut replayability, events);
            variants.push(replayability);

            let mut settings = exact.clone();
            let mut events = settings.events.as_slice().to_vec();
            let super::super::SurfaceEvent::Operation(
                super::super::OperationPatch::Requested { operation },
            ) = &mut events[0].event
            else {
                unreachable!();
            };
            operation.intent.settings_revision =
                super::super::SettingsRevision::try_new(99).unwrap();
            replace_batch_events(&mut settings, events);
            variants.push(settings);

            let mut fingerprint = exact.clone();
            let mut events = fingerprint.events.as_slice().to_vec();
            let super::super::SurfaceEvent::Operation(
                super::super::OperationPatch::GenerationStarted { witness, .. },
            ) = &mut events[2].event
            else {
                unreachable!();
            };
            witness.capability_fingerprint = digest(222);
            replace_batch_events(&mut fingerprint, events);
            variants.push(fingerprint);

            let mut extra_event = exact.clone();
            let mut events = extra_event.events.as_slice().to_vec();
            events.push(events[0].clone());
            replace_batch_events(&mut extra_event, events);
            variants.push(extra_event);

            for (index, batch) in variants.iter().enumerate() {
                let owner_dir = tempfile::tempdir().unwrap();
                let owner = ExclusiveOwnerLease::acquire_thread(
                    owner_dir.path().join("thread.lock"),
                    owner_dir.path().join("thread.epoch"),
                    thread_id(),
                    &TestClock,
                )
                .unwrap();
                let mut coordinator = RuntimeCommitCoordinator::new_with_owned_lease(
                    TestLedger::default(),
                    SurfaceReducerState::new(reducer_snapshot()),
                    owner,
                )
                .unwrap();
                assert_eq!(
                    coordinator.commit_active_task_adoption_batch(receipt, batch),
                    Err(SurfaceCommitError::StalePublisherPermit),
                    "variant {index} unexpectedly committed"
                );
            }
        })
        .unwrap()
        .unwrap();
}

#[test]
fn actor_permit_cannot_commit_active_task_adoption_batch() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let dir = tempfile::tempdir().unwrap();
    let registry = TaskRegistry::new_persistent(
        uuid::Uuid::from_bytes(*thread_id().as_bytes()).to_string(),
        dir.path().join("tasks"),
    )
    .unwrap();
    let legacy = registry.create_main_session("legacy active".to_string());
    registry.mark_running(&legacy.id).unwrap();
    let batch = registry
        .with_active_main_session_adoption(|receipt| {
            active_task_adoption_batch(&state, receipt.records())
        })
        .unwrap()
        .unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();

    assert_eq!(
        coordinator.commit_actor_batch(&batch),
        Err(SurfaceCommitError::StalePublisherPermit)
    );
}

#[test]
fn actor_permit_cannot_commit_task_reconciliation() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let task = terminal_history_task(
        super::super::SurfaceTaskId::try_new("legacy-terminal").unwrap(),
        super::super::SurfaceTaskStatus::Completed,
    );
    let batch = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Task(super::super::TaskPatch::Reconciled {
                source_revision: super::super::TaskRevision::try_new(1).unwrap(),
                tasks: vec![task],
            }),
        )],
    );
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();

    assert!(matches!(
        coordinator.commit_actor_batch(&batch),
        Err(SurfaceCommitError::StalePublisherPermit)
    ));
}

#[test]
fn terminal_task_receipt_authorizes_exact_append_only_batch() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();
    let registry = TaskRegistry::new_persistent(
        uuid::Uuid::from_bytes(*thread_id().as_bytes()).to_string(),
        dir.path().join("tasks"),
    )
    .unwrap();
    let legacy = registry.create_main_session("legacy terminal history".to_string());
    registry.mark_running(&legacy.id).unwrap();
    registry.complete(&legacy.id, "done".to_string()).unwrap();

    let committed = registry
        .with_terminal_main_session_reconciliation(|receipt| {
            let batch = test_batch_with_events(
                coordinator.state(),
                vec![(
                    SurfaceScope::Thread,
                    super::super::SurfaceEvent::Task(super::super::TaskPatch::Reconciled {
                        source_revision: super::super::TaskRevision::try_new(
                            receipt.publication_horizon(),
                        )
                        .unwrap(),
                        tasks: receipt.reconciled_surface_tasks(),
                    }),
                )],
            );
            coordinator.commit_terminal_task_reconciliation_batch(receipt, &batch)
        })
        .unwrap()
        .unwrap();

    assert!(committed.is_ok());
    assert_eq!(coordinator.state().snapshot().tasks.len(), 1);
    assert_eq!(
        coordinator.state().snapshot().tasks[0].task_id.as_str(),
        legacy.id
    );
}

#[test]
fn terminal_task_receipt_rejects_substitution_omission_and_active_rows() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();
    let registry = TaskRegistry::new_persistent(
        uuid::Uuid::from_bytes(*thread_id().as_bytes()).to_string(),
        dir.path().join("tasks"),
    )
    .unwrap();
    let legacy = registry.create_main_session("legacy terminal history".to_string());
    registry.mark_running(&legacy.id).unwrap();
    registry.complete(&legacy.id, "done".to_string()).unwrap();

    registry
        .with_terminal_main_session_reconciliation(|receipt| {
            let mut substituted = receipt.reconciled_surface_tasks();
            substituted[0].description = super::super::DisplayText::new("substituted");
            let substituted = test_batch_with_events(
                coordinator.state(),
                vec![(
                    SurfaceScope::Thread,
                    super::super::SurfaceEvent::Task(super::super::TaskPatch::Reconciled {
                        source_revision: super::super::TaskRevision::try_new(
                            receipt.publication_horizon(),
                        )
                        .unwrap(),
                        tasks: substituted,
                    }),
                )],
            );
            assert!(matches!(
                coordinator.commit_terminal_task_reconciliation_batch(receipt, &substituted),
                Err(SurfaceCommitError::StalePublisherPermit)
            ));

            let omitted = test_batch_with_events(
                coordinator.state(),
                vec![(
                    SurfaceScope::Thread,
                    super::super::SurfaceEvent::Task(super::super::TaskPatch::Reconciled {
                        source_revision: super::super::TaskRevision::try_new(
                            receipt.publication_horizon(),
                        )
                        .unwrap(),
                        tasks: Vec::new(),
                    }),
                )],
            );
            assert!(matches!(
                coordinator.commit_terminal_task_reconciliation_batch(receipt, &omitted),
                Err(SurfaceCommitError::StalePublisherPermit)
            ));

            let mut active = receipt.reconciled_surface_tasks();
            active[0].status = super::super::SurfaceTaskStatus::Running;
            active[0].completed_at = None;
            let active = test_batch_with_events(
                coordinator.state(),
                vec![(
                    SurfaceScope::Thread,
                    super::super::SurfaceEvent::Task(super::super::TaskPatch::Reconciled {
                        source_revision: super::super::TaskRevision::try_new(
                            receipt.publication_horizon(),
                        )
                        .unwrap(),
                        tasks: active,
                    }),
                )],
            );
            assert!(matches!(
                coordinator.commit_terminal_task_reconciliation_batch(receipt, &active),
                Err(SurfaceCommitError::StalePublisherPermit)
            ));
        })
        .unwrap()
        .unwrap();
}

#[test]
fn prepared_terminal_task_reconciliation_recovers_only_safe_shape() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let terminal = terminal_history_task(
        super::super::SurfaceTaskId::try_new("prepared-terminal").unwrap(),
        super::super::SurfaceTaskStatus::Stopped,
    );
    let safe = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Task(super::super::TaskPatch::Reconciled {
                source_revision: super::super::TaskRevision::try_new(1).unwrap(),
                tasks: vec![terminal.clone()],
            }),
        )],
    );
    let mut active = terminal;
    active.status = super::super::SurfaceTaskStatus::Running;
    active.completed_at = None;
    let active = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Task(super::super::TaskPatch::Reconciled {
                source_revision: super::super::TaskRevision::try_new(1).unwrap(),
                tasks: vec![active],
            }),
        )],
    );
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();

    assert!(matches!(
        coordinator.issue_exact_recovered_authority(&safe),
        Ok(RecoveredBatchAuthority::RecoveredTaskReconciliation { .. })
    ));
    assert!(matches!(
        coordinator.issue_exact_recovered_authority(&active),
        Err(SurfaceCommitError::StalePublisherPermit)
    ));
}

#[test]
fn prepared_active_task_adoption_recovers_only_canonical_shape() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let dir = tempfile::tempdir().unwrap();
    let registry = TaskRegistry::new_persistent(
        uuid::Uuid::from_bytes(*thread_id().as_bytes()).to_string(),
        dir.path().join("tasks"),
    )
    .unwrap();
    let legacy = registry.create_main_session("prepared active".to_string());
    registry.mark_running(&legacy.id).unwrap();
    let canonical = registry
        .with_active_main_session_adoption(|receipt| {
            active_task_adoption_batch(&state, receipt.records())
        })
        .unwrap()
        .unwrap();

    let mut replayability = canonical.clone();
    let mut events = replayability.events.as_slice().to_vec();
    let super::super::SurfaceEvent::Operation(super::super::OperationPatch::Requested {
        operation,
    }) = &mut events[0].event
    else {
        unreachable!();
    };
    operation.intent.initial_replayability = super::super::Replayability::NonReplayable {
        reason: super::super::NonReplayableReason::SecretInput,
        live_capsule: super::super::LiveOperationCapsule::Unavailable,
    };
    replace_batch_events(&mut replayability, events);

    let mut missing_task = canonical.clone();
    let mut events = missing_task.events.as_slice().to_vec();
    events.remove(3);
    replace_batch_events(&mut missing_task, events);

    let mut wrong_fence = canonical.clone();
    let mut events = wrong_fence.events.as_slice().to_vec();
    let super::super::SurfaceEvent::Operation(
        super::super::OperationPatch::GenerationTransferred {
            background_fence, ..
        },
    ) = &mut events[4].event
    else {
        unreachable!();
    };
    background_fence.background_owner_token =
        super::super::SurfaceBackgroundOwnerToken::new([201; 32]);
    replace_batch_events(&mut wrong_fence, events);

    let mut non_main = canonical.clone();
    let mut events = non_main.events.as_slice().to_vec();
    let super::super::SurfaceEvent::Task(super::super::TaskPatch::Upserted { task, .. }) =
        &mut events[3].event
    else {
        unreachable!();
    };
    task.task_type = super::super::SurfaceTaskType::Workflow;
    replace_batch_events(&mut non_main, events);

    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();
    assert!(matches!(
        coordinator.issue_exact_recovered_authority(&canonical),
        Ok(RecoveredBatchAuthority::RecoveredActiveTaskAdoption { .. })
    ));
    for batch in [replayability, missing_task, wrong_fence, non_main] {
        assert!(matches!(
            coordinator.issue_exact_recovered_authority(&batch),
            Err(SurfaceCommitError::StalePublisherPermit)
        ));
    }
}

/// A command that outlived its call, published as the actor does when
/// it ends: its task created running, then settled as `status`.
fn shell_task_settled_events(
    task_id: &str,
    status: super::super::SurfaceTaskStatus,
    error: Option<&str>,
) -> Vec<(SurfaceScope, super::super::SurfaceEvent)> {
    let task_id = super::super::SurfaceTaskId::try_new(task_id).unwrap();
    vec![
        (
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Task(super::super::TaskPatch::Upserted {
                expected_revision: None,
                task: super::super::SurfaceTask {
                    task_id: task_id.clone(),
                    revision: super::super::TaskRevision::try_new(1).unwrap(),
                    task_type: super::super::SurfaceTaskType::Shell,
                    status: super::super::SurfaceTaskStatus::Running,
                    backgrounded: false,
                    description: super::super::DisplayText::new("sleep 1; exit 3"),
                    created_at: super::super::UnixMillis::new(10),
                    started_at: Some(super::super::UnixMillis::new(10)),
                    completed_at: None,
                    parent_operation: None,
                    parent_task_id: None,
                    background_fence: None,
                    workflow_run_id: None,
                    subagent_id: None,
                    pending_interaction_id: None,
                    usage: None,
                    result: None,
                    error: None,
                    retry_count: 0,
                    output_truncated: false,
                },
            }),
        ),
        (
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Task(super::super::TaskPatch::StatusChanged {
                task_id,
                expected_revision: super::super::TaskRevision::try_new(1).unwrap(),
                next_revision: super::super::TaskRevision::try_new(2).unwrap(),
                status,
                completed_at: Some(super::super::UnixMillis::new(20)),
                result: None,
                error: error.map(super::super::DisplayText::new),
            }),
        ),
    ]
}

#[test]
fn actor_permit_publishes_a_settled_shell_task_only_in_its_exact_shape() {
    use super::super::SurfaceTaskStatus::{Cancelled, Completed, Failed, Running, Stopped};
    use super::super::{SurfaceEvent, SurfaceTask, TaskPatch, TaskRevision, UnixMillis};

    /// A change to the batch the actor publishes.
    type Change<T> = fn(&mut T);

    fn created(events: &mut [(SurfaceScope, SurfaceEvent)]) -> &mut SurfaceTask {
        let SurfaceEvent::Task(TaskPatch::Upserted { task, .. }) = &mut events[0].1 else {
            unreachable!()
        };
        task
    }
    fn settled(events: &mut [(SurfaceScope, SurfaceEvent)]) -> &mut TaskPatch {
        let SurfaceEvent::Task(patch) = &mut events[1].1 else {
            unreachable!()
        };
        patch
    }

    let state = SurfaceReducerState::new(reducer_snapshot());
    let permit = SurfacePublisherPermit::ActorControl {
        permit_id: super::super::SurfacePublisherPermitId::new([4; 32]),
        thread_id: thread_id(),
        owner_epoch: ThreadOwnerEpoch::new(1),
    };
    let authorizes = |state: &SurfaceReducerState, events| {
        permit_authorizes(
            state,
            std::slice::from_ref(&permit),
            &permit,
            &test_batch_with_events(state, events),
            ThreadOwnerEpoch::new(1),
        )
    };
    for (status, error) in [
        (Completed, None),
        (Failed, Some("exit code 3")),
        (Failed, Some("exit code -1")),
        (Failed, Some("timed out")),
        (Failed, None),
        (Stopped, None),
        (Cancelled, None),
    ] {
        assert!(
            authorizes(
                &state,
                shell_task_settled_events("task-shell", status, error)
            ),
            "{status:?} {error:?}"
        );
    }

    let exact = || shell_task_settled_events("task-shell", Failed, Some("exit code 3"));
    let mut rejected = Vec::new();
    rejected.push(("the creation alone", exact()[..1].to_vec()));
    rejected.push(("the two swapped", exact().into_iter().rev().collect()));
    let mut extra = exact();
    extra.push((
        SurfaceScope::Thread,
        SurfaceEvent::Session(super::super::SessionPatch::RuntimeFault {
            class: super::super::FailureClass::Persistence,
            message: super::super::DisplayText::new("rides along"),
            causative_generation: None,
        }),
    ));
    rejected.push(("an extra event", extra));
    for task_type in [
        super::super::SurfaceTaskType::MainSession,
        super::super::SurfaceTaskType::Workflow,
        super::super::SurfaceTaskType::Subagent,
        super::super::SurfaceTaskType::Monitor,
    ] {
        let mut events = exact();
        created(&mut events).task_type = task_type;
        rejected.push(("another task type", events));
    }
    let mut events = exact();
    created(&mut events).revision = TaskRevision::try_new(2).unwrap();
    let TaskPatch::StatusChanged {
        expected_revision,
        next_revision,
        ..
    } = settled(&mut events)
    else {
        unreachable!()
    };
    *expected_revision = TaskRevision::try_new(2).unwrap();
    *next_revision = TaskRevision::try_new(3).unwrap();
    rejected.push(("created at revision 2", events));
    let settlements: Vec<(&str, Change<TaskPatch>)> = vec![
        ("settled at revision 3", |patch| {
            let TaskPatch::StatusChanged { next_revision, .. } = patch else {
                unreachable!()
            };
            *next_revision = TaskRevision::try_new(3).unwrap();
        }),
        ("another task settled", |patch| {
            let TaskPatch::StatusChanged { task_id, .. } = patch else {
                unreachable!()
            };
            *task_id = super::super::SurfaceTaskId::try_new("task-other").unwrap();
        }),
        ("settled queued", |patch| {
            let TaskPatch::StatusChanged { status, error, .. } = patch else {
                unreachable!()
            };
            *status = super::super::SurfaceTaskStatus::Queued;
            *error = None;
        }),
        ("settled running", |patch| {
            let TaskPatch::StatusChanged { status, error, .. } = patch else {
                unreachable!()
            };
            *status = Running;
            *error = None;
        }),
        ("settled without an end time", |patch| {
            let TaskPatch::StatusChanged { completed_at, .. } = patch else {
                unreachable!()
            };
            *completed_at = None;
        }),
        ("settled with a result", |patch| {
            let TaskPatch::StatusChanged { result, .. } = patch else {
                unreachable!()
            };
            *result = Some(super::super::DisplayText::new("done"));
        }),
        ("failed with an error the end does not write", |patch| {
            let TaskPatch::StatusChanged { error, .. } = patch else {
                unreachable!()
            };
            *error = Some(super::super::DisplayText::new("failed"));
        }),
        ("failed with an exit code written another way", |patch| {
            let TaskPatch::StatusChanged { error, .. } = patch else {
                unreachable!()
            };
            *error = Some(super::super::DisplayText::new("exit code 03"));
        }),
        ("completed with an error", |patch| {
            let TaskPatch::StatusChanged { status, error, .. } = patch else {
                unreachable!()
            };
            *status = Completed;
            *error = Some(super::super::DisplayText::new("exit code 0"));
        }),
        ("stopped with an error", |patch| {
            let TaskPatch::StatusChanged { status, error, .. } = patch else {
                unreachable!()
            };
            *status = Stopped;
            *error = Some(super::super::DisplayText::new("timed out"));
        }),
        ("cancelled with an error", |patch| {
            let TaskPatch::StatusChanged { status, error, .. } = patch else {
                unreachable!()
            };
            *status = Cancelled;
            *error = Some(super::super::DisplayText::new("exit code 1"));
        }),
    ];
    for (case, change) in settlements {
        let mut events = exact();
        change(settled(&mut events));
        rejected.push((case, events));
    }
    let operation_fence = test_operation_fence(150);
    for scope in [
        SurfaceScope::Operation {
            operation_id: operation_fence.operation_id.clone(),
        },
        SurfaceScope::Generation {
            fence: operation_fence.clone(),
        },
    ] {
        for index in 0..2 {
            let mut events = exact();
            events[index].0 = scope.clone();
            rejected.push(("an event outside the thread scope", events));
        }
    }
    let creations: Vec<(&str, Change<SurfaceTask>)> = vec![
        ("created queued", |task| {
            task.status = super::super::SurfaceTaskStatus::Queued
        }),
        ("created backgrounded", |task| task.backgrounded = true),
        ("created without a start", |task| task.started_at = None),
        ("created ended", |task| {
            task.completed_at = Some(UnixMillis::new(20))
        }),
        ("created under an operation", |task| {
            task.parent_operation = Some(test_operation_fence(151).operation_id)
        }),
        ("created under a task", |task| {
            task.parent_task_id =
                Some(super::super::SurfaceTaskId::try_new("task-parent").unwrap())
        }),
        ("created with a background fence", |task| {
            task.background_fence = Some(super::super::SurfaceBackgroundFence {
                operation_fence: test_operation_fence(152),
                background_owner_token: super::super::SurfaceBackgroundOwnerToken::new(
                    [153; 32],
                ),
            })
        }),
        ("created for a workflow run", |task| {
            task.workflow_run_id =
                Some(super::super::SurfaceWorkflowRunId::try_new("run-1").unwrap())
        }),
        ("created for a subagent", |task| {
            task.subagent_id =
                Some(super::super::SurfaceSubagentId::try_new("agent-1").unwrap())
        }),
        ("created awaiting an interaction", |task| {
            task.pending_interaction_id = Some(
                super::super::SurfaceInteractionId::try_from_bytes(uuid_v7_bytes(154)).unwrap(),
            )
        }),
        ("created with usage", |task| task.usage = Some(zero_usage())),
        ("created with a result", |task| {
            task.result = Some(super::super::DisplayText::new("done"))
        }),
        ("created with an error", |task| {
            task.error = Some(super::super::DisplayText::new("exit code 3"))
        }),
        ("created retried", |task| task.retry_count = 1),
        ("created with truncated output", |task| {
            task.output_truncated = true
        }),
    ];
    for (case, change) in creations {
        let mut events = exact();
        change(created(&mut events));
        rejected.push((case, events));
    }
    for (case, events) in rejected {
        assert!(!authorizes(&state, events), "{case}");
    }

    // The exact shape commits, and a task that exists is not created again.
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();
    let batch = test_batch_with_events(coordinator.state(), exact());
    coordinator.commit_actor_batch(&batch).unwrap();
    let task = &coordinator.state().snapshot().tasks[0];
    assert_eq!(task.task_type, super::super::SurfaceTaskType::Shell);
    assert_eq!(task.revision.get(), 2);
    assert_eq!(task.status, Failed);
    assert_eq!(task.completed_at, Some(UnixMillis::new(20)));
    assert_eq!(
        task.error.as_ref().map(super::super::DisplayText::as_str),
        Some("exit code 3")
    );
    assert!(!authorizes(coordinator.state(), exact()));
    let again = test_batch_with_events(coordinator.state(), exact());
    assert_eq!(
        coordinator.commit_actor_batch(&again),
        Err(SurfaceCommitError::StalePublisherPermit)
    );
}

#[test]
fn prepared_shell_task_settlement_recovers_as_an_actor_batch() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let settled = test_batch_with_events(
        &state,
        shell_task_settled_events(
            "task-prepared-shell",
            super::super::SurfaceTaskStatus::Failed,
            Some("timed out"),
        ),
    );
    let mut workflow = settled.clone();
    let mut events = workflow.events.as_slice().to_vec();
    let super::super::SurfaceEvent::Task(super::super::TaskPatch::Upserted { task, .. }) =
        &mut events[0].event
    else {
        unreachable!();
    };
    task.task_type = super::super::SurfaceTaskType::Workflow;
    replace_batch_events(&mut workflow, events);
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owned_lease(TestLedger::default(), state, owner)
            .unwrap();

    assert!(matches!(
        coordinator.issue_exact_recovered_authority(&settled),
        Ok(RecoveredBatchAuthority::Single(
            SurfacePublisherPermit::ActorControl { .. }
        ))
    ));
    assert!(matches!(
        coordinator.issue_exact_recovered_authority(&workflow),
        Err(SurfaceCommitError::StalePublisherPermit)
    ));
}

#[test]
fn a_failed_prepare_rollback_fences_the_writer_until_the_next_open() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let path = tempfile::tempdir().unwrap();
    let transcript = path.path().join("thread.jsonl");
    let meta = crate::history::create_meta(path.path(), "mock", None, "prepare rollback");
    crate::thread_store::write_durable_record(&transcript, &crate::thread_store::SessionRecord::Meta(meta)).unwrap();
    let mut ledger = super::super::JsonlSurfaceCommitLedger::new(&transcript, state.snapshot().cursor.clone());
    let batch = test_batch(&state);
    crate::thread_store::fail_prepare_sync_and_rollback(transcript.clone());
    assert!(matches!(ledger.append_complete_batch(&batch), Err(SurfaceLedgerError::AppendFailed)));
    let failed_prepare = std::fs::read(&transcript).unwrap();
    assert!(matches!(ledger.append_complete_batch(&batch), Err(SurfaceLedgerError::AppendFailed)));
    assert_eq!(std::fs::read(&transcript).unwrap(), failed_prepare);
    drop(ledger);

    let mut ledger = super::super::JsonlSurfaceCommitLedger::new(&transcript, state.snapshot().cursor.clone());
    assert!(ledger.recover_batches().unwrap().prepared == Some(batch.clone()));
    let receipt = ledger.append_complete_batch(&batch).unwrap();
    ledger.checkpoint(&receipt).unwrap();
    assert!(ledger.recover_batches().unwrap().committed == [batch]);
}

/// The stored form of a settled shell task, as Orca writes it to a
/// session and as v0.5.7, whose stored forms and digests are the same,
/// reads it back.
#[test]
fn a_settled_shell_task_keeps_its_stored_form() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let batch = test_batch_with_events(
        &state,
        shell_task_settled_events(
            "task-stored-shell",
            super::super::SurfaceTaskStatus::Failed,
            Some("exit code 3"),
        ),
    );
    let stored = serde_json::to_value(
        super::super::StoredSurfaceCommitBatchV1::from_live(&batch).unwrap(),
    )
    .unwrap();
    let read: super::super::StoredSurfaceCommitBatchV1 =
        serde_json::from_value(stored.clone()).unwrap();
    assert!(read.into_live().unwrap() == batch);
    assert_eq!(
        stored,
        serde_json::json!({
            "batch_digest": [106, 159, 2, 168, 60, 163, 145, 134, 211, 37, 88, 25, 202, 54, 207, 94, 90, 186, 137, 141, 23, 80, 245, 106, 208, 213, 93, 108, 186, 101, 51, 159],
            "commit_class": {
                "Recorded": {
                    "commit_id": "5b5b5b5b-5b5b-7b5b-9b5b-5b5b5b5b5b5b",
                    "durable_revision": 2,
                    "thread_owner_epoch": 1,
                },
            },
            "cursor_after": {
                "incarnation": "05050505-0505-7505-8505-050505050505",
                "next_seq": 2,
                "source_revision": {
                    "Recorded": {
                        "durable_revision": 2,
                    },
                },
                "thread_id": "01010101-0101-0101-0101-010101010101",
            },
            "cursor_before": {
                "incarnation": "05050505-0505-7505-8505-050505050505",
                "next_seq": 0,
                "source_revision": {
                    "Recorded": {
                        "durable_revision": 1,
                    },
                },
                "thread_id": "01010101-0101-0101-0101-010101010101",
            },
            "event_count": 2,
            "events": [
                {
                    "commit_class": {
                        "Recorded": {
                            "commit_id": "5b5b5b5b-5b5b-7b5b-9b5b-5b5b5b5b5b5b",
                            "durable_revision": 2,
                            "thread_owner_epoch": 1,
                        },
                    },
                    "event": {
                        "Task": {
                            "Upserted": {
                                "expected_revision": null,
                                "task": {
                                    "background_fence": null,
                                    "backgrounded": false,
                                    "completed_at": null,
                                    "created_at": 10,
                                    "description": "sleep 1; exit 3",
                                    "error": null,
                                    "output_truncated": false,
                                    "parent_operation": null,
                                    "parent_task_id": null,
                                    "pending_interaction_id": null,
                                    "result": null,
                                    "retry_count": 0,
                                    "revision": 1,
                                    "started_at": 10,
                                    "status": "Running",
                                    "subagent_id": null,
                                    "task_id": "task-stored-shell",
                                    "task_type": "Shell",
                                    "usage": null,
                                    "workflow_run_id": null,
                                },
                            },
                        },
                    },
                    "event_id": "64646464-6464-7464-a464-646464646464",
                    "ordinal": 0,
                    "scope": "Thread",
                },
                {
                    "commit_class": {
                        "Recorded": {
                            "commit_id": "5b5b5b5b-5b5b-7b5b-9b5b-5b5b5b5b5b5b",
                            "durable_revision": 2,
                            "thread_owner_epoch": 1,
                        },
                    },
                    "event": {
                        "Task": {
                            "StatusChanged": {
                                "completed_at": 20,
                                "error": "exit code 3",
                                "expected_revision": 1,
                                "next_revision": 2,
                                "result": null,
                                "status": "Failed",
                                "task_id": "task-stored-shell",
                            },
                        },
                    },
                    "event_id": "65656565-6565-7565-a565-656565656565",
                    "ordinal": 1,
                    "scope": "Thread",
                },
            ],
            "version": 1,
        })
    );
}

#[test]
fn actor_control_permit_cannot_publish_terminal() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let operation_id = test_operation_fence(111).operation_id;
    let finalize_intent_id =
        super::super::SurfaceFinalizeIntentId::try_from_bytes(uuid_v7_bytes(112)).unwrap();
    let batch = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Operation {
                operation_id: operation_id.clone(),
            },
            super::super::SurfaceEvent::Operation(super::super::OperationPatch::Terminal {
                record: super::super::OperationTerminalRecord {
                    operation_id,
                    finalize_intent_id,
                    terminal: super::super::OperationTerminal::NotAdmitted {
                        reason: super::super::NotAdmittedReason::RuntimeRestart,
                    },
                    usage: zero_usage(),
                    source_diagnostic_digest: None,
                    settlement_receipts: Vec::new(),
                    completion_proof: super::super::SurfaceOperationCompletionProof::unverified(
                        "test terminal has no verifier proof",
                    ),
                    committed_at: super::super::UnixMillis::new(0),
                },
            }),
        )],
    );
    let permit = SurfacePublisherPermit::ActorControl {
        permit_id: super::super::SurfacePublisherPermitId::new([3; 32]),
        thread_id: thread_id(),
        owner_epoch: ThreadOwnerEpoch::new(1),
    };

    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn actor_generation_interrupt_authority_is_exact_and_recoverable() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let fence = test_operation_fence(111);
    let interaction_id =
        super::super::SurfaceInteractionId::try_from_bytes(uuid_v7_bytes(112)).unwrap();
    let batch = test_batch_with_events(
        &state,
        vec![
            (
                SurfaceScope::Operation {
                    operation_id: fence.operation_id.clone(),
                },
                super::super::SurfaceEvent::Operation(
                    super::super::OperationPatch::ControlIntentCommitted {
                        operation_id: fence.operation_id.clone(),
                        request_id: super::super::SurfaceRequestId::try_from_bytes(
                            uuid_v7_bytes(113),
                        )
                        .unwrap(),
                        intent: super::super::PendingControlIntent::Interrupt {
                            generation_fence: fence.clone(),
                        },
                    },
                ),
            ),
            (
                SurfaceScope::Generation {
                    fence: fence.clone(),
                },
                super::super::SurfaceEvent::Interaction(
                    super::super::InteractionPatch::Cancelled {
                        interaction_id,
                        expected_revision: super::super::InteractionRevision::try_new(1)
                            .unwrap(),
                        next_revision: super::super::InteractionRevision::try_new(2).unwrap(),
                        reason: super::super::InteractionCancelReason::OperationCancelled {
                            reason: super::super::CancelReason::User,
                        },
                    },
                ),
            ),
        ],
    );
    let actor = SurfacePublisherPermit::ActorControl {
        permit_id: super::super::SurfacePublisherPermitId::new([14; 32]),
        thread_id: thread_id(),
        owner_epoch: ThreadOwnerEpoch::new(1),
    };
    let generation = SurfacePublisherPermit::Generation {
        permit_id: super::super::SurfacePublisherPermitId::new([15; 32]),
        fence: fence.clone(),
    };
    assert!(actor_generation_interrupt_authorized(
        &state,
        &[actor.clone(), generation.clone()],
        &actor,
        &generation,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));

    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let mut coordinator = RuntimeCommitCoordinator::new_with_owner_lease(
        TestLedger::default(),
        state.clone(),
        &owner,
    )
    .unwrap();
    assert!(matches!(
        coordinator.issue_exact_recovered_authority(&batch).unwrap(),
        RecoveredBatchAuthority::ActorGenerationInterrupt { .. }
    ));

    let other_generation = SurfacePublisherPermit::Generation {
        permit_id: super::super::SurfacePublisherPermitId::new([16; 32]),
        fence: test_operation_fence(114),
    };
    assert!(!actor_generation_interrupt_authorized(
        &state,
        &[actor.clone(), other_generation.clone()],
        &actor,
        &other_generation,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn detached_permission_owner_accepts_a_later_activity_revision() {
    let mut snapshot = reducer_snapshot();
    let operation = started_operation();
    let fence = operation.generations[0].fence.clone();
    let turn_id = operation.generations[0].logical_turn_id.clone();
    let task_id = super::super::SurfaceTaskId::try_new("detached-task").unwrap();
    let agent_id = super::super::SurfaceSubagentId::try_new("detached-agent").unwrap();
    snapshot.tasks.push(super::super::SurfaceTask {
        task_id: task_id.clone(),
        revision: super::super::TaskRevision::try_new(1).unwrap(),
        task_type: super::super::SurfaceTaskType::Subagent,
        status: super::super::SurfaceTaskStatus::Running,
        backgrounded: false,
        description: super::super::DisplayText::new("detached task"),
        created_at: super::super::UnixMillis::new(1),
        started_at: Some(super::super::UnixMillis::new(1)),
        completed_at: None,
        parent_operation: Some(fence.operation_id.clone()),
        parent_task_id: None,
        background_fence: None,
        workflow_run_id: None,
        subagent_id: Some(agent_id.clone()),
        pending_interaction_id: None,
        usage: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
    });
    snapshot.subagents.push(super::super::SurfaceSubagent {
        subagent_id: agent_id.clone(),
        task_id: task_id.clone(),
        revision: super::super::SubagentRevision::try_new(2).unwrap(),
        description: super::super::DisplayText::new("detached agent"),
        child_thread_id: None,
        batch_id: super::super::NonEmptyText::try_new("batch-detached").unwrap(),
        batch_size: 1,
        status: super::super::SurfaceSubagentStatus::Running,
        activity: Some(super::super::DisplayText::new("tool")),
        subagent_activity_history: Vec::new(),
        turn: Some(1),
        usage: None,
        output: None,
        error: None,
        continuation: None,
        owner: super::super::SurfaceSubagentOwner::DetachedTask {
            owner: super::super::SurfaceTaskOwnerRef::new(
                task_id.clone(),
                super::super::TaskRevision::try_new(1).unwrap(),
                super::super::SurfaceTaskAttemptId::try_new("attempt-1").unwrap(),
                super::super::Sha256Digest::new([9; 32]),
            ),
        },
        source: super::super::SurfaceSubagentSource::new(
            super::super::SurfaceTaskAttemptId::try_new("attempt-1").unwrap(),
            turn_id,
            2,
            super::super::UnixMillis::new(2),
            super::super::SurfaceCommitId::try_from_bytes(uuid_v7_bytes(175)).unwrap(),
            super::super::Sha256Digest::new([8; 32]),
        ),
    });
    let state = SurfaceReducerState::new(snapshot);
    let subagent = &state.snapshot().subagents[0];
    assert!(child_permission_subagent_revision_matches(
        subagent,
        super::super::SubagentRevision::try_new(1).unwrap(),
    ));

    let mut generation = subagent.clone();
    generation.owner = super::super::SurfaceSubagentOwner::Generation { fence };
    assert!(!child_permission_subagent_revision_matches(
        &generation,
        super::super::SubagentRevision::try_new(1).unwrap(),
    ));
}

#[test]
fn actor_permit_settles_a_detached_subagent_only_with_the_matching_task_outcome() {
    let mut snapshot = reducer_snapshot();
    let operation = started_operation();
    let fence = operation.generations[0].fence.clone();
    let turn_id = operation.generations[0].logical_turn_id.clone();
    snapshot.operation_history.push(operation);
    let task_id = super::super::SurfaceTaskId::try_new("settled-task").unwrap();
    let agent_id = super::super::SurfaceSubagentId::try_new("settled-agent").unwrap();
    let owner = super::super::SurfaceSubagentOwner::DetachedTask {
        owner: super::super::SurfaceTaskOwnerRef::new(
            task_id.clone(),
            super::super::TaskRevision::try_new(1).unwrap(),
            super::super::SurfaceTaskAttemptId::try_new("attempt-settled").unwrap(),
            super::super::Sha256Digest::new([9; 32]),
        ),
    };
    snapshot.tasks.push(super::super::SurfaceTask {
        task_id: task_id.clone(),
        revision: super::super::TaskRevision::try_new(3).unwrap(),
        task_type: super::super::SurfaceTaskType::Subagent,
        status: super::super::SurfaceTaskStatus::Running,
        backgrounded: false,
        description: super::super::DisplayText::new("detached task"),
        created_at: super::super::UnixMillis::new(1),
        started_at: Some(super::super::UnixMillis::new(1)),
        completed_at: None,
        parent_operation: Some(fence.operation_id.clone()),
        parent_task_id: None,
        background_fence: None,
        workflow_run_id: None,
        subagent_id: Some(agent_id.clone()),
        pending_interaction_id: None,
        usage: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
    });
    snapshot.subagents.push(super::super::SurfaceSubagent {
        subagent_id: agent_id.clone(),
        task_id: task_id.clone(),
        revision: super::super::SubagentRevision::try_new(3).unwrap(),
        description: super::super::DisplayText::new("detached agent"),
        child_thread_id: None,
        batch_id: super::super::NonEmptyText::try_new("batch-settled").unwrap(),
        batch_size: 1,
        status: super::super::SurfaceSubagentStatus::Running,
        activity: Some(super::super::DisplayText::new("phase: Thinking")),
        subagent_activity_history: Vec::new(),
        turn: Some(1),
        usage: None,
        output: None,
        error: None,
        continuation: None,
        owner: owner.clone(),
        source: super::super::SurfaceSubagentSource::new(
            super::super::SurfaceTaskAttemptId::try_new("attempt-settled").unwrap(),
            turn_id,
            3,
            super::super::UnixMillis::new(3),
            super::super::SurfaceCommitId::try_from_bytes(uuid_v7_bytes(176)).unwrap(),
            super::super::Sha256Digest::new([8; 32]),
        ),
    });
    let state = SurfaceReducerState::new(snapshot);
    let settle = |task_status, subagent_status| {
        test_batch_with_events(
            &state,
            vec![
                (
                    SurfaceScope::Thread,
                    super::super::SurfaceEvent::Task(super::super::TaskPatch::StatusChanged {
                        task_id: task_id.clone(),
                        expected_revision: super::super::TaskRevision::try_new(3).unwrap(),
                        next_revision: super::super::TaskRevision::try_new(4).unwrap(),
                        status: task_status,
                        completed_at: Some(super::super::UnixMillis::new(9)),
                        result: Some(super::super::DisplayText::new("report")),
                        error: None,
                    }),
                ),
                (
                    SurfaceScope::Thread,
                    super::super::SurfaceEvent::Subagent(
                        super::super::SubagentPatch::Settled {
                            subagent_id: agent_id.clone(),
                            expected_revision: super::super::SubagentRevision::try_new(3)
                                .unwrap(),
                            next_revision: super::super::SubagentRevision::try_new(4).unwrap(),
                            owner: owner.clone(),
                            status: subagent_status,
                            output: Some(super::super::DisplayText::new("report")),
                            error: None,
                            usage: None,
                            subagent_activity_history: Vec::new(),
                            continuation: None,
                        },
                    ),
                ),
            ],
        )
    };

    for (task_status, subagent_status) in [
        (
            super::super::SurfaceTaskStatus::Completed,
            super::super::SurfaceSubagentTerminalStatus::Completed,
        ),
        (
            super::super::SurfaceTaskStatus::Failed,
            super::super::SurfaceSubagentTerminalStatus::Failed,
        ),
        (
            super::super::SurfaceTaskStatus::Stopped,
            super::super::SurfaceSubagentTerminalStatus::Cancelled,
        ),
    ] {
        assert!(
            actor_control_subagent_activity_authorized(
                &state,
                &settle(task_status, subagent_status.clone())
            ),
            "{task_status:?} settles a {subagent_status:?} child"
        );
    }
    assert!(
        !actor_control_subagent_activity_authorized(
            &state,
            &settle(
                super::super::SurfaceTaskStatus::Failed,
                super::super::SurfaceSubagentTerminalStatus::Completed,
            ),
        ),
        "the task and its subagent must end the same way"
    );
    assert!(
        !actor_control_subagent_activity_authorized(
            &state,
            &settle(
                super::super::SurfaceTaskStatus::Running,
                super::super::SurfaceSubagentTerminalStatus::Completed,
            ),
        ),
        "a settled subagent needs a finished task"
    );
}

/// A child kept in the process that a person stopped ends cancelled from
/// inside its own turn; its task may then show the stop. Any other end
/// still has to match its task's, and a detached child's cancelled end
/// never shows as a stop: its stop is written by the actor instead.
#[test]
fn actor_permit_lets_a_cancelled_kept_subagent_end_its_task_as_stopped() {
    let operation = started_operation();
    let fence = operation.generations[0].fence.clone();
    let turn_id = operation.generations[0].logical_turn_id.clone();
    let task_id = super::super::SurfaceTaskId::try_new("kept-task").unwrap();
    let agent_id = super::super::SurfaceSubagentId::try_new("kept-agent").unwrap();
    let attempt_id = super::super::SurfaceTaskAttemptId::try_new("attempt-kept").unwrap();
    let kept = super::super::SurfaceSubagentOwner::Generation {
        fence: fence.clone(),
    };
    let detached = super::super::SurfaceSubagentOwner::DetachedTask {
        owner: super::super::SurfaceTaskOwnerRef::new(
            task_id.clone(),
            super::super::TaskRevision::try_new(3).unwrap(),
            attempt_id.clone(),
            super::super::Sha256Digest::new([9; 32]),
        ),
    };
    let state_owned_by = |owner: &super::super::SurfaceSubagentOwner| {
        let mut snapshot = reducer_snapshot();
        snapshot.operation_history.push(operation.clone());
        snapshot.tasks.push(super::super::SurfaceTask {
            task_id: task_id.clone(),
            revision: super::super::TaskRevision::try_new(3).unwrap(),
            task_type: super::super::SurfaceTaskType::Subagent,
            status: super::super::SurfaceTaskStatus::Running,
            backgrounded: false,
            description: super::super::DisplayText::new("kept task"),
            created_at: super::super::UnixMillis::new(1),
            started_at: Some(super::super::UnixMillis::new(1)),
            completed_at: None,
            parent_operation: Some(fence.operation_id.clone()),
            parent_task_id: None,
            background_fence: None,
            workflow_run_id: None,
            subagent_id: Some(agent_id.clone()),
            pending_interaction_id: None,
            usage: None,
            result: None,
            error: None,
            retry_count: 0,
            output_truncated: false,
        });
        snapshot.subagents.push(super::super::SurfaceSubagent {
            subagent_id: agent_id.clone(),
            task_id: task_id.clone(),
            revision: super::super::SubagentRevision::try_new(3).unwrap(),
            description: super::super::DisplayText::new("kept agent"),
            child_thread_id: None,
            batch_id: super::super::NonEmptyText::try_new("batch-kept").unwrap(),
            batch_size: 1,
            status: super::super::SurfaceSubagentStatus::Running,
            activity: Some(super::super::DisplayText::new("phase: Thinking")),
            subagent_activity_history: Vec::new(),
            turn: Some(1),
            usage: None,
            output: None,
            error: None,
            continuation: None,
            owner: owner.clone(),
            source: super::super::SurfaceSubagentSource::new(
                attempt_id.clone(),
                turn_id.clone(),
                3,
                super::super::UnixMillis::new(3),
                super::super::SurfaceCommitId::try_from_bytes(uuid_v7_bytes(177)).unwrap(),
                super::super::Sha256Digest::new([8; 32]),
            ),
        });
        SurfaceReducerState::new(snapshot)
    };
    let end = |state: &SurfaceReducerState,
               owner: &super::super::SurfaceSubagentOwner,
               task_status,
               subagent_status| {
        let scope = match owner {
            super::super::SurfaceSubagentOwner::Generation { fence } => {
                SurfaceScope::Generation {
                    fence: fence.clone(),
                }
            }
            super::super::SurfaceSubagentOwner::DetachedTask { .. } => SurfaceScope::Thread,
        };
        test_batch_with_events(
            state,
            vec![
                (
                    SurfaceScope::Thread,
                    super::super::SurfaceEvent::Task(super::super::TaskPatch::StatusChanged {
                        task_id: task_id.clone(),
                        expected_revision: super::super::TaskRevision::try_new(3).unwrap(),
                        next_revision: super::super::TaskRevision::try_new(4).unwrap(),
                        status: task_status,
                        completed_at: Some(super::super::UnixMillis::new(9)),
                        result: None,
                        error: None,
                    }),
                ),
                (
                    scope,
                    super::super::SurfaceEvent::Subagent(
                        super::super::SubagentPatch::Completed {
                            subagent_id: agent_id.clone(),
                            expected_revision: super::super::SubagentRevision::try_new(3)
                                .unwrap(),
                            next_revision: super::super::SubagentRevision::try_new(4).unwrap(),
                            owner: owner.clone(),
                            source: super::super::SurfaceSubagentSource::new(
                                attempt_id.clone(),
                                turn_id.clone(),
                                4,
                                super::super::UnixMillis::new(9),
                                super::super::SurfaceCommitId::try_from_bytes(uuid_v7_bytes(
                                    178,
                                ))
                                .unwrap(),
                                super::super::Sha256Digest::new([7; 32]),
                            ),
                            status: subagent_status,
                            output: None,
                            error: None,
                            usage: None,
                            subagent_activity_history: Vec::new(),
                            continuation: None,
                        },
                    ),
                ),
            ],
        )
    };

    let state = state_owned_by(&kept);
    for task_status in [
        super::super::SurfaceTaskStatus::Cancelled,
        super::super::SurfaceTaskStatus::Stopped,
    ] {
        assert!(
            actor_control_subagent_activity_authorized(
                &state,
                &end(
                    &state,
                    &kept,
                    task_status,
                    super::super::SurfaceSubagentTerminalStatus::Cancelled
                )
            ),
            "a cancelled child ends a {task_status:?} task"
        );
    }
    for subagent_status in [
        super::super::SurfaceSubagentTerminalStatus::Completed,
        super::super::SurfaceSubagentTerminalStatus::Failed,
    ] {
        assert!(
            !actor_control_subagent_activity_authorized(
                &state,
                &end(
                    &state,
                    &kept,
                    super::super::SurfaceTaskStatus::Stopped,
                    subagent_status.clone()
                )
            ),
            "a {subagent_status:?} child does not end a stopped task"
        );
    }

    let state = state_owned_by(&detached);
    assert!(
        actor_control_subagent_activity_authorized(
            &state,
            &end(
                &state,
                &detached,
                super::super::SurfaceTaskStatus::Cancelled,
                super::super::SurfaceSubagentTerminalStatus::Cancelled
            )
        ),
        "a detached child's cancelled end ends a cancelled task"
    );
    assert!(
        !actor_control_subagent_activity_authorized(
            &state,
            &end(
                &state,
                &detached,
                super::super::SurfaceTaskStatus::Stopped,
                super::super::SurfaceSubagentTerminalStatus::Cancelled
            )
        ),
        "a detached child's cancelled end does not end a stopped task"
    );
}

/// One parent's turn with its generation at `phase`, and one running
/// agent row of `owner` under it, for the late-end permit tests.
fn kept_agent_under_generation(
    phase: super::super::GenerationPhase,
    owner: &super::super::SurfaceSubagentOwner,
) -> SurfaceReducerState {
    let mut operation = started_operation();
    operation.generations[0].phase = phase;
    let fence = operation.generations[0].fence.clone();
    let turn_id = operation.generations[0].logical_turn_id.clone();
    let mut snapshot = reducer_snapshot();
    snapshot.operation_history.push(operation);
    let task_id = super::super::SurfaceTaskId::try_new("late-task").unwrap();
    let agent_id = super::super::SurfaceSubagentId::try_new("late-agent").unwrap();
    snapshot.tasks.push(super::super::SurfaceTask {
        task_id: task_id.clone(),
        revision: super::super::TaskRevision::try_new(3).unwrap(),
        task_type: super::super::SurfaceTaskType::Subagent,
        status: super::super::SurfaceTaskStatus::Running,
        backgrounded: false,
        description: super::super::DisplayText::new("late task"),
        created_at: super::super::UnixMillis::new(1),
        started_at: Some(super::super::UnixMillis::new(1)),
        completed_at: None,
        parent_operation: Some(fence.operation_id.clone()),
        parent_task_id: None,
        background_fence: None,
        workflow_run_id: None,
        subagent_id: Some(agent_id.clone()),
        pending_interaction_id: None,
        usage: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
    });
    snapshot.subagents.push(super::super::SurfaceSubagent {
        subagent_id: agent_id,
        task_id,
        revision: super::super::SubagentRevision::try_new(3).unwrap(),
        description: super::super::DisplayText::new("late agent"),
        child_thread_id: None,
        batch_id: super::super::NonEmptyText::try_new("batch-late").unwrap(),
        batch_size: 1,
        status: super::super::SurfaceSubagentStatus::Running,
        activity: Some(super::super::DisplayText::new("thinking")),
        subagent_activity_history: Vec::new(),
        turn: Some(1),
        usage: None,
        output: None,
        error: None,
        continuation: None,
        owner: owner.clone(),
        source: super::super::SurfaceSubagentSource::new(
            super::super::SurfaceTaskAttemptId::try_new("attempt-late").unwrap(),
            turn_id,
            3,
            super::super::UnixMillis::new(3),
            super::super::SurfaceCommitId::try_from_bytes(uuid_v7_bytes(181)).unwrap(),
            super::super::Sha256Digest::new([8; 32]),
        ),
    });
    SurfaceReducerState::new(snapshot)
}

/// The batch a report of the late agent commits: its task patch, and its
/// subagent patch at `scope` claiming `owner`. An end sets the task to
/// `task_status` and the agent to `subagent_status`; a progress report
/// keeps both running.
fn late_agent_report(
    state: &SurfaceReducerState,
    scope: SurfaceScope,
    owner: &super::super::SurfaceSubagentOwner,
    end: Option<(
        super::super::SurfaceTaskStatus,
        super::super::SurfaceSubagentTerminalStatus,
    )>,
) -> SurfaceCommitBatch {
    let task_id = super::super::SurfaceTaskId::try_new("late-task").unwrap();
    let agent_id = super::super::SurfaceSubagentId::try_new("late-agent").unwrap();
    let turn_id = state.snapshot().subagents[0].source.turn_id.clone();
    let source = super::super::SurfaceSubagentSource::new(
        super::super::SurfaceTaskAttemptId::try_new("attempt-late").unwrap(),
        turn_id,
        4,
        super::super::UnixMillis::new(9),
        super::super::SurfaceCommitId::try_from_bytes(uuid_v7_bytes(182)).unwrap(),
        super::super::Sha256Digest::new([7; 32]),
    );
    let expected_revision = super::super::SubagentRevision::try_new(3).unwrap();
    let next_revision = super::super::SubagentRevision::try_new(4).unwrap();
    let (task_status, completed_at, subagent_event) = match end {
        Some((task_status, subagent_status)) => (
            task_status,
            Some(super::super::UnixMillis::new(9)),
            super::super::SubagentPatch::Completed {
                subagent_id: agent_id,
                expected_revision,
                next_revision,
                owner: owner.clone(),
                source,
                status: subagent_status,
                output: None,
                error: None,
                usage: None,
                subagent_activity_history: Vec::new(),
                continuation: None,
            },
        ),
        None => (
            super::super::SurfaceTaskStatus::Running,
            None,
            super::super::SubagentPatch::Progress {
                subagent_id: agent_id,
                expected_revision,
                next_revision,
                owner: owner.clone(),
                source,
                activity: super::super::DisplayText::new("thinking"),
                turn: Some(1),
                usage: None,
                subagent_activity_history: Vec::new(),
                continuation: None,
            },
        ),
    };
    test_batch_with_events(
        state,
        vec![
            (
                SurfaceScope::Thread,
                super::super::SurfaceEvent::Task(super::super::TaskPatch::StatusChanged {
                    task_id,
                    expected_revision: super::super::TaskRevision::try_new(3).unwrap(),
                    next_revision: super::super::TaskRevision::try_new(4).unwrap(),
                    status: task_status,
                    completed_at,
                    result: None,
                    error: None,
                }),
            ),
            (scope, super::super::SurfaceEvent::Subagent(subagent_event)),
        ],
    )
}

#[test]
fn actor_permit_settles_only_a_running_agent_of_its_stopped_generation_once() {
    use super::super::{
        GenerationPhase, SubagentPatch, SurfaceEvent, SurfaceSubagentOwner,
        SurfaceSubagentStatus, SurfaceSubagentTerminalStatus, SurfaceTaskStatus, TaskPatch,
    };
    let fence = started_operation().generations[0].fence.clone();
    let owner = SurfaceSubagentOwner::Generation {
        fence: fence.clone(),
    };
    let state = kept_agent_under_generation(GenerationPhase::Stopped, &owner);
    let settle = |state: &SurfaceReducerState, owner: &SurfaceSubagentOwner, upsert: bool| {
        let task = state.snapshot().tasks[0].clone();
        let row = &state.snapshot().subagents[0];
        let next_revision =
            super::super::TaskRevision::try_new(task.revision.get() + 1).unwrap();
        let completed_at = Some(super::super::UnixMillis::new(9));
        let task_patch = if upsert {
            TaskPatch::Upserted {
                expected_revision: Some(task.revision),
                task: super::super::SurfaceTask {
                    revision: next_revision,
                    status: SurfaceTaskStatus::Failed,
                    completed_at,
                    ..task
                },
            }
        } else {
            TaskPatch::StatusChanged {
                task_id: task.task_id,
                expected_revision: task.revision,
                next_revision,
                status: SurfaceTaskStatus::Failed,
                completed_at,
                result: None,
                error: None,
            }
        };
        test_batch_with_events(
            state,
            vec![
                (SurfaceScope::Thread, SurfaceEvent::Task(task_patch)),
                (
                    SurfaceScope::Generation {
                        fence: fence.clone(),
                    },
                    SurfaceEvent::Subagent(SubagentPatch::Settled {
                        subagent_id: row.subagent_id.clone(),
                        expected_revision: row.revision,
                        next_revision: super::super::SubagentRevision::try_new(
                            row.revision.get() + 1,
                        )
                        .unwrap(),
                        owner: owner.clone(),
                        status: SurfaceSubagentTerminalStatus::Failed,
                        output: None,
                        error: None,
                        usage: None,
                        subagent_activity_history: Vec::new(),
                        continuation: None,
                    }),
                ),
            ],
        )
    };
    let first = settle(&state, &owner, false);
    assert!(actor_control_subagent_activity_authorized(&state, &first));
    for phase in [GenerationPhase::Started, GenerationPhase::Transferred] {
        let live = kept_agent_under_generation(phase, &owner);
        assert!(!actor_control_subagent_activity_authorized(
            &live,
            &settle(&live, &owner, false)
        ));
    }
    let mut ended = state.snapshot().clone();
    ended.subagents[0].status = SurfaceSubagentStatus::Cancelled;
    assert!(!actor_control_subagent_activity_authorized(
        &SurfaceReducerState::new(ended),
        &first
    ));
    assert!(!actor_control_subagent_activity_authorized(
        &state,
        &settle(&state, &owner, true)
    ));
    let other = SurfaceSubagentOwner::Generation {
        fence: super::super::SurfaceOperationFence {
            generation_id: super::super::SurfaceGenerationId::new(77),
            ..fence.clone()
        },
    };
    assert!(!actor_control_subagent_activity_authorized(
        &state,
        &settle(&state, &other, false)
    ));
    let SurfaceReduceResult::Applied { state: after } =
        reduce_batch(SurfaceReduceMode::Live, &state, &first)
    else {
        panic!("first settlement must commit")
    };
    assert!(!actor_control_subagent_activity_authorized(
        &after,
        &settle(&after, &owner, false)
    ));
}

/// An interrupted turn does not wait for the agents it keeps in the
/// process, so an agent's end may come after its generation stopped. The
/// permit takes that end at the generation's own scope, and only there:
/// not at another generation's, not for a detached agent, not twice.
#[test]
fn actor_permit_takes_the_end_of_a_stopped_generations_kept_agent() {
    let fence = started_operation().generations[0].fence.clone();
    let other_fence = super::super::SurfaceOperationFence {
        generation_id: super::super::SurfaceGenerationId::new(1),
        ..fence.clone()
    };
    let kept = super::super::SurfaceSubagentOwner::Generation {
        fence: fence.clone(),
    };
    let at_own_scope = || SurfaceScope::Generation {
        fence: fence.clone(),
    };
    let agent_id = super::super::SurfaceSubagentId::try_new("late-agent").unwrap();
    let state = kept_agent_under_generation(super::super::GenerationPhase::Stopped, &kept);

    // Its end, as an interrupt or a person's stop ends it, or as it ends
    // on its own.
    for (task_status, subagent_status) in [
        (
            super::super::SurfaceTaskStatus::Cancelled,
            super::super::SurfaceSubagentTerminalStatus::Cancelled,
        ),
        (
            super::super::SurfaceTaskStatus::Stopped,
            super::super::SurfaceSubagentTerminalStatus::Cancelled,
        ),
        (
            super::super::SurfaceTaskStatus::Completed,
            super::super::SurfaceSubagentTerminalStatus::Completed,
        ),
    ] {
        let batch = late_agent_report(
            &state,
            at_own_scope(),
            &kept,
            Some((task_status, subagent_status.clone())),
        );
        assert!(
            actor_control_subagent_activity_authorized(&state, &batch),
            "a {subagent_status:?} end ending a {task_status:?} task"
        );
        assert!(stopped_generation_admits_subagent_end(
            state.snapshot(),
            &batch.events.as_slice()[1].event,
            &agent_id,
            &fence,
            &fence,
        ));
    }
    let cancelled = Some((
        super::super::SurfaceTaskStatus::Cancelled,
        super::super::SurfaceSubagentTerminalStatus::Cancelled,
    ));

    // At another generation's scope, or claiming another owner.
    let elsewhere = late_agent_report(
        &state,
        SurfaceScope::Generation {
            fence: other_fence.clone(),
        },
        &kept,
        cancelled.clone(),
    );
    assert!(!actor_control_subagent_activity_authorized(
        &state, &elsewhere
    ));
    assert!(!stopped_generation_admits_subagent_end(
        state.snapshot(),
        &elsewhere.events.as_slice()[1].event,
        &agent_id,
        &fence,
        &other_fence,
    ));
    let other_owner = super::super::SurfaceSubagentOwner::Generation {
        fence: other_fence.clone(),
    };
    assert!(!actor_control_subagent_activity_authorized(
        &state,
        &late_agent_report(&state, at_own_scope(), &other_owner, cancelled.clone()),
    ));
    // A stopped generation of another thread, owning the row.
    let foreign = super::super::SurfaceOperationFence {
        thread_id: super::super::SurfaceThreadId::try_from_bytes([2; 16]).unwrap(),
        ..fence.clone()
    };
    let mut foreign_snapshot = state.snapshot().clone();
    foreign_snapshot.operation_history[0].generations[0].fence = foreign.clone();
    foreign_snapshot.subagents[0].owner = super::super::SurfaceSubagentOwner::Generation {
        fence: foreign.clone(),
    };
    assert!(!stopped_generation_admits_subagent_end(
        &foreign_snapshot,
        &elsewhere.events.as_slice()[1].event,
        &agent_id,
        &foreign,
        &foreign,
    ));

    // A detached agent's row is not a generation's to end.
    let detached = super::super::SurfaceSubagentOwner::DetachedTask {
        owner: super::super::SurfaceTaskOwnerRef::new(
            super::super::SurfaceTaskId::try_new("late-task").unwrap(),
            super::super::TaskRevision::try_new(3).unwrap(),
            super::super::SurfaceTaskAttemptId::try_new("attempt-late").unwrap(),
            super::super::Sha256Digest::new([9; 32]),
        ),
    };
    let detached_state =
        kept_agent_under_generation(super::super::GenerationPhase::Stopped, &detached);
    let claimed = late_agent_report(&detached_state, at_own_scope(), &kept, cancelled.clone());
    assert!(!actor_control_subagent_activity_authorized(
        &detached_state,
        &claimed
    ));
    assert!(!stopped_generation_admits_subagent_end(
        detached_state.snapshot(),
        &claimed.events.as_slice()[1].event,
        &agent_id,
        &fence,
        &fence,
    ));

    // A row that has already ended is not ended again.
    let mut ended = state.snapshot().clone();
    ended.subagents[0].status = super::super::SurfaceSubagentStatus::Cancelled;
    let ended = SurfaceReducerState::new(ended);
    assert!(!stopped_generation_admits_subagent_end(
        ended.snapshot(),
        &late_agent_report(&ended, at_own_scope(), &kept, cancelled.clone())
            .events
            .as_slice()[1]
            .event,
        &agent_id,
        &fence,
        &fence,
    ));

    // A live generation's end goes through the live arm, not this one.
    let live = kept_agent_under_generation(super::super::GenerationPhase::Started, &kept);
    let live_end = late_agent_report(&live, at_own_scope(), &kept, cancelled.clone());
    assert!(actor_control_subagent_activity_authorized(&live, &live_end));
    assert!(!stopped_generation_admits_subagent_end(
        live.snapshot(),
        &live_end.events.as_slice()[1].event,
        &agent_id,
        &fence,
        &fence,
    ));
    // Nor does a generation that is only reserved take it.
    let reserved = kept_agent_under_generation(super::super::GenerationPhase::Reserved, &kept);
    assert!(!actor_control_subagent_activity_authorized(
        &reserved,
        &late_agent_report(&reserved, at_own_scope(), &kept, cancelled),
    ));
}

/// Only the end of a stopped generation's agent is taken late; a
/// progress report of it is still refused, as it is taken while the
/// generation runs.
#[test]
fn a_late_progress_of_an_ended_generation_is_still_refused() {
    let fence = started_operation().generations[0].fence.clone();
    let kept = super::super::SurfaceSubagentOwner::Generation {
        fence: fence.clone(),
    };
    let agent_id = super::super::SurfaceSubagentId::try_new("late-agent").unwrap();
    let at_own_scope = SurfaceScope::Generation {
        fence: fence.clone(),
    };

    let stopped = kept_agent_under_generation(super::super::GenerationPhase::Stopped, &kept);
    let progress = late_agent_report(&stopped, at_own_scope.clone(), &kept, None);
    assert!(!actor_control_subagent_activity_authorized(
        &stopped, &progress
    ));
    assert!(!stopped_generation_admits_subagent_end(
        stopped.snapshot(),
        &progress.events.as_slice()[1].event,
        &agent_id,
        &fence,
        &fence,
    ));

    let running = kept_agent_under_generation(super::super::GenerationPhase::Started, &kept);
    assert!(actor_control_subagent_activity_authorized(
        &running,
        &late_agent_report(&running, at_own_scope, &kept, None),
    ));
}

#[test]
fn child_permission_authority_binds_activity_and_request_decision_epochs() {
    let mut snapshot = reducer_snapshot();
    let operation = started_operation();
    let fence = operation.generations[0].fence.clone();
    let turn_id = operation.generations[0].logical_turn_id.clone();
    snapshot.foreground_operation = Some(operation);

    let tool_call_id = super::super::SurfaceToolCallId::try_new("child-tool-1").unwrap();
    let task_id = super::super::SurfaceTaskId::try_new("child-task-1").unwrap();
    let agent_id = super::super::SurfaceSubagentId::try_new("child-agent-1").unwrap();
    snapshot.tools.push(super::super::SurfaceToolView {
        request: super::super::SurfaceToolRequest {
            tool_call_id: tool_call_id.clone(),
            source_response_id: None,
            turn_id: turn_id.clone(),
            name: super::super::NonEmptyText::try_new("bash").unwrap(),
            action: super::super::SurfaceToolAction::Shell,
            target: None,
            raw_arguments: super::super::DisplayText::new("{}"),
            arguments_digest: digest(120),
        },
        state: super::super::SurfaceToolViewState::Requested,
        invocation_started: None,
        arguments_bytes: super::super::ByteCount::new(2),
        output_bytes: super::super::ByteCount::new(0),
        streamed_output: super::super::DisplayText::new(""),
        streamed_output_truncated: false,
        result: None,
        capability_calls: Vec::new(),
        terminal_leases: Vec::new(),
    });
    snapshot.tasks.push(super::super::SurfaceTask {
        task_id: task_id.clone(),
        revision: super::super::TaskRevision::try_new(1).unwrap(),
        task_type: super::super::SurfaceTaskType::Subagent,
        status: super::super::SurfaceTaskStatus::Running,
        backgrounded: false,
        description: super::super::DisplayText::new("child task"),
        created_at: super::super::UnixMillis::new(1),
        started_at: Some(super::super::UnixMillis::new(1)),
        completed_at: None,
        parent_operation: Some(fence.operation_id.clone()),
        parent_task_id: None,
        background_fence: None,
        workflow_run_id: None,
        subagent_id: Some(agent_id.clone()),
        pending_interaction_id: None,
        usage: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
    });
    snapshot.subagents.push(super::super::SurfaceSubagent {
        subagent_id: agent_id.clone(),
        task_id: task_id.clone(),
        revision: super::super::SubagentRevision::try_new(1).unwrap(),
        description: super::super::DisplayText::new("child agent"),
        child_thread_id: None,
        batch_id: super::super::NonEmptyText::try_new("batch-child").unwrap(),
        batch_size: 1,
        status: super::super::SurfaceSubagentStatus::Running,
        activity: Some(super::super::DisplayText::new("bash")),
        subagent_activity_history: Vec::new(),
        turn: Some(1),
        usage: None,
        output: None,
        error: None,
        continuation: None,
        owner: super::super::SurfaceSubagentOwner::Generation {
            fence: fence.clone(),
        },
        source: super::super::SurfaceSubagentSource::new(
            super::super::SurfaceTaskAttemptId::try_new("attempt-1").unwrap(),
            turn_id.clone(),
            1,
            super::super::UnixMillis::new(1),
            super::super::SurfaceCommitId::try_from_bytes(uuid_v7_bytes(122)).unwrap(),
            super::super::Sha256Digest::new([1; 32]),
        ),
    });
    let state = SurfaceReducerState::new(snapshot);
    let interaction_id =
        super::super::SurfaceInteractionId::try_from_bytes(uuid_v7_bytes(121)).unwrap();
    let context = super::super::SurfacePermissionContext {
        owner: super::super::SurfacePermissionOwnerRef::Child {
            task_id: task_id.clone(),
            task_revision: super::super::TaskRevision::try_new(1).unwrap(),
            agent_id: agent_id.clone(),
            agent_revision: super::super::SubagentRevision::try_new(1).unwrap(),
            activity_id: super::super::SurfaceActivityId::try_new(tool_call_id.as_str())
                .unwrap(),
            turn_id,
            tool_call_id: tool_call_id.clone(),
        },
        origin: super::super::SurfacePermissionOrigin::ChildAgent,
    };
    let interaction = super::super::SurfaceInteractionView {
        interaction_id: interaction_id.clone(),
        revision: super::super::InteractionRevision::try_new(1).unwrap(),
        fence: fence.clone(),
        kind: super::super::SurfaceInteractionKind::PermissionRequest,
        request: super::super::SurfaceInteractionRequest::PermissionRequest {
            tool_call_id: tool_call_id.clone(),
            context,
            reason: None,
            permissions: super::super::SurfacePermissionProfile::empty(),
            authority: super::super::AuthorityFingerprint::new(
                fence.operation_id.clone(),
                digest(122),
                digest(123),
                state.snapshot().settings.effective.cwd.clone(),
                digest(124),
                state.snapshot().settings.effective.policy_epoch,
                digest(125),
                digest(126),
                digest(127),
            ),
        },
        route: super::super::SurfaceInteractionRoute::Unassigned {
            epoch: super::super::ResponseRouteEpoch::try_new(1).unwrap(),
        },
        lifecycle: super::super::SurfaceInteractionLifecycle::Requested,
        recovery_disposition: super::super::InteractionUnavailableDisposition::FailOperation,
    };
    let request_batch = test_batch_with_events(
        &state,
        vec![
            (
                SurfaceScope::Generation {
                    fence: fence.clone(),
                },
                super::super::SurfaceEvent::Interaction(
                    super::super::InteractionPatch::Requested {
                        interaction: interaction.clone(),
                    },
                ),
            ),
            (
                SurfaceScope::Thread,
                super::super::SurfaceEvent::Task(super::super::TaskPatch::InteractionChanged {
                    task_id: task_id.clone(),
                    expected_revision: super::super::TaskRevision::try_new(1).unwrap(),
                    next_revision: super::super::TaskRevision::try_new(2).unwrap(),
                    status: super::super::SurfaceTaskStatus::ApprovalRequired,
                    pending_interaction_id: Some(interaction_id.clone()),
                }),
            ),
        ],
    );
    let actor = SurfacePublisherPermit::ActorControl {
        permit_id: super::super::SurfacePublisherPermitId::new([21; 32]),
        thread_id: thread_id(),
        owner_epoch: ThreadOwnerEpoch::new(1),
    };
    let generation = SurfacePublisherPermit::Generation {
        permit_id: super::super::SurfacePublisherPermitId::new([22; 32]),
        fence: fence.clone(),
    };
    let permits = [actor.clone(), generation.clone()];
    assert!(actor_generation_permission_request_authorized(
        &state,
        &permits,
        &actor,
        &generation,
        &request_batch,
        ThreadOwnerEpoch::new(1),
    ));
    // A bare actor permit must not be able to publish a child prompt. The
    // paired generation permit and task transition are the authority
    // boundary for this lifecycle event.
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&actor),
        &actor,
        &request_batch,
        ThreadOwnerEpoch::new(1),
    ));

    let mut stale_activity = request_batch.clone();
    let mut stale_events = stale_activity.events.as_slice().to_vec();
    let super::super::SurfaceEvent::Interaction(super::super::InteractionPatch::Requested {
        interaction: stale_interaction,
    }) = &mut stale_events[0].event
    else {
        unreachable!();
    };
    let super::super::SurfaceInteractionRequest::PermissionRequest { context, .. } =
        &mut stale_interaction.request
    else {
        unreachable!();
    };
    let super::super::SurfacePermissionOwnerRef::Child { activity_id, .. } = &mut context.owner
    else {
        unreachable!();
    };
    *activity_id = super::super::SurfaceActivityId::try_new("stale-activity").unwrap();
    stale_activity.events = super::super::NonEmptyVec::try_new(stale_events).unwrap();
    stale_activity.batch_digest = super::super::canonical_batch_digest(&stale_activity);
    assert!(!actor_generation_permission_request_authorized(
        &state,
        &permits,
        &actor,
        &generation,
        &stale_activity,
        ThreadOwnerEpoch::new(1),
    ));

    let mut after_snapshot = state.snapshot().clone();
    after_snapshot.interactions.push(
        request_batch
            .events
            .as_slice()
            .first()
            .and_then(|event| match &event.event {
                super::super::SurfaceEvent::Interaction(
                    super::super::InteractionPatch::Requested { interaction },
                ) => Some(interaction.clone()),
                _ => None,
            })
            .expect("request batch contains interaction"),
    );
    after_snapshot.tasks[0].revision = super::super::TaskRevision::try_new(2).unwrap();
    after_snapshot.tasks[0].pending_interaction_id = Some(interaction_id.clone());
    after_snapshot.tasks[0].status = super::super::SurfaceTaskStatus::ApprovalRequired;
    let after_request = SurfaceReducerState::new(after_snapshot);
    let resolution_batch = test_batch_with_events(
        &after_request,
        vec![
            (
                SurfaceScope::Generation {
                    fence: fence.clone(),
                },
                super::super::SurfaceEvent::Interaction(
                    super::super::InteractionPatch::Resolved {
                        interaction_id: interaction_id.clone(),
                        expected_revision: super::super::InteractionRevision::try_new(1)
                            .unwrap(),
                        next_revision: super::super::InteractionRevision::try_new(2).unwrap(),
                        receipt: super::super::SurfaceInteractionResolutionReceipt {
                            response_id: super::super::SurfaceResponseId::try_from_bytes(
                                uuid_v7_bytes(128),
                            )
                            .unwrap(),
                            receipt_id: super::super::SurfaceResponseReceiptId::try_from_bytes(
                                uuid_v7_bytes(129),
                            )
                            .unwrap(),
                            kind: super::super::SurfaceInteractionKind::PermissionRequest,
                            safe_projection:
                                super::super::SurfaceInteractionSafeProjection::PermissionRequest {
                                    decision: super::super::SurfaceAllowDeny::Allow,
                                    scope: super::super::PermissionGrantScope::Turn,
                                    permissions: super::super::SurfacePermissionProfile {
                                        file_system: None,
                                        network: None,
                                    },
                                    strict_auto_review: false,
                                },
                        },
                        continuation: None,
                    },
                ),
            ),
            (
                SurfaceScope::Thread,
                super::super::SurfaceEvent::Task(
                    super::super::TaskPatch::InteractionChanged {
                        task_id,
                        expected_revision: super::super::TaskRevision::try_new(2).unwrap(),
                        next_revision: super::super::TaskRevision::try_new(3).unwrap(),
                        status: super::super::SurfaceTaskStatus::Running,
                        pending_interaction_id: None,
                    },
                ),
            ),
        ],
    );
    assert!(actor_generation_permission_resolution_authorized(
        &after_request,
        &permits,
        &actor,
        &generation,
        &resolution_batch,
        ThreadOwnerEpoch::new(1),
    ));
    assert!(!permit_authorizes(
        &after_request,
        std::slice::from_ref(&actor),
        &actor,
        &resolution_batch,
        ThreadOwnerEpoch::new(1),
    ));
    let cancellation_batch = test_batch_with_events(
        &after_request,
        vec![(
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Interaction(
                super::super::InteractionPatch::Cancelled {
                    interaction_id: interaction_id.clone(),
                    expected_revision: super::super::InteractionRevision::try_new(1).unwrap(),
                    next_revision: super::super::InteractionRevision::try_new(2).unwrap(),
                    reason: super::super::InteractionCancelReason::CapabilityUnavailable,
                },
            ),
        )],
    );
    assert!(!permit_authorizes(
        &after_request,
        std::slice::from_ref(&actor),
        &actor,
        &cancellation_batch,
        ThreadOwnerEpoch::new(1),
    ));

    let mut stale = resolution_batch.clone();
    let mut stale_events = stale.events.as_slice().to_vec();
    let super::super::SurfaceEvent::Task(super::super::TaskPatch::InteractionChanged {
        expected_revision,
        ..
    }) = &mut stale_events[1].event
    else {
        unreachable!();
    };
    *expected_revision = super::super::TaskRevision::try_new(1).unwrap();
    stale.events = super::super::NonEmptyVec::try_new(stale_events).unwrap();
    stale.batch_digest = super::super::canonical_batch_digest(&stale);
    assert!(!actor_generation_permission_resolution_authorized(
        &after_request,
        &permits,
        &actor,
        &generation,
        &stale,
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn actor_control_permit_rejects_specialized_authority_classes() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let operation_fence = test_operation_fence(112);
    let operation_id = operation_fence.operation_id.clone();
    let permit = SurfacePublisherPermit::ActorControl {
        permit_id: super::super::SurfacePublisherPermitId::new([13; 32]),
        thread_id: thread_id(),
        owner_epoch: ThreadOwnerEpoch::new(1),
    };
    let finalizing = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Operation {
                operation_id: operation_id.clone(),
            },
            super::super::SurfaceEvent::Operation(finalization_started(
                operation_id,
                super::super::SurfaceFinalizeIntentId::try_from_bytes(uuid_v7_bytes(113))
                    .unwrap(),
            )),
        )],
    );
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &finalizing,
        ThreadOwnerEpoch::new(1),
    ));

    let generation = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Generation {
                fence: operation_fence,
            },
            super::super::SurfaceEvent::Session(super::super::SessionPatch::RuntimeFault {
                class: super::super::FailureClass::Persistence,
                message: super::super::DisplayText::new("generation authority"),
                causative_generation: None,
            }),
        )],
    );
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &generation,
        ThreadOwnerEpoch::new(1),
    ));

    let goal_id = super::super::SurfaceGoalId::try_new("actor-control-goal").unwrap();
    let goal = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Goal {
                goal_id: goal_id.clone(),
                causative_generation: None,
            },
            super::super::SurfaceEvent::Goal(super::super::GoalPatchEnvelope {
                receipt: super::super::SurfaceGoalStoreReceipt {
                    goal_id: goal_id.clone(),
                    goal_revision: super::super::GoalRevision::try_new(2).unwrap(),
                    objective_revision: super::super::GoalObjectiveRevision::new(1),
                    catalog_revision: super::super::GoalCatalogRevision::try_new(1).unwrap(),
                    goal_owner_epoch: super::super::GoalOwnerEpoch::try_new(1).unwrap(),
                    row_state: super::super::SurfaceGoalReceiptState::Removed {
                        tombstone_revision: super::super::GoalRevision::try_new(2).unwrap(),
                    },
                    store_commit_id: SurfaceCommitId::try_from_bytes(uuid_v7_bytes(114))
                        .unwrap(),
                    receipt_digest: digest(114),
                },
                patch: super::super::GoalPatch::Removed {
                    goal_id,
                    previous_revision: super::super::GoalRevision::try_new(1).unwrap(),
                    tombstone_revision: super::super::GoalRevision::try_new(2).unwrap(),
                },
            }),
        )],
    );
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &goal,
        ThreadOwnerEpoch::new(1),
    ));

    let mut poison_task = terminal_history_task(
        super::super::SurfaceTaskId::try_new("poison-child").unwrap(),
        super::super::SurfaceTaskStatus::Completed,
    );
    poison_task.task_type = super::super::SurfaceTaskType::Subagent;
    poison_task.status = super::super::SurfaceTaskStatus::Running;
    poison_task.completed_at = None;
    poison_task.result = None;
    poison_task.subagent_id =
        Some(super::super::SurfaceSubagentId::try_new("poison-child-agent").unwrap());
    let poison = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Task(super::super::TaskPatch::Upserted {
                expected_revision: None,
                task: poison_task,
            }),
        )],
    );
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &poison,
        ThreadOwnerEpoch::new(1),
    ));

    let materialized = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Thread,
            super::super::SurfaceEvent::Session(super::super::SessionPatch::Materialized {
                thread: state.snapshot().thread.clone(),
            }),
        )],
    );
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &materialized,
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn permission_receipt_profile_must_be_a_subset_of_the_request() {
    let label =
        |value| super::super::SurfacePermissionPathLabel(super::super::DisplayText::new(value));
    let requested = super::super::SurfacePermissionProfile {
        file_system: Some(super::super::SurfaceFileSystemPermissionProfile {
            read: None,
            write: Some(vec![label("/workspace")]),
        }),
        network: None,
    };
    let exact = requested.clone();
    let broader = super::super::SurfacePermissionProfile {
        file_system: Some(super::super::SurfaceFileSystemPermissionProfile {
            read: None,
            write: Some(vec![label("/workspace"), label("/etc")]),
        }),
        network: None,
    };
    assert!(permission_profile_is_subset(&exact, &requested));
    assert!(!permission_profile_is_subset(&broader, &requested));
}

#[test]
fn actor_generation_terminalization_requires_matching_interaction_cancel_reason() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let fence = test_operation_fence(113);
    let actor = SurfacePublisherPermit::ActorControl {
        permit_id: super::super::SurfacePublisherPermitId::new([31; 32]),
        thread_id: thread_id(),
        owner_epoch: ThreadOwnerEpoch::new(1),
    };
    let generation = SurfacePublisherPermit::Generation {
        permit_id: super::super::SurfacePublisherPermitId::new([32; 32]),
        fence: fence.clone(),
    };
    let issued = vec![actor.clone(), generation.clone()];
    let cases = [
        (
            super::super::TerminalizationCause::UserCancel,
            super::super::InteractionCancelReason::OperationCancelled {
                reason: super::super::CancelReason::User,
            },
        ),
        (
            super::super::TerminalizationCause::GoalPause,
            super::super::InteractionCancelReason::OperationCancelled {
                reason: super::super::CancelReason::GoalPause,
            },
        ),
        (
            super::super::TerminalizationCause::HostShutdown,
            super::super::InteractionCancelReason::HostShutdown,
        ),
        (
            super::super::TerminalizationCause::ThreadClose,
            super::super::InteractionCancelReason::ThreadClose,
        ),
    ];

    for (cause_index, (cause, _)) in cases.iter().enumerate() {
        for (reason_index, (_, reason)) in cases.iter().enumerate() {
            let operation_id = fence.operation_id.clone();
            let batch = test_batch_with_events(
                &state,
                vec![
                    (
                        SurfaceScope::Operation {
                            operation_id: operation_id.clone(),
                        },
                        super::super::SurfaceEvent::Operation(
                            super::super::OperationPatch::ControlIntentCommitted {
                                operation_id: operation_id.clone(),
                                request_id: super::super::SurfaceRequestId::try_from_bytes(
                                    uuid_v7_bytes(130),
                                )
                                .unwrap(),
                                intent: super::super::PendingControlIntent::Terminalize {
                                    operation_id: operation_id.clone(),
                                    cause: *cause,
                                },
                            },
                        ),
                    ),
                    (
                        SurfaceScope::Generation {
                            fence: fence.clone(),
                        },
                        super::super::SurfaceEvent::Interaction(
                            super::super::InteractionPatch::Cancelled {
                                interaction_id:
                                    super::super::SurfaceInteractionId::try_from_bytes(
                                        uuid_v7_bytes(131),
                                    )
                                    .unwrap(),
                                expected_revision: super::super::InteractionRevision::try_new(
                                    1,
                                )
                                .unwrap(),
                                next_revision: super::super::InteractionRevision::try_new(2)
                                    .unwrap(),
                                reason: reason.clone(),
                            },
                        ),
                    ),
                ],
            );

            assert_eq!(
                actor_generation_terminalization_authorized(
                    &state,
                    &issued,
                    &actor,
                    &generation,
                    &batch,
                    ThreadOwnerEpoch::new(1),
                ),
                cause_index == reason_index,
                "cause {cause:?} with cancellation {reason:?}",
            );
        }
    }
}

#[test]
fn finalizer_permit_binds_operation_and_finalize_intent() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let operation_id = test_operation_fence(113).operation_id;
    let finalize_intent_id =
        super::super::SurfaceFinalizeIntentId::try_from_bytes(uuid_v7_bytes(114)).unwrap();
    let batch = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Operation {
                operation_id: operation_id.clone(),
            },
            super::super::SurfaceEvent::Operation(finalization_started(
                operation_id.clone(),
                finalize_intent_id.clone(),
            )),
        )],
    );
    let permit = SurfacePublisherPermit::Finalizer {
        permit_id: super::super::SurfacePublisherPermitId::new([4; 32]),
        operation_id: operation_id.clone(),
        finalize_intent_id,
        owner_epoch: ThreadOwnerEpoch::new(1),
    };
    let wrong_intent = SurfacePublisherPermit::Finalizer {
        permit_id: super::super::SurfacePublisherPermitId::new([5; 32]),
        operation_id,
        finalize_intent_id: super::super::SurfaceFinalizeIntentId::try_from_bytes(
            uuid_v7_bytes(115),
        )
        .unwrap(),
        owner_epoch: ThreadOwnerEpoch::new(1),
    };

    assert!(permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&wrong_intent),
        &wrong_intent,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &test_batch(&state),
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn recovery_permit_binds_exact_historical_fence_and_disposition() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let historical_fence = test_operation_fence(116);
    let batch = test_batch_with_events(
        &state,
        vec![
            (
                SurfaceScope::Generation {
                    fence: historical_fence.clone(),
                },
                super::super::SurfaceEvent::Operation(
                    super::super::OperationPatch::GenerationStopped {
                        fence: historical_fence.clone(),
                        reason: super::super::GenerationStopReason::RuntimeRestart,
                        usage_delta: zero_usage(),
                    },
                ),
            ),
            (
                SurfaceScope::Operation {
                    operation_id: historical_fence.operation_id.clone(),
                },
                super::super::SurfaceEvent::Operation(
                    super::super::OperationPatch::Suspended {
                        operation_id: historical_fence.operation_id.clone(),
                        cause: super::super::SuspensionCause::RecoveryRequired {
                            generation_id: historical_fence.generation_id,
                        },
                    },
                ),
            ),
        ],
    );
    let permit = SurfacePublisherPermit::Recovery {
        permit_id: super::super::SurfacePublisherPermitId::new([6; 32]),
        current_owner_epoch: ThreadOwnerEpoch::new(1),
        historical_fence: historical_fence.clone(),
    };
    let wrong_fence = SurfacePublisherPermit::Recovery {
        permit_id: super::super::SurfacePublisherPermitId::new([7; 32]),
        current_owner_epoch: ThreadOwnerEpoch::new(1),
        historical_fence: test_operation_fence(117),
    };

    assert!(permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&wrong_fence),
        &wrong_fence,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
    let stop_only = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Generation {
                fence: historical_fence.clone(),
            },
            super::super::SurfaceEvent::Operation(
                super::super::OperationPatch::GenerationStopped {
                    fence: historical_fence.clone(),
                    reason: super::super::GenerationStopReason::RuntimeRestart,
                    usage_delta: zero_usage(),
                },
            ),
        )],
    );
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &stop_only,
        ThreadOwnerEpoch::new(1),
    ));
    let two_dispositions = test_batch_with_events(
        &state,
        vec![
            (
                SurfaceScope::Generation {
                    fence: historical_fence.clone(),
                },
                super::super::SurfaceEvent::Operation(
                    super::super::OperationPatch::GenerationStopped {
                        fence: historical_fence.clone(),
                        reason: super::super::GenerationStopReason::RuntimeRestart,
                        usage_delta: zero_usage(),
                    },
                ),
            ),
            (
                SurfaceScope::Operation {
                    operation_id: historical_fence.operation_id.clone(),
                },
                super::super::SurfaceEvent::Operation(
                    super::super::OperationPatch::Suspended {
                        operation_id: historical_fence.operation_id.clone(),
                        cause: super::super::SuspensionCause::RecoveryRequired {
                            generation_id: historical_fence.generation_id,
                        },
                    },
                ),
            ),
            (
                SurfaceScope::Operation {
                    operation_id: historical_fence.operation_id.clone(),
                },
                super::super::SurfaceEvent::Operation(finalization_started(
                    historical_fence.operation_id.clone(),
                    super::super::SurfaceFinalizeIntentId::try_from_bytes(uuid_v7_bytes(118))
                        .unwrap(),
                )),
            ),
        ],
    );
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &two_dispositions,
        ThreadOwnerEpoch::new(1),
    ));
    let arbitrary = test_batch_with_events(
        &state,
        vec![
            (
                SurfaceScope::Generation {
                    fence: historical_fence.clone(),
                },
                super::super::SurfaceEvent::Operation(
                    super::super::OperationPatch::GenerationStopped {
                        fence: historical_fence,
                        reason: super::super::GenerationStopReason::RuntimeRestart,
                        usage_delta: zero_usage(),
                    },
                ),
            ),
            (
                SurfaceScope::Thread,
                super::super::SurfaceEvent::Session(super::super::SessionPatch::RuntimeFault {
                    class: super::super::FailureClass::Persistence,
                    message: super::super::DisplayText::new("arbitrary recovery write"),
                    causative_generation: None,
                }),
            ),
        ],
    );
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &arbitrary,
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn goal_permit_binds_exact_fence_and_receipt_digest() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let goal_id = super::super::SurfaceGoalId::try_new("goal-permit").unwrap();
    let goal_fence = super::super::SurfaceGoalFence {
        goal_id: goal_id.clone(),
        goal_revision: super::super::GoalRevision::try_new(2).unwrap(),
        goal_owner_epoch: super::super::GoalOwnerEpoch::try_new(3).unwrap(),
    };
    let receipt_digest = digest(118);
    let batch = test_batch_with_events(
        &state,
        vec![(
            SurfaceScope::Goal {
                goal_id: goal_id.clone(),
                causative_generation: None,
            },
            super::super::SurfaceEvent::Goal(super::super::GoalPatchEnvelope {
                receipt: super::super::SurfaceGoalStoreReceipt {
                    goal_id: goal_id.clone(),
                    goal_revision: goal_fence.goal_revision,
                    objective_revision: super::super::GoalObjectiveRevision::new(1),
                    catalog_revision: super::super::GoalCatalogRevision::try_new(1).unwrap(),
                    goal_owner_epoch: goal_fence.goal_owner_epoch,
                    row_state: super::super::SurfaceGoalReceiptState::Removed {
                        tombstone_revision: goal_fence.goal_revision,
                    },
                    store_commit_id: SurfaceCommitId::try_from_bytes(uuid_v7_bytes(119))
                        .unwrap(),
                    receipt_digest: receipt_digest.clone(),
                },
                patch: super::super::GoalPatch::Removed {
                    goal_id,
                    previous_revision: super::super::GoalRevision::try_new(1).unwrap(),
                    tombstone_revision: goal_fence.goal_revision,
                },
            }),
        )],
    );
    let permit = SurfacePublisherPermit::Goal {
        permit_id: super::super::SurfacePublisherPermitId::new([8; 32]),
        goal_fence: goal_fence.clone(),
        receipt_digest,
    };
    let wrong_digest = SurfacePublisherPermit::Goal {
        permit_id: super::super::SurfacePublisherPermitId::new([9; 32]),
        goal_fence,
        receipt_digest: digest(120),
    };

    assert!(permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&wrong_digest),
        &wrong_digest,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn recovery_permit_requires_exact_generation_stop_in_same_batch() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let mut batch = test_batch(&state);
    let operation_id =
        super::super::SurfaceOperationId::try_from_bytes(uuid_v7_bytes(94)).unwrap();
    let historical_fence = super::super::SurfaceOperationFence {
        thread_id: thread_id(),
        thread_owner_epoch: ThreadOwnerEpoch::new(1),
        operation_id: operation_id.clone(),
        generation_id: super::super::SurfaceGenerationId::new(0),
    };
    let permit = SurfacePublisherPermit::Recovery {
        permit_id: super::super::SurfacePublisherPermitId::new([2; 32]),
        current_owner_epoch: ThreadOwnerEpoch::new(1),
        historical_fence,
    };
    batch.events =
        super::super::NonEmptyVec::try_new(vec![super::super::SurfaceEventEnvelope {
            ordinal: 0,
            event_id: super::super::SurfaceEventId::try_from_bytes(uuid_v7_bytes(95)).unwrap(),
            commit_class: batch.commit_class.clone(),
            scope: SurfaceScope::Operation {
                operation_id: operation_id.clone(),
            },
            event: super::super::SurfaceEvent::Operation(
                super::super::OperationPatch::FinalizationStarted {
                    operation_id,
                    finalize_intent_id: super::super::SurfaceFinalizeIntentId::try_from_bytes(
                        uuid_v7_bytes(96),
                    )
                    .unwrap(),
                    terminal_commit_id: SurfaceCommitId::try_from_bytes(uuid_v7_bytes(97))
                        .unwrap(),
                    selected_cause: super::super::OperationFinalizationCause::Reservation(
                        super::super::ReservationFinalizerReason::RuntimeRestart,
                    ),
                    suspended_cause: None,
                    expected_settlements: Vec::new(),
                },
            ),
        }])
        .unwrap();
    batch.batch_digest = super::super::canonical_batch_digest(&batch);

    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn completion_only_recovery_requires_persisted_external_effect_ambiguity() {
    let fence = test_operation_fence(121);
    let tool_call_id = super::super::SurfaceToolCallId::try_new("recovery-tool").unwrap();
    let turn_id = super::super::SurfaceTurnId::new();
    let mut snapshot = reducer_snapshot();
    snapshot.tools.push(super::super::SurfaceToolView {
        request: super::super::SurfaceToolRequest {
            tool_call_id: tool_call_id.clone(),
            source_response_id: Some(
                super::super::UuidV7::try_from_bytes(uuid_v7_bytes(122)).unwrap(),
            ),
            turn_id: turn_id.clone(),
            name: super::super::NonEmptyText::try_new("read_file").unwrap(),
            action: super::super::SurfaceToolAction::Read,
            target: Some(super::super::DisplayText::new("/tmp/input")),
            raw_arguments: super::super::DisplayText::new(r#"{"path":"/tmp/input"}"#),
            arguments_digest: digest(123),
        },
        state: super::super::SurfaceToolViewState::Running,
        invocation_started: None,
        arguments_bytes: super::super::ByteCount::new(21),
        output_bytes: super::super::ByteCount::new(0),
        streamed_output: super::super::DisplayText::new(""),
        streamed_output_truncated: false,
        result: None,
        capability_calls: vec![super::super::SurfaceCapabilityCall {
            call_id: super::super::SurfaceCapabilityCallId::try_from_bytes(uuid_v7_bytes(124))
                .unwrap(),
            acp_session_id: super::super::NonEmptyText::try_new("session").unwrap(),
            fence: fence.clone(),
            capability_revision: super::super::CapabilityRevision::try_new(1).unwrap(),
            policy_epoch: super::super::PolicyEpoch::try_new(1).unwrap(),
            kind: super::super::SurfaceCapabilityCallKind::ReadTextFile,
            arguments_digest: digest(125),
            owning_tool_call_id: tool_call_id.clone(),
            state: super::super::SurfaceCapabilityCallState::FailedBeforeWrite {
                error: super::super::SafeDiagnosticText::try_new("request was never written")
                    .unwrap(),
            },
        }],
        terminal_leases: Vec::new(),
    });
    let state = SurfaceReducerState::new(snapshot);
    let terminal = super::super::SurfaceToolTerminal {
        kind: super::super::SurfaceToolResultKind::ExternalEffectAmbiguous,
        source: super::super::ToolTerminalSource::Observed,
        invocation_started: super::super::ToolInvocationStarted::Yes,
    };
    let content = super::super::DisplayText::new("forged ambiguity");
    let scope = SurfaceScope::Generation {
        fence: fence.clone(),
    };
    let batch = test_batch_with_events(
        &state,
        vec![
            (
                scope.clone(),
                super::super::SurfaceEvent::Tool(super::super::ToolPatch::Completed {
                    result: super::super::SurfaceToolResult {
                        tool_call_id: tool_call_id.clone(),
                        name: super::super::NonEmptyText::try_new("read_file").unwrap(),
                        terminal: terminal.clone(),
                        output: None,
                        error: Some(content.clone()),
                        exit_code: None,
                        truncated: false,
                        file_change: None,
                    },
                }),
            ),
            (
                scope,
                super::super::SurfaceEvent::Item(super::super::ItemPatch::Added {
                    item: super::super::SurfaceItem::ToolResultMessage {
                        id: super::super::SurfaceItemId::new(),
                        turn_id,
                        tool_call_id,
                        content,
                        terminal,
                        pinned: false,
                    },
                }),
            ),
        ],
    );
    let permit = SurfacePublisherPermit::Recovery {
        permit_id: super::super::SurfacePublisherPermitId::new([12; 32]),
        current_owner_epoch: ThreadOwnerEpoch::new(1),
        historical_fence: fence,
    };

    assert!(permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
    assert!(!recovery_capability_completion_matches_state(
        &state, &permit, &batch,
    ));
}

#[test]
fn terminal_stream_disposition_requires_exact_open_stream_coverage() {
    let fence = test_operation_fence(130);
    let mut snapshot = reducer_snapshot();
    let first = super::super::SurfaceAssistantStream {
        stream_id: super::super::SurfaceStreamId::try_from_bytes(uuid_v7_bytes(131)).unwrap(),
        fence: fence.clone(),
        turn_id: orca_core::thread_identity::TurnId::new(),
        item_id: orca_core::thread_identity::ConversationItemId::new(),
        channel: super::super::AssistantChannel::Message,
        next_offset: super::super::ByteOffset::new(5),
        text: super::super::DisplayText::new("first"),
        state: super::super::SurfaceAssistantStreamState::Open,
    };
    let second = super::super::SurfaceAssistantStream {
        stream_id: super::super::SurfaceStreamId::try_from_bytes(uuid_v7_bytes(132)).unwrap(),
        fence: fence.clone(),
        turn_id: first.turn_id.clone(),
        item_id: orca_core::thread_identity::ConversationItemId::new(),
        channel: super::super::AssistantChannel::Reasoning,
        next_offset: super::super::ByteOffset::new(6),
        text: super::super::DisplayText::new("second"),
        state: super::super::SurfaceAssistantStreamState::Open,
    };
    snapshot.assistant_streams = vec![first.clone(), second.clone()];
    let state = SurfaceReducerState::new(snapshot);
    let scope = SurfaceScope::Generation {
        fence: fence.clone(),
    };
    let discard = |stream_id| {
        (
            scope.clone(),
            super::super::SurfaceEvent::Assistant(
                super::super::AssistantPatch::StreamDiscarded {
                    stream_id,
                    reason: super::super::AssistantDiscardReason::ProviderFailed,
                },
            ),
        )
    };
    let exact = test_batch_with_events(
        &state,
        vec![
            discard(first.stream_id.clone()),
            discard(second.stream_id.clone()),
        ],
    );
    let missing = test_batch_with_events(&state, vec![discard(first.stream_id.clone())]);
    let reversed = test_batch_with_events(
        &state,
        vec![discard(second.stream_id), discard(first.stream_id)],
    );

    assert!(stream_discards_cover_open_streams(
        &state,
        &fence,
        &scope,
        super::super::AssistantDiscardReason::ProviderFailed,
        exact.events.as_slice(),
    ));
    assert!(!stream_discards_cover_open_streams(
        &state,
        &fence,
        &scope,
        super::super::AssistantDiscardReason::ProviderFailed,
        missing.events.as_slice(),
    ));
    assert!(!stream_discards_cover_open_streams(
        &state,
        &fence,
        &scope,
        super::super::AssistantDiscardReason::ProviderFailed,
        reversed.events.as_slice(),
    ));
}

#[test]
fn recovery_permit_rejects_live_completed_stop_and_finalizer() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let fence = test_operation_fence(121);
    let finalize_intent_id =
        super::super::SurfaceFinalizeIntentId::try_from_bytes(uuid_v7_bytes(122)).unwrap();
    let batch = test_batch_with_events(
        &state,
        vec![
            (
                SurfaceScope::Generation {
                    fence: fence.clone(),
                },
                super::super::SurfaceEvent::Operation(
                    super::super::OperationPatch::GenerationStopped {
                        fence: fence.clone(),
                        reason: super::super::GenerationStopReason::Completed {
                            status: super::super::GenerationCompletionStatus::Success,
                        },
                        usage_delta: zero_usage(),
                    },
                ),
            ),
            (
                SurfaceScope::Operation {
                    operation_id: fence.operation_id.clone(),
                },
                super::super::SurfaceEvent::Operation(finalization_started(
                    fence.operation_id.clone(),
                    finalize_intent_id,
                )),
            ),
        ],
    );
    let permit = SurfacePublisherPermit::Recovery {
        permit_id: super::super::SurfacePublisherPermitId::new([10; 32]),
        current_owner_epoch: ThreadOwnerEpoch::new(1),
        historical_fence: fence,
    };

    assert!(!permit_authorizes(
        &state,
        std::slice::from_ref(&permit),
        &permit,
        &batch,
        ThreadOwnerEpoch::new(1),
    ));
}

#[test]
fn projection_pending_requires_exact_retry_without_second_append() {
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let state = SurfaceReducerState::new(reducer_snapshot());
    let batch = test_batch(&state);
    let context = SurfaceProjectionContext {
        request_id: super::super::SurfaceRequestId::try_from_bytes(uuid_v7_bytes(93)).unwrap(),
        target: super::super::MutationTarget::Thread {
            thread_id: thread_id(),
        },
        fact_family: SurfaceFactFamily::Session,
    };
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owner_lease(TestLedger::default(), state, &owner)
            .unwrap();
    coordinator.inject_projection_failure(true);

    let error = coordinator
        .commit_actor_batch_for_projection(&context, &batch)
        .unwrap_err();
    let SurfaceCommitError::ProjectionPending { token } = error else {
        panic!("expected projection retry token");
    };
    assert_eq!(coordinator.ledger().writes, 2);
    assert!(matches!(
        coordinator.commit_actor_batch(&batch),
        Err(SurfaceCommitError::ProjectionPending { token: pending }) if pending == token
    ));
    assert_eq!(coordinator.ledger().writes, 2);

    coordinator.inject_projection_failure(false);
    coordinator.retry_projection(&token).unwrap();
    assert_eq!(coordinator.ledger().writes, 2);
    assert_eq!(coordinator.state().snapshot().cursor.next_seq.get(), 1);
}

#[test]
fn interrupted_manual_compaction_context_is_reset_before_operation_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let operation_id = test_operation_fence(132).operation_id;
    let mut snapshot = reducer_snapshot();
    snapshot.context.compaction = super::super::CompactionState::Running {
        operation_id: operation_id.clone(),
        reason: super::super::CompactionReason::Manual,
        before_messages: 4,
    };
    let state = SurfaceReducerState::new(snapshot);
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owner_lease(TestLedger::default(), state, &owner)
            .unwrap();
    assert!(
        coordinator
            .recover_interrupted_manual_compaction(&operation_id, None)
            .unwrap()
    );
    assert!(matches!(
        coordinator.state().snapshot().context.compaction,
        super::super::CompactionState::Idle
    ));
    assert_eq!(
        coordinator.state().snapshot().context.revision,
        super::super::ContextRevision::try_new(2).unwrap()
    );
    assert_eq!(coordinator.ledger().writes, 2);
    assert!(
        !coordinator
            .recover_interrupted_manual_compaction(&operation_id, None)
            .unwrap()
    );
    assert_eq!(coordinator.ledger().writes, 2);
}

#[test]
fn s80_interrupted_manual_compaction_preserves_kept_result_and_settles_context() {
    let dir = tempfile::tempdir().unwrap();
    let owner = ExclusiveOwnerLease::acquire_thread(
        dir.path().join("thread.lock"),
        dir.path().join("thread.epoch"),
        thread_id(),
        &TestClock,
    )
    .unwrap();
    let fence = test_operation_fence(133);
    let operation_id = fence.operation_id.clone();
    let mut snapshot = reducer_snapshot();
    let replayability = super::super::Replayability::NonReplayable {
        reason: super::super::NonReplayableReason::Missing,
        live_capsule: super::super::LiveOperationCapsule::Available {
            incarnation: snapshot.cursor.incarnation.clone(),
        },
    };
    let capability_fingerprint = digest(133);
    let logical_turn_id = super::super::SurfaceTurnId::new();
    snapshot.foreground_operation = Some(super::super::OperationRecord {
        operation_id: operation_id.clone(),
        request_id: super::super::SurfaceRequestId::try_from_bytes(uuid_v7_bytes(135)).unwrap(),
        intent: super::super::OperationIntent {
            origin: super::super::OperationOrigin::TuiUser,
            kind: super::super::OperationKind::ManualCompaction {
                reason: super::super::ManualCompactionReason::Manual,
            },
            initial_replayability: replayability.clone(),
            busy_disposition: super::super::BusyDisposition::Queue,
            interrupt_settlement:
                super::super::InterruptSettlement::SuspendUntilExplicitControl,
            legacy_visibility: super::super::LegacyVisibility::PublishAfterAdmitted,
            settings_revision: snapshot.settings.thread_revision,
            policy_epoch: snapshot.settings.effective.policy_epoch,
            required_capabilities: Default::default(),
            capability_fingerprint: capability_fingerprint.clone(),
            settings_receipt: super::super::OperationSettingsPreparationReceipt::Current {
                settings_revision: snapshot.settings.thread_revision,
                policy_epoch: snapshot.settings.effective.policy_epoch,
            },
        },
        phase: super::super::OperationPhase::Admitted,
        reservation: super::super::ReservationLease::new(
            super::super::SurfaceAdmissionLeaseId::try_from_bytes(uuid_v7_bytes(136)).unwrap(),
            operation_id.clone(),
            super::super::SequenceNumber::new(1),
            super::super::HostIncarnation::try_from_bytes(uuid_v7_bytes(137)).unwrap(),
            super::super::MonotonicInstant {
                clock_id: super::super::HostMonotonicClockId::try_from_bytes(uuid_v7_bytes(
                    138,
                ))
                .unwrap(),
                tick: super::super::MonotonicTick::new(0),
            },
        ),
        ready_for_admission: false,
        initial_logical_turn_id: Some(logical_turn_id.clone()),
        initial_input_item_id: None,
        generations: vec![super::super::GenerationRecord {
            fence: fence.clone(),
            logical_turn_id,
            input: super::super::GenerationInputState::NotApplicable,
            predecessor: None,
            attempt: super::super::GenerationAttempt::Initial,
            goal_identity: None,
            replayability: replayability.clone(),
            required_capabilities: Default::default(),
            capability_fingerprint: capability_fingerprint.clone(),
            phase: super::super::GenerationPhase::Started,
            started_witness: Some(super::super::GenerationStartedWitness {
                started_commit_id: super::super::SurfaceCommitId::try_from_bytes(
                    uuid_v7_bytes(139),
                )
                .unwrap(),
                settings_revision: snapshot.settings.thread_revision,
                policy_epoch: snapshot.settings.effective.policy_epoch,
                durable_replayability_digest: super::super::canonical_replayability_digest(
                    &replayability,
                ),
                capability_fingerprint,
            }),
            stop_reason: None,
        }],
        agent_loop_turns: Vec::new(),
        pending_control: None,
        finalization: None,
        terminal: None,
    });
    let compacted_item_id = super::super::SurfaceItemId::new();
    let retained_user_id = super::super::SurfaceItemId::new();
    let retained_message_id = super::super::SurfaceItemId::new();
    let retained_reasoning_id = super::super::SurfaceItemId::new();
    let retained_plan_id = super::super::SurfaceItemId::new();
    let retained_turn_id = super::super::SurfaceTurnId::new();
    snapshot.items.extend([
        super::super::SurfaceItem::SystemMessage {
            id: compacted_item_id.clone(),
            content: super::super::DisplayText::new("old context"),
            pinned: false,
            origin: super::super::SurfaceItemOrigin::HistoryMaterialization,
        },
        super::super::SurfaceItem::UserMessage {
            id: retained_user_id.clone(),
            turn_id: retained_turn_id.clone(),
            input: super::super::SurfaceUserInputState::Resolved {
                fact: super::super::SurfaceResolvedInputFact::NonReplayable {
                    presentation: super::super::SurfaceInputPresentation::Visible {
                        text: super::super::DisplayText::new("retained user"),
                    },
                    live_capsule_incarnation: snapshot.cursor.incarnation.clone(),
                },
            },
            pinned: false,
            origin: super::super::SurfaceItemOrigin::UserInput,
        },
        super::super::SurfaceItem::AssistantMessage {
            cut_short: None,
            id: retained_message_id.clone(),
            turn_id: retained_turn_id.clone(),
            text: super::super::DisplayText::new("retained assistant"),
            pinned: false,
        },
        super::super::SurfaceItem::AssistantReasoning {
            id: retained_reasoning_id.clone(),
            turn_id: retained_turn_id.clone(),
            summary: super::super::DisplayText::new("reasoning summary"),
            content: super::super::DisplayText::new("retained reasoning"),
            pinned: false,
        },
        super::super::SurfaceItem::AssistantPlan {
            id: retained_plan_id.clone(),
            turn_id: retained_turn_id,
            text: super::super::DisplayText::new("retained plan"),
            message_offset: None,
            cut_short: None,
            pinned: false,
        },
    ]);
    let tool_call_id = super::super::SurfaceToolCallId::try_new("kept-read").unwrap();
    snapshot
        .items
        .push(super::super::SurfaceItem::ToolResultMessage {
            id: super::super::SurfaceItemId::new(),
            turn_id: super::super::SurfaceTurnId::new(),
            tool_call_id: tool_call_id.clone(),
            content: super::super::DisplayText::new("read result"),
            terminal: super::super::SurfaceToolTerminal {
                kind: super::super::SurfaceToolResultKind::Success,
                source: super::super::ToolTerminalSource::Observed,
                invocation_started: super::super::ToolInvocationStarted::Yes,
            },
            pinned: false,
        });
    let items = snapshot.items.clone();
    let window = snapshot.context.window_id.clone();
    let revision = snapshot.context.revision.get();
    snapshot.context.compaction = super::super::CompactionState::Running {
        operation_id: operation_id.clone(),
        reason: super::super::CompactionReason::Manual,
        before_messages: 6,
    };
    let state = SurfaceReducerState::new(snapshot);
    let mut coordinator =
        RuntimeCommitCoordinator::new_with_owner_lease(TestLedger::default(), state, &owner)
            .unwrap();
    let mut observed = orca_core::conversation::Conversation::new();
    observed.add_system(
        "[Earlier conversation history was truncated to fit context window]".to_string(),
    );
    observed.add_user("retained user".to_string());
    observed.add_assistant(
        Some("retained assistant".to_string()),
        Some("retained reasoning".to_string()),
        Vec::new(),
    );
    observed.add_assistant(Some("retained plan".to_string()), None, Vec::new());
    observed.add_tool_result(tool_call_id.as_str().to_string(), "read result".to_string());
    let durable_snapshot = crate::thread_store::ManualCompactionDurableSnapshot {
        operation_id: operation_id.clone(),
        strategy: "local_truncation".to_string(),
        before_messages: 6,
        conversation: observed,
    };

    assert!(
        coordinator
            .recover_interrupted_manual_compaction(&operation_id, Some(&durable_snapshot),)
            .unwrap()
    );
    let recovered = coordinator.state().snapshot();
    assert_eq!(
        recovered.context.compaction,
        super::super::CompactionState::Idle
    );
    assert_eq!(recovered.context.revision.get(), revision + 2);
    assert_ne!(recovered.context.window_id, window);
    assert_eq!(recovered.items, items);
    assert_eq!(coordinator.ledger().writes, 4);
}

#[test]
fn unbound_publication_suffix_is_latest_contiguous_and_budget_bounded() {
    let state = SurfaceReducerState::new(reducer_snapshot());
    let template = test_batch(&state);
    let mut committed = Vec::new();
    let mut cursor = template.cursor_before.clone();
    for index in 0..10_u64 {
        let mut batch = template.clone();
        batch.cursor_before = cursor.clone();
        batch.cursor_after = super::super::SurfaceCursor {
            next_seq: super::super::SequenceNumber::new(
                cursor.next_seq.get() + super::super::SURFACE_COMMIT_BATCH_EVENT_LIMIT,
            ),
            ..cursor.clone()
        };
        batch.event_count = super::super::SURFACE_COMMIT_BATCH_EVENT_LIMIT as u32;
        batch.batch_digest = digest(index as u8);
        cursor = batch.cursor_after.clone();
        committed.push(batch);
    }
    let expected_first = committed[2].batch_digest.clone();

    let suffix = BoundedPublicationSuffix::from_committed(committed);

    assert_eq!(suffix.batches.len(), 8);
    assert_eq!(suffix.events, super::super::SURFACE_RETAINED_EVENT_LIMIT);
    assert!(suffix.bytes <= super::super::SURFACE_RETAINED_BYTE_LIMIT);
    assert_eq!(suffix.batches.front().unwrap().batch_digest, expected_first);

    let mut disconnected = Vec::new();
    let mut first = template.clone();
    first.cursor_after.next_seq = super::super::SequenceNumber::new(1);
    let mut tail_first = template.clone();
    tail_first.cursor_before.next_seq = super::super::SequenceNumber::new(5);
    tail_first.cursor_after.next_seq = super::super::SequenceNumber::new(6);
    let mut tail_second = template;
    tail_second.cursor_before = tail_first.cursor_after.clone();
    tail_second.cursor_after.next_seq = super::super::SequenceNumber::new(7);
    disconnected.extend([first, tail_first, tail_second]);

    let suffix = BoundedPublicationSuffix::from_committed(disconnected);
    assert_eq!(suffix.batches.len(), 2);
    assert_eq!(
        suffix.batches.front().unwrap().cursor_before.next_seq.get(),
        5
    );
}
