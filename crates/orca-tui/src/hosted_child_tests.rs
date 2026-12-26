use orca_core::conversation::ConversationTarget;
use orca_core::cost_types::UsageTotals;
use orca_core::task_types::{BackgroundTaskSummary, TaskStatus, TaskType};

use orca_runtime::surface::{
    CanonicalPath, CompactionState, ContextRevision, CursorSourceRevision, DisplayText,
    DurableRevision, McpCatalogRevision, NonEmptyText, PinnedContextRevision, PlanRevision,
    PolicyEpoch, ProviderReplayHealth, SequenceNumber, SessionHealthRevision,
    SessionMetadataRevision, SettingsRevision, Sha256Digest, SubagentRevision,
    SurfaceApprovalMode, SurfaceCommitId, SurfaceContextSnapshot, SurfaceCursor,
    SurfaceGenerationId, SurfaceIncarnation, SurfaceMcpCatalogSnapshot,
    SurfaceNetworkPermissions, SurfaceOperationFence, SurfaceOperationId,
    SurfacePermissionRuleSet, SurfacePinnedContextSnapshot, SurfacePlanSnapshot,
    SurfaceReasoningEffort, SurfaceRuntimeSettings, SurfaceSessionHealth,
    SurfaceSettingsSnapshot, SurfaceSnapshot, SurfaceSubagent, SurfaceSubagentId,
    SurfaceSubagentOwner, SurfaceSubagentSource, SurfaceSubagentStatus, SurfaceTask,
    SurfaceTaskAttemptId, SurfaceTaskId, SurfaceTaskStatus, SurfaceTaskType, SurfaceThreadId,
    SurfaceThreadSnapshot, SurfaceTurnId, SurfaceUsageSnapshot, TaskRevision, ThreadOwnerEpoch,
    ThreadPersistence, UnixMillis, UsageRevision, UsageTotals as SurfaceUsageTotals,
};

use super::{ChildBinding, project_hosted_child_attached};
use crate::attachment_routing::accept_attached_tui_event;
use crate::protocol::SessionAttachmentId;
use crate::surface_projection::SurfaceProjectionState;
use crate::types::AppState;

fn task(id: &str, task_type: TaskType) -> BackgroundTaskSummary {
    BackgroundTaskSummary {
        id: id.to_string(),
        parent_task_id: None,
        task_type,
        status: TaskStatus::Running,
        is_backgrounded: false,
        lifetime: orca_core::task_types::TaskLifetime::Task,
        description: id.to_string(),
        created_at_ms: 1,
        sequence: 0,
        started_at_ms: Some(1),
        completed_at_ms: None,
        command: None,
        agent_type: None,
        server: None,
        tool: None,
        pending_tool_call: None,
        name: Some(id.to_string()),
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: None,
        continuation: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: Some(1),
    }
}

fn uuid_v7_bytes(seed: u8) -> [u8; 16] {
    let mut bytes = [seed; 16];
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes
}

/// A parent snapshot holding one running subagent task, `child`, at
/// `revision`, bound to the hosted thread `child_thread_seed`.
pub(crate) fn snapshot_with_child(revision: u64, child_thread_seed: u8) -> SurfaceSnapshot {
    let path = CanonicalPath::try_new(std::env::temp_dir().join("orca-tui-child-binding"))
        .expect("canonical test path");
    let task_id = SurfaceTaskId::try_new("child").unwrap();
    let subagent_id = SurfaceSubagentId::try_new("agent-child").unwrap();
    let thread_id = SurfaceThreadId::try_from_bytes(uuid_v7_bytes(1)).unwrap();
    SurfaceSnapshot {
        cursor: SurfaceCursor {
            thread_id: thread_id.clone(),
            incarnation: SurfaceIncarnation::try_from_bytes(uuid_v7_bytes(2)).unwrap(),
            next_seq: SequenceNumber::new(0),
            source_revision: CursorSourceRevision::Recorded {
                durable_revision: DurableRevision::try_new(1).unwrap(),
            },
        },
        thread: SurfaceThreadSnapshot {
            thread_id,
            owner_epoch: ThreadOwnerEpoch::new(1),
            persistence: ThreadPersistence::RecordedCatalogued,
            title: DisplayText::new("Parent"),
            metadata_revision: SessionMetadataRevision::try_new(1).unwrap(),
            created_at: UnixMillis::new(1),
            updated_at: UnixMillis::new(1),
            cwd: path.clone(),
            workspace_roots: vec![path.clone()],
            closed: false,
        },
        foreground_operation: None,
        queued_operations: Vec::new(),
        background_operations: Vec::new(),
        operation_history: Vec::new(),
        items: Vec::new(),
        transcript_positions: Default::default(),
        background_reply_items: Default::default(),
        assistant_streams: Vec::new(),
        tools: Vec::new(),
        plan: SurfacePlanSnapshot {
            revision: PlanRevision::try_new(1).unwrap(),
            explanation: None,
            items: Vec::new(),
            causative_generation: None,
        },
        usage: SurfaceUsageSnapshot {
            revision: UsageRevision::try_new(1).unwrap(),
            thread_total: SurfaceUsageTotals::default(),
            active_operation: None,
            goal: None,
            workflow: Vec::new(),
        },
        context: SurfaceContextSnapshot {
            revision: ContextRevision::try_new(1).unwrap(),
            window_id: orca_runtime::surface::ContextWindowId::new(),
            used_tokens: 0,
            limit_tokens: 128_000,
            compaction: CompactionState::Idle,
            fragments: Vec::new(),
            provider_replay: ProviderReplayHealth::None,
        },
        interactions: Vec::new(),
        tasks: vec![SurfaceTask {
            task_id: task_id.clone(),
            revision: TaskRevision::try_new(revision).unwrap(),
            task_type: SurfaceTaskType::Subagent,
            status: SurfaceTaskStatus::Running,
            backgrounded: false,
            description: DisplayText::new("child"),
            created_at: UnixMillis::new(1),
            started_at: Some(UnixMillis::new(1)),
            completed_at: None,
            parent_operation: None,
            parent_task_id: None,
            background_fence: None,
            workflow_run_id: None,
            subagent_id: Some(subagent_id.clone()),
            pending_interaction_id: None,
            usage: None,
            result: None,
            error: None,
            retry_count: 0,
            output_truncated: false,
        }],
        workflows: Vec::new(),
        subagents: vec![SurfaceSubagent {
            subagent_id,
            task_id,
            revision: SubagentRevision::try_new(1).unwrap(),
            description: DisplayText::new("child"),
            child_thread_id: Some(
                SurfaceThreadId::try_from_bytes(uuid_v7_bytes(child_thread_seed)).unwrap(),
            ),
            batch_id: NonEmptyText::try_new("batch-child").unwrap(),
            batch_size: 1,
            status: SurfaceSubagentStatus::Running,
            activity: None,
            subagent_activity_history: Vec::new(),
            turn: Some(1),
            usage: None,
            output: None,
            error: None,
            continuation: None,
            owner: SurfaceSubagentOwner::Generation {
                fence: SurfaceOperationFence {
                    thread_id: SurfaceThreadId::try_from_bytes(uuid_v7_bytes(1)).unwrap(),
                    thread_owner_epoch: ThreadOwnerEpoch::new(1),
                    operation_id: SurfaceOperationId::try_from_bytes(uuid_v7_bytes(3)).unwrap(),
                    generation_id: SurfaceGenerationId::new(3),
                },
            },
            source: SurfaceSubagentSource::new(
                SurfaceTaskAttemptId::try_new("attempt-child").unwrap(),
                SurfaceTurnId::new(),
                1,
                UnixMillis::new(1),
                SurfaceCommitId::try_from_bytes(uuid_v7_bytes(4)).unwrap(),
                Sha256Digest::new([4; 32]),
            ),
        }],
        goal: None,
        settings: SurfaceSettingsSnapshot {
            host_revision: SettingsRevision::try_new(1).unwrap(),
            thread_revision: SettingsRevision::try_new(1).unwrap(),
            effective: SurfaceRuntimeSettings {
                model: NonEmptyText::try_new("deepseek-v4").unwrap(),
                reasoning_effort: SurfaceReasoningEffort::High,
                approval_mode: SurfaceApprovalMode::AutoEdit,
                cwd: path.clone(),
                workspace_roots: vec![path],
                active_permission_profile: None,
                permission_rules: SurfacePermissionRuleSet {
                    ordered_rules: Vec::new(),
                    digest: Sha256Digest::new([1; 32]),
                },
                additional_working_directories: Vec::new(),
                network_permissions: SurfaceNetworkPermissions {
                    enabled: Some(true),
                    domains: Vec::new(),
                },
                policy_epoch: PolicyEpoch::try_new(1).unwrap(),
            },
            pending: None,
            frozen_generation_revision: None,
        },
        mcp_catalog: SurfaceMcpCatalogSnapshot {
            revision: McpCatalogRevision::try_new(1).unwrap(),
            servers: Vec::new(),
            tools: Vec::new(),
            prompts: Vec::new(),
            resources: Vec::new(),
            resource_templates: Vec::new(),
            diagnostics: Vec::new(),
        },
        pinned_context: SurfacePinnedContextSnapshot {
            revision: PinnedContextRevision::try_new(1).unwrap(),
            entries: Vec::new(),
        },
        session_health: SurfaceSessionHealth {
            revision: SessionHealthRevision::try_new(1).unwrap(),
            accepting_admission: true,
            issues: Vec::new(),
            closing: false,
            closed: false,
        },
    }
}

#[test]
fn a_child_whose_revision_moved_on_is_still_the_one_selected() {
    let snapshot = snapshot_with_child(7, 9);
    let binding =
        super::child_binding(&snapshot, "child", 3).expect("a newer revision is the same task");
    assert_eq!(
        binding.child_thread_id,
        uuid::Uuid::from_bytes(uuid_v7_bytes(9)).to_string()
    );
}

#[test]
fn a_snapshot_older_than_what_was_seen_is_refused() {
    let snapshot = snapshot_with_child(2, 9);
    let error =
        super::child_binding(&snapshot, "child", 3).expect_err("older than what was seen");
    assert_eq!(
        error,
        "the selected child task is stale (expected revision 3)"
    );
}

#[test]
fn child_open_uses_the_ended_tasks_current_revision() {
    let mut snapshot = snapshot_with_child(7, 9);
    snapshot.tasks[0].status = SurfaceTaskStatus::Completed;
    snapshot.subagents[0].status = SurfaceSubagentStatus::Completed;
    let (binding, open) = super::resolve_child_open(&snapshot, "child", 3).unwrap();
    assert_eq!(
        binding,
        super::child_binding(&snapshot, "child", 3).unwrap()
    );
    assert_eq!(open, super::ChildOpen::Finished { revision: 7 });
}

#[test]
fn child_open_is_interactive_for_a_running_agent() {
    let snapshot = snapshot_with_child(7, 9);
    let (binding, open) = super::resolve_child_open(&snapshot, "child", 3).unwrap();
    assert_eq!(
        binding,
        super::child_binding(&snapshot, "child", 3).unwrap()
    );
    assert_eq!(open, super::ChildOpen::Interactive);
}

fn assert_child_open_refused(status: SurfaceSubagentStatus) {
    let mut snapshot = snapshot_with_child(7, 9);
    snapshot.subagents[0].status = status;
    assert_eq!(
        super::resolve_child_open(&snapshot, "child", 3).unwrap_err(),
        "the selected child is no longer running"
    );
}

#[test]
fn child_open_refuses_a_completed_agent_before_its_task_ends() {
    assert_child_open_refused(SurfaceSubagentStatus::Completed);
}

#[test]
fn child_open_refuses_a_failed_agent_before_its_task_ends() {
    assert_child_open_refused(SurfaceSubagentStatus::Failed);
}

#[test]
fn child_open_refuses_a_cancelled_agent_before_its_task_ends() {
    assert_child_open_refused(SurfaceSubagentStatus::Cancelled);
}

#[test]
fn child_open_refuses_a_blocked_agent_before_its_task_ends() {
    assert_child_open_refused(SurfaceSubagentStatus::Blocked);
}

#[test]
fn binding_identity_is_only_the_runtime_resolved_child_id() {
    let left = ChildBinding {
        child_thread_id: "child-a".to_string(),
    };
    let right = ChildBinding {
        child_thread_id: "child-a".to_string(),
    };
    assert_eq!(left, right);
}

#[test]
fn hosted_child_projection_sets_target_before_merging_child_tasks() {
    let (action_tx, _action_rx) = crossbeam_channel::unbounded();
    let mut state = AppState::new(
        action_tx,
        "test".to_string(),
        "mock".to_string(),
        "/tmp".to_string(),
    );
    let parent_task = task("parent-task", TaskType::Workflow);
    let child_task = task("child-task", TaskType::Subagent);
    state.apply_workflow_tasks_for_test(vec![parent_task.clone()]);

    let attachment = SessionAttachmentId::new(2);
    state.active_session_attachment = Some(attachment);
    let projection = SurfaceProjectionState {
        cursor: crate::surface_projection::test_surface_cursor(2),
        session_id: Some("child-session".to_string()),
        title: "Child".to_string(),
        usage_revision: 1,
        usage: UsageTotals::default(),
        context_revision: 1,
        context_used_tokens: 0,
        context_limit_tokens: 128_000,
        workflow_tasks: vec![child_task.clone()],
        current_goal: None,
        foreground_operation_id: None,
        recoverable_operation_id: None,
        goal_presentation: None,
        session_presentation: None,
        mcp_catalog: Default::default(),
    };
    let (root_tx, root_rx) = crossbeam_channel::unbounded();

    project_hosted_child_attached(
        child_task.id.clone(),
        &snapshot_with_child(1, 5),
        projection,
        super::HostedConversation {
            agent_lines: Default::default(),
            messages: Vec::new(),
            plan: None,
        },
        attachment,
        &root_tx,
        None,
    )
    .expect("project child");
    for index in 0..2 {
        let event = root_rx.recv().expect("hosted child event");
        if let Some(event) =
            accept_attached_tui_event(&mut state, event).expect("active attachment")
        {
            if index == 1 {
                assert!(matches!(
                    event,
                    super::TuiEvent::ConversationReprojected { .. }
                ));
            }
            state.update(event);
        }
    }

    assert_eq!(
        state.conversation_target(),
        &ConversationTarget::subagent(child_task.id.clone())
    );
    assert_eq!(
        state
            .background_workflow_tasks
            .iter()
            .map(|task| task.id.as_str())
            .collect::<Vec<_>>(),
        vec![parent_task.id.as_str()]
    );
    assert!(
        state
            .workflow_tasks()
            .iter()
            .any(|task| task.id == parent_task.id)
    );
    assert!(
        state
            .workflow_tasks()
            .iter()
            .any(|task| task.id == child_task.id)
    );
}

/// A thread of a runtime host standing in for a child kept in the
/// process: the bridge reads nothing but the thread's surface, and a turn
/// run here is an operation of that surface, as a delegated turn is.
struct ChildThread {
    config: orca_core::config::RunConfig,
    thread: orca_runtime::runtime_host::RuntimeThreadHandle,
    host: orca_runtime::runtime_host::RuntimeHost,
    home: crate::test_support::OrcaHomeGuard,
}

impl ChildThread {
    fn start() -> Self {
        Self::configured(|_| {})
    }

    fn configured(configure: impl FnOnce(&mut orca_core::config::RunConfig)) -> Self {
        Self::with_host(
            || orca_runtime::runtime_host::RuntimeHost::start().expect("runtime host"),
            configure,
        )
    }

    fn with_host(
        start_host: impl FnOnce() -> orca_runtime::runtime_host::RuntimeHost,
        configure: impl FnOnce(&mut orca_core::config::RunConfig),
    ) -> Self {
        let home = crate::test_support::isolate_orca_home();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(home.path().to_path_buf());
        config.history_mode = orca_core::config::HistoryMode::Record;
        configure(&mut config);
        let host = start_host();
        let thread = host
            .start_thread(config.clone(), "child")
            .expect("child thread");
        Self {
            config,
            thread,
            host,
            home,
        }
    }

    /// Attaches a bridge the way a focus does and lets it read.
    fn open_view(
        &self,
        control: &crate::operation_controller::TuiSurfaceTaskControl,
    ) -> (
        super::HostedChildEventBridge,
        SurfaceProjectionState,
        crossbeam_channel::Receiver<crate::protocol::TuiEvent>,
    ) {
        let (event_tx, events) = crossbeam_channel::unbounded();
        let (bridge, projection, _messages, _interactions) =
            super::HostedChildEventBridge::prepare(
                &self.thread,
                super::FocusedAgent {
                    task_id: "child".to_string(),
                    started_at_ms: None,
                },
                SessionAttachmentId::new(2),
                event_tx,
                control,
            )
            .expect("attach the child's view");
        bridge.start();
        (bridge, projection, events)
    }

    fn shutdown(self) {
        self.thread.shutdown().expect("child thread shutdown");
        self.host.shutdown().expect("host shutdown");
        drop(self.home);
    }
}

/// Runs one turn on `thread`'s surface through a client of its own: it is
/// reserved and then admitted there, as a delegated turn is. Returns once
/// the turn has ended.
fn run_child_turn(
    thread: &orca_runtime::runtime_host::RuntimeThreadHandle,
    config: orca_core::config::RunConfig,
    prompt: &str,
    event_tx: &crossbeam_channel::Sender<crate::protocol::TuiEvent>,
) {
    let status = child_turn_status(thread, config, prompt, event_tx);
    assert_eq!(
        status,
        "success",
        "child turn: {prompt}; terminal: {:?}",
        super::read_parent_snapshot(thread)
            .unwrap()
            .operation_history
            .last()
            .and_then(|op| op.terminal.as_ref())
    );
}

fn child_turn_status(
    thread: &orca_runtime::runtime_host::RuntimeThreadHandle,
    config: orca_core::config::RunConfig,
    prompt: &str,
    event_tx: &crossbeam_channel::Sender<crate::protocol::TuiEvent>,
) -> String {
    let request = orca_runtime::runtime_host::HostedTurnRequest::new(prompt);
    let control = crate::operation_controller::TuiSurfaceTaskControl::isolated_for_test();
    let outcome = crate::surface_actions::TuiSurfaceActions::new(thread.typed_surface())
        .run_turn(request, config, &control, event_tx)
        .expect("the child's turn");
    let crate::hosted_runtime::TuiHostedOperationOutcome::Turn { status } = outcome else {
        panic!("expected a turn")
    };
    status
}

pub(crate) fn with_streaming_main<T>(
    read: impl FnOnce(&super::RuntimeThreadHandle, SurfaceSnapshot) -> T,
) -> T {
    let main = ChildThread::start();
    let marker = main.home.path().join("release-streaming-main");
    let (sender, events) = crossbeam_channel::unbounded();
    let turn = {
        let thread = main.thread.clone();
        let config = main.config.clone();
        let prompt = format!("mock_stream_release_marker {}", marker.display());
        std::thread::spawn(move || run_child_turn(&thread, config, &prompt, &sender))
    };
    while !matches!(
        events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap(),
        crate::protocol::TuiEvent::MessageDelta(_)
    ) {}
    let snapshot = super::read_parent_snapshot(&main.thread).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        read(&main.thread, snapshot)
    }));
    std::fs::write(&marker, b"").unwrap();
    turn.join().unwrap();
    main.shutdown();
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

struct AgentVisit {
    view: crate::hosted_view::HostedView,
    control: super::TuiSurfaceTaskControl,
    events: crossbeam_channel::Receiver<super::TuiEvent>,
    state: AppState,
}

impl AgentVisit {
    fn new(parent: &ChildThread) -> Self {
        let (root, events) = crossbeam_channel::unbounded();
        let attachment = SessionAttachmentId::new(1);
        let view = crate::hosted_view::HostedView::new(
            parent.host.handle(),
            root.clone(),
            super::Arc::new(super::Mutex::new(super::AttachmentRouting::new(attachment))),
            root,
            attachment,
        );
        view.note_main_thread(&parent.thread);
        let control = super::TuiSurfaceTaskControl::isolated_for_test();
        control.bind_view(view.clone());
        let mut state = AppState::new(
            crossbeam_channel::unbounded().0,
            "test".into(),
            "mock".into(),
            "/tmp".into(),
        );
        state.active_session_attachment = Some(attachment);
        Self {
            view,
            control,
            events,
            state,
        }
    }

    fn apply(&mut self) {
        for event in self.events.try_iter() {
            if let Ok(Some(payload)) = accept_attached_tui_event(&mut self.state, event) {
                self.state.update(payload);
            }
        }
    }

    fn open(&mut self, row: &BackgroundTaskSummary) {
        self.view.handle(
            super::HostedChildAction::Focus {
                task_id: row.id.clone(),
                expected_revision: row.publication_revision.unwrap(),
            },
            &self.control,
        );
        self.apply();
        assert_eq!(
            self.state.conversation_target().task_id(),
            Some(row.id.as_str())
        );
    }

    fn assert_reopen_stays_in_conversation(&mut self, task_id: &str) {
        let (actions, sent) = crossbeam_channel::unbounded();
        assert!(crate::agent_workspace_actions::open_agent_task(
            &mut self.state,
            &actions,
            task_id,
        ));
        assert!(sent.is_empty());
        assert_eq!(self.state.conversation_target().task_id(), Some(task_id));
    }

    fn assert_finished(&mut self, main: &str) {
        use crate::transcript_state::ChatMessage;
        assert!(self.state.finished_child);
        assert!(
            matches!(self.state.transcript.messages.last(),Some(ChatMessage::System{text,..}) if text==super::READ_ONLY)
        );
        let frame = crate::test_support::frame_string(&mut self.state, 120, 40);
        assert_eq!(frame.matches(super::READ_ONLY).count(), 1, "{frame}");
        assert!(
            frame.contains(main) && !frame.contains("Esc interrupt"),
            "{frame}"
        );
    }
}

fn parent_with_kept_agents() -> ChildThread {
    let parent = ChildThread::configured(|config| {
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
        config.subagents.max_depth = 3;
    });
    parent.host.handle().keep_subagents_in_process();
    parent
}

struct HeldAgent {
    child_marker: ReleaseOnDrop,
    other_marker: ReleaseOnDrop,
    parent_marker: ReleaseOnDrop,
    parent: ChildThread,
    worker: Option<std::thread::JoinHandle<String>>,
}

impl HeldAgent {
    fn start(case: &str, batch: bool, idle: bool) -> Self {
        let parent = parent_with_kept_agents();
        let child_marker = parent.home.path().join("release-child");
        let other_marker = parent.home.path().join("release-sibling");
        let parent_marker = parent.home.path().join("release-main");
        let prompt = if batch {
            format!(
                "subagent batch async mock_stage3 {case} {}\nmock_second_child mock_stage3 {case} {}",
                child_marker.display(),
                other_marker.display()
            )
        } else if idle {
            format!(
                "mock_stage3_textless_parent {} mock_stage3 {case} {}",
                parent_marker.display(),
                child_marker.display()
            )
        } else {
            format!(
                "subagent async mock_stage3 {case} {}",
                child_marker.display()
            )
        };
        let mut test = Self {
            parent,
            child_marker: ReleaseOnDrop(child_marker),
            other_marker: ReleaseOnDrop(other_marker),
            parent_marker: ReleaseOnDrop(parent_marker),
            worker: None,
        };
        test.start_main(prompt);
        test.agents(if batch { 2 } else { 1 });
        test
    }

    fn start_main(&mut self, prompt: String) {
        let main = self.parent.thread.clone();
        let config = self.parent.config.clone();
        self.worker = Some(std::thread::spawn(move || {
            let (send, _events) = crossbeam_channel::unbounded();
            child_turn_status(&main, config, &prompt, &send)
        }));
    }

    fn agents(&self, count: usize) -> Vec<BackgroundTaskSummary> {
        wait_for_surface(&self.parent.thread, |snapshot| {
            let rows: Vec<_> = SurfaceProjectionState::from_surface_snapshot(snapshot)
                .workflow_tasks
                .into_iter()
                .filter(|row| {
                    row.status == TaskStatus::Running && row.subagent_child_thread_id.is_some()
                })
                .collect();
            (rows.len() == count).then_some(rows)
        })
    }

    fn child(&self, row: &BackgroundTaskSummary) -> super::RuntimeThreadHandle {
        self.parent
            .host
            .handle()
            .resolve_live_thread(row.subagent_child_thread_id.as_deref().unwrap())
            .unwrap()
    }

    fn finish_main(&mut self) {
        std::fs::write(&*self.parent_marker, b"").unwrap();
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}

struct ReleaseOnDrop(std::path::PathBuf);

impl std::ops::Deref for ReleaseOnDrop {
    type Target = std::path::Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.0, b"");
    }
}

pub(crate) fn with_bound_agent(
    exercise: impl FnOnce(
        super::TuiSurfaceTaskControl,
        crate::protocol::SubmissionTarget,
        super::RuntimeThreadHandle,
    ),
) {
    let mut test = HeldAgent::start("hold", false, false);
    let row = test.agents(1).pop().unwrap();
    let child = test.child(&row);
    let mut visit = AgentVisit::new(&test.parent);
    visit.open(&row);
    let target = visit.state.submission_target(false);
    assert!(matches!(
        target.destination,
        crate::protocol::MessageTarget::Agent { .. }
    ));
    exercise(visit.control.clone(), target, child);
    std::fs::write(&*test.child_marker, b"").unwrap();
    test.finish_main();
    drop(visit);
    test.parent.shutdown();
}

pub(crate) fn with_progressing_agent_view(
    exercise: impl FnOnce(&mut AppState, &BackgroundTaskSummary),
) {
    let mut test = HeldAgent::start("hold", false, false);
    let row = test.agents(1).pop().unwrap();
    let child = test.child(&row);
    let mut operation = wait_for_surface(&child, |snapshot| {
        (!snapshot.assistant_streams.is_empty()).then(|| {
            snapshot
                .foreground_operation
                .as_ref()
                .unwrap()
                .operation_id
                .clone()
        })
    });
    let mut visit = AgentVisit::new(&test.parent);
    visit.open(&row);
    let mut revision = agent_row(&test.parent).publication_revision.unwrap();
    let mut release = ReleaseOnDrop(test.child_marker.to_path_buf());
    for turn in 2..=3 {
        let next = ReleaseOnDrop(test.parent.home.path().join(format!("hold-{turn}")));
        let prompt = format!("mock_stage3 second {}", next.display());
        add_to_queue(&child, &prompt);
        std::fs::write(&*release, b"").unwrap();
        operation = wait_for_surface(&child, |snapshot| {
            let current = &snapshot.foreground_operation.as_ref()?.operation_id;
            (current != &operation
                && snapshot
                    .assistant_streams
                    .iter()
                    .any(|stream| stream.text.as_str().contains("stage3 started second")))
            .then(|| current.clone())
        });
        let tasks = wait_for_surface(&test.parent.thread, |snapshot| {
            let tasks = crate::surface_projection::workflow_task_summaries(snapshot);
            tasks
                .iter()
                .any(|task| {
                    task.id == row.id
                        && task.status.is_active()
                        && task.subagent_child_thread_id == row.subagent_child_thread_id
                        && task.publication_revision > Some(revision)
                })
                .then_some(tasks)
        });
        revision = tasks
            .iter()
            .find(|task| task.id == row.id)
            .unwrap()
            .publication_revision
            .unwrap();
        visit
            .state
            .update(super::TuiEvent::BackgroundTasksUpdated(tasks));
        release = next;
    }
    let current = visit
        .state
        .workflow_tasks()
        .iter()
        .find(|task| task.id == row.id)
        .unwrap()
        .clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        exercise(&mut visit.state, &current);
    }));
    drop(release);
    test.finish_main();
    drop(visit);
    test.parent.shutdown();
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

fn wait_for_surface<T>(
    thread: &super::RuntimeThreadHandle,
    mut check: impl FnMut(&super::SurfaceSnapshot) -> Option<T>,
) -> T {
    use orca_runtime::surface::{
        AttachResult, FreshAttachRequest, SurfaceAttachmentRole, SurfaceCapability,
    };
    let surface = thread.surface();
    let AttachResult::FreshAttached { attachment } = surface.attach_fresh(FreshAttachRequest {
        request_id: super::SurfaceRequestId::new(),
        role: SurfaceAttachmentRole::Tui,
        requested_capabilities: [SurfaceCapability::ReadSnapshot].into(),
        interaction_capabilities: Default::default(),
    }) else {
        panic!("attach surface witness")
    };
    let mut subscription = surface
        .claim_subscription(&attachment.subscription)
        .unwrap();
    let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
    let result = loop {
        if let Some(value) = check(&super::read_parent_snapshot(thread).unwrap()) {
            break value;
        }
        assert!(
            subscription
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .is_some(),
            "missing surface effect on {}: {:?}",
            thread.thread_id(),
            thread
                .task_registry()
                .list()
                .iter()
                .map(|task| (&task.description, &task.status, &task.error))
                .collect::<Vec<_>>()
        );
    };
    super::detach_child_surface(&surface, &attachment.client);
    result
}

fn wait_for_queue(
    thread: &super::RuntimeThreadHandle,
    predicate: impl Fn(&orca_runtime::prompt_queue::PromptQueueSnapshot) -> bool,
) -> orca_runtime::prompt_queue::PromptQueueSnapshot {
    let mut watch = thread.subscribe_prompt_queue();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(super::Duration::from_secs(5), watch.wait_for(predicate))
                .await
                .expect("missing queue revision")
                .expect("queue watch closed")
                .clone()
        })
}

fn queue(
    thread: &super::RuntimeThreadHandle,
) -> orca_runtime::prompt_queue::PromptQueueSnapshot {
    thread
        .prompt_queue(orca_runtime::prompt_queue::PromptQueueAction::List)
        .unwrap()
}

fn enter(
    visit: &mut AgentVisit,
    actions: &crossbeam_channel::Sender<crate::protocol::UserAction>,
    prompt: &str,
    idle: bool,
    now: bool,
) {
    use crate::{composer_textarea::make_textarea_with_text, theme::Theme, vim::VimState};
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = VimState::new(false);
    let mut textarea = make_textarea_with_text(prompt, &vim, &theme);
    if idle {
        let mut config = crate::test_support::test_run_config();
        let shared = super::Arc::new(super::Mutex::new(config.clone()));
        assert!(crate::idle_submit_actions::handle_idle_submit(
            &mut textarea,
            &mut vim,
            &theme,
            &mut visit.state,
            &mut config,
            &shared,
            actions,
            None
        ));
    } else if now {
        assert!(crate::queued_input_actions::submit_composer_follow_up_now(
            &mut visit.state,
            actions,
            &mut textarea,
            &mut vim,
            &theme
        ));
    } else {
        assert!(
            crate::queued_input_actions::enqueue_composer_follow_up_to_runtime(
                &mut visit.state,
                actions,
                &mut textarea,
                &mut vim,
                &theme
            )
        );
    }
}

fn count_user(state: &AppState, prompt: &str) -> usize {
    state.transcript.messages.iter().filter(|row| matches!(row, crate::transcript_state::ChatMessage::User(text) if text == prompt)).count()
}

fn apply_until_child_queue(
    visit: &mut AgentVisit,
    expected: &orca_runtime::prompt_queue::PromptQueueSnapshot,
) {
    let deadline = std::time::Instant::now() + super::Duration::from_secs(5);
    while visit.state.child_queue.snapshot() != expected {
        let event = visit
            .events
            .recv_deadline(deadline)
            .expect("child queue observation");
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
            visit.state.update(payload);
        }
    }
}

fn add_to_queue(thread: &super::RuntimeThreadHandle, text: &str) {
    thread
        .prompt_queue(orca_runtime::prompt_queue::PromptQueueAction::Add { input: text.into() })
        .unwrap();
}

const CONVERSATION_STOP: &str = "the person using Risso stopped this subagent from its conversation; it was not stopped by you and it did not fail. Do not start it again unless they ask.";

fn type_stop(
    visit: &mut AgentVisit,
    actions: &crossbeam_channel::Sender<crate::protocol::UserAction>,
) {
    use crate::{composer_textarea::make_textarea_with_text, theme::Theme, vim::VimState};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = VimState::new(false);
    let mut textarea = make_textarea_with_text("/stop", &vim, &theme);
    let mut config = crate::test_support::test_run_config();
    let shared = super::Arc::new(super::Mutex::new(config.clone()));
    if visit.state.status == crate::types::AppStatus::Running {
        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(crate::queued_input_actions::handle_running_key(
            &Event::Key(key),
            &key,
            &mut visit.state,
            &mut config,
            &shared,
            actions,
            &mut textarea,
            &mut vim,
            &theme,
        ));
    } else {
        assert!(crate::idle_submit_actions::handle_idle_submit(
            &mut textarea,
            &mut vim,
            &theme,
            &mut visit.state,
            &mut config,
            &shared,
            actions,
            None,
        ));
    }
}

fn check_conversation_stop(main_idle: bool) {
    use crate::protocol::{TuiEvent, UserAction};
    use orca_core::conversation::Message;
    use orca_runtime::prompt_queue::QueueCloseReason;

    let mut test = HeldAgent::start("hold", !main_idle, main_idle);
    let rows = test.agents(if main_idle { 1 } else { 2 });
    let a = rows
        .iter()
        .find(|row| row.description.contains("release-child"))
        .unwrap();
    let sibling = rows.iter().find(|row| row.id != a.id);
    let child = test.child(a);
    wait_for_surface(&child, |snapshot| {
        (!snapshot.assistant_streams.is_empty()).then_some(())
    });
    let second = ReleaseOnDrop(test.parent.home.path().join("release-second"));
    if main_idle {
        add_to_queue(&child, &format!("mock_stage3 second {}", second.display()));
        test.finish_main();
        assert!(!test.parent.thread.is_busy());
        std::fs::write(&*test.child_marker, b"").unwrap();
        wait_for_surface(&child, |snapshot| {
            snapshot
                .assistant_streams
                .iter()
                .any(|stream| stream.text.as_str().contains("stage3 started second"))
                .then_some(())
        });
    }
    let before = queue(&test.parent.thread);
    let mut visit = AgentVisit::new(&test.parent);
    visit.open(a);
    let target = visit.state.submission_target(false);
    visit
        .view
        .send_to_agent(
            &target,
            UserAction::QueuePrompt {
                target: target.clone(),
                prompt: "unsent child draft".into(),
                bindings: Default::default(),
                images: Vec::new(),
            },
        )
        .unwrap_or_else(|refused| panic!("{}", refused.message));
    visit.state.agent_dock_selected_task_id = sibling.map(|row| row.id.clone());
    let (accepted, source) = crossbeam_channel::unbounded();
    let (send, events) = crossbeam_channel::unbounded();
    let (mut dispatcher, _commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        send,
        visit.control.clone(),
        8,
        8,
    )
    .unwrap();
    let (key_tx, key_rx) = crossbeam_channel::unbounded();
    type_stop(&mut visit, &key_tx);
    let stop = key_rx
        .try_recv()
        .expect("Enter must emit the accepted stop intent");
    assert!(matches!(&stop, UserAction::StopTask { .. }), "{stop:?}");
    assert!(key_rx.try_recv().is_err());
    accepted.send(stop).unwrap();
    let deadline = std::time::Instant::now() + super::Duration::from_secs(30);
    loop {
        match events.recv_deadline(deadline).expect("stop notice") {
            TuiEvent::Notice(line) if line.starts_with("Stopping ") => break,
            TuiEvent::Error(message)
            | TuiEvent::OperationRejected(message)
            | TuiEvent::CommandRefused { text: message, .. } => panic!("stop failed: {message}"),
            _ => {}
        }
    }

    let closed = wait_for_queue(&child, |snapshot| snapshot.closed.is_some());
    assert_eq!(
        closed.closed.as_ref().unwrap().reason,
        QueueCloseReason::Stopped
    );
    assert_eq!(
        closed
            .items
            .iter()
            .map(|item| item.input.text.as_str())
            .collect::<Vec<_>>(),
        ["unsent child draft"]
    );
    assert_eq!(queue(&test.parent.thread), before);
    if let Some(sibling) = sibling {
        assert!(test.parent.thread.is_busy());
        let record = test.parent.thread.task_registry().get(&sibling.id).unwrap();
        assert_eq!(record.status, TaskStatus::Running);
        assert!(!record.stop_requested);
    }
    let finished = wait_for_surface(&test.parent.thread, |snapshot| {
        SurfaceProjectionState::from_surface_snapshot(snapshot)
            .workflow_tasks
            .into_iter()
            .find(|task| task.id == a.id && task.status == TaskStatus::Stopped)
    });
    assert_eq!(
        test.parent
            .thread
            .task_registry()
            .get(&a.id)
            .unwrap()
            .result
            .as_deref(),
        Some(CONVERSATION_STOP)
    );
    let saved_child =
        orca_runtime::thread_store::load_session(child.session_id().unwrap()).unwrap();
    assert!(
        !saved_child.messages.iter().any(
            |message| matches!(message, Message::User { content, .. } if content == "/stop")
        )
    );

    let theme = crate::theme::Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = crate::vim::VimState::new(false);
    let mut textarea =
        crate::composer_textarea::make_textarea_with_text("new draft", &vim, &theme);
    let pending = crate::bridge::PendingWorkflowNotifications::new();
    let mut presentation = crate::terminal_presentation::TerminalPresentation::new(
        false,
        crate::terminal_presentation::TerminalPresentationProfile {
            osc9_supported: false,
            tmux_passthrough: false,
        },
    );
    let deadline = std::time::Instant::now() + super::Duration::from_secs(5);
    let delivery = loop {
        let event = visit
            .events
            .recv_deadline(deadline)
            .expect("unsent messages returned");
        if matches!(&event, TuiEvent::QueuedMessagesReturned { task_id, .. } if task_id == &a.id)
        {
            break event;
        }
        if let Ok(Some(event)) = accept_attached_tui_event(&mut visit.state, event) {
            visit.state.update(event);
        }
    };
    for event in [delivery.clone(), delivery] {
        crate::runtime_event_actions::handle_runtime_event(
            event,
            &mut visit.state,
            &key_tx,
            &pending,
            &mut textarea,
            &mut vim,
            &theme,
            &mut presentation,
        );
    }
    assert_eq!(
        crate::composer_textarea::textarea_text(&textarea),
        "new draft\n\nunsent child draft"
    );
    assert_eq!(visit.state.transcript.messages.iter().filter(|message| matches!(message,
        crate::transcript_state::ChatMessage::System { text, .. } if text.ends_with("came back to the composer.")
    )).count(), 1);
    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    visit.apply();
    visit.open(&finished);
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(
        frame.contains(super::READ_ONLY) && !frame.contains(" · /stop"),
        "{frame}"
    );
    if sibling.is_some() {
        std::fs::write(&*test.other_marker, b"").unwrap();
    }
    test.finish_main();
    if main_idle {
        test.start_main("show me the delegated result".into());
        test.finish_main();
    }
    let saved_main =
        orca_runtime::thread_store::load_session(test.parent.thread.session_id().unwrap())
            .unwrap();
    assert!(
        !saved_main.messages.iter().any(
            |message| matches!(message, Message::User { content, .. } if content == "/stop")
        )
    );
    let notices: Vec<_> = saved_main
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::System { content, .. }
                if content.starts_with("<task-notification>") && content.contains(&a.id) =>
            {
                Some(content)
            }
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0].contains(CONVERSATION_STOP)
            && !notices[0].contains("child agent's own report"),
        "{notices:?}"
    );
    dispatcher.shutdown().unwrap();
    drop(visit);
    test.parent.shutdown();
}

#[test]
fn stop_in_a_running_agents_view_stops_that_agent() {
    check_conversation_stop(false);
}

#[test]
fn stop_in_an_agents_view_stops_a_draining_child_while_main_is_idle() {
    check_conversation_stop(true);
}

#[test]
fn a_conversation_stop_rereads_the_task_when_its_record_ends_before_the_surface() {
    use crate::surface_client::{TaskStopError, stop_task};
    use orca_runtime::surface::{StopOrigin, SurfaceTaskStatus};

    let mut test = HeldAgent::start("hold", false, false);
    let row = test.agents(1).pop().unwrap();
    let parent = &test.parent.thread;
    wait_for_surface(parent, |snapshot| {
        snapshot
            .subagents
            .iter()
            .any(|agent| agent.task_id.as_str() == row.id && agent.revision.get() >= 4)
            .then_some(())
    });
    // Settle the record while the held provider stream keeps the parent's row running.
    parent
        .task_registry()
        .stop(&row.id, "record settled".into())
        .unwrap();
    let snapshot = super::read_parent_snapshot(parent).unwrap();
    assert!(snapshot.tasks.iter().any(|task| {
        task.task_id.as_str() == row.id && task.status == SurfaceTaskStatus::Running
    }));
    let label = crate::background_tasks::task_notice_label(
        &SurfaceProjectionState::from_surface_snapshot(&snapshot).workflow_tasks,
        &row.id,
    );
    let (send, _events) = crossbeam_channel::unbounded();
    let result = stop_task(
        &parent.typed_surface(),
        &row.id,
        StopOrigin::AgentConversation,
        &super::TuiSurfaceTaskControl::isolated_for_test(),
        &send,
    );
    std::fs::write(&*test.child_marker, b"").unwrap();
    test.finish_main();
    test.parent.shutdown();

    assert_eq!(
        result.err(),
        Some(TaskStopError::RowKeptChanging(format!(
            "Could not stop {label}. Run /stop again."
        )))
    );
}

#[test]
fn a_stale_conversation_stop_stops_nothing() {
    use crate::protocol::{TuiEvent, UserAction};
    let mut test = HeldAgent::start("hold", true, false);
    let rows = test.agents(2);
    let mut visit = AgentVisit::new(&test.parent);
    visit.open(&rows[0]);
    let (held_tx, held_rx) = crossbeam_channel::unbounded();
    type_stop(&mut visit, &held_tx);
    let held = held_rx.try_recv().expect("the stamped stop");
    visit.open(&rows[1]);
    let (actions, source) = crossbeam_channel::unbounded();
    let (send, events) = crossbeam_channel::unbounded();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        send,
        visit.control.clone(),
        8,
        8,
    )
    .unwrap();
    actions.send(held.clone()).unwrap();
    actions
        .send(UserAction::OpenToolImages {
            call_id: "barrier".into(),
        })
        .unwrap();
    commands
        .recv_timeout(super::Duration::from_secs(5))
        .unwrap();
    assert!(
        matches!(events.try_recv().unwrap(), TuiEvent::CommandRefused { text, .. } if text == "the conversation is unavailable")
    );
    let registry = test.parent.thread.task_registry();
    for row in &rows {
        let record = registry.get(&row.id).unwrap();
        assert_eq!(record.status, TaskStatus::Running);
        assert!(!record.stop_requested);
    }
    for marker in [&test.child_marker, &test.other_marker] {
        std::fs::write(&**marker, b"").unwrap();
    }
    test.finish_main();
    actions.send(held).unwrap();
    assert!(
        matches!(events.recv_timeout(super::Duration::from_secs(5)).unwrap(), TuiEvent::CommandRefused { text, .. } if text == "the conversation is unavailable")
    );
    assert!(
        rows.iter()
            .all(|row| registry.get(&row.id).unwrap().status == TaskStatus::Completed)
    );
    dispatcher.shutdown().unwrap();
    drop(visit);
    test.parent.shutdown();
}

#[test]
fn stop_is_offered_only_in_a_running_agents_view() {
    let mut test = HeldAgent::start("hold", false, false);
    let row = test.agents(1).pop().unwrap();
    let mut visit = AgentVisit::new(&test.parent);
    let (actions, accepted) = crossbeam_channel::unbounded();
    let theme = crate::theme::Theme::named(orca_core::config::ThemeName::Dark);
    let vim = crate::vim::VimState::new(false);
    let textarea = crate::composer_textarea::make_textarea_with_text("/st", &vim, &theme);
    let expect_offer = |state: &mut AppState, expected| {
        crate::slash_menu_actions::update_slash_menu(&textarea, state, &test.parent.config);
        let offered = state
            .slash_menu
            .as_ref()
            .into_iter()
            .flat_map(|menu| &menu.items)
            .any(|item| item.command == "/stop" && item.description == "Stop this agent");
        assert_eq!(offered, expected);
    };
    expect_offer(&mut visit.state, false);
    type_stop(&mut visit, &actions);
    assert!(
        matches!(visit.state.transcript.messages.last(), Some(crate::transcript_state::ChatMessage::Diagnostic(line)) if line.detail() == "unknown slash command `/stop`. Type / to view available commands.")
    );
    assert!(accepted.try_recv().is_err());
    visit.state.side_conversation_visible = true;
    expect_offer(&mut visit.state, false);
    visit.state.side_conversation_visible = false;
    visit.open(&row);
    expect_offer(&mut visit.state, true);
    visit.state.finished_child = true;
    expect_offer(&mut visit.state, false);
    let before = visit.state.transcript.messages.len();
    type_stop(&mut visit, &actions);
    assert!(visit.state.transcript.messages[before..].iter().any(|message| matches!(message,
        crate::transcript_state::ChatMessage::System { text, .. } if text == super::READ_ONLY
    )));
    assert!(accepted.try_recv().is_err());
    std::fs::write(&*test.child_marker, b"").unwrap();
    test.finish_main();
    drop(visit);
    test.parent.shutdown();
}

#[test]
fn a_stopped_agents_unsent_messages_come_back_once() {
    use crate::composer_images::ComposerImageState;
    use crate::composer_textarea::{make_textarea_with_text, textarea_text};
    use crate::protocol::{TuiEvent, UserAction};
    use crate::terminal_presentation::{TerminalPresentation, TerminalPresentationProfile};
    use crate::theme::Theme;
    use crate::transcript_state::ChatMessage;
    use crate::vim::VimState;
    use orca_core::conversation::{ImageDetail, ImageInput, ImageSource};
    use orca_runtime::mentions::{
        MentionBinding, MentionBindings, MentionFileKind, MentionTarget,
    };
    use orca_runtime::prompt_queue::QueueCloseReason;

    for (off_screen, reason) in [
        (false, QueueCloseReason::Stopped),
        (true, QueueCloseReason::Stopped),
        (true, QueueCloseReason::Failed),
        (true, QueueCloseReason::Finished),
    ] {
        let mut test = HeldAgent::start("hold", false, false);
        let row = test.agents(1).pop().unwrap();
        let child = test.child(&row);
        let mut visit = AgentVisit::new(&test.parent);
        visit.open(&row);
        let target = visit.state.submission_target(false);
        let label = row.name.as_deref().unwrap_or(&row.description);
        let notice = format!("Messages queued for {label} came back to the composer.");
        let returned = if reason == QueueCloseReason::Finished {
            Vec::new()
        } else {
            vec!["@missing.txt", "@second.txt"]
        };
        let mut expected_images = Vec::new();
        for text in &returned {
            let image = ImageInput {
                source: ImageSource::Url {
                    url: format!("https://example.com/{text}.png"),
                },
                detail: ImageDetail::High,
            };
            let (_, images) = ComposerImageState::attach_inputs(text, vec![image.clone()]);
            expected_images.push(image);
            let bindings = MentionBindings::from_bindings(
                text,
                vec![MentionBinding {
                    start: 0,
                    end: text.len(),
                    visible: (*text).into(),
                    target: MentionTarget::File {
                        root: test.parent.home.path().to_path_buf(),
                        path: text[1..].into(),
                        kind: MentionFileKind::File,
                    },
                }],
            );
            visit
                .view
                .send_to_agent(
                    &target,
                    UserAction::QueuePrompt {
                        target: target.clone(),
                        prompt: (*text).into(),
                        bindings,
                        images,
                    },
                )
                .unwrap_or_else(|refused| panic!("{}", refused.message));
        }
        if reason == QueueCloseReason::Finished {
            visit
                .view
                .send_to_agent(
                    &target,
                    UserAction::QueuePrompt {
                        target: target.clone(),
                        prompt: "mock_stage3 final".into(),
                        bindings: Default::default(),
                        images: Vec::new(),
                    },
                )
                .unwrap_or_else(|refused| panic!("{}", refused.message));
        }
        if off_screen {
            visit
                .view
                .handle(super::HostedChildAction::Return, &visit.control);
            visit.apply();
            assert!(visit.state.conversation_target().task_id().is_none());
        }
        let (actions, sent) = crossbeam_channel::unbounded();
        let theme = Theme::named(orca_core::config::ThemeName::Dark);
        let mut vim = VimState::new(false);
        let draft = if off_screen { "newer draft" } else { "" };
        let mut textarea = make_textarea_with_text(draft, &vim, &theme);
        let mut presentation = TerminalPresentation::new(
            false,
            TerminalPresentationProfile {
                osc9_supported: false,
                tmux_passthrough: false,
            },
        );
        let pending = crate::bridge::PendingWorkflowNotifications::new();

        if reason == QueueCloseReason::Stopped {
            visit
                .control
                .stop_background_task(
                    &row.id,
                    orca_runtime::surface::StopOrigin::AgentsPanel,
                    None,
                    &visit.view.main_sender(),
                )
                .unwrap()
                .unwrap();
        } else {
            std::fs::write(&*test.child_marker, b"").unwrap();
        }
        let snapshot = wait_for_queue(&child, |snapshot| snapshot.closed.is_some());
        assert_eq!(snapshot.closed.as_ref().unwrap().reason, reason);
        assert_eq!(
            snapshot
                .items
                .iter()
                .map(|item| item.input.text.as_str())
                .collect::<Vec<_>>(),
            returned
        );
        test.finish_main();
        let final_row = wait_for_surface(&test.parent.thread, |snapshot| {
            crate::surface_projection::workflow_task_summaries(snapshot)
                .into_iter()
                .find(|task| task.id == row.id && !task.status.is_active())
        });
        let apply = |event,
                     state: &mut AppState,
                     textarea: &mut ratatui_textarea::TextArea,
                     vim: &mut VimState,
                     presentation: &mut TerminalPresentation| {
            if let Ok(Some(event)) = accept_attached_tui_event(state, event) {
                crate::runtime_event_actions::handle_runtime_event(
                    event,
                    state,
                    &actions,
                    &pending,
                    textarea,
                    vim,
                    &theme,
                    presentation,
                );
            }
        };
        if reason == QueueCloseReason::Finished {
            for event in visit.events.try_iter() {
                apply(
                    event,
                    &mut visit.state,
                    &mut textarea,
                    &mut vim,
                    &mut presentation,
                );
            }
            assert_eq!(textarea_text(&textarea), draft);
            assert!(visit.state.transcript.messages.iter().all(
                |row| !matches!(row, ChatMessage::System { text, .. } if text == &notice)
            ));
        } else {
            let deadline = std::time::Instant::now() + super::Duration::from_secs(5);
            let is_notice = |row: &ChatMessage| matches!(row, ChatMessage::System { text, .. } if text == &notice);
            let mut delivery = None;
            while !visit.state.transcript.messages.iter().any(is_notice) {
                let event = visit.events.recv_deadline(deadline).unwrap_or_else(|_| panic!("closed {reason:?} queue did not return its entries (off screen: {off_screen})"));
                if matches!(event, TuiEvent::QueuedMessagesReturned { ref task_id, .. } if task_id == &row.id)
                {
                    delivery = Some(event.clone());
                }
                apply(
                    event,
                    &mut visit.state,
                    &mut textarea,
                    &mut vim,
                    &mut presentation,
                );
            }
            let delivery = delivery.expect("live close delivery for this task");
            let rebuilt = TuiEvent::ConversationReprojected {
                agent_lines: Default::default(),
                messages: Vec::new(),
                plan: None,
            };
            for event in [rebuilt, delivery.clone()] {
                apply(
                    event,
                    &mut visit.state,
                    &mut textarea,
                    &mut vim,
                    &mut presentation,
                );
            }
            let expected = if off_screen {
                "newer draft\n\n@missing.txt [Image #1] \n\n@second.txt [Image #2] "
            } else {
                "@missing.txt [Image #1] \n\n@second.txt [Image #2] "
            };
            assert_eq!(textarea_text(&textarea), expected);
            assert_eq!(
                ComposerImageState::image_inputs(
                    &visit.state.composer_images.attachments_for_text(expected)
                ),
                expected_images
            );
            assert_eq!(
                visit
                    .state
                    .mention_bindings
                    .bindings()
                    .iter()
                    .map(|binding| binding.start)
                    .collect::<Vec<_>>(),
                vec![
                    expected.find("@missing").unwrap(),
                    expected.find("@second").unwrap()
                ]
            );
            assert_eq!(
                visit
                    .state
                    .transcript
                    .messages
                    .iter()
                    .filter(|row| is_notice(row))
                    .count(),
                1
            );
            assert_eq!(
                visit.state.conversation_target().task_id().is_none(),
                off_screen
            );
            visit.open(&final_row);
            apply(
                delivery,
                &mut visit.state,
                &mut textarea,
                &mut vim,
                &mut presentation,
            );
            assert_eq!(textarea_text(&textarea), expected);
        }
        let before_reopen = textarea_text(&textarea);
        visit.open(&final_row);
        assert!(visit.state.finished_child);
        apply(
            TuiEvent::FinishedChildProjection {
                task_id: final_row.id,
                main_status: super::SideParentStatus::Idle,
                projection: None,
                closed_queue: Some(snapshot),
            },
            &mut visit.state,
            &mut textarea,
            &mut vim,
            &mut presentation,
        );
        assert_eq!(textarea_text(&textarea), before_reopen);
        assert!(sent.is_empty());
        drop(visit);
        test.parent.shutdown();
    }
}

#[test]
fn an_agents_queued_messages_are_listed_in_its_view() {
    let mut test = HeldAgent::start("hold", false, false);
    let row = test.agents(1).pop().unwrap();
    let child = test.child(&row);
    let mut visit = AgentVisit::new(&test.parent);
    crate::hosted_session::announce_runtime_ready(
        &test.parent.thread,
        &visit.view.main_sender(),
        &visit.control,
    );
    add_to_queue(&test.parent.thread, "main only");
    visit.open(&row);
    let (actions, source) = crossbeam_channel::unbounded();
    for text in ["mock_stage3 first for A", "mock_stage3 latest for A"] {
        enter(&mut visit, &actions, text, false, false);
        visit
            .view
            .send_to_agent(
                &visit.state.submission_target(false),
                source.try_recv().unwrap(),
            )
            .unwrap_or_else(|refused| panic!("{}", refused.message));
    }
    let expected = queue(&child);
    apply_until_child_queue(&mut visit, &expected);
    let check_child = |state: &mut AppState| {
        let frame = crate::test_support::frame_string(state, 120, 40);
        let first = frame
            .find("↳ mock_stage3 first for A")
            .unwrap_or_else(|| panic!("missing first queue row:\n{frame}"));
        let latest = frame
            .find("↳ mock_stage3 latest for A")
            .unwrap_or_else(|| panic!("missing latest queue row:\n{frame}"));
        assert!(frame.contains("Queued 2") && first < latest, "{frame}");
        assert!(!frame.contains("main only"), "{frame}");
        assert!(
            frame
                .lines()
                .position(|line| line.contains("↳ mock_stage3 latest for A"))
                .unwrap()
                < usize::from(state.viewport.input_area.unwrap().y)
        );
    };
    check_child(&mut visit.state);

    add_to_queue(&test.parent.thread, "main while hidden");
    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    visit.apply();
    let main = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(
        main.contains("↳ main only") && main.contains("↳ main while hidden"),
        "{main}"
    );
    assert!(!main.contains("for A"), "{main}");

    visit.open(&row);
    apply_until_child_queue(&mut visit, &expected);
    check_child(&mut visit.state);
    std::fs::write(&*test.child_marker, b"").unwrap();
    test.finish_main();
    drop(visit);
    test.parent.shutdown();
}

#[test]
fn editing_an_agents_queued_message_edits_its_queue() {
    use crate::composer_textarea::{make_textarea, textarea_text};
    use crate::terminal_presentation::{TerminalPresentation, TerminalPresentationProfile};
    use orca_runtime::prompt_queue::PromptQueueAction;

    let mut test = HeldAgent::start("hold", false, false);
    let row = test.agents(1).pop().unwrap();
    let child = test.child(&row);
    add_to_queue(&test.parent.thread, "main only");
    for text in ["mock_stage3 first for A", "mock_stage3 latest for A"] {
        add_to_queue(&child, text);
    }
    let main = queue(&test.parent.thread);
    let mut visit = AgentVisit::new(&test.parent);
    visit.open(&row);
    let (actions, source) = crossbeam_channel::unbounded();
    let theme = crate::theme::Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = crate::vim::VimState::new(false);
    let mut textarea = make_textarea(&vim, &theme);
    let mut config = crate::test_support::test_run_config();
    let shared = super::Arc::new(super::Mutex::new(config.clone()));
    let mut presentation =
        TerminalPresentation::new(false, TerminalPresentationProfile::from_env());
    let pending = crate::bridge::PendingWorkflowNotifications::new();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        visit.view.main_sender(),
        visit.control.clone(),
        1,
        1,
    )
    .unwrap();
    let (edit_tx, edits) = crossbeam_channel::unbounded();
    for conflict in [false, true] {
        let before = queue(&child);
        apply_until_child_queue(&mut visit, &before);
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let key = KeyEvent::new(KeyCode::Up, KeyModifiers::ALT);
        assert!(crate::queued_input_actions::handle_running_key(
            &Event::Key(key),
            &key,
            &mut visit.state,
            &mut config,
            &shared,
            &edit_tx,
            &mut textarea,
            &mut vim,
            &theme,
        ));
        let action = edits
            .try_recv()
            .expect("Alt+Up should delete from the child queue");
        let latest = before.items.last().unwrap();
        assert!(matches!(&action,
            crate::protocol::UserAction::PromptQueueControl(
                PromptQueueAction::Delete { expected_revision, id }, target
            ) if *expected_revision == before.revision && id == &latest.id
                && target == &visit.state.submission_target(false)
        ));
        let conflict_message = if conflict {
            add_to_queue(&child, "mock_stage3 arrived during edit");
            Some(format!(
                "prompt queue revision conflict; current revision is {}",
                queue(&child).revision.get()
            ))
        } else {
            None
        };
        actions.send(action).unwrap();
        let deadline = std::time::Instant::now() + super::Duration::from_secs(5);
        while textarea_text(&textarea) != latest.input.text {
            let event = visit
                .events
                .recv_deadline(deadline)
                .expect("child queue edit receipt");
            if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
                crate::runtime_event_actions::handle_runtime_event(
                    payload,
                    &mut visit.state,
                    &actions,
                    &pending,
                    &mut textarea,
                    &mut vim,
                    &theme,
                    &mut presentation,
                );
            }
        }
        let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
        assert!(frame.contains("↳ mock_stage3 first for A"), "{frame}");
        assert_eq!(
            queue(&child).items.iter().any(|item| item.id == latest.id),
            conflict
        );
        if let Some(message) = conflict_message {
            assert!(frame.contains(&message), "{frame}");
            assert!(
                frame.contains("↳ mock_stage3 arrived during edit"),
                "{frame}"
            );
        } else {
            assert!(!frame.contains("↳ mock_stage3 latest for A"), "{frame}");
        }
        assert_eq!(visit.state.status, crate::types::AppStatus::Running);
        assert_eq!(queue(&test.parent.thread), main);
        assert!(commands.is_empty());
    }
    std::fs::write(&*test.child_marker, b"").unwrap();
    test.finish_main();
    dispatcher.shutdown().unwrap();
    drop(visit);
    test.parent.shutdown();
}

#[test]
fn the_queue_rows_follow_the_conversation_on_screen_after_a_rebuild() {
    let mut test = HeldAgent::start("hold", true, false);
    let rows = test.agents(2);
    let (a, b) = (&rows[0], &rows[1]);
    let (child_a, child_b) = (test.child(a), test.child(b));
    add_to_queue(&child_a, "mock_stage3 only A");
    add_to_queue(&child_a, "mock_stage3 late A");
    add_to_queue(&child_b, "mock_stage3 only B");
    let mut visit = AgentVisit::new(&test.parent);
    let open = |row: &BackgroundTaskSummary| super::HostedChildAction::Focus {
        task_id: row.id.clone(),
        expected_revision: row.publication_revision.unwrap(),
    };
    visit.view.handle(open(a), &visit.control);
    let deadline = std::time::Instant::now() + super::Duration::from_secs(5);
    let mut reset_seen = false;
    let a_update = loop {
        let event = visit
            .events
            .recv_deadline(deadline)
            .expect("child reset and queue");
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
            if matches!(&payload, super::TuiEvent::ChildProjectionReset { task_id, .. } if task_id == &a.id)
            {
                reset_seen = true;
            }
            if matches!(&payload, super::TuiEvent::ChildQueueUpdated { .. }) {
                assert!(reset_seen, "queue arrived before the projection reset");
                visit.state.update(payload.clone());
                break payload;
            }
            visit.state.update(payload);
        }
    };
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(
        frame.contains("↳ mock_stage3 only A") && frame.contains("↳ mock_stage3 late A"),
        "{frame}"
    );
    let super::TuiEvent::ChildQueueUpdated {
        thread_id,
        attachment,
        snapshot,
        ..
    } = &a_update
    else {
        unreachable!("captured the first queue update");
    };
    let newer = {
        add_to_queue(&child_a, "mock_stage3 newest A");
        let snapshot = queue(&child_a);
        apply_until_child_queue(&mut visit, &snapshot);
        snapshot
    };
    let projection = SurfaceProjectionState::from_surface_snapshot(
        &super::read_parent_snapshot(&child_a).unwrap(),
    );
    // Simulate the reset from the gap recovery path, followed by an old
    // observation and then the reader's current snapshot.
    visit.state.update(super::TuiEvent::ChildProjectionReset {
        task_id: a.id.clone(),
        main_status: None,
        projection: Box::new(projection),
        input_context: None,
    });
    assert_eq!(
        visit.state.child_input.as_ref().unwrap().thread_id,
        child_a.thread_id()
    );
    visit
        .state
        .update(super::TuiEvent::BackgroundTasksUpdated(vec![
            a.clone(),
            b.clone(),
        ]));
    visit.assert_reopen_stays_in_conversation(&a.id);
    visit.state.update(a_update.clone());
    assert_eq!(visit.state.child_queue.snapshot(), &newer);
    visit.state.update(super::TuiEvent::ChildQueueUpdated {
        thread_id: thread_id.clone(),
        attachment: *attachment,
        snapshot: newer,
        edit: None,
    });
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(
        frame.contains("Queued 3") && frame.contains("latest: mock_stage3 newest A"),
        "{frame}"
    );

    visit.open(b);
    let snapshot_b = queue(&child_b);
    apply_until_child_queue(&mut visit, &snapshot_b);
    for (thread_id, attachment) in [
        (thread_id.clone(), *attachment),
        (
            thread_id.clone(),
            visit.state.active_session_attachment.unwrap(),
        ),
        (child_b.thread_id().to_owned(), *attachment),
    ] {
        visit.state.update(super::TuiEvent::ChildQueueUpdated {
            thread_id,
            attachment,
            snapshot: snapshot.clone(),
            edit: None,
        });
    }
    assert_eq!(
        visit.state.child_queue.snapshot(),
        &snapshot_b,
        "a retired child overwrote the focused queue"
    );
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(frame.contains("↳ mock_stage3 only B"), "{frame}");
    assert!(
        !frame.contains("only A") && !frame.contains("late A"),
        "{frame}"
    );
    std::fs::write(&*test.child_marker, b"").unwrap();
    std::fs::write(&*test.other_marker, b"").unwrap();
    test.finish_main();
    drop(visit);
    test.parent.shutdown();
}

fn check_pending_child_edit(next_view: Option<&str>) {
    use crate::protocol::{ChildInputContext, ChildQueueEdit, TuiEvent, UserAction};
    use orca_runtime::prompt_queue::{PromptQueueAction, PromptQueueState};

    let child = ChildThread::start();
    let mut state = AgentVisit::new(&child).state;
    let snapshot = super::read_parent_snapshot(&child.thread).unwrap();
    let thread_id = child.thread.thread_id().to_owned();
    let context = ChildInputContext {
        scheduled_label: None,
        owner: "main".into(),
        thread_id: thread_id.clone(),
        surface: child.thread.typed_surface(),
        roots: Vec::new(),
    };
    let projection = || Box::new(SurfaceProjectionState::from_surface_snapshot(&snapshot));
    let attachment = state.active_session_attachment.unwrap();
    let (actions, _) = crossbeam_channel::unbounded::<UserAction>();
    let pending = crate::bridge::PendingWorkflowNotifications::new();
    let theme = crate::theme::Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = crate::vim::VimState::new(false);
    let mut textarea =
        crate::composer_textarea::make_textarea_with_text("newer draft", &vim, &theme);
    let mut presentation = crate::terminal_presentation::TerminalPresentation::new(
        false,
        crate::terminal_presentation::TerminalPresentationProfile::from_env(),
    );
    let mut handle =
        |event, state: &mut AppState, textarea: &mut ratatui_textarea::TextArea| {
            crate::runtime_event_actions::handle_runtime_event(
                event,
                state,
                &actions,
                &pending,
                textarea,
                &mut vim,
                &theme,
                &mut presentation,
            );
        };
    handle(
        TuiEvent::ChildProjectionReset {
            task_id: "first".into(),
            main_status: None,
            projection: projection(),
            input_context: Some(context),
        },
        &mut state,
        &mut textarea,
    );
    let mut queue = PromptQueueState::from_snapshot(Default::default());
    let waiting = queue
        .apply(
            PromptQueueAction::Add {
                input: "waiting message".into(),
            },
            1,
        )
        .unwrap();
    handle(
        TuiEvent::ChildQueueUpdated {
            thread_id: thread_id.clone(),
            attachment,
            snapshot: waiting.clone(),
            edit: None,
        },
        &mut state,
        &mut textarea,
    );
    let delete = state
        .begin_latest_queued_edit()
        .expect("waiting message can be edited");
    let id = waiting.items[0].id.clone();

    let reset = match next_view {
        None => TuiEvent::ReturnedMainProjection(projection(), None),
        Some(task_id) => TuiEvent::ChildProjectionReset {
            task_id: task_id.into(),
            main_status: None,
            projection: projection(),
            input_context: None,
        },
    };
    handle(reset, &mut state, &mut textarea);
    let text_before_receipt = crate::composer_textarea::textarea_text(&textarea);
    let target = state.conversation_target().task_id().map(str::to_owned);
    handle(
        TuiEvent::ChildQueueUpdated {
            thread_id,
            attachment,
            snapshot: queue.apply(delete, 2).unwrap(),
            edit: Some(ChildQueueEdit::Deleted(id)),
        },
        &mut state,
        &mut textarea,
    );
    child.shutdown();

    assert_eq!(target.as_deref(), next_view);
    if next_view == Some("first") {
        assert_eq!(text_before_receipt, "newer draft");
        assert_eq!(
            crate::composer_textarea::textarea_text(&textarea),
            "waiting message"
        );
    } else {
        assert_eq!(text_before_receipt, "newer draft\n\nwaiting message");
        assert_eq!(
            crate::composer_textarea::textarea_text(&textarea),
            text_before_receipt
        );
    }
}

#[test]
fn pending_child_edit_returns_to_the_draft_on_main() {
    check_pending_child_edit(None);
}

#[test]
fn pending_child_edit_returns_to_the_draft_on_opening_another_agent() {
    check_pending_child_edit(Some("second"));
}

#[test]
fn pending_child_edit_waits_for_its_receipt_across_a_same_child_gap() {
    check_pending_child_edit(Some("first"));
}

fn check_enter_in_agents_view(main_idle: bool) {
    let mut test = HeldAgent::start("hold", false, main_idle);
    let row = test.agents(1).pop().unwrap();
    let child = test.child(&row);
    wait_for_surface(&child, |snapshot| {
        snapshot
            .assistant_streams
            .iter()
            .any(|stream| stream.text.as_str().contains("stage3 started hold"))
            .then_some(())
    });
    if main_idle {
        test.finish_main();
        assert!(!test.parent.thread.is_busy());
    } else {
        assert!(test.parent.thread.is_busy());
    }
    let mut visit = AgentVisit::new(&test.parent);
    let (events_tx, receipts) = crossbeam_channel::unbounded();
    crate::hosted_session::announce_runtime_ready(
        &test.parent.thread,
        &visit.view.main_sender(),
        &visit.control,
    );
    visit.open(&row);
    let (actions, source) = crossbeam_channel::unbounded();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        events_tx,
        visit.control.clone(),
        1,
        1,
    )
    .unwrap();
    let before = queue(&test.parent.thread);
    let main_operations = super::read_parent_snapshot(&test.parent.thread)
        .unwrap()
        .operation_history
        .len();
    let prompt = "mock_stage3 last for A";
    enter(&mut visit, &actions, prompt, main_idle, false);
    actions
        .send(crate::protocol::UserAction::OpenToolImages {
            call_id: "barrier".into(),
        })
        .unwrap();
    let deadline = std::time::Instant::now() + super::Duration::from_secs(5);
    assert!(
        commands.recv_deadline(deadline).is_ok(),
        "dispatcher did not reach the barrier"
    );
    let received: Vec<_> = receipts.try_iter().collect();
    assert!(
        !received.iter().any(|event| matches!(
            event,
            super::TuiEvent::RefusedElsewhere { .. }
                | super::TuiEvent::SubmissionRejected { .. }
        )),
        "{received:?}"
    );
    wait_for_queue(&child, |snapshot| {
        snapshot.items.iter().any(|item| item.input.text == prompt)
    });
    assert_eq!(queue(&test.parent.thread), before);
    if main_idle {
        assert!(!test.parent.thread.is_busy());
        let snapshot = super::read_parent_snapshot(&test.parent.thread).unwrap();
        assert_eq!(snapshot.operation_history.len(), main_operations);
        assert!(snapshot.foreground_operation.is_none());
        assert!(
            matches!(&snapshot.operation_history.last().unwrap().terminal.as_ref().unwrap().terminal,
            orca_runtime::surface::OperationTerminal::Failed { message, .. }
                if message.as_str() == "assistant response did not contain content or tool calls")
        );
    }
    std::fs::write(&*test.child_marker, b"").unwrap();
    if main_idle {
        let closed = wait_for_queue(&child, |snapshot| snapshot.closed.is_some());
        let surface = super::read_parent_snapshot(&child).unwrap();
        let terminals: Vec<_> = surface
            .operation_history
            .iter()
            .map(|op| (&op.operation_id, &op.terminal))
            .collect();
        assert_eq!(
            closed.closed.as_ref().unwrap().reason,
            orca_runtime::prompt_queue::QueueCloseReason::Finished,
            "child queue: {closed:?}; child terminals: {terminals:?}"
        );
    }
    let deadline = std::time::Instant::now() + super::Duration::from_secs(5);
    while count_user(&visit.state, prompt) == 0 {
        let event = visit.events.recv_deadline(deadline).expect("live user row");
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
            visit.state.update(payload);
        }
    }
    visit.apply();
    assert_eq!(count_user(&visit.state, prompt), 1);
    let finished = wait_for_surface(&test.parent.thread, |snapshot| {
        SurfaceProjectionState::from_surface_snapshot(snapshot)
            .workflow_tasks
            .into_iter()
            .find(|task| task.id == row.id && task.status == TaskStatus::Completed)
    });
    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    visit.apply();
    assert_eq!(count_user(&visit.state, prompt), 0);
    visit.open(&finished);
    test.finish_main();
    assert_eq!(count_user(&visit.state, prompt), 1);
    dispatcher.shutdown().unwrap();
    drop(visit);
    let ChildThread {
        thread,
        host,
        mut config,
        home,
    } = test.parent;
    let main_id = thread.thread_id().to_owned();
    thread.shutdown().unwrap();
    host.shutdown().unwrap();
    config.history_mode = orca_core::config::HistoryMode::Resume("latest".into());
    let host = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
    let thread = host.start_thread(config.clone(), "latest").unwrap();
    assert_eq!(thread.thread_id(), main_id);
    let cold_parent = ChildThread {
        config,
        thread,
        host,
        home,
    };
    let mut visit = AgentVisit::new(&cold_parent);
    visit.open(&agent_row(&cold_parent));
    assert_eq!(count_user(&visit.state, prompt), 1);
    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    visit.apply();
    assert_eq!(count_user(&visit.state, prompt), 0);
    cold_parent.shutdown();
}

#[test]
fn enter_in_a_running_agents_view_queues_for_that_agent() {
    check_enter_in_agents_view(false);
}

#[test]
fn enter_in_a_running_agents_view_queues_for_the_agent_while_main_is_idle() {
    check_enter_in_agents_view(true);
}

#[test]
fn an_agent_steer_stamp_uses_the_displayed_operation_after_the_runtime_shuts_down() {
    use crate::protocol::{ChildInputContext, MessageTarget};

    let child = ChildThread::start();
    let mut state = AgentVisit::new(&child).state;
    let projection = SurfaceProjectionState::from_surface_snapshot(
        &super::read_parent_snapshot(&child.thread).unwrap(),
    );
    let thread = child.thread.thread_id().to_owned();
    let task_id = "child".to_owned();
    state.update(super::TuiEvent::ChildProjectionReset {
        task_id: task_id.clone(),
        main_status: None,
        projection: Box::new(projection),
        input_context: Some(ChildInputContext {
            scheduled_label: None,
            owner: "main".into(),
            thread_id: thread.clone(),
            surface: child.thread.typed_surface(),
            roots: Vec::new(),
        }),
    });
    child.shutdown();
    let displayed = orca_runtime::surface::SurfaceOperationId::try_from_bytes([
        0x01, 0x8f, 0, 0, 0, 0, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 5,
    ])
    .unwrap();
    state.replace_surface_operation_for_test(Some(displayed.clone()), None);

    let target = state.submission_target(true);
    assert_eq!(
        target.destination,
        MessageTarget::Agent {
            owner: "main".into(),
            task_id,
            thread,
        }
    );
    assert_eq!(target.operation, Some(displayed));
    assert_eq!(state.submission_target(false).operation, None);
}

#[test]
fn a_delayed_agent_steer_queues_first_when_the_child_runs_a_later_operation() {
    use orca_runtime::prompt_queue::PromptQueueAction;

    let mut test = HeldAgent::start("hold", false, false);
    let row = test.agents(1).pop().unwrap();
    let child = test.child(&row);
    let first = wait_for_surface(&child, |snapshot| {
        let operation = snapshot.foreground_operation.as_ref()?;
        snapshot
            .assistant_streams
            .iter()
            .any(|stream| stream.text.as_str().contains("stage3 started hold"))
            .then(|| operation.operation_id.clone())
    });
    let mut visit = AgentVisit::new(&test.parent);
    visit.open(&row);
    assert_eq!(visit.state.foreground_operation_id(), Some(&first));
    let (hold, held) = crossbeam_channel::bounded(1);
    let urgent = "delayed steer for the first operation";
    enter(&mut visit, &hold, urgent, false, true);
    let action = held.try_recv().unwrap();
    assert_eq!(
        action.submission_target().unwrap().operation.as_ref(),
        Some(&first)
    );

    let second_marker = ReleaseOnDrop(test.parent.home.path().join("release-second"));
    child
        .prompt_queue(PromptQueueAction::Add {
            input: format!("mock_stage3 second {}", second_marker.display()).into(),
        })
        .unwrap();
    std::fs::write(&*test.child_marker, b"").unwrap();
    wait_for_surface(&child, |snapshot| {
        let operation = snapshot.foreground_operation.as_ref()?;
        (operation.operation_id != first
            && operation.terminal.is_none()
            && snapshot
                .assistant_streams
                .iter()
                .any(|stream| stream.text.as_str().contains("stage3 started second")))
        .then_some(())
    });
    let (actions, source) = crossbeam_channel::unbounded();
    let (send, _events) = crossbeam_channel::unbounded();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        send,
        visit.control.clone(),
        1,
        1,
    )
    .unwrap();
    let ordinary = "ordinary queued follow-up";
    enter(&mut visit, &actions, ordinary, false, false);
    wait_for_queue(&child, |snapshot| {
        snapshot
            .items
            .iter()
            .any(|item| item.input.text == ordinary)
    });
    actions.send(action).unwrap();
    actions
        .send(crate::protocol::UserAction::OpenToolImages {
            call_id: "delayed steer barrier".into(),
        })
        .unwrap();
    commands
        .recv_timeout(super::Duration::from_secs(5))
        .unwrap();
    let queued = queue(&child);
    let pending: Vec<_> = queued.items[usize::from(queued.running_item().is_some())..]
        .iter()
        .map(|item| item.input.text.as_str())
        .collect();
    assert_eq!(pending, [urgent, ordinary]);

    std::fs::write(&*second_marker, b"").unwrap();
    dispatcher.shutdown().unwrap();
    test.finish_main();
    drop(visit);
    test.parent.shutdown();
}

#[test]
fn ctrl_enter_in_a_running_agents_view_steers_its_operation() {
    let mut test = HeldAgent::start("steer", false, false);
    let row = test.agents(1).pop().unwrap();
    let child = test.child(&row);
    wait_for_surface(&child, |snapshot| {
        snapshot
            .assistant_streams
            .iter()
            .any(|stream| stream.text.as_str().contains("stage3 started steer"))
            .then_some(())
    });
    let mut visit = AgentVisit::new(&test.parent);
    visit.open(&row);
    let (actions, source) = crossbeam_channel::unbounded();
    let (send, events) = crossbeam_channel::unbounded();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        send,
        visit.control.clone(),
        1,
        1,
    )
    .unwrap();
    let before = queue(&test.parent.thread);
    let prompt = "steer for A only\nmock_history_echo";
    enter(&mut visit, &actions, prompt, false, true);
    actions
        .send(crate::protocol::UserAction::OpenToolImages {
            call_id: "barrier".into(),
        })
        .unwrap();
    commands
        .recv_timeout(super::Duration::from_secs(5))
        .unwrap();
    let receipts: Vec<_> = events.try_iter().collect();
    assert!(
        !receipts.iter().any(|event| matches!(
            event,
            super::TuiEvent::RefusedElsewhere { .. }
                | super::TuiEvent::SubmissionRejected { .. }
        )),
        "{receipts:?}"
    );
    assert!(queue(&child).items.is_empty());
    let normal = "regular follow-up";
    enter(&mut visit, &actions, normal, false, false);
    wait_for_queue(&child, |snapshot| {
        snapshot.items.iter().any(|item| item.input.text == normal)
    });
    let text = "Read @child.txt";
    let bindings = orca_runtime::mentions::MentionBindings::from_bindings(
        text,
        vec![orca_runtime::mentions::MentionBinding {
            start: "Read ".len(),
            end: text.len(),
            visible: "@child.txt".into(),
            target: orca_runtime::mentions::MentionTarget::File {
                root: test.parent.home.path().to_path_buf(),
                path: "child.txt".into(),
                kind: orca_runtime::mentions::MentionFileKind::File,
            },
        }],
    );
    std::fs::write(
        test.parent.home.path().join("child.txt"),
        "child workspace contents",
    )
    .unwrap();
    visit.state.mention_bindings = bindings;
    let (insertion, expected_images) = crate::action_dispatcher::tests::paste_test_image(
        &mut visit.state.composer_images,
        text,
    );
    let with_image = format!("{text}{insertion}");
    enter(&mut visit, &actions, &with_image, false, true);
    actions
        .send(crate::protocol::UserAction::OpenToolImages {
            call_id: "image barrier".into(),
        })
        .unwrap();
    commands
        .recv_timeout(super::Duration::from_secs(5))
        .unwrap();
    let queued = wait_for_queue(&child, |snapshot| {
        snapshot
            .items
            .first()
            .is_some_and(|item| !item.input.images.is_empty())
    });
    assert_eq!(queued.items.len(), 2);
    assert_eq!(queued.items[0].input.text, text);
    assert_eq!(
        queued.items[0].input.images,
        crate::composer_images::ComposerImageState::image_inputs(&expected_images)
    );
    assert!(!queued.items[0].input.mention_bindings.is_empty());
    assert_eq!(queued.items[1].input.text, normal);
    std::fs::write(&*test.child_marker, b"").unwrap();
    let finished = wait_for_surface(&test.parent.thread, |snapshot| {
        SurfaceProjectionState::from_surface_snapshot(snapshot)
            .workflow_tasks
            .into_iter()
            .find(|task| task.id == row.id && task.status == TaskStatus::Completed)
    });
    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    visit.apply();
    visit.open(&finished);
    assert!(visit.state.transcript.messages.iter().any(|row| matches!(row, crate::transcript_state::ChatMessage::Assistant(text) if text.starts_with("Mock history users:") && text.ends_with(prompt))), "{:?}", visit.state.transcript.messages);
    let saved = orca_runtime::thread_store::load_session(child.session_id().unwrap()).unwrap();
    assert!(saved.messages.iter().any(|message| matches!(message, orca_core::conversation::Message::User { content, .. } if content.contains("child workspace contents"))));
    assert_eq!(queue(&test.parent.thread), before);
    dispatcher.shutdown().unwrap();
    test.finish_main();
    let main =
        orca_runtime::thread_store::load_session(test.parent.thread.session_id().unwrap())
            .unwrap();
    assert!(!main.messages.iter().any(|message| matches!(message, orca_core::conversation::Message::User { content, .. } if content.contains(prompt))));
}

#[test]
fn a_held_message_keeps_its_target_across_a_return() {
    let mut test = HeldAgent::start("hold", true, false);
    let rows = test.agents(2);
    let a = rows
        .iter()
        .find(|row| row.description.contains("release-child"))
        .unwrap();
    let b = rows
        .iter()
        .find(|row| row.description.contains("release-sibling"))
        .unwrap();
    let child = test.child(a);
    let other = test.child(b);
    for runtime in [&child, &other] {
        wait_for_surface(runtime, |snapshot| {
            (!snapshot.assistant_streams.is_empty()).then_some(())
        });
    }
    let mut visit = AgentVisit::new(&test.parent);
    crate::hosted_session::announce_runtime_ready(
        &test.parent.thread,
        &visit.view.main_sender(),
        &visit.control,
    );
    visit.apply();
    let (actions, source) = crossbeam_channel::unbounded();
    let (send, events) = crossbeam_channel::unbounded();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        send,
        visit.control.clone(),
        1,
        1,
    )
    .unwrap();
    let config = super::Arc::new(super::Mutex::new(test.parent.config.clone()));
    let preloaded = super::Arc::new(super::Mutex::new(None));
    let host = test.parent.host.handle();
    let mut main = Some(test.parent.thread.clone());
    for (from, to, prompt) in [
        (Some(a), None, "child to main"),
        (None, Some(a), "main to child"),
        (Some(a), Some(b), "agent to sibling"),
        (Some(a), Some(a), "agent ended"),
    ] {
        visit
            .view
            .handle(super::HostedChildAction::Return, &visit.control);
        visit.apply();
        if let Some(from) = from {
            visit.open(from);
        }
        actions
            .send(crate::protocol::UserAction::OpenToolImages {
                call_id: "barrier".into(),
            })
            .unwrap();
        let token = visit.state.new_submit_token();
        visit.state.awaited_turn = Some(token);
        enter(&mut visit, &actions, prompt, false, false);
        assert_eq!(visit.state.held_submissions.len(), 1);
        if prompt == "agent ended" {
            std::fs::write(&*test.child_marker, b"").unwrap();
            wait_for_queue(&child, |snapshot| snapshot.closed.is_some());
        } else if let Some(to) = to {
            visit.open(to);
        } else {
            visit
                .view
                .handle(super::HostedChildAction::Return, &visit.control);
            visit.apply();
        }
        let deadline = std::time::Instant::now() + super::Duration::from_secs(5);
        while commands.is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "dispatcher never filled controller mailbox"
            );
            std::thread::yield_now();
        }
        assert!(
            commands.is_full(),
            "controller command must still occupy its only mailbox slot"
        );
        crate::idle_submit_actions::release_held_submissions(
            &mut visit.state,
            &actions,
            Some(token),
        );
        assert!(matches!(
            commands.recv_timeout(super::Duration::from_secs(5)),
            Ok(crate::protocol::UserAction::OpenToolImages { .. })
        ));
        if prompt == "agent ended" {
            let event = events.recv_timeout(super::Duration::from_secs(5)).unwrap();
            assert!(
                matches!(event, super::TuiEvent::RefusedElsewhere { prompt: Some(text), message, .. } if text == prompt && message == "this agent has finished: return to the main conversation to send a message")
            );
            assert!(
                test.parent
                    .thread
                    .task_registry()
                    .list()
                    .iter()
                    .any(|record| record.id == b.id && record.status == TaskStatus::Running)
            );
            assert!(
                super::read_parent_snapshot(&other)
                    .unwrap()
                    .foreground_operation
                    .is_some()
            );
        } else {
            if from.is_none() {
                let crate::protocol::UserAction::QueuePrompt {
                    target,
                    prompt,
                    bindings,
                    images,
                } = commands
                    .recv_timeout(super::Duration::from_secs(5))
                    .unwrap()
                else {
                    panic!("main follow-up did not reach controller")
                };
                assert_eq!(
                    target.main_thread.as_deref(),
                    Some(test.parent.thread.thread_id())
                );
                assert!(crate::hosted_view::HostedView::controller_accepts(
                    &target,
                    main.as_ref(),
                    Some(SessionAttachmentId::new(1)),
                    false
                ));
                crate::hosted_submission::handle_hosted_queued_prompt(
                    prompt,
                    bindings,
                    images,
                    &config,
                    &preloaded,
                    &mut main,
                    &visit.view.main_sender(),
                    &visit.control,
                    &host,
                );
            }
            let destination = if from.is_some() {
                &child
            } else {
                &test.parent.thread
            };
            wait_for_queue(destination, |snapshot| {
                snapshot.items.iter().any(|item| item.input.text == prompt)
            });
            assert!(
                !queue(&other)
                    .items
                    .iter()
                    .any(|item| item.input.text == prompt)
            );
            assert!(
                !queue(if from.is_some() {
                    &test.parent.thread
                } else {
                    &child
                })
                .items
                .iter()
                .any(|item| item.input.text == prompt)
            );
        }
    }
    dispatcher.shutdown().unwrap();
    std::fs::write(&*test.other_marker, b"").unwrap();
    test.finish_main();
}

#[test]
fn the_controller_stays_on_main_while_an_agent_is_on_screen() {
    use crate::protocol::UserAction;
    use crate::test_support::hosted_tui::Tui;
    let home = crate::test_support::isolate_orca_home();
    let a = ReleaseOnDrop(home.path().join("release-first"));
    let b = ReleaseOnDrop(home.path().join("release-second"));
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(home.path().to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Record;
    config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
    config.subagents.max_depth = 3;
    let mut tui = Tui::start(config);
    tui.send(&format!(
        "subagent batch async mock_stage3 hold {}\nmock_second_child mock_stage3 hold {}",
        a.display(),
        b.display()
    ));
    tui.until("two bound agents", |state| {
        state
            .workflow_tasks()
            .iter()
            .filter(|row| {
                row.status == TaskStatus::Running && row.subagent_child_thread_id.is_some()
            })
            .count()
            == 2
    });
    let control = tui.control();
    let main = control.runtime_thread().unwrap();
    let assert_main = || {
        assert_eq!(
            control.runtime_thread().unwrap().thread_id(),
            main.thread_id()
        )
    };
    assert!(tui.state.conversation_target().task_id().is_none());
    assert_main();
    let row = |marker: &str| {
        tui.state
            .workflow_tasks()
            .iter()
            .find(|row| row.description.contains(marker))
            .unwrap()
            .clone()
    };
    let first = row("release-first");
    let second = row("release-second");
    for row in [&first, &first, &second] {
        let before = tui.state.active_session_attachment;
        tui.state
            .event_tx
            .send(UserAction::FocusChildThread {
                task_id: row.id.clone(),
                expected_revision: row.publication_revision.unwrap(),
            })
            .unwrap();
        tui.until("focused agent attachment", |state| {
            state.conversation_target().task_id() == Some(row.id.as_str())
                && state.active_session_attachment != before
        });
        assert_main();
    }
    tui.state
        .event_tx
        .send(UserAction::ReturnToParentThread)
        .unwrap();
    tui.until("return to main", |state| {
        state.conversation_target().task_id().is_none()
    });
    assert_main();
    std::fs::write(&*a, b"").unwrap();
    std::fs::write(&*b, b"").unwrap();
    tui.until("main turn ends", |state| {
        state.status == crate::types::AppStatus::Idle
    });
    let prompt = "mock_stage3 last after returning";
    tui.send(prompt);
    tui.until("main reply after returning", |state| state.transcript.messages.iter().any(|row| matches!(row, crate::transcript_state::ChatMessage::Assistant(text) if text == "stage3 reply last")) && state.status == crate::types::AppStatus::Idle);
    let saved = orca_runtime::thread_store::load_session(main.session_id().unwrap()).unwrap();
    assert_eq!(saved.messages.iter().filter(|message| matches!(message, orca_core::conversation::Message::User { content, .. } if content == prompt)).count(), 1);
    assert_main();
    tui.quit();
}

#[test]
fn a_kept_child_retry_is_visible_only_until_its_read_only_view() {
    use super::live_child_for_test::StagedRetry;
    use orca_runtime::runtime_host::RuntimeHost;

    let child_prompt = "retry in a kept child";
    let (executor, retry) = StagedRetry::new(child_prompt);
    let parent = ChildThread::with_host(
        || RuntimeHost::start_with_executor(super::Arc::new(executor)).unwrap(),
        |config| config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto,
    );
    parent.host.handle().keep_subagents_in_process();
    let (sender, events) = crossbeam_channel::unbounded();
    let prompt = format!("subagent async {child_prompt}");
    let thread = parent.thread.clone();
    let config = parent.config.clone();
    let worker = std::thread::spawn(move || run_child_turn(&thread, config, &prompt, &sender));
    let timeout = super::Duration::from_secs(10);
    let deadline = std::time::Instant::now() + timeout;
    let row = loop {
        if let super::TuiEvent::SurfaceProjectionSynced(projection) =
            events.recv_deadline(deadline).unwrap().into_test_payload()
            && let Some(row) = projection.workflow_tasks.iter().find(|row| {
                row.status == TaskStatus::Running && row.subagent_child_thread_id.is_some()
            })
        {
            break row.clone();
        }
    };
    retry.started.recv_deadline(deadline).unwrap();
    let mut visit = AgentVisit::new(&parent);
    visit.open(&row);
    retry.publish.send(()).unwrap();
    while visit.state.provider_retry.is_none() {
        let event = visit.events.recv_deadline(deadline).unwrap();
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
            visit.state.update(payload);
        }
    }
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(
        frame.contains("Retrying in") && frame.contains("controlled test retry"),
        "{frame}"
    );
    let bound_thread_id = row.subagent_child_thread_id.clone().unwrap();
    let attachment = visit.state.active_session_attachment.unwrap();
    assert!(!visit.state.finished_child);
    retry.finish.send(()).unwrap();
    worker.join().unwrap();
    let deadline = std::time::Instant::now() + timeout;
    let ended = loop {
        let current = agent_row(&parent);
        if current.status == TaskStatus::Completed {
            break current;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "main did not publish the child's end"
        );
        std::thread::sleep(super::Duration::from_millis(10));
    };
    assert_eq!(
        (&ended.id, &ended.name, &ended.subagent_child_thread_id),
        (&row.id, &row.name, &row.subagent_child_thread_id)
    );
    let finished = |attachment| {
        super::HostedChildAction::Finished(super::FinishedTask {
            attachment,
            task_id: row.id.clone(),
            bound_thread_id: bound_thread_id.clone(),
        })
    };
    visit.view.handle(finished(attachment), &visit.control);
    visit.apply();
    assert!(visit.state.finished_child);
    assert_eq!(
        visit.state.conversation_target().task_id(),
        Some(row.id.as_str())
    );
    assert!(visit.state.provider_retry.is_none());
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(!frame.contains("Retrying in"), "{frame}");
    let static_attachment = visit.state.active_session_attachment.unwrap();
    visit
        .view
        .handle(finished(static_attachment), &visit.control);
    visit.apply();
    assert_eq!(
        visit.state.active_session_attachment,
        Some(static_attachment)
    );
    assert!(visit.view.close().unwrap().interactive.is_none());
    parent.shutdown();
}

fn agent_row(parent: &ChildThread) -> BackgroundTaskSummary {
    let snapshot = super::read_parent_snapshot(&parent.thread).unwrap();
    SurfaceProjectionState::from_surface_snapshot(&snapshot)
        .workflow_tasks
        .into_iter()
        .find(|row| {
            row.task_type == TaskType::Subagent && row.subagent_child_thread_id.is_some()
        })
        .unwrap()
}

fn finished_nested() -> (ChildThread, BackgroundTaskSummary) {
    let parent = parent_with_kept_agents();
    let (sender, _events) = crossbeam_channel::unbounded();
    run_child_turn(
        &parent.thread,
        parent.config.clone(),
        "subagent sync subagent sync mock_usage",
        &sender,
    );
    let row = agent_row(&parent);
    assert_eq!(row.status, TaskStatus::Completed);
    (parent, row)
}

#[test]
fn a_finished_kept_agents_thread_refuses_another_turn() {
    use orca_runtime::surface::OperationTerminal;

    let (parent, original) = finished_nested();
    let child_id = original.subagent_child_thread_id.as_deref().unwrap();
    let child = parent.host.handle().resolve_live_thread(child_id).unwrap();
    let prompt = "second task on the same kept thread";
    let (sender, _events) = crossbeam_channel::unbounded();
    assert_eq!(
        child_turn_status(&child, parent.config.clone(), prompt, &sender),
        "failed"
    );
    let snapshot = super::read_parent_snapshot(&child).unwrap();
    let terminal = &snapshot
        .operation_history
        .last()
        .unwrap()
        .terminal
        .as_ref()
        .unwrap()
        .terminal;
    assert!(
        matches!(terminal, OperationTerminal::Failed { message, .. }
            if message.as_str() == "the agent has finished"),
        "{terminal:?}"
    );
    let bound_tasks = parent
        .thread
        .task_registry()
        .list()
        .into_iter()
        .filter(|task| task.subagent_child_thread_id.as_deref() == Some(child_id))
        .map(|task| task.id)
        .collect::<Vec<_>>();
    assert_eq!(bound_tasks, [original.id.clone()]);

    let mut live = AgentVisit::new(&parent);
    live.open(&original);
    let resumed_parent = resume_parent(parent);
    let mut cold = AgentVisit::new(&resumed_parent);
    cold.open(&original);
    resumed_parent.shutdown();
    // The refused prompt currently appears in both read-only transcripts.
    assert!(live.state.finished_child && cold.state.finished_child);
}

fn resume_parent(parent: ChildThread) -> ChildThread {
    let ChildThread {
        thread,
        host,
        mut config,
        home,
    } = parent;
    config.history_mode = orca_core::config::HistoryMode::Resume(thread.thread_id().into());
    thread.shutdown().unwrap();
    host.shutdown().unwrap();
    let host = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
    let thread = host.start_thread(config.clone(), "resumed main").unwrap();
    ChildThread {
        thread,
        host,
        config,
        home,
    }
}

#[test]
fn finished_child_write_keeps_its_saved_diff_after_resume() {
    use orca_core::conversation::Message;

    let parent = parent_with_kept_agents();
    let (sender, _events) = crossbeam_channel::unbounded();
    let file = "stage3-patch.txt";
    let hunk = "stage3 distinct one-line patch 197";
    let args = serde_json::json!({ "path": file, "content": format!("{hunk}\n") });
    run_child_turn(
        &parent.thread,
        parent.config.clone(),
        &format!("subagent sync mock_stream_tool_delay_ms 0 mock_write_file {args}"),
        &sender,
    );
    let row = agent_row(&parent);
    let frame = |parent: &ChildThread| {
        let mut visit = AgentVisit::new(parent);
        visit.open(&row);
        assert!(visit.state.finished_child);
        crate::test_support::frame_string(&mut visit.state, 120, 40)
    };
    let live = frame(&parent);
    std::fs::remove_file(parent.home.path().join(file)).unwrap();
    let resumed = resume_parent(parent);
    let cold = frame(&resumed);
    let mut saved = crate::hosted_session::load_saved_history_fallback(
        row.subagent_child_thread_id.as_deref().unwrap(),
    )
    .unwrap();
    assert!(
        saved.messages.iter().any(|message| matches!(message,
            Message::Assistant { content: None, reasoning_content: None, tool_calls, .. }
                if tool_calls.iter().any(|call| call.function_name == "write_file")
        )),
        "the saved fixture must include an assistant message containing only a write call"
    );
    let log = std::fs::read_to_string(&saved.path).unwrap();
    resumed.shutdown();
    for (label, frame) in [("live", live), ("resumed", cold)] {
        assert!(
            !frame.contains("Previous assistant requested tools"),
            "{label}\n{frame}"
        );
        assert!(
            frame.contains("✎ write  stage3-patch.txt  +1 −0"),
            "{label}\n{frame}"
        );
        assert!(
            frame
                .lines()
                .any(|line| line.contains(&format!("+ {hunk}"))),
            "{label}\n{frame}"
        );
    }
    let temp = tempfile::tempdir().unwrap();
    saved.path = temp.path().join("session.jsonl");
    std::fs::write(&saved.path, &log).unwrap();
    assert_eq!(saved.saved_tool_diffs().len(), 1);
    let mut uncommitted = String::new();
    let mut completion = None;
    for line in log.lines() {
        let record: serde_json::Value = serde_json::from_str(line).unwrap();
        if record["type"] == "runtime.surface_commit.prepared"
            && line.contains("\"UnifiedDiff\"")
        {
            completion = record["commit_id"].as_str().map(str::to_owned);
        }
        if record["type"] == "runtime.surface_commit.committed"
            && completion.as_deref() == record["commit_id"].as_str()
        {
            continue;
        }
        uncommitted.push_str(line);
        uncommitted.push('\n');
    }
    assert!(completion.is_some());
    std::fs::write(&saved.path, uncommitted).unwrap();
    assert!(saved.saved_tool_diffs().is_empty());
    for tail in ["\n".repeat(10_000), " ".repeat(8 * 1024 * 1024)] {
        std::fs::write(&saved.path, format!("{log}{tail}")).unwrap();
        assert!(saved.saved_tool_diffs().is_empty());
    }
}

#[test]
fn a_real_continuation_vetoes_the_original_tasks_live_and_saved_thread() {
    let (parent, original) = finished_nested();
    let child_id = original.subagent_child_thread_id.as_deref().unwrap();
    let prompt = "second task on the same kept thread";
    let registry = parent.thread.task_registry();
    let later = registry.create_subagent(prompt.into(), None);
    registry
        .bind_subagent_thread_for_test(&later.id, child_id)
        .unwrap();

    let live = super::read_parent_snapshot(&parent.thread).unwrap();
    let live_binding =
        super::child_binding(&live, &later.id, 1).map(|binding| binding.child_thread_id);
    let mut visit = AgentVisit::new(&parent);
    visit.open(&original);
    let original_shows_later = visit.state.transcript.messages.iter().any(|message| matches!(message, crate::transcript_state::ChatMessage::User(text) if text == prompt));
    let resumed_parent = resume_parent(parent);
    let resumed = super::read_parent_snapshot(&resumed_parent.thread).unwrap();
    let cold_binding =
        super::child_binding(&resumed, &later.id, 1).map(|binding| binding.child_thread_id);
    let cold_registry = resumed_parent
        .thread
        .task_registry()
        .get(&later.id)
        .unwrap();
    assert_eq!(
        cold_registry.subagent_child_thread_id.as_deref(),
        Some(child_id)
    );
    let mut cold_visit = AgentVisit::new(&resumed_parent);
    cold_visit.open(&original);
    let cold_shows_later = cold_visit.state.transcript.messages.iter().any(|message| matches!(message, crate::transcript_state::ChatMessage::User(text) if text == prompt));
    resumed_parent.shutdown();
    // Follow-up: publish the continuation's own row, binding and lifecycle in main.
    assert!(live_binding.is_err() && cold_binding.is_err());
    for snapshot in [live, resumed] {
        assert!(
            !snapshot
                .tasks
                .iter()
                .any(|row| row.task_id.as_str() == later.id)
        );
    }
    assert!(
        !original_shows_later && !cold_shows_later,
        "A showed B: live={original_shows_later}, saved={cold_shows_later}"
    );
    for state in [visit.state, cold_visit.state] {
        assert_only_checkpoint(&state);
    }
}

fn assert_only_checkpoint(state: &AppState) {
    use crate::transcript_state::ChatMessage;
    assert!(
        matches!(&state.transcript.messages[..], [ChatMessage::System{text:first,..}, ChatMessage::System{text:last,..}] if first==super::CHECKPOINT && last==super::READ_ONLY),
        "{:?}",
        state.transcript.messages
    );
}

#[test]
fn nested_agent_enter_and_click_stay_in_the_childs_panel() {
    use crate::agent_workspace_actions::{handle_agent_workspace_key, open_agent_task};
    let (parent, row) = finished_nested();
    for status in [TaskStatus::Completed, TaskStatus::Running] {
        for by_click in [false, true] {
            let mut visit = AgentVisit::new(&parent);
            visit.open(&row);
            let mut child = visit.state.focused_workflow_tasks.clone();
            let nested = child
                .iter_mut()
                .find(|task| {
                    task.task_type == TaskType::Subagent
                        && task.subagent_child_thread_id.is_some()
                })
                .unwrap();
            nested.status = status;
            let id = nested.id.clone();
            let mut projection = SurfaceProjectionState::from_surface_snapshot(
                &super::read_parent_snapshot(
                    &parent
                        .host
                        .handle()
                        .resolve_live_thread(row.subagent_child_thread_id.as_ref().unwrap())
                        .unwrap(),
                )
                .unwrap(),
            );
            projection.workflow_tasks = child;
            visit
                .state
                .update(super::TuiEvent::SurfaceProjectionSynced(Box::new(
                    projection,
                )));
            visit.state.show_agents();
            visit.state.select_agent_workspace_task(&id);
            let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
            assert!(
                frame.contains("Enter transcript")
                    && !frame.contains("Enter open conversation"),
                "{frame}"
            );
            let (actions, source) = crossbeam_channel::unbounded();
            if by_click {
                let hit = visit
                    .state
                    .agent_hit_areas
                    .iter()
                    .find(|hit| {
                        hit.target
                            == crate::agent_workspace::AgentHitTarget::WorkspaceRow(
                                visit.state.agent_selected_index(),
                            )
                    })
                    .unwrap();
                let event = crossterm::event::Event::Mouse(crossterm::event::MouseEvent {
                    kind: crossterm::event::MouseEventKind::Down(
                        crossterm::event::MouseButton::Left,
                    ),
                    column: hit.rect.x + 2,
                    row: hit.rect.y,
                    modifiers: crossterm::event::KeyModifiers::NONE,
                });
                let crate::input_event_actions::MouseFlow::OpenAgent(selected) =
                    crate::input_event_actions::handle_mouse_event(
                        &event,
                        &mut visit.state,
                        &mut Default::default(),
                        std::time::Instant::now(),
                    )
                else {
                    panic!("click the nested row")
                };
                assert!(open_agent_task(&mut visit.state, &actions, &selected));
            } else {
                assert!(handle_agent_workspace_key(
                    crossterm::event::KeyCode::Enter,
                    &mut visit.state,
                    &actions
                ));
            }
            assert!(
                matches!(source.try_recv(),Ok(crate::protocol::UserAction::ReadTaskTranscript(request)) if request.task_id==id)
            );
            assert!(source.is_empty());
            assert_eq!(visit.state.panel_mode, crate::types::PanelMode::Agents);
            assert_eq!(
                visit.state.conversation_target().task_id(),
                Some(row.id.as_str())
            );
            assert!(
                !crate::test_support::frame_string(&mut visit.state, 120, 40)
                    .contains("no longer present")
            );
        }
    }
    parent.shutdown();
}

#[test]
fn an_unreadable_registry_vetoes_even_a_cached_single_binding() {
    let (parent, row) = finished_nested();
    let path = parent
        .home
        .path()
        .join("task-sessions")
        .join(parent.thread.thread_id())
        .join("tasks.json");
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"not a registry").unwrap();
    let mut visit = AgentVisit::new(&parent);
    visit.open(&row);
    std::fs::write(path, original).unwrap();
    parent.shutdown();
    assert_only_checkpoint(&visit.state);
}

#[test]
fn a_revision_zero_session_surrogate_is_not_a_task_checkpoint() {
    use crate::transcript_state::ChatMessage;
    let (parent, row) = finished_nested();
    let revision = row.publication_revision.unwrap();
    let request = crate::protocol::TaskTranscriptRequest {
        task_id: row.id.clone(),
        expected_revision: revision,
    };
    let answer =
        crate::surface_client::read_task_transcript(&parent.thread.typed_surface(), &request);
    assert!(
        matches!(answer, crate::protocol::TaskTranscriptResult::Found(record) if record.checkpoint_revision == 0 && !record.items.is_empty())
    );
    let mut visit = AgentVisit::new(&parent);
    visit.open(&row);
    let mut focus = visit.view.close().unwrap();
    focus.bound_thread_id = uuid::Uuid::new_v4().to_string();
    let snapshot = super::read_parent_snapshot(&parent.thread).unwrap();
    for expected in [revision, revision + 1] {
        let candidate = super::saved_or_checkpoint(
            &parent.thread,
            &row.id,
            expected,
            &focus.bound_thread_id,
        );
        assert!(
            matches!(&candidate.messages[..],[ChatMessage::System{text,..}] if text==super::CHECKPOINT)
        );
        let (root, events) = crossbeam_channel::unbounded();
        let routing = super::Arc::new(super::Mutex::new(super::AttachmentRouting::new(
            focus.parent_attachment,
        )));
        super::show_finished_child(
            &mut focus,
            &snapshot,
            expected,
            None,
            &routing,
            &root,
            &visit.control,
        );
        visit.events = events;
        visit.apply();
        assert_only_checkpoint(&visit.state);
    }
    parent.shutdown();
}

#[test]
fn finished_agent_uses_main_status_when_the_read_only_view_is_published() {
    let (parent, row) = finished_nested();
    let mut visit = AgentVisit::new(&parent);
    visit.open(&row);
    let mut focus = visit.view.close().unwrap();
    let marker = ReleaseOnDrop(parent.home.path().join("release-main-before-child-reset"));
    let prompt = format!("mock_stream_release_marker {}", marker.display());
    let thread = parent.thread.clone();
    let config = parent.config.clone();
    let worker = std::thread::spawn(move || {
        let (sender, _events) = crossbeam_channel::unbounded();
        child_turn_status(&thread, config, &prompt, &sender)
    });
    let stale = wait_for_surface(&parent.thread, |snapshot| {
        (super::main_status_for_child(snapshot) == super::SideParentStatus::Running)
            .then(|| snapshot.clone())
    });
    std::fs::write(&*marker, b"").unwrap();
    worker.join().unwrap();
    wait_for_surface(&parent.thread, |snapshot| {
        (super::main_status_for_child(snapshot) == super::SideParentStatus::Idle).then_some(())
    });
    let (root, events) = crossbeam_channel::unbounded();
    let routing = super::Arc::new(super::Mutex::new(super::AttachmentRouting::new(
        focus.parent_attachment,
    )));
    super::show_finished_child(
        &mut focus,
        &stale,
        row.publication_revision.unwrap(),
        None,
        &routing,
        &root,
        &visit.control,
    );
    visit.events = events;
    visit.apply();
    assert!(visit.state.main_can_take_action());
    parent.shutdown();
}

#[test]
fn checkpoint_tool_rows_use_the_live_status_vocabulary() {
    use crate::transcript_state::ChatMessage;
    use orca_runtime::surface::{
        SurfaceHistoryId, TaskTranscriptItem, TaskTranscriptToolStatus,
    };
    let call = |id| TaskTranscriptItem::ToolCall {
        id: SurfaceHistoryId::try_new(id).unwrap(),
        name: NonEmptyText::try_new("read").unwrap(),
    };
    let messages = super::cold_conversation("parent", "child", None, || {
        vec![
            call("one"),
            TaskTranscriptItem::ToolResult {
                id: SurfaceHistoryId::try_new("one").unwrap(),
                content: DisplayText::new("unavailable"),
                status: TaskTranscriptToolStatus::NotImplemented,
            },
            call("two"),
        ]
    })
    .messages;
    assert!(
        matches!(&messages[..],[_,ChatMessage::ToolCall{status:done,..},ChatMessage::ToolCall{status:pending,..}] if done==orca_core::tool_types::ToolStatus::NotImplemented.as_str() && pending=="running"),
        "{messages:?}"
    );
}

#[test]
fn a_finished_agent_is_bound_read_only_from_its_snapshot() {
    use crate::transcript_state::ChatMessage;
    let (parent, row) = finished_nested();
    let mut visit = AgentVisit::new(&parent);
    let child_id = row.subagent_child_thread_id.as_deref().unwrap();
    let child = parent.host.handle().resolve_live_thread(child_id).unwrap();
    let reads = crate::surface_client::trace_snapshot_reads(|| visit.open(&row));
    visit.assert_finished("Main is idle · Esc return");
    let reads: Vec<_> = reads
        .iter()
        .filter(|read| {
            uuid::Uuid::from_bytes(*read.baseline.cursor.thread_id.as_bytes()).to_string()
                == child_id
        })
        .collect();
    assert_eq!(reads.len(), 1);
    assert_eq!(
        reads[0].capabilities.grant.capabilities.as_set(),
        &super::BTreeSet::from([super::SurfaceCapability::ReadSnapshot])
    );
    assert!(reads[0].capabilities.interaction_kinds.is_empty());
    assert!(
        child
            .typed_surface()
            .surface()
            .claim_subscription(&reads[0].subscription)
            .is_none()
    );
    let notes: Vec<_> = visit
        .state
        .transcript
        .messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::System { text, .. }
                if text.starts_with("Delegating") || text.starts_with("Agent completed:") =>
            {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        notes,
        ["Delegating to 1 agent", "Agent completed: mock_usage"]
    );
    assert_eq!(
        visit.control.main_runtime().unwrap().thread_id(),
        parent.thread.thread_id()
    );
    assert!(visit.view.close().unwrap().interactive.is_none());
    parent.shutdown();
}

#[test]
fn a_finished_agent_after_a_resume_is_read_from_its_saved_session() {
    use crate::transcript_state::ChatMessage;
    let (parent, original) = finished_nested();
    let ChildThread {
        thread,
        host,
        mut config,
        home,
    } = parent;
    config.history_mode = orca_core::config::HistoryMode::Resume(thread.thread_id().to_owned());
    thread.shutdown().unwrap();
    host.shutdown().unwrap();
    let host = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
    let thread = host.start_thread(config.clone(), "resumed parent").unwrap();
    let parent = ChildThread {
        thread,
        host,
        config,
        home,
    };
    let row = agent_row(&parent);
    assert_eq!(
        row.subagent_child_thread_id,
        original.subagent_child_thread_id
    );
    assert!(
        parent
            .host
            .handle()
            .resolve_live_thread(row.subagent_child_thread_id.as_ref().unwrap())
            .is_err()
    );
    let mut visit = AgentVisit::new(&parent);
    visit.open(&row);
    visit.assert_finished("Main is idle · Esc return");
    visit
        .state
        .update(super::TuiEvent::BackgroundTasksUpdated(vec![row.clone()]));
    visit.assert_reopen_stays_in_conversation(&row.id);
    let messages = &visit.state.transcript.messages;
    let user_messages: Vec<_> = messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::User(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(user_messages, ["subagent sync mock_usage"]);
    assert!(
        messages.iter().any(
            |message| matches!(message, ChatMessage::ToolCall{name,..} if name=="subagent")
        ),
        "{messages:?}"
    );
    assert!(messages.iter().any(|message| matches!(message, ChatMessage::Assistant(text) | ChatMessage::AssistantChunk{text,..} if text.contains("Mock completed after tool execution."))));
    assert!(!messages.iter().any(|message| matches!(message, ChatMessage::System{text,..} if text.starts_with("Delegating") || text.starts_with("Agent completed:") || text==super::CHECKPOINT)));
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 60);
    assert!(
        !frame.contains("You are a delegated child agent"),
        "{frame}"
    );
    parent.shutdown();
}

#[test]
fn a_finished_agent_whose_session_cannot_be_loaded_shows_its_checkpoint() {
    use crate::transcript_state::ChatMessage;
    use orca_runtime::surface::{
        SurfaceHistoryId, TaskTranscriptItem, TaskTranscriptToolStatus,
    };
    let (parent, row) = finished_nested();
    let id = row.subagent_child_thread_id.as_deref().unwrap();
    let load = || crate::hosted_session::load_saved_history_fallback(id).unwrap();
    for (parent_id, child_id, saved) in [
        (parent.thread.thread_id(), id, None),
        ("wrong-parent", id, Some(load())),
        (parent.thread.thread_id(), "wrong-child", Some(load())),
    ] {
        let messages = super::cold_conversation(parent_id, child_id, saved, || {
            vec![
                TaskTranscriptItem::User {
                    content: DisplayText::new("task"),
                },
                TaskTranscriptItem::Assistant {
                    content: DisplayText::new("reply"),
                },
                TaskTranscriptItem::ToolCall {
                    id: SurfaceHistoryId::try_new("one").unwrap(),
                    name: NonEmptyText::try_new("read").unwrap(),
                },
                TaskTranscriptItem::ToolResult {
                    id: SurfaceHistoryId::try_new("one").unwrap(),
                    content: DisplayText::new("bytes"),
                    status: TaskTranscriptToolStatus::Completed,
                },
            ]
        })
        .messages;
        assert!(
            matches!(&messages[..], [ChatMessage::System{text,..},ChatMessage::User(task),ChatMessage::Assistant(reply),ChatMessage::ToolCall{id,name,status,output:Some(output),diff:None,..}] if text==super::CHECKPOINT && task=="task" && reply=="reply" && id=="one" && name=="read" && status=="completed" && output=="bytes")
        );
    }
    parent.shutdown();
}

pub(crate) fn check_finished_submit() {
    let (parent, row) = finished_nested();
    let mut visit = AgentVisit::new(&parent);
    visit.open(&row);
    visit.assert_finished("Main is idle · Esc return");
    let (actions, source) = crossbeam_channel::unbounded();
    let (sender, events) = crossbeam_channel::unbounded();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        sender,
        visit.control.clone(),
        4,
        4,
    )
    .unwrap();
    let before = visit.state.transcript.messages.len();
    crate::idle_submit_actions::submit_command_line_prompt(
        &mut visit.state,
        &actions,
        "kept draft".into(),
    );
    let rejection = events.recv_timeout(super::Duration::from_secs(5)).unwrap();
    assert!(
        matches!(&rejection,super::TuiEvent::SubmissionRejected {prompt,message,..} if prompt=="kept draft" && message=="this agent has finished: return to the main conversation to send a message")
    );
    visit.state.update(rejection);
    assert_eq!(visit.state.transcript.messages.len(), before + 1);
    assert!(
        matches!(&visit.state.transcript.messages[before - 1], crate::transcript_state::ChatMessage::System {text,..} if text == super::READ_ONLY)
    );
    assert_eq!(
        crate::test_support::frame_string(&mut visit.state, 120, 40)
            .matches(
                "this agent has finished: return to the main conversation to send a message"
            )
            .count(),
        1
    );
    assert!(commands.is_empty());
    dispatcher.shutdown().unwrap();
    parent.shutdown();
}

pub(crate) fn check_finished_edge() {
    use orca_runtime::prompt_queue::PromptQueueAction;

    let parent = parent_with_kept_agents();
    let marker = parent.home.path().join("finish-child");
    let prompt = format!(
        "subagent async mock_stream_release_marker {}",
        marker.display()
    );
    let (sender, events) = crossbeam_channel::unbounded();
    let worker = {
        let thread = parent.thread.clone();
        let config = parent.config.clone();
        std::thread::spawn(move || run_child_turn(&thread, config, &prompt, &sender))
    };
    let row = loop {
        let event = events
            .recv_timeout(super::Duration::from_secs(10))
            .unwrap()
            .into_test_payload();
        if let super::TuiEvent::SurfaceProjectionSynced(projection) = event
            && let Some(row) = projection.workflow_tasks.iter().find(|row| {
                row.status == TaskStatus::Running && row.subagent_child_thread_id.is_some()
            })
        {
            break row.clone();
        }
    };
    let child = parent
        .host
        .handle()
        .resolve_live_thread(row.subagent_child_thread_id.as_deref().unwrap())
        .unwrap();
    // The parent publishes the binding before the child's operation starts.
    // Focus only after the operation has something for the reader to follow.
    wait_for_surface(&child, |snapshot| {
        snapshot
            .foreground_operation
            .as_ref()
            .filter(|operation| operation.terminal.is_none())
            .map(|_| ())
    });
    let mut visit = AgentVisit::new(&parent);
    let (captured, attachment_rx) = crossbeam_channel::bounded(1);
    let thread = parent.thread.clone();
    let id = row.id.clone();
    super::BEFORE_CHILD_RESET.set(Some(Box::new(move |bridge| {
        captured
            .send((bridge.surface.clone(), bridge.client.clone()))
            .unwrap();
        std::fs::write(marker, b"").unwrap();
        worker.join().unwrap();
        let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
        while super::finished_revision(&super::read_parent_snapshot(&thread).unwrap(), &id)
            .is_none()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "main never published the task's end"
            );
            std::thread::sleep(super::Duration::from_millis(10));
        }
        // Keep the child reader parked until retirement so it cannot
        // clear the operation binding ahead of the wrong notices.
        true
    })));
    visit.view.handle(
        super::HostedChildAction::Focus {
            task_id: row.id.clone(),
            expected_revision: row.publication_revision.unwrap(),
        },
        &visit.control,
    );
    let (old_surface, old_client) = attachment_rx.try_recv().unwrap();
    assert!(visit.control.has_focused_child_surface());
    let (actions, source) = crossbeam_channel::unbounded();
    let mut runtime = crate::agent_runtime::TuiAgentRuntime::spawn_hosted(
        source,
        visit.view.main_sender(),
        4,
        visit.control.clone(),
        |_, _, _| {},
    )
    .unwrap();
    let mut end_event = None;
    let mut catalog_delivered = false;
    while end_event.is_none() || !catalog_delivered {
        let event = visit
            .events
            .recv_timeout(super::Duration::from_secs(5))
            .expect("focus delivers the initial catalog and the committed task end");
        if let super::TuiEvent::Attached(attached) = &event {
            match attached.event {
                super::TuiEvent::BackgroundTasksUpdated(_) => {
                    end_event = Some(event);
                    continue;
                }
                super::TuiEvent::MainMcpCatalogWhileVisiting(_) => catalog_delivered = true,
                _ => {}
            }
        }
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
            visit.state.update(payload);
        }
    }
    // Announcing readiness enables main's finished-result wake. Keep its
    // real queue paused while testing how the child end reaches the view.
    assert!(
        parent
            .thread
            .prompt_queue(PromptQueueAction::Pause {
                expected_revision: queue(&parent.thread).revision,
            })
            .unwrap()
            .paused
    );
    crate::hosted_session::announce_runtime_ready(
        &parent.thread,
        &visit.view.main_sender(),
        &visit.control,
    );
    assert_eq!(
        visit.control.runtime_thread().unwrap().thread_id(),
        parent.thread.thread_id()
    );
    let old = visit.state.active_session_attachment.unwrap();
    let visible = || {
        visit.view.visible_binding(
            Some(parent.thread.clone()),
            &visit.view.main_sender(),
            SessionAttachmentId::new(1),
        )
    };
    let ended = agent_row(&parent);
    assert_eq!(ended.status, TaskStatus::Completed);
    let notice = || super::FinishedTask {
        attachment: old,
        task_id: row.id.clone(),
        bound_thread_id: row.subagent_child_thread_id.clone().unwrap(),
    };
    for wrong in [
        super::FinishedTask {
            task_id: "other".into(),
            ..notice()
        },
        super::FinishedTask {
            bound_thread_id: "other".into(),
            ..notice()
        },
        super::FinishedTask {
            attachment: old.next(),
            ..notice()
        },
    ] {
        visit
            .view
            .handle(super::HostedChildAction::Finished(wrong), &visit.control);
        assert!(visit.control.has_focused_child_surface());
        let (child, _, attachment) = visible();
        assert_eq!(
            child.unwrap().thread_id(),
            row.subagent_child_thread_id.as_deref().unwrap()
        );
        assert_eq!(attachment, old);
    }
    crate::renderer_runtime::tests::deliver_to_hosted_view(&runtime,&mut visit.state,end_event.expect("an end committed during open is delivered after reset without another main publication"));
    loop {
        let event = visit
            .events
            .recv_timeout(super::Duration::from_secs(5))
            .expect("renderer and dispatcher install the finished view");
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
            // The finished catalog follows the conversation on the same sender.
            let finished_catalog =
                matches!(payload, super::TuiEvent::MainMcpCatalogWhileVisiting(_));
            visit.state.update(payload);
            if finished_catalog {
                break;
            }
        }
    }
    visit.apply();
    visit.assert_finished("Main is idle · Esc return");
    let current = visit.state.active_session_attachment.unwrap();
    visit.view.handle(
        super::HostedChildAction::Finished(super::FinishedTask {
            attachment: current,
            ..notice()
        }),
        &visit.control,
    );
    assert!(!visit.control.has_focused_child_surface());
    assert!(matches!(
        old_surface.detach(
            &old_client,
            orca_runtime::surface::DetachRequest {
                request_id: super::SurfaceRequestId::new()
            }
        ),
        orca_runtime::surface::DetachResult::AlreadyDetached { .. }
    ));
    assert!(super::FinishedTask::for_view(&visit.state, &[ended]).is_none());
    assert!(visit.events.is_empty());
    assert_eq!(
        visit.control.runtime_thread().unwrap().thread_id(),
        parent.thread.thread_id()
    );
    assert_ne!(visit.state.active_session_attachment, Some(old));
    runtime.shutdown().unwrap();
    drop(actions);
    parent.shutdown();
}

pub(crate) fn check_finished_return() {
    let (parent, row) = finished_nested();
    for has_reader in [false, true] {
        let mut visit = AgentVisit::new(&parent);
        let marker = parent
            .home
            .path()
            .join(format!("release-main-{has_reader}"));
        let prompt = format!("mock_stream_release_marker {}", marker.display());
        let (sender, events) = crossbeam_channel::unbounded();
        let control = if has_reader {
            visit.control.clone()
        } else {
            super::TuiSurfaceTaskControl::isolated_for_test()
        };
        let runtime = parent.thread.typed_surface();
        let config = parent.config.clone();
        let worker = std::thread::spawn(move || {
            crate::surface_actions::TuiSurfaceActions::new(runtime)
                .run_turn(
                    orca_runtime::runtime_host::HostedTurnRequest::new(prompt),
                    config,
                    &control,
                    &sender,
                )
                .unwrap()
        });
        while !matches!(
            events
                .recv_timeout(super::Duration::from_secs(5))
                .unwrap()
                .into_test_payload(),
            super::TuiEvent::MessageDelta(_)
        ) {}
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            visit.open(&row);
            visit.assert_finished("Main is running · Esc return");
            visit
                .view
                .handle(super::HostedChildAction::Return, &visit.control);
            visit.apply();
            assert!(!visit.state.finished_child);
            assert!(visit.state.conversation_target().task_id().is_none());
            assert_eq!(visit.state.status, crate::types::AppStatus::Running);
            assert_eq!(
                visit.state.lifecycle_cursor.as_ref().unwrap().live,
                has_reader
            );
        }));
        std::fs::write(marker, b"").unwrap();
        worker.join().unwrap();
        if let Err(panic) = checked {
            std::panic::resume_unwind(panic);
        }
    }
    parent.shutdown();
}

#[test]
fn failed_and_blocked_agent_end_lines_name_the_agent_live_and_after_resume() {
    use crate::transcript_state::ChatMessage;
    let parent = ChildThread::configured(|config| {
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
    });
    parent.host.handle().keep_subagents_in_process();
    let (sender, events) = crossbeam_channel::unbounded();
    run_child_turn(
        &parent.thread,
        parent.config.clone(),
        "subagent sync mock_fail",
        &sender,
    );
    let mut state = AgentVisit::new(&parent).state;
    for event in events.try_iter() {
        state.update(event.into_test_payload());
    }
    let resumed = resume_parent(parent);
    let snapshot = super::read_parent_snapshot(&resumed.thread).unwrap();
    let rebuilt = crate::surface_projection::history_messages_from_surface_snapshot(&snapshot);
    let mut blocked = snapshot.clone();
    let task = blocked
        .tasks
        .iter_mut()
        .find(|task| task.task_type == orca_runtime::surface::SurfaceTaskType::Subagent)
        .unwrap();
    task.status = orca_runtime::surface::SurfaceTaskStatus::Blocked;
    task.description = orca_runtime::surface::DisplayText::new("scout");
    task.error = Some(orca_runtime::surface::DisplayText::new("offline"));
    let mut blocked_live = AgentVisit::new(&resumed).state;
    blocked_live.update(crate::protocol::TuiEvent::SurfaceProjectionSynced(
        Box::new(SurfaceProjectionState::from_surface_snapshot(&blocked)),
    ));
    let blocked_rebuilt =
        crate::surface_projection::history_messages_from_surface_snapshot(&blocked);
    let lines = [
        &state.transcript.messages,
        &rebuilt,
        &blocked_live.transcript.messages,
        &blocked_rebuilt,
    ]
    .map(|messages| {
        messages
            .iter()
            .filter_map(|message| match message {
                ChatMessage::System { text, .. }
                    if text.starts_with("Agent failed: ")
                        || text.starts_with("Agent blocked: ") =>
                {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        lines,
        [
            ["Agent failed: mock_fail"],
            ["Agent failed: mock_fail"],
            ["Agent blocked: scout"],
            ["Agent blocked: scout"]
        ]
    );
    for (app, reason) in [
        (&mut state, "mock child failure requested"),
        (&mut blocked_live, "offline"),
    ] {
        app.panel_mode = crate::types::PanelMode::Agents;
        let frame = crate::test_support::frame_string(app, 120, 40);
        assert!(frame.contains(&format!("error {reason}")), "{frame}");
    }
    resumed.shutdown();
}

#[test]
fn a_uuid_sync_batch_has_no_launch_item_live_or_rebuilt() {
    use crate::transcript_state::ChatMessage;
    let child = ChildThread::configured(|config| {
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto
    });
    child.host.handle().keep_subagents_in_process();
    let (sender, events) = crossbeam_channel::unbounded();
    run_child_turn(
        &child.thread,
        child.config.clone(),
        "subagent batch schema_fail",
        &sender,
    );
    let snapshot = super::read_parent_snapshot(&child.thread).unwrap();
    let requests: Vec<_> = snapshot
        .tools
        .iter()
        .filter(|tool| tool.request.name.as_str() == "subagent")
        .collect();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|tool| tool.result.is_none()));
    assert!(!snapshot.items.iter().any(|item| matches!(
        item,
        orca_runtime::surface::SurfaceItem::ToolResultMessage { .. }
    )));
    assert_eq!(snapshot.subagents.len(), 2);
    let batch = &snapshot.subagents[0].batch_id;
    uuid::Uuid::parse_str(batch.as_str()).unwrap();
    assert!(
        snapshot
            .subagents
            .iter()
            .all(|agent| &agent.batch_id == batch && agent.batch_size == 2)
    );
    let mut state = crate::types::AppState::new(
        crossbeam_channel::unbounded().0,
        "test".into(),
        "mock".into(),
        "/tmp".into(),
    );
    for event in events.try_iter() {
        state.update(event.into_test_payload());
    }
    let rows = |messages: &[ChatMessage]| {
        messages
            .iter()
            .filter_map(|message| match message {
                ChatMessage::System { text, .. } if text.starts_with("Delegating") => {
                    Some("launch")
                }
                ChatMessage::System { text, .. } if text.starts_with("Agent completed:") => {
                    Some("success")
                }
                ChatMessage::System { text, .. } if text.starts_with("Agent failed:") => {
                    Some("failure")
                }
                ChatMessage::Assistant(text) | ChatMessage::AssistantChunk { text, .. }
                    if text.contains("Mock completed after tool execution.") =>
                {
                    Some("reply")
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let live = rows(&state.transcript.messages);
    let rebuilt =
        rows(&crate::surface_projection::history_messages_from_surface_snapshot(&snapshot));
    assert_eq!(live.len(), 4, "{live:?}");
    assert_eq!((live[0], live[3]), ("launch", "reply"));
    let saved =
        crate::hosted_session::load_saved_history_fallback(child.thread.thread_id()).unwrap();
    let records = std::fs::read_to_string(saved.path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    let mut launches = Vec::new();
    let mut ends = Vec::new();
    let mut replies = Vec::new();
    for pair in records.windows(2) {
        let [prepared, committed] = pair else {
            unreachable!()
        };
        if prepared["type"] != "runtime.surface_commit.prepared"
            || committed["type"] != "runtime.surface_commit.committed"
            || prepared["commit_id"] != committed["commit_id"]
            || prepared["batch_digest"] != committed["batch_digest"]
        {
            continue;
        }
        for envelope in prepared["batch"]["events"].as_array().unwrap() {
            let seq = prepared["cursor_before"].as_u64().unwrap()
                + envelope["ordinal"].as_u64().unwrap();
            let event = &envelope["event"];
            if event["Subagent"]["Started"].is_object() {
                launches.push(seq);
            }
            if event["Subagent"]["Completed"].is_object() {
                ends.push(seq);
            }
            if event["Assistant"]["ResponseCompleted"]["response"]["message_item"]["text"]
                == "Mock completed after tool execution."
            {
                replies.push(seq);
            }
        }
    }
    assert_eq!((launches.len(), ends.len(), replies.len()), (2, 2, 1));
    assert!(launches[1] < ends[0] && ends[1] < replies[0]);

    let (returned, cold) = returned_and_resumed_main(child, &state);
    assert_eq!(
        [&rebuilt, &rows(&returned), &rows(&cold)],
        [&live, &live, &live],
        "main commit positions: launches={launches:?}, ends={ends:?}, reply={replies:?}"
    );
    for ends in [&live[1..3], &rebuilt[1..3]] {
        assert_eq!(ends.len(), 2);
        assert!(ends.contains(&"success") && ends.contains(&"failure"));
    }
}

fn attach_schedule_controls(parent: &ChildThread, now_ms: i64) {
    use orca_runtime::prompt_queue::PromptQueueAction;
    parent
        .thread
        .schedules()
        .unwrap()
        .set_clock(super::Arc::new(move || now_ms));
    parent.host.handle().keep_subagents_in_process();
    parent.thread.prompt_queue(PromptQueueAction::List).unwrap();
    parent
        .thread
        .set_prompt_queue_event_observer(super::Arc::new(
            |_: &orca_core::event_schema::EventEnvelope| Ok(()),
        ));
}

struct HoldRun {
    release: crossbeam_channel::Receiver<()>,
}

impl orca_runtime::runtime_host::ThreadOperationExecutor for HoldRun {
    fn run_turn(
        &self,
        thread: &mut orca_runtime::thread::RuntimeThread,
        request: &orca_runtime::runtime_host::HostedTurnRequest,
        generation: &orca_runtime::runtime_host::GenerationContext,
        events: &mut orca_core::event_schema::EventFactory,
        writer: &mut (dyn std::io::Write + Send),
        cancel: &orca_core::cancel::CancelToken,
    ) -> std::io::Result<orca_runtime::runtime_host::ThreadOperationOutcome> {
        if request.prompt().starts_with("<scheduled-run ") {
            let _ = self.release.recv_timeout(super::Duration::from_secs(15));
        }
        orca_runtime::runtime_host::RuntimeHost::default_executor_for_test()
            .run_turn(thread, request, generation, events, writer, cancel)
    }
}

fn held_schedule_parent() -> (ChildThread, crossbeam_channel::Sender<()>) {
    held_schedule_parent_with(0, |_| {})
}

fn held_schedule_parent_with(
    now_ms: i64,
    configure: impl FnOnce(&mut orca_core::config::RunConfig),
) -> (ChildThread, crossbeam_channel::Sender<()>) {
    use orca_runtime::runtime_host::RuntimeHost;
    let (release, wait) = crossbeam_channel::bounded(1);
    let parent = ChildThread::with_host(
        || {
            RuntimeHost::start_with_executor(super::Arc::new(HoldRun { release: wait }))
                .unwrap()
        },
        |config| {
            config.alarms.interactive = true;
            configure(config);
        },
    );
    attach_schedule_controls(&parent, now_ms);
    (parent, release)
}

fn wait_for_schedule(predicate: impl FnMut() -> bool) {
    wait_for_schedule_value({
        let mut predicate = predicate;
        move || predicate().then_some(())
    });
}

fn wait_for_schedule_value<T>(mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "schedule effect did not arrive"
        );
        std::thread::sleep(super::Duration::from_millis(10));
    }
}

fn start_held_run(
    parent: &ChildThread,
    task: &orca_runtime::schedules::Task,
) -> orca_runtime::schedules::LiveRun {
    parent
        .thread
        .schedule_control(orca_runtime::runtime_host::ScheduleControl::RunNow {
            id: task.id.clone(),
        })
        .unwrap();
    let store = parent.thread.schedules().unwrap();
    wait_for_schedule_value(|| {
        store
            .view()
            .live
            .into_iter()
            .find(|run| run.thread_id.is_some())
    })
}

fn schedule_key(
    state: &mut AppState,
    config: &orca_core::config::RunConfig,
    actions: &crossbeam_channel::Sender<crate::protocol::UserAction>,
    input: &[crossterm::event::KeyCode],
) {
    use crate::input_event_actions::BatchedInputEvent;
    use crate::terminal_presentation::{TerminalPresentation, TerminalPresentationProfile};
    use crossterm::event::{Event, KeyEvent, KeyModifiers};
    let mut config = config.clone();
    let shared = super::Arc::new(super::Mutex::new(config.clone()));
    let preloaded = super::Arc::new(super::Mutex::new(None));
    let theme = crate::theme::Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = crate::vim::VimState::new(false);
    let mut textarea = crate::composer_textarea::make_textarea(&vim, &theme);
    let mut terminal = TerminalPresentation::new(
        false,
        TerminalPresentationProfile {
            osc9_supported: false,
            tmux_passthrough: false,
        },
    );
    for &key in input {
        crate::renderer_input_router::RendererInputRouter::new(
            state,
            &mut config,
            &shared,
            actions,
            &preloaded,
            &mut textarea,
            &mut vim,
            &theme,
            &mut terminal,
            &None,
        )
        .route(
            BatchedInputEvent::Event(Event::Key(KeyEvent::new(key, KeyModifiers::NONE))),
            std::time::Instant::now(),
            || Ok(()),
        )
        .unwrap();
    }
}

fn publish_main_schedule(visit: &mut AgentVisit, parent: &ChildThread) {
    let attachment = visit.state.active_session_attachment.unwrap();
    let (sender, events) = crossbeam_channel::unbounded();
    super::project_returned_main(
        &parent.thread,
        &super::read_parent_snapshot(&parent.thread).unwrap(),
        attachment,
        &sender,
        &visit.control,
        &super::Arc::new(super::Mutex::new(super::AttachmentRouting::new(attachment))),
    )
    .unwrap();
    for event in events.try_iter() {
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
            visit.state.update(payload);
        }
    }
}

#[test]
fn recurring_run_workspace_opens_queues_and_stops_a_deleted_tasks_run() {
    use crate::protocol::{TuiEvent, UserAction};
    use crossterm::event::KeyCode;
    use orca_runtime::prompt_queue::PromptQueueAction;
    let (parent, release) = held_schedule_parent();
    let store = parent.thread.schedules().unwrap();
    let task = crate::surfaces::schedule::tests::create_task(&store, "Commit digest", 10);
    let run = start_held_run(&parent, &task);
    let child = parent
        .host
        .handle()
        .resolve_live_thread(run.thread_id.as_deref().unwrap())
        .unwrap();
    let mut binding_in_flight = run.clone();
    binding_in_flight.thread_id = None;
    store.set_live(binding_in_flight);
    assert_eq!(
        super::scheduled_child_binding(&parent.thread, &run.agent_task_id)
            .err()
            .unwrap(),
        "the selected child has no live conversation"
    );
    store.set_live(run.clone());
    let mut visit = AgentVisit::new(&parent);
    store.delete(&task.id).unwrap();
    visit
        .state
        .update(crate::protocol::TuiEvent::SchedulesUpdated(Some(
            store.view(),
        )));
    visit.state.show_agents();
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(frame.contains("Commit digest · scheduled"), "{frame}");
    assert!(!frame.contains("No tasks yet"), "{frame}");
    let (actions, sent) = crossbeam_channel::unbounded();
    crate::agent_workspace_actions::handle_agent_workspace_key(
        KeyCode::Enter,
        &mut visit.state,
        &actions,
    );
    let UserAction::FocusChildThread { task_id, .. } = sent.try_recv().unwrap() else {
        panic!("focus action");
    };
    visit.view.handle(
        super::HostedChildAction::Focus {
            task_id,
            expected_revision: u64::MAX,
        },
        &visit.control,
    );
    visit.apply();
    assert_eq!(
        visit.state.conversation_target().task_id(),
        Some(run.agent_task_id.as_str())
    );
    assert!(visit.state.agent_display_tasks().is_empty());
    visit.state.console = Some(Default::default());
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(
        frame.contains("← Main · Commit digest · scheduled"),
        "{frame}"
    );
    let target = visit.state.submission_target(false);
    let queued = || UserAction::QueuePrompt {
        target: target.clone(),
        prompt: "only for the run".into(),
        bindings: Default::default(),
        images: Vec::new(),
    };
    let mut message: Vec<_> = "only for the run".chars().map(KeyCode::Char).collect();
    message.push(KeyCode::Enter);
    schedule_key(&mut visit.state, &parent.config, &actions, &message);
    let action = sent.try_recv().expect("typed message action");
    assert!(
        matches!(&action, UserAction::QueuePrompt { prompt, .. } | UserAction::SubmitWithMentions { prompt, .. } if prompt == "only for the run")
    );
    visit
        .view
        .send_to_agent(&target, action)
        .unwrap_or_else(|error| panic!("{}", error.message));
    assert_eq!(
        child
            .prompt_queue(PromptQueueAction::List)
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(
        parent
            .thread
            .prompt_queue(PromptQueueAction::List)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        super::read_parent_snapshot(&parent.thread)
            .unwrap()
            .tasks
            .is_empty()
    );
    let mut rebound = run.clone();
    rebound.thread_id = Some(uuid::Uuid::new_v4().to_string());
    store.set_live(rebound);
    assert_eq!(
        visit
            .view
            .send_to_agent(&target, queued())
            .err()
            .unwrap()
            .message,
        "the conversation is unavailable"
    );
    store.set_live(run.clone());

    let (events, notices) = crossbeam_channel::unbounded();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        sent,
        events,
        visit.control.clone(),
        8,
        8,
    )
    .unwrap();
    let stop = [
        KeyCode::Char('/'),
        KeyCode::Char('s'),
        KeyCode::Char('t'),
        KeyCode::Char('o'),
        KeyCode::Char('p'),
        KeyCode::Enter,
    ];
    schedule_key(&mut visit.state, &parent.config, &actions, &stop);
    assert!(
        matches!(notices.recv_timeout(super::Duration::from_secs(10)).unwrap(),
        TuiEvent::Notice(text) if text == "Stopping \"Commit digest · scheduled\".")
    );
    assert!(commands.is_empty());
    release.send(()).unwrap();
    wait_for_schedule(|| store.view().live.is_empty());
    let record = store.runs(&task.id, 1).unwrap().pop().unwrap();
    assert_eq!(
        record.outcome,
        orca_runtime::schedules::Outcome::Interrupted
    );
    assert_eq!(record.reason.as_deref(), Some("Stopped by you"));
    assert_eq!(
        super::scheduled_child_binding(&parent.thread, &run.agent_task_id)
            .err()
            .unwrap(),
        "the selected child is no longer running"
    );
    assert_eq!(
        visit
            .view
            .send_to_agent(&target, queued())
            .err()
            .unwrap()
            .message,
        crate::hosted_view::FINISHED_AGENT
    );
    assert_eq!(
        visit.state.conversation_target().task_id(),
        Some(run.agent_task_id.as_str())
    );
    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    visit.apply();
    assert!(visit.state.conversation_target().task_id().is_none());
    visit.state.show_agents();
    let frame = crate::test_support::frame_string(&mut visit.state, 120, 40);
    assert!(frame.contains("No tasks yet"), "{frame}");
    dispatcher.shutdown().unwrap();
    drop(visit);
    parent.shutdown();
}

#[test]
fn schedule_records_replay_a_compressed_run_after_shutdown() {
    use crate::protocol::UserAction;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use orca_runtime::thread_store::{compress_session, delete_session};

    let (parent, release) = held_schedule_parent();
    let store = parent.thread.schedules().unwrap();
    let task = crate::surfaces::schedule::tests::create_task(&store, "Commit digest", 10);
    let first = start_held_run(&parent, &task);
    let session = first.thread_id.as_deref().unwrap();
    release.send(()).unwrap();
    wait_for_schedule(|| store.view().live.is_empty());
    store.delivered(&first.run_id).unwrap();
    let second = start_held_run(&parent, &task);
    assert_ne!(second.run_id, first.run_id);
    wait_for_schedule(|| parent.host.handle().resolve_live_thread(session).is_err());
    // The host forgets a thread only after its actor has ended and released the lease.
    let compressed = compress_session(session).unwrap();
    let bytes = std::fs::read(&compressed).unwrap();

    let mut visit = AgentVisit::new(&parent);
    publish_main_schedule(&mut visit, &parent);
    let (actions, sent) = crossbeam_channel::unbounded();
    let key = |state: &mut AppState, code| {
        crate::command_surface_actions::handle_command_surface_key(
            state,
            KeyEvent::new(code, KeyModifiers::NONE),
            &actions,
        );
    };
    let theme = crate::theme::Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = crate::vim::VimState::new(false);
    let mut textarea = crate::composer_textarea::make_textarea_with_text_at_cursor(
        "keep this main draft",
        4,
        &vim,
        &theme,
    );
    let mut presentation = crate::terminal_presentation::TerminalPresentation::new(
        false,
        crate::terminal_presentation::TerminalPresentationProfile {
            osc9_supported: false,
            tmux_passthrough: false,
        },
    );
    let pending = crate::bridge::PendingWorkflowNotifications::new();
    let mut apply = |visit: &mut AgentVisit, textarea: &mut ratatui_textarea::TextArea| {
        for event in visit.events.try_iter() {
            if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
                crate::runtime_event_actions::handle_runtime_event(
                    payload,
                    &mut visit.state,
                    &actions,
                    &pending,
                    textarea,
                    &mut vim,
                    &theme,
                    &mut presentation,
                );
            }
        }
    };
    crate::surfaces::schedule::open(&mut visit.state);
    key(&mut visit.state, KeyCode::Enter);
    let UserAction::ReadSchedule(read) = sent.try_recv().unwrap() else {
        panic!("runs page read");
    };
    visit.state.update(crate::action_dispatcher::read_schedule(
        Some(&parent.thread),
        read,
    ));
    key(&mut visit.state, KeyCode::Enter);
    let UserAction::FocusScheduleRun(request) = sent.try_recv().expect("live run focus") else {
        panic!("live run focus");
    };
    visit.view.handle(
        super::HostedChildAction::ScheduleRun(request),
        &visit.control,
    );
    apply(&mut visit, &mut textarea);
    assert!(textarea.is_empty());
    textarea.insert_str("unsent run draft");
    assert_eq!(
        visit.state.conversation_target().task_id(),
        Some(second.agent_task_id.as_str())
    );
    let target = visit.state.submission_target(false);
    let message = |target| UserAction::QueuePrompt {
        target,
        prompt: "Only for the run".into(),
        bindings: Default::default(),
        images: Vec::new(),
    };
    visit
        .view
        .send_to_agent(&target, message(target.clone()))
        .unwrap_or_else(|error| panic!("{}", error.message));

    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    apply(&mut visit, &mut textarea);
    assert_eq!(
        crate::composer_textarea::textarea_text(&textarea),
        "keep this main draft"
    );
    assert_eq!(textarea.cursor(), (0, 4));
    key(&mut visit.state, KeyCode::Down);
    assert_eq!(visit.state.command_surface.as_ref().unwrap().selected, 1);
    let open_ended = |visit: &mut AgentVisit| {
        key(&mut visit.state, KeyCode::Enter);
        let UserAction::FocusScheduleRun(request) = sent.try_recv().expect("ended run focus")
        else {
            panic!("ended run focus");
        };
        visit.view.handle(
            super::HostedChildAction::ScheduleRun(request),
            &visit.control,
        );
        visit.apply();
        assert!(visit.state.finished_child);
    };
    open_ended(&mut visit);
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(
        frame.contains("Mock completed after tool execution."),
        "{frame}"
    );
    let target = visit.state.submission_target(false);
    let refusal = visit
        .view
        .send_to_agent(&target, message(target.clone()))
        .unwrap_err();
    assert!(
        refusal.message.contains("This run has ended"),
        "{}",
        refusal.message
    );
    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    visit.apply();
    assert_eq!(visit.state.command_surface.as_ref().unwrap().selected, 1);
    assert_eq!(
        visit.state.surface_session.thread_id().as_deref(),
        Some(parent.thread.thread_id())
    );
    assert_eq!(std::fs::read(&compressed).unwrap(), bytes);
    assert!(parent.host.handle().resolve_live_thread(session).is_err());

    delete_session(session).unwrap();
    open_ended(&mut visit);
    assert!(matches!(visit.state.transcript.messages.as_slice(),
        [crate::transcript_state::ChatMessage::System { text, .. }]
        if text == "This run's conversation was removed by risso storage."));
    visit
        .view
        .handle(super::HostedChildAction::Return, &visit.control);
    visit.apply();
    let cleared = parent.thread.clear_schedule_history(&task.id).unwrap();
    assert_eq!(
        (cleared.records, cleared.conversations, cleared.stayed),
        (1, 0, 0)
    );
    assert!(store.runs_page(&task.id, None, 20).unwrap().is_empty());
    visit.state.clear_command_surface();
    visit
        .state
        .update(super::TuiEvent::SchedulesUpdated(Some(store.view())));
    visit.state.show_agents();
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(frame.contains("1 task · 1 active"), "{frame}");
    assert!(
        frame.contains("Commit digest · scheduled · running"),
        "{frame}"
    );
    assert!(
        visit
            .state
            .agent_display_tasks()
            .iter()
            .all(|row| row.id != first.agent_task_id)
    );
    assert!(
        visit
            .state
            .agent_display_tasks()
            .iter()
            .any(|row| row.id == second.agent_task_id)
    );
    release.send(()).unwrap();
    drop(visit);
    parent.shutdown();
}

fn load_schedule_catalog(state: &mut AppState, parent: &ChildThread) -> Vec<String> {
    let page = orca_runtime::thread_store::list_session_page(0, 100, false, None).unwrap();
    let owner = parent.thread.session_id().unwrap();
    let saved_runs = page
        .sessions
        .iter()
        .filter(|session| {
            session.parent_id.as_deref() == Some(owner) && session.is_scheduled_run().unwrap()
        })
        .map(|session| session.session_id.clone())
        .collect::<Vec<_>>();
    let catalog = crate::session_catalog::SessionCatalog::from_page(&state.project_path, page);
    for session in catalog.children_of(owner) {
        assert!(!saved_runs.contains(&session.session_id));
    }
    state
        .console
        .get_or_insert_with(Default::default)
        .threads
        .catalog = Some(catalog);
    saved_runs
}

fn hosted_switch_events(
    parent: &ChildThread,
    state: &mut AppState,
    current: &mut Option<super::RuntimeThreadHandle>,
    action: crate::hosted_session_lifecycle::HostedSessionAction,
) -> Vec<super::TuiEvent> {
    use crate::protocol::TuiEvent;
    let (root, events) = crossbeam_channel::unbounded();
    let mut sender = root.clone();
    let mut attachment = state
        .active_session_attachment
        .unwrap_or(SessionAttachmentId::new(1));
    let routing = super::Arc::new(super::Mutex::new(super::AttachmentRouting::new(attachment)));
    let control = super::TuiSurfaceTaskControl::isolated_for_test();
    crate::hosted_session_lifecycle::handle_hosted_session_action(
        action,
        current,
        &parent.host.handle(),
        &super::Arc::new(super::Mutex::new(parent.config.clone())),
        &Default::default(),
        &crate::bridge::PendingWorkflowNotifications::new(),
        &root,
        &mut sender,
        &mut attachment,
        &routing,
        &control,
    );
    sender
        .send(TuiEvent::Notice("end of switch events".into()))
        .unwrap();
    let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
    let mut received = Vec::new();
    loop {
        let event = events.recv_deadline(deadline).unwrap();
        if let Ok(Some(event)) = accept_attached_tui_event(state, event) {
            if matches!(&event, TuiEvent::Notice(text) if text == "end of switch events") {
                return received;
            }
            state.update(event.clone());
            received.push(event);
        }
    }
}

fn assert_switch_notice(events: &[super::TuiEvent], expected: Option<&str>) {
    use crate::protocol::TuiEvent;
    let mut new_view = false;
    let mut notices = Vec::new();
    for event in events {
        match event {
            TuiEvent::NewSessionStarted | TuiEvent::HistoryLoaded { .. } => new_view = true,
            TuiEvent::Notice(text) if text.starts_with("Stopped ") => {
                assert!(
                    new_view,
                    "notice was sent before the new conversation was shown"
                );
                notices.push(text.as_str());
            }
            _ => {}
        }
    }
    assert_eq!(notices, expected.into_iter().collect::<Vec<_>>());
}

#[test]
fn leaving_runs_stops_them_on_new_fork_and_resume_and_keeps_the_timetable() {
    use crate::hosted_session_lifecycle::HostedSessionAction;
    use orca_runtime::schedules::{Days, Outcome, Rule, TaskDraft, TaskMode};
    for switch in ["new", "fork", "resume"] {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (parent, release) = held_schedule_parent_with(now_ms, |_| {});
        let saved = parent
            .host
            .start_thread(parent.config.clone(), "another conversation")
            .unwrap();
        let saved_id = saved.session_id().unwrap().to_owned();
        saved.shutdown().unwrap();
        let store = parent.thread.schedules().unwrap();
        let task = store
            .commit(
                store
                    .normalize(
                        None,
                        TaskDraft {
                            name: "Commit digest".into(),
                            prompt: "Report changes".into(),
                            mode: TaskMode::AutoEdit,
                            model: None,
                            rule: Rule::At {
                                hour: 9,
                                minute: 0,
                                days: Days::Every,
                            },
                            run_limit_secs: None,
                            failure_limit: None,
                        },
                        &chrono::Local,
                    )
                    .unwrap(),
            )
            .unwrap();
        let original_id = parent.thread.session_id().unwrap().to_owned();
        let mut visit = AgentVisit::new(&parent);
        let run = start_held_run(&parent, &task);
        publish_main_schedule(&mut visit, &parent);
        assert_eq!(visit.state.schedules.as_ref().unwrap().live, [run]);
        let mut current = Some(parent.thread.clone());
        let action = match switch {
            "new" => HostedSessionAction::New,
            "fork" => HostedSessionAction::ForkCurrent { title: None },
            _ => HostedSessionAction::ResumeSaved {
                session_id: saved_id,
            },
        };
        let events = hosted_switch_events(&parent, &mut visit.state, &mut current, action);
        release.send(()).unwrap();
        let notice = "Stopped 1 run of a recurring task.";
        assert_switch_notice(&events, Some(notice));
        let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
        assert_eq!(frame.matches(notice).count(), 1, "{frame}");
        assert!(
            current
                .as_ref()
                .unwrap()
                .schedules()
                .unwrap()
                .list()
                .is_empty()
        );
        wait_for_schedule(|| store.view().live.is_empty());
        let run = store.runs(&task.id, 1).unwrap().pop().unwrap();
        assert_eq!(run.outcome, Outcome::Interrupted);
        assert_eq!(
            run.reason.as_deref(),
            Some("The conversation was closed during the run")
        );
        wait_for_schedule(|| {
            parent
                .host
                .handle()
                .resolve_live_thread(&original_id)
                .is_err()
        });
        let events = hosted_switch_events(
            &parent,
            &mut visit.state,
            &mut current,
            HostedSessionAction::ResumeSaved {
                session_id: original_id,
            },
        );
        assert_switch_notice(&events, None);
        let reopened = current.unwrap();
        let view = reopened.schedules().unwrap().view();
        assert!(view.live.is_empty());
        assert_eq!(view.tasks[0].next_due_at_ms, task.next_due_at_ms);
        assert_eq!(view.tasks[0].failures_in_a_row, 0);
        assert_eq!(visit.state.schedules.as_ref(), Some(&view));
        visit.state.show_agents();
        let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
        assert!(frame.contains("No tasks yet"), "{frame}");
        visit.state.show_conversation();
        crate::surfaces::schedule::open(&mut visit.state);
        let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
        let next = crate::surfaces::schedule::format_due_time(
            task.next_due_at_ms.unwrap(),
            None,
            &chrono::Local,
        );
        assert!(frame.contains(" · last interrupted"), "{frame}");
        assert!(frame.contains(&next), "{next}: {frame}");
        reopened.shutdown().unwrap();
        drop(visit);
        parent.host.shutdown().unwrap();
    }
}

#[test]
fn leaving_runs_counts_an_end_waiting_for_its_journal() {
    use crate::hosted_session_lifecycle::HostedSessionAction;
    let (parent, release) = held_schedule_parent();
    let store = parent.thread.schedules().unwrap();
    let ending = crate::surfaces::schedule::tests::create_task(&store, "Finished digest", 10);
    let running = crate::surfaces::schedule::tests::create_task(&store, "Held digest", 10);
    let journal = orca_runtime::tasks::scheduled_task_dir(
        parent.thread.session_id().unwrap(),
        &ending.id,
    )
    .unwrap()
    .join("runs.jsonl");
    std::fs::create_dir_all(&journal).unwrap();
    let ended = start_held_run(&parent, &ending);
    release.send(()).unwrap();
    let registry = parent.thread.task_registry();
    wait_for_schedule(|| {
        !registry
            .get(&ended.agent_task_id)
            .unwrap()
            .status
            .is_active()
    });
    // The actor settled the agent before trying to save the end. The
    // directory at the journal path keeps the live entry in the view.
    parent
        .thread
        .prompt_queue(orca_runtime::prompt_queue::PromptQueueAction::List)
        .unwrap();
    parent.thread.schedule_run_now(&running.id).unwrap();
    assert_eq!(store.view().live.len(), 2);
    let mut current = Some(parent.thread.clone());
    let mut visit = AgentVisit::new(&parent);
    publish_main_schedule(&mut visit, &parent);
    assert_eq!(visit.state.schedules.as_ref().unwrap().live.len(), 2);
    let events = hosted_switch_events(
        &parent,
        &mut visit.state,
        &mut current,
        HostedSessionAction::New,
    );
    std::fs::remove_dir(journal).unwrap();
    release.send(()).unwrap();
    assert_switch_notice(&events, Some("Stopped 2 runs of recurring tasks."));
    current.unwrap().shutdown().unwrap();
    drop(visit);
    parent.host.shutdown().unwrap();
}

#[test]
fn leaving_runs_does_nothing_when_the_switch_is_refused() {
    use crate::hosted_session_lifecycle::HostedSessionAction;
    let (parent, release) = held_schedule_parent();
    let store = parent.thread.schedules().unwrap();
    let task = crate::surfaces::schedule::tests::create_task(&store, "Commit digest", 10);
    let run = start_held_run(&parent, &task);
    let mut current = Some(parent.thread.clone());
    let mut visit = AgentVisit::new(&parent);
    publish_main_schedule(&mut visit, &parent);
    let events = hosted_switch_events(
        &parent,
        &mut visit.state,
        &mut current,
        HostedSessionAction::ResumeSaved {
            session_id: "missing session".into(),
        },
    );
    assert!(events.iter().any(
        |event| matches!(event, super::TuiEvent::OperationRejected(message)
        if message.starts_with("failed to load saved conversation: "))
    ));
    assert_switch_notice(&events, None);
    assert_eq!(store.view().live, [run.clone()]);
    assert_eq!(current.unwrap().thread_id(), parent.thread.thread_id());
    assert!(
        !parent
            .thread
            .task_registry()
            .get(&run.agent_task_id)
            .unwrap()
            .control
            .cancel
            .is_cancelled()
    );
    release.send(()).unwrap();
    wait_for_schedule(|| store.view().live.is_empty());
    assert_eq!(
        store.runs(&task.id, 1).unwrap()[0].outcome,
        orca_runtime::schedules::Outcome::Report
    );
    drop(visit);
    parent.shutdown();
}

#[test]
fn leaving_runs_reopen_recovers_a_run_that_outlived_the_owner() {
    use crate::hosted_session_lifecycle::HostedSessionAction;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (parent, release) = held_schedule_parent_with(now_ms, |_| {});
    let store = parent.thread.schedules().unwrap();
    let task = crate::surfaces::schedule::tests::create_task(&store, "Slow digest", 10);
    let owner = parent.thread.session_id().unwrap().to_owned();
    let run = start_held_run(&parent, &task);
    let child_id = run.thread_id.unwrap();
    let host = parent.host.handle();
    let mut visit = AgentVisit::new(&parent);
    let mut current = Some(parent.thread.clone());
    publish_main_schedule(&mut visit, &parent);
    let events = hosted_switch_events(
        &parent,
        &mut visit.state,
        &mut current,
        HostedSessionAction::New,
    );
    assert_switch_notice(&events, Some("Stopped 1 run of a recurring task."));
    wait_for_schedule(|| host.resolve_live_thread(&owner).is_err());
    assert!(host.resolve_live_thread(&child_id).is_ok());
    release.send(()).unwrap();
    wait_for_schedule(|| host.resolve_live_thread(&child_id).is_err());

    let events = hosted_switch_events(
        &parent,
        &mut visit.state,
        &mut current,
        HostedSessionAction::ResumeSaved { session_id: owner },
    );
    assert_switch_notice(&events, None);
    let reopened = current.unwrap();
    let restored = reopened.schedules().unwrap();
    let runs = restored.runs(&task.id, 5).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].reason.as_deref(), Some("Risso quit during the run"));
    assert!(visit.state.schedules.as_ref().unwrap().live.is_empty());
    visit.state.show_agents();
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(frame.contains("No tasks yet"), "{frame}");
    visit.state.show_conversation();
    crate::surfaces::schedule::open(&mut visit.state);
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(frame.contains(" · last interrupted"), "{frame}");
    assert_eq!(restored.view().tasks[0].next_due_at_ms, task.next_due_at_ms);
    reopened.shutdown().unwrap();
    drop(visit);
    parent.host.shutdown().unwrap();
}

#[test]
fn compressed_main_and_agent_resume_with_their_hosted_rows() {
    use crate::transcript_state::ChatMessage;
    use orca_core::config::HistoryMode;
    use orca_runtime::thread_store::{archive_session, compress_session, list_session_page};

    let rows = |thread: &super::RuntimeThreadHandle, mode: &HistoryMode| {
        let (sender, events) = crossbeam_channel::unbounded();
        crate::hosted_session::emit_typed_history_snapshot(thread, mode, None, &sender)
            .unwrap();
        let super::TuiEvent::HistoryLoaded { messages, .. } = events.try_recv().unwrap() else {
            panic!("expected hosted history rows");
        };
        messages
    };
    let parent = ChildThread::configured(|config| {
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
    });
    let (sender, _) = crossbeam_channel::unbounded();
    run_child_turn(
        &parent.thread,
        parent.config.clone(),
        "subagent sync mock_usage",
        &sender,
    );
    let main = parent.thread.session_id().unwrap().to_owned();
    let agent = list_session_page(0, 100, false, None)
        .unwrap()
        .sessions
        .into_iter()
        .find(|session| session.parent_id.as_deref() == Some(main.as_str()))
        .unwrap()
        .session_id;
    parent.host.shutdown().unwrap();

    let host = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
    let paths =
        [(main, "subagent sync mock_usage"), (agent, "mock_usage")].map(|(id, prompt)| {
            let mut config = parent.config.clone();
            config.history_mode = HistoryMode::Resume(id.clone());
            let active = host
                .start_thread(config.clone(), "ended conversation")
                .unwrap();
            let expected = rows(&active, &config.history_mode);
            assert!(
                expected
                    .iter()
                    .any(|row| matches!(row, ChatMessage::User(text) if text == prompt)),
                "{expected:?}"
            );
            active.shutdown().unwrap();
            let archived = archive_session(&id).unwrap();
            let plain = host
                .start_thread(config.clone(), "plain archive")
                .unwrap_or_else(|error| panic!("plain archive {id}: {error}"));
            assert_eq!(
                format!("{:?}", rows(&plain, &config.history_mode)),
                format!("{expected:?}")
            );
            plain.shutdown().unwrap();
            let compressed = compress_session(&id).unwrap();
            let resumed = host.start_thread(config, "compressed archive");
            (id, archived, compressed, expected, resumed)
        });
    let errors = paths
        .iter()
        .filter_map(|(id, _, _, _, result)| {
            result.as_ref().err().map(|error| format!("{id}: {error}"))
        })
        .collect::<Vec<_>>();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    for (id, archived, compressed, expected, resumed) in paths {
        let thread = resumed.unwrap();
        assert_eq!(thread.session_id(), Some(id.as_str()));
        let actual = rows(&thread, &HistoryMode::Resume(id.clone()));
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        assert!(archived.is_file());
        assert!(!compressed.exists());
        let page = list_session_page(0, 100, true, None).unwrap();
        let saved = page
            .sessions
            .iter()
            .filter(|session| session.session_id == id);
        let [saved]: [_; 1] = saved.collect::<Vec<_>>().try_into().unwrap();
        assert!(saved.archived);
        assert_eq!(saved.path, archived);
        thread.shutdown().unwrap();
    }
    host.shutdown().unwrap();
}

#[test]
fn recurring_run_conversations_stay_out_of_tui_lists_and_latest() {
    use crate::console::threads::{ThreadRow, thread_rows};
    use crate::surfaces::{SurfaceCommand, sessions, view};
    use orca_core::config::HistoryMode;
    use orca_runtime::surface::RuntimeSurfaceHostHandle;
    use orca_runtime::thread_store::{
        archive_session, compress_session, list_session_page, load_session,
    };

    let (parent, release) = held_schedule_parent_with(0, |config| {
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
    });
    let (sender, _) = crossbeam_channel::unbounded();
    run_child_turn(
        &parent.thread,
        parent.config.clone(),
        "subagent sync mock_usage",
        &sender,
    );
    let owner = parent.thread.session_id().unwrap().to_owned();
    let other = parent
        .host
        .start_thread(parent.config.clone(), "Ordinary saved conversation")
        .unwrap();
    let other_id = other.session_id().unwrap().to_owned();
    other.shutdown().unwrap();
    let archived_main = parent
        .host
        .start_thread(parent.config.clone(), "Ordinary archived conversation")
        .unwrap();
    let archived_main_id = archived_main.session_id().unwrap().to_owned();
    archived_main.shutdown().unwrap();
    archive_session(&archived_main_id).unwrap();
    let task = crate::surfaces::schedule::tests::create_task(
        &parent.thread.schedules().unwrap(),
        "Recurring catalog digest",
        10,
    );
    let run = start_held_run(&parent, &task);
    let run_id = run.thread_id.unwrap();
    let run_transcript = load_session(&run_id).unwrap();
    let mut state = crate::test_support::test_state();
    state.project_path = parent.config.cwd.as_ref().unwrap().display().to_string();
    let (actions, _) = crossbeam_channel::unbounded();
    let mut config = parent.config.clone();
    let shared = super::Arc::new(super::Mutex::new(config.clone()));
    let picker_shortcut = |state: &mut AppState, key| {
        let mut surface = state.command_surface.take().unwrap();
        assert!(matches!(
            crate::surfaces::on_command(state, &mut surface, SurfaceCommand::Shortcut(key)),
            crate::command_surface::SurfaceOutcome::Stay
        ));
        state.command_surface = Some(surface);
    };
    let assert_picker_ids = |state: &AppState, expected: &[&str]| {
        let surface = state.command_surface.as_ref().unwrap();
        let surface = view(state, surface, 140);
        let ids = surface
            .items
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), expected.len(), "{ids:?}");
        assert!(expected.iter().all(|id| ids.contains(id)), "{ids:?}");
    };

    for phase in ["live", "ended", "archived", "compressed"] {
        let archived = matches!(phase, "archived" | "compressed");
        RuntimeSurfaceHostHandle::wait_for_saved_session_index().unwrap();
        let all = list_session_page(0, 100, true, None).unwrap();
        let saved_run = all
            .sessions
            .iter()
            .find(|row| row.session_id == run_id)
            .unwrap();
        assert_eq!(saved_run.archived, archived);
        assert!(saved_run.is_scheduled_run().unwrap());
        assert_eq!(
            saved_run.path.extension().unwrap() == "zst",
            phase == "compressed"
        );
        let picker_id = |id: &str| {
            let summary = all
                .sessions
                .iter()
                .find(|row| row.session_id == id)
                .unwrap();
            crate::session_picker_actions::session_catalog_identity(summary)
        };
        let ordinary_child = all
            .sessions
            .iter()
            .find(|row| row.parent_id.as_deref() == Some(&owner) && row.session_id != run_id)
            .unwrap();
        assert!(!ordinary_child.is_scheduled_run().unwrap());

        state.console = None;
        sessions::open_at_launch(&mut state);
        picker_shortcut(&mut state, 't');
        assert_picker_ids(&state, &[picker_id(&owner), picker_id(&other_id)]);
        state.command_surface = None;
        crate::slash_command_actions::handle_slash_command(
            "/resume",
            &mut config,
            &shared,
            &mut state,
            &actions,
        )
        .unwrap();
        picker_shortcut(&mut state, 't');
        assert_picker_ids(&state, &[picker_id(&owner), picker_id(&other_id)]);
        picker_shortcut(&mut state, 'g');
        assert_picker_ids(&state, &[picker_id(&archived_main_id)]);
        state.command_surface = None;

        let active =
            RuntimeSurfaceHostHandle::list_saved_session_page_with_parent_context(0, 100, None)
                .unwrap();
        let catalog =
            crate::session_catalog::SessionCatalog::from_page(&state.project_path, active);
        assert_eq!(
            catalog
                .children_of(&owner)
                .map(|child| child.session_id.as_str())
                .collect::<Vec<_>>(),
            [ordinary_child.session_id.as_str()]
        );
        state.console = Some(Default::default());
        let threads = &mut state.console.as_mut().unwrap().threads;
        threads.catalog = Some(catalog);
        let rows = thread_rows(&state, &state.console.as_ref().unwrap().threads);
        assert!(
            rows.iter()
                .any(|row| matches!(row, ThreadRow::Project { count: 3, .. }))
        );
        let ids = rows
            .iter()
            .filter_map(|row| match row {
                ThreadRow::Session { summary, .. } => Some(summary.session_id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 2, "{phase}: {ids:?}");
        assert!(ids.contains(&owner.as_str()) && ids.contains(&other_id.as_str()));

        let query = &saved_run.title;
        let search = RuntimeSurfaceHostHandle::list_saved_session_page_with_parent_context(
            0,
            1,
            Some(query),
        )
        .unwrap();
        if !archived {
            assert_eq!(search.sessions[0].session_id, run_id);
            assert!(search.sessions.iter().any(|row| row.session_id == owner));
        }
        crate::console::actions::set_threads_query(&mut state, query.clone());
        let threads = &mut state.console.as_mut().unwrap().threads;
        threads.search.as_mut().unwrap().catalog = Some(
            crate::session_catalog::SessionCatalog::from_page(&state.project_path, search),
        );
        let rows = thread_rows(&state, &state.console.as_ref().unwrap().threads);
        assert!(!rows.iter().any(|row| matches!(row, ThreadRow::Session { summary, .. } if summary.session_id == run_id)));
        assert_eq!(load_session(&run_id).unwrap().meta.session_id, run_id);
        assert_ne!(load_session("latest").unwrap().meta.session_id, run_id);

        match phase {
            "live" => {
                let first = list_session_page(0, 1, false, None).unwrap();
                assert_eq!(first.sessions[0].session_id, run_id);
                assert_eq!(first.next_offset, Some(1));
                let latest = load_session("latest").unwrap().meta.session_id;
                assert!(latest == owner || latest == other_id, "{latest}");
                release.send(()).unwrap();
                wait_for_schedule(|| parent.thread.schedules().unwrap().view().live.is_empty());
            }
            "ended" | "archived" | "compressed" => {
                if phase == "ended" {
                    parent.thread.shutdown().unwrap();
                    wait_for_schedule(|| {
                        parent.host.handle().resolve_live_thread(&run_id).is_err()
                    });
                    assert!(run_transcript.path.is_file());
                }
                let mut reopen = parent.config.clone();
                reopen.history_mode = HistoryMode::Resume(run_id.clone());
                let explicit = parent
                    .host
                    .start_thread(reopen, "open the run by id")
                    .unwrap_or_else(|error| panic!("{phase}: {error}"));
                assert_eq!(explicit.session_id(), Some(run_id.as_str()));
                explicit.shutdown().unwrap();
                if phase == "ended" {
                    archive_session(&run_id).unwrap();
                } else if phase == "archived" {
                    compress_session(&run_id).unwrap();
                }
            }
            _ => unreachable!("unknown catalog phase"),
        }
    }
    parent.host.shutdown().unwrap();
}

#[test]
fn recurring_run_rows_stop_from_workspace_and_stay_gone_after_reopen() {
    use crate::protocol::{TuiEvent, UserAction};
    use crossterm::event::KeyCode;
    use orca_runtime::runtime_host::ScheduleControl;
    use orca_runtime::schedules::Outcome;
    let (parent, release) = held_schedule_parent();
    let store = parent.thread.schedules().unwrap();
    let task = crate::surfaces::schedule::tests::create_task(&store, "Commit digest", 10);
    let mut visit = AgentVisit::new(&parent);
    publish_main_schedule(&mut visit, &parent);
    let (watch_tx, watch_rx) = crossbeam_channel::unbounded();
    crate::hosted_session::announce_runtime_ready(&parent.thread, &watch_tx, &visit.control);
    let run = start_held_run(&parent, &task);
    let latest = |view: &orca_runtime::schedules::SchedulesView| {
        view.live.iter().any(|entry| entry == &run)
    };
    let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
    loop {
        let event = watch_rx.recv_deadline(deadline).unwrap();
        let bound = matches!(&event, TuiEvent::SchedulesUpdated(Some(view)) if latest(view));
        visit.state.update(event);
        if bound {
            break;
        }
    }
    let (actions, sent) = crossbeam_channel::unbounded();
    let tick = visit.state.tick;
    let now = std::time::Instant::now();
    let cadence = super::Duration::from_millis(100);
    let mut frame_owner = crate::renderer_frame::RendererFrameOwner::new(now, cadence, cadence);
    let mut terminal = crate::terminal_presentation::TerminalPresentation::new(
        false,
        crate::terminal_presentation::TerminalPresentationProfile {
            osc9_supported: false,
            tmux_passthrough: false,
        },
    );
    frame_owner.prepare_iteration(now + cadence, &mut visit.state, &mut terminal);
    assert_ne!(visit.state.tick, tick);
    schedule_key(&mut visit.state, &parent.config, &actions, &[KeyCode::Esc]);
    assert!(
        sent.try_iter().all(|action| !matches!(
            action,
            UserAction::StopTask { .. } | UserAction::Interrupt
        ))
    );
    assert_eq!(store.view().live, [run.clone()]);
    assert!(visit.state.workflow_tasks().is_empty());
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(frame.contains("Agents 1 active"), "{frame}");
    visit.state.select_next_agent_dock_task();
    assert_eq!(
        visit.state.selected_agent_dock_task().unwrap().id,
        run.agent_task_id
    );
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(
        frame.contains("Commit digest · scheduled · running"),
        "{frame}"
    );
    assert!(visit.state.agent_hit_areas.iter().any(|hit| matches!(
        &hit.target,
        crate::agent_workspace::AgentHitTarget::DockAgent(id) if id == &run.agent_task_id
    )));
    crate::surfaces::usage_status::open(&mut visit.state, &parent.config, 1);
    visit.state.command_surface.as_mut().unwrap().query = "Active tasks".into();
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(
        frame
            .lines()
            .any(|line| line.trim() == "1" || line.trim_end().ends_with(" 1")),
        "{frame}"
    );
    visit.state.command_surface = None;
    visit.state.console = Some(Default::default());
    assert_eq!(load_schedule_catalog(&mut visit.state, &parent).len(), 1);
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(frame.contains("Subagents · 1"), "{frame}");
    assert!(frame.contains("Commit digest · scheduled"), "{frame}");
    visit.state.update(TuiEvent::SideConversationChanged {
        active: true,
        available: false,
        parent_thread_id: parent.thread.thread_id().into(),
        parent_title: "Main".into(),
        parent_status: super::SideParentStatus::Idle,
    });
    assert!(visit.state.agent_display_tasks().is_empty());
    visit.state.update(TuiEvent::SideConversationChanged {
        active: false,
        available: false,
        parent_thread_id: parent.thread.thread_id().into(),
        parent_title: "Main".into(),
        parent_status: super::SideParentStatus::Idle,
    });
    publish_main_schedule(&mut visit, &parent);
    visit.state.console = None;
    visit.state.show_agents();
    let row = visit.state.agent_rows().pop().unwrap();
    let crate::agent_workspace::AgentWorkspaceRow::Subagent { task: row, .. } = row else {
        panic!("scheduled agent row");
    };
    assert_eq!(row.started_at_ms, Some(run.started_at_ms));
    assert_eq!(row.description, "Commit digest · scheduled");
    let (events, notices) = crossbeam_channel::unbounded();
    let (mut dispatcher, commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        sent,
        events,
        visit.control.clone(),
        8,
        8,
    )
    .unwrap();
    schedule_key(
        &mut visit.state,
        &parent.config,
        &actions,
        &[KeyCode::Char('s')],
    );
    let notice = notices
        .recv_timeout(super::Duration::from_secs(10))
        .unwrap();
    assert!(
        matches!(&notice, TuiEvent::Notice(text) if text == "Stopping \"Commit digest · scheduled\".")
    );
    visit.state.update(notice);
    assert!(commands.is_empty());
    release.send(()).unwrap();
    let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
    loop {
        let event = watch_rx.recv_deadline(deadline).unwrap();
        let settled = matches!(&event, TuiEvent::SchedulesUpdated(Some(view)) if view.live.is_empty() && view.tasks[0].last_outcome == Some(Outcome::Interrupted));
        visit.state.update(event);
        if settled {
            break;
        }
    }
    assert!(
        super::read_parent_snapshot(&parent.thread)
            .unwrap()
            .tasks
            .is_empty()
    );
    let record = store.runs(&task.id, 1).unwrap().pop().unwrap();
    assert_eq!(record.outcome, Outcome::Interrupted);
    assert_eq!(record.reason.as_deref(), Some("Stopped by you"));
    let stale_stop = crate::action_dispatcher::stop_scheduled_run(
        &parent.thread,
        &run.agent_task_id,
        orca_runtime::surface::StopOrigin::AgentsPanel,
        None,
    );
    assert!(
        matches!(stale_stop, TuiEvent::Notice(text) if text == "the task had already finished.")
    );
    assert_eq!(
        store.view().tasks[0].failures_in_a_row,
        task.failures_in_a_row
    );
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(frame.contains("No tasks yet"), "{frame}");
    visit.state.show_conversation();
    crate::surfaces::schedule::open(&mut visit.state);
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(frame.contains(" · last interrupted"), "{frame}");
    visit.state.command_surface = None;
    visit.state.console = Some(Default::default());
    assert_eq!(load_schedule_catalog(&mut visit.state, &parent).len(), 1);
    let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
    assert!(!frame.contains("Subagents · 1"), "{frame}");
    dispatcher.shutdown().unwrap();
    drop(visit);

    start_held_run(&parent, &task);
    parent
        .thread
        .schedule_control(ScheduleControl::Leave)
        .unwrap();
    release.send(()).unwrap();
    wait_for_schedule(|| store.view().live.is_empty());
    let parent = resume_parent(parent);
    let restored = parent.thread.schedules().unwrap();
    let record = restored.runs(&task.id, 1).unwrap().pop().unwrap();
    assert_eq!(record.outcome, Outcome::Interrupted);
    assert_eq!(
        record.reason.as_deref(),
        Some("The conversation was closed during the run")
    );
    let mut reopened = AgentVisit::new(&parent);
    publish_main_schedule(&mut reopened, &parent);
    reopened.state.show_agents();
    let frame = crate::test_support::frame_string(&mut reopened.state, 145, 40);
    assert!(frame.contains("No tasks yet"), "{frame}");
    reopened.state.show_conversation();
    let frame = crate::test_support::frame_string(&mut reopened.state, 145, 40);
    assert!(!frame.contains("Agents 1 active"), "{frame}");
    crate::surfaces::usage_status::open(&mut reopened.state, &parent.config, 1);
    reopened.state.command_surface.as_mut().unwrap().query = "Active tasks".into();
    let frame = crate::test_support::frame_string(&mut reopened.state, 145, 40);
    assert!(
        frame
            .lines()
            .any(|line| line.trim() == "0" || line.trim_end().ends_with(" 0")),
        "{frame}"
    );
    reopened.state.command_surface = None;
    let mut saved_runs = load_schedule_catalog(&mut reopened.state, &parent);
    assert_eq!(saved_runs.len(), 2);
    let frame = crate::test_support::frame_string(&mut reopened.state, 145, 40);
    assert!(!frame.contains("Subagents ·"), "{frame}");
    for id in &saved_runs {
        let path = orca_runtime::thread_store::compress_session(id).unwrap();
        assert_eq!(path.extension().unwrap(), "zst");
    }
    let mut compressed_runs = load_schedule_catalog(&mut reopened.state, &parent);
    saved_runs.sort();
    compressed_runs.sort();
    assert_eq!(compressed_runs, saved_runs);
    let frame = crate::test_support::frame_string(&mut reopened.state, 145, 40);
    assert!(!frame.contains("Subagents ·"), "{frame}");
    crate::surfaces::schedule::open(&mut reopened.state);
    let frame = crate::test_support::frame_string(&mut reopened.state, 200, 40);
    assert!(frame.contains(" · last interrupted"), "{frame}");
    drop(reopened);
    parent.shutdown();
}

#[test]
fn recurring_run_focused_transcript_survives_replacement_and_deletion() {
    use crate::protocol::UserAction;
    use orca_runtime::runtime_host::ScheduleControl;
    use orca_runtime::surface::{
        AttachResult, FreshAttachRequest, SurfaceAttachmentRole, SurfaceCapability,
        SurfaceSubscriptionItem,
    };
    for replace in [true, false] {
        let (parent, release) = held_schedule_parent();
        let store = parent.thread.schedules().unwrap();
        let task = crate::surfaces::schedule::tests::create_task(&store, "Commit digest", 10);
        let run = start_held_run(&parent, &task);
        let thread_id = run.thread_id.as_ref().unwrap();
        let child = parent.host.handle().resolve_live_thread(thread_id).unwrap();
        let surface = child.surface();
        let AttachResult::FreshAttached { attachment } =
            surface.attach_fresh(FreshAttachRequest {
                request_id: super::SurfaceRequestId::new(),
                role: SurfaceAttachmentRole::Tui,
                requested_capabilities: [SurfaceCapability::ReadSnapshot].into(),
                interaction_capabilities: Default::default(),
            })
        else {
            panic!("attach closure witness")
        };
        let mut subscription = surface
            .claim_subscription(&attachment.subscription)
            .unwrap();
        let mut visit = AgentVisit::new(&parent);
        visit.open(&crate::surface_projection::scheduled_run_summary(&run));
        release.send(()).unwrap();
        wait_for_schedule(|| store.view().live.is_empty());
        wait_for_schedule(|| {
            visit.apply();
            crate::test_support::frame_string(&mut visit.state, 120, 40)
                .contains("Mock completed after tool execution.")
        });
        assert!(parent.host.handle().resolve_live_thread(thread_id).is_ok());
        if replace {
            parent
                .thread
                .schedule_control(ScheduleControl::RunNow {
                    id: task.id.clone(),
                })
                .unwrap();
            release.send(()).unwrap();
        } else {
            store.delete(&task.id).unwrap();
        }
        let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "the run's surface did not seal");
            match subscription.recv_timeout(remaining) {
                Some(SurfaceSubscriptionItem::Sealed { .. }) => break,
                Some(_) => {}
                None => panic!("the run's surface disconnected before Sealed"),
            }
        }
        visit.apply();
        visit.state.console = Some(Default::default());
        let frame = crate::test_support::frame_string(&mut visit.state, 145, 40);
        assert!(
            frame.contains("← Main · Commit digest · scheduled · idle"),
            "{frame}"
        );
        assert!(
            frame.contains("Mock completed after tool execution."),
            "{frame}"
        );
        assert_eq!(
            visit.state.conversation_target().task_id(),
            Some(run.agent_task_id.as_str())
        );
        let target = visit.state.submission_target(false);
        let refusal = visit
            .view
            .send_to_agent(
                &target,
                UserAction::QueuePrompt {
                    target: target.clone(),
                    prompt: "Do not send".into(),
                    bindings: Default::default(),
                    images: Vec::new(),
                },
            )
            .err()
            .expect("a finished run refuses input");
        assert_eq!(refusal.message, crate::hosted_view::FINISHED_AGENT);
        visit
            .view
            .handle(super::HostedChildAction::Return, &visit.control);
        visit.apply();
        assert!(visit.state.conversation_target().task_id().is_none());
        drop(visit);
        parent.shutdown();
    }
}

#[test]
fn recurring_schedule_view_is_resent_on_return_to_main() {
    use std::sync::{Arc, Mutex};

    for enabled in [true, false] {
        let parent = ChildThread::configured(|config| config.alarms.interactive = enabled);
        let expected = parent.thread.schedules().map(|store| {
            crate::surfaces::schedule::tests::create_task(&store, "Daily digest", 10);
            store.view()
        });
        assert_eq!(expected.is_some(), enabled);
        let snapshot = super::read_parent_snapshot(&parent.thread).unwrap();
        let mut visit = AgentVisit::new(&parent);
        let attachment = visit.state.active_session_attachment.unwrap();
        let (sender, events) = crossbeam_channel::unbounded();
        super::project_returned_main(
            &parent.thread,
            &snapshot,
            attachment,
            &sender,
            &visit.control,
            &Arc::new(Mutex::new(super::AttachmentRouting::new(attachment))),
        )
        .unwrap();
        let mut received = false;
        for event in events.try_iter() {
            if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
                received |= matches!(&payload, crate::protocol::TuiEvent::SchedulesUpdated(view) if *view == expected);
                visit.state.update(payload);
            }
        }
        assert!(received);
        assert_eq!(visit.state.schedules, expected);
        parent.shutdown();
    }
}

#[test]
fn the_alarm_view_is_sent_again_on_return_to_main() {
    use std::sync::{Arc, Mutex};

    let parent = ChildThread::configured(|config| config.alarms.interactive = true);
    let store = parent.thread.alarms().unwrap();
    store.set_clock(Arc::new(|| 0));
    store.set(60_000, "check CI").unwrap();
    let snapshot = super::read_parent_snapshot(&parent.thread).unwrap();
    let visit = AgentVisit::new(&parent);
    let attachment = visit.state.active_session_attachment.unwrap();
    let (sender, events) = crossbeam_channel::unbounded();
    super::project_returned_main(
        &parent.thread,
        &snapshot,
        attachment,
        &sender,
        &visit.control,
        &Arc::new(Mutex::new(super::AttachmentRouting::new(attachment))),
    )
    .unwrap();
    let mut state = visit.state;
    for event in events.try_iter() {
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut state, event) {
            state.update(payload);
        }
    }
    assert_eq!(state.alarms, Some(store.view()));
    parent.shutdown();
}

fn returned_and_resumed_main(
    main: ChildThread,
    live: &AppState,
) -> (
    Vec<crate::transcript_state::ChatMessage>,
    Vec<crate::transcript_state::ChatMessage>,
) {
    let agents = |state: &AppState| {
        state
            .workflow_tasks()
            .iter()
            .filter(|row| row.task_type == TaskType::Subagent)
            .map(|row| (row.id.clone(), row.description.clone(), row.status))
            .collect::<Vec<_>>()
    };
    let row = agent_row(&main);
    let return_to_main = |main: &ChildThread| {
        let mut visit = AgentVisit::new(main);
        visit.open(&row);
        visit
            .view
            .handle(super::HostedChildAction::Return, &visit.control);
        visit.apply();
        (agents(&visit.state), visit.state.transcript.messages)
    };
    let (returned_agents, returned) = return_to_main(&main);
    let resumed = resume_parent(main);
    let (resumed_agents, cold) = return_to_main(&resumed);
    resumed.shutdown();
    assert_eq!(returned_agents, agents(live), "Agents after return");
    assert_eq!(resumed_agents, returned_agents, "Agents after resume");
    (returned, cold)
}

fn main_agent_line_order(messages: &[crate::transcript_state::ChatMessage]) -> Vec<&str> {
    use crate::transcript_state::ChatMessage;
    messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::System { text, .. } if text.starts_with("Delegating") => {
                Some("launch")
            }
            ChatMessage::System { text, .. } if text.starts_with("Agent completed:") => {
                Some("end")
            }
            ChatMessage::Assistant(text) | ChatMessage::AssistantChunk { text, .. }
                if text.contains("Mock completed after tool execution.")
                    || text.contains("Mock release-marker stream completed.") =>
            {
                Some("reply")
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_kept_agents_end_after_mains_reply_keeps_its_committed_order() {
    use crate::protocol::TuiEvent;
    let main = parent_with_kept_agents();
    let release = ReleaseOnDrop(main.home.path().join("release-late-agent"));
    let (sender, events) = crossbeam_channel::unbounded();
    let worker = {
        let thread = main.thread.clone();
        let config = main.config.clone();
        let prompt = format!("subagent async mock_stage3 hold {}", release.display());
        std::thread::spawn(move || run_child_turn(&thread, config, &prompt, &sender))
    };
    // Release only after the first main reply is a committed item.
    wait_for_surface(&main.thread, |snapshot| {
        snapshot
            .items
            .iter()
            .any(|item| {
                matches!(item,
        orca_runtime::surface::SurfaceItem::AssistantMessage { text, .. }
            if text.as_str() == "Mock completed after tool execution." )
            })
            .then_some(())
    });
    std::fs::write(&*release, b"").unwrap();
    worker.join().unwrap();
    let mut state = AppState::new(
        crossbeam_channel::unbounded().0,
        "test".into(),
        "mock".into(),
        "/tmp".into(),
    );
    for event in events.try_iter() {
        let event: TuiEvent = event.into_test_payload();
        state.update(event);
    }
    let (returned, cold) = returned_and_resumed_main(main, &state);
    let live = main_agent_line_order(&state.transcript.messages);
    assert_eq!(live, ["launch", "reply", "end", "reply"], "live");
    assert_eq!(main_agent_line_order(&returned), live, "return");
    assert_eq!(main_agent_line_order(&cold), live, "resume");
}

#[test]
fn a_kept_agents_end_committed_during_the_next_dated_turn_stays_there() {
    use orca_runtime::surface::{SurfaceAssistantStreamState, SurfaceSubagentStatus};
    let main = parent_with_kept_agents();
    let child_release = ReleaseOnDrop(main.home.path().join("release-agent-from-first-turn"));
    let first_release = ReleaseOnDrop(main.home.path().join("release-first-turn"));
    let release = ReleaseOnDrop(main.home.path().join("release-next-turn"));
    let (sender, events) = crossbeam_channel::unbounded();
    let spawn = |prompt: String| {
        let thread = main.thread.clone();
        let config = main.config.clone();
        let sender = sender.clone();
        std::thread::spawn(move || child_turn_status(&thread, config, &prompt, &sender))
    };
    let first_turn = spawn(format!(
        "mock_stage3_textless_parent {} mock_stage3 hold {}",
        first_release.display(),
        child_release.display()
    ));
    let first = wait_for_surface(&main.thread, |snapshot| {
        crate::surface_projection::workflow_task_summaries(snapshot)
            .into_iter()
            .find(|row| {
                row.task_type == TaskType::Subagent
                    && row.status == TaskStatus::Running
                    && row.subagent_child_thread_id.is_some()
            })
    });
    std::fs::write(&*first_release, b"").unwrap();
    assert_eq!(
        first_turn.join().unwrap(),
        "failed",
        "textless first turn leaves its kept child running"
    );
    assert!(!main.thread.is_busy());
    let first_operation = super::read_parent_snapshot(&main.thread)
        .unwrap()
        .operation_history
        .last()
        .unwrap()
        .operation_id
        .clone();
    let worker = spawn(format!("mock_stream_release_marker {}", release.display()));
    let turn_tasks = wait_for_surface(&main.thread, |snapshot| {
        snapshot
            .assistant_streams
            .iter()
            .any(|stream| {
                stream.state == SurfaceAssistantStreamState::Open
                    && stream
                        .text
                        .as_str()
                        .contains("Mock release-marker stream started.")
            })
            .then(|| {
                snapshot
                    .operation_history
                    .iter()
                    .chain(&snapshot.foreground_operation)
                    .flat_map(|operation| &operation.agent_loop_turns)
                    .filter_map(|turn| turn.admitted_main_task_id.clone())
                    .collect::<Vec<_>>()
            })
    });
    let registry = main.thread.task_registry();
    let dates = turn_tasks
        .iter()
        .map(|id| {
            let row = registry.get(id.as_str()).unwrap();
            assert_eq!(row.task_type, TaskType::MainSession);
            row.started_at_ms.unwrap()
        })
        .collect::<Vec<_>>();
    std::fs::write(&*child_release, b"").unwrap();
    let ended = wait_for_surface(&main.thread, |snapshot| {
        snapshot
            .subagents
            .iter()
            .any(|agent| {
                agent.task_id.as_str() == first.id
                    && agent.status == SurfaceSubagentStatus::Completed
            })
            .then_some(())?;
        snapshot
            .tasks
            .iter()
            .find(|task| task.task_id.as_str() == first.id)?
            .completed_at
    });
    std::fs::write(&*release, b"").unwrap();
    assert_eq!(worker.join().unwrap(), "success");
    let mut state = AppState::new(
        crossbeam_channel::unbounded().0,
        "test".into(),
        "mock".into(),
        "/tmp".into(),
    );
    for event in events.try_iter() {
        state.update(event.into_test_payload());
    }
    let snapshot = super::read_parent_snapshot(&main.thread).unwrap();
    assert_eq!(dates.len(), 2, "dated main turns: {dates:?}");
    assert!(dates[0] < dates[1] && dates[1] <= ended.get());
    let task = snapshot
        .tasks
        .iter()
        .find(|task| task.task_id.as_str() == first.id)
        .unwrap();
    assert_eq!(task.parent_operation.as_ref(), Some(&first_operation));
    let (returned, cold) = returned_and_resumed_main(main, &state);
    let live = main_agent_line_order(&state.transcript.messages);
    assert_eq!(live, ["launch", "end", "reply"], "live");
    assert_eq!(main_agent_line_order(&returned), live, "return");
    assert_eq!(main_agent_line_order(&cold), live, "resume");
}

/// What the view was sent for one turn of the child.
struct ViewedTurn {
    started: bool,
    reply: String,
}

/// Reads what the bridge sends up to the end of the child's next turn,
/// keeping every event in `seen`. A turn that does not reach the view
/// within ten seconds, or a bridge that ends first, fails the test.
fn next_viewed_turn(
    events: &crossbeam_channel::Receiver<crate::protocol::TuiEvent>,
    seen: &mut Vec<crate::protocol::TuiEvent>,
) -> ViewedTurn {
    use crate::protocol::TuiEvent;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut turn = ViewedTurn {
        started: false,
        reply: String::new(),
    };
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let event = match events.recv_timeout(remaining) {
            Ok(event) => event,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                panic!("the child's turn did not reach its view; it was sent {seen:?}")
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                panic!("the child's view ended before its turn did; it was sent {seen:?}")
            }
        };
        let ended = match &event {
            TuiEvent::TurnStarted { .. } => {
                turn.started = true;
                None
            }
            TuiEvent::MessageDelta(text) => {
                turn.reply.push_str(text);
                None
            }
            // A completed response replaces what was streamed.
            TuiEvent::AssistantResponseCompleted(Some(text), _) => {
                turn.reply = text.clone();
                None
            }
            TuiEvent::SessionCompleted { status } => Some(status.clone()),
            _ => None,
        };
        seen.push(event);
        if let Some(status) = ended {
            assert_eq!(status, "success", "the child's turn ends as it did");
            return turn;
        }
    }
}

#[test]
fn a_child_opened_before_its_turn_starts_is_followed_once_it_does() {
    let child = ChildThread::start();
    let control = crate::operation_controller::TuiSurfaceTaskControl::isolated_for_test();
    let (mut bridge, projection, events) = child.open_view(&control);
    assert!(
        projection.foreground_operation_id.is_none(),
        "the child has no operation when its view opens"
    );

    let (turn_tx, _turn_events) = crossbeam_channel::unbounded();
    run_child_turn(
        &child.thread,
        child.config.clone(),
        "hello\nmock_history_echo",
        &turn_tx,
    );
    let mut seen = Vec::new();
    let turn = next_viewed_turn(&events, &mut seen);

    assert!(turn.started, "the view shows the turn starting: {seen:?}");
    assert!(
        turn.reply.contains("hello"),
        "the view shows the child's reply, got {:?}",
        turn.reply
    );
    bridge.stop();
    child.shutdown();
}

#[test]
fn the_view_goes_on_to_the_childs_next_turn() {
    let child = ChildThread::start();
    let control = crate::operation_controller::TuiSurfaceTaskControl::isolated_for_test();
    // The first turn streams its first words and then waits for the
    // marker, so the view opens on it while it runs.
    let marker = child.home.path().join("release-the-first-turn");
    let (first_tx, first_events) = crossbeam_channel::unbounded();
    let first_turn = {
        let thread = child.thread.clone();
        let config = child.config.clone();
        let prompt = format!("mock_stream_release_marker {}", marker.display());
        std::thread::spawn(move || run_child_turn(&thread, config, &prompt, &first_tx))
    };
    loop {
        match first_events.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok(crate::protocol::TuiEvent::MessageDelta(_)) => break,
            Ok(_) => {}
            Err(error) => panic!("the first turn did not start streaming: {error:?}"),
        }
    }
    let (mut bridge, projection, events) = child.open_view(&control);
    assert!(
        projection.foreground_operation_id.is_some(),
        "the view opens on the running first turn"
    );

    std::fs::write(&marker, b"").expect("release the first turn");
    first_turn.join().expect("the first turn's client");
    let mut seen = Vec::new();
    let first = next_viewed_turn(&events, &mut seen);
    let (second_tx, _second_events) = crossbeam_channel::unbounded();
    run_child_turn(
        &child.thread,
        child.config.clone(),
        "two\nmock_history_echo",
        &second_tx,
    );
    let second = next_viewed_turn(&events, &mut seen);

    assert!(first.started, "the view shows the first turn: {seen:?}");
    assert_eq!(
        first.reply,
        "Mock release-marker stream started.Mock release-marker stream completed."
    );
    assert!(
        second.started,
        "the view shows the next turn starting: {seen:?}"
    );
    assert!(
        second.reply.contains("two"),
        "the view shows the next turn's reply after the first's, got {:?}",
        second.reply
    );

    // The child's thread closes after its last turn: the view ends there
    // on its own, and says nothing went wrong.
    let ChildThread {
        thread, host, home, ..
    } = child;
    thread.shutdown().expect("the child's thread closes");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match events.recv_timeout(remaining) {
            Ok(event) => seen.push(event),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                panic!("the view did not end with the child's thread; it was sent {seen:?}")
            }
        }
    }
    bridge.stop();
    host.shutdown().expect("host shutdown");
    drop(home);
    assert!(
        !seen
            .iter()
            .any(|event| matches!(event, crate::protocol::TuiEvent::Error(_))),
        "the view reports no error: {seen:?}"
    );
}

#[test]
fn running_agent_can_use_the_slash_menu_and_stop_from_it() {
    use crate::composer_textarea::{make_textarea, textarea_text};
    use crate::protocol::UserAction;
    use crate::theme::Theme;
    use crate::types::AppStatus;
    use crate::vim::VimState;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    let mut held = HeldAgent::start("hold", false, false);
    let row = held.agents(1).pop().unwrap();
    let child = held.child(&row);
    wait_for_surface(&child, |snapshot| {
        (!snapshot.assistant_streams.is_empty()).then_some(())
    });
    let mut visit = AgentVisit::new(&held.parent);
    visit.open(&row);
    let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
    while visit.state.status != AppStatus::Running {
        let event = visit
            .events
            .recv_deadline(deadline)
            .expect("agent's Running projection");
        if let Ok(Some(payload)) = accept_attached_tui_event(&mut visit.state, event) {
            visit.state.update(payload);
        }
    }
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut config = held.parent.config.clone();
    let shared = super::Arc::new(super::Mutex::new(config.clone()));
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut vim = VimState::new(false);
    let mut press = |code, state: &mut AppState, textarea: &mut _, vim: &mut _| {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        assert!(crate::queued_input_actions::handle_running_key(
            &Event::Key(key),
            &key,
            state,
            &mut config,
            &shared,
            &tx,
            textarea,
            vim,
            &theme,
        ));
    };
    let mut textarea = make_textarea(&vim, &theme);
    for ch in "/mo".chars() {
        press(KeyCode::Char(ch), &mut visit.state, &mut textarea, &mut vim);
    }
    let highlight = |state: &AppState| {
        let menu = state
            .slash_menu
            .as_ref()
            .expect("running agent's slash menu");
        menu.items[menu.selected].command.clone()
    };
    assert_eq!(highlight(&visit.state), "/model");
    press(KeyCode::Down, &mut visit.state, &mut textarea, &mut vim);
    assert_eq!(highlight(&visit.state), "/mode");
    press(KeyCode::Up, &mut visit.state, &mut textarea, &mut vim);
    assert_eq!(highlight(&visit.state), "/model");
    press(KeyCode::Tab, &mut visit.state, &mut textarea, &mut vim);
    assert_eq!(textarea_text(&textarea), "/model ");
    assert!(visit.state.slash_menu.is_none());

    textarea = make_textarea(&vim, &theme);
    for ch in "/sta".chars() {
        press(KeyCode::Char(ch), &mut visit.state, &mut textarea, &mut vim);
    }
    assert_eq!(highlight(&visit.state), "/status");
    press(KeyCode::Enter, &mut visit.state, &mut textarea, &mut vim);
    let surface = visit.state.command_surface.take().expect("status surface");
    assert_eq!(
        surface.kind,
        crate::command_surface::SurfaceKind::UsageStatus
    );
    assert_eq!(surface.tab, 1);
    assert!(rx.is_empty());

    for ch in "/sto".chars() {
        press(KeyCode::Char(ch), &mut visit.state, &mut textarea, &mut vim);
    }
    assert_eq!(highlight(&visit.state), "/stop");
    press(KeyCode::Enter, &mut visit.state, &mut textarea, &mut vim);
    let stop = rx
        .try_recv()
        .expect("highlighted /stop emits the stop intent");
    assert!(
        matches!(&stop, UserAction::StopTask { task_id, origin: orca_runtime::surface::StopOrigin::AgentConversation, .. } if *task_id == row.id)
    );
    assert!(rx.is_empty());
    let (actions, source) = crossbeam_channel::unbounded();
    let (events, _received) = crossbeam_channel::unbounded();
    let (mut dispatcher, _commands) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        events,
        visit.control.clone(),
        8,
        8,
    )
    .unwrap();
    actions.send(stop).unwrap();
    let closed = wait_for_queue(&child, |snapshot| snapshot.closed.is_some());
    assert_eq!(
        closed.closed.unwrap().reason,
        orca_runtime::prompt_queue::QueueCloseReason::Stopped
    );
    dispatcher.shutdown().unwrap();
    held.finish_main();
    drop(visit);
    held.parent.shutdown();
}

/// A prompt that attached an MCP resource shows the resource's text after a
/// resume, from the surface or from the saved history, without the lines
/// that mark it as read from outside; the saved session keeps them for the
/// model.
#[test]
fn a_resumed_prompt_shows_an_attached_resource_without_its_marker_lines() {
    use crate::transcript_state::ChatMessage;
    use orca_core::conversation::Message;
    use orca_core::external_content::{ExternalSource, mark};

    let main = ChildThread::start();
    let source = ExternalSource::new(
        "read_mcp_resource",
        Some("memo://one from MCP server notes"),
    );
    let resource = |text: &str| {
        format!(
            "summarize @memo\n\n<mcp_resource server=\"notes\" uri=\"memo://one\">\n{text}\n</mcp_resource>"
        )
    };
    let sent = resource(&mark(&source, "Memo text."));
    let shown = resource("Memo text.");
    let (sender, _events) = crossbeam_channel::unbounded();
    run_child_turn(&main.thread, main.config.clone(), &sent, &sender);
    let resumed = resume_parent(main);

    let snapshot = super::read_parent_snapshot(&resumed.thread).unwrap();
    let from_surface = crate::surface_projection::history_messages_from_surface_snapshot(&snapshot);
    let saved =
        orca_runtime::thread_store::load_session(resumed.thread.session_id().unwrap()).unwrap();
    let from_saved =
        crate::hosted_session::HistoryReplay::default().convert_all(saved.messages.clone());
    for messages in [&from_surface, &from_saved] {
        let users = messages
            .iter()
            .filter_map(|message| match message {
                ChatMessage::User(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(users, [shown.as_str()], "{messages:?}");
    }
    assert!(
        saved.messages.iter().any(|message| matches!(
            message,
            Message::User { content, .. } if *content == sent
        )),
        "the saved session keeps the marked prompt"
    );
    resumed.shutdown();
}

/// The rows of an agent's conversation as a view of it reads them again:
/// from its surface and its saved file.
fn read_child_back(child: &super::RuntimeThreadHandle) -> Vec<String> {
    let (_, conversation) = crate::hosted_session::read_hosted_projection_batch(
        child,
        crate::hosted_session::HistoryTarget::Conversation,
    )
    .expect("the agent's conversation read again");
    crate::rewind_background_tests::rows_of(&conversation.messages)
}

/// The context Risso pins for an agent before its first turn is no row of
/// the person's: the agent's conversation opens on its brief.
#[test]
fn an_agents_conversation_shows_no_row_for_the_context_risso_pinned() {
    let mut test = HeldAgent::start("hold", false, false);
    let row = test.agents(1).pop().unwrap();
    let child = test.child(&row);
    let mut visit = AgentVisit::new(&test.parent);
    visit.open(&row);
    let view = |visit: &AgentVisit| {
        crate::rewind_background_tests::rows_of(&visit.state.transcript.messages)
    };
    // The agent's turn runs: its brief is all that can be said yet, once the
    // turn saved it.
    let brief = format!("user: mock_stage3 hold {}", test.child_marker.display());
    for (rows, read) in [
        (view(&visit), "the agent's view"),
        (read_child_back(&child), "read again"),
    ] {
        assert!(
            rows.is_empty() || rows == [brief.clone()],
            "{read}: {rows:?}"
        );
    }

    std::fs::write(&*test.child_marker, b"").unwrap();
    wait_for_surface(&child, |snapshot| {
        (snapshot.foreground_operation.is_none()
            && snapshot
                .operation_history
                .last()
                .is_some_and(|operation| operation.terminal.is_some()))
        .then_some(())
    });
    // The agent's brief and its answer.
    let ended = vec![brief, "assistant: stage3 reply hold".to_string()];
    assert_eq!(read_child_back(&child), ended, "read again once it ended");
    test.finish_main();
    drop(visit);
    test.parent.shutdown();
}

/// A scheduled run's view shows no row for the context Risso pinned for it,
/// a recurring task's among it.
#[test]
fn a_scheduled_runs_view_shows_no_row_for_the_context_risso_pinned() {
    let (parent, release) = held_schedule_parent();
    let store = parent.thread.schedules().unwrap();
    let task = crate::surfaces::schedule::tests::create_task(&store, "Commit digest", 10);
    let run = start_held_run(&parent, &task);
    let thread_id = run.thread_id.clone().unwrap();
    let mut visit = AgentVisit::new(&parent);
    visit.open(&crate::surface_projection::scheduled_run_summary(&run));
    release.send(()).unwrap();
    wait_for_schedule(|| store.view().live.is_empty());
    wait_for_schedule(|| {
        visit.apply();
        crate::test_support::frame_string(&mut visit.state, 120, 40)
            .contains("Mock completed after tool execution.")
    });
    let shown = crate::rewind_background_tests::rows_of(&visit.state.transcript.messages);
    // The run's prompt, which Risso wrote and the run shows, and its answer.
    assert!(
        matches!(
            shown.as_slice(),
            [prompt, answer]
                if prompt.starts_with(
                    "user: <scheduled-run task=\"s1\" name=\"Commit digest\">\n"
                ) && prompt.ends_with("<task>\nCheck the repository\n</task>")
                    && answer == "assistant: Mock completed after tool execution."
        ),
        "the run's view: {shown:?}"
    );
    let child = parent
        .host
        .handle()
        .resolve_live_thread(&thread_id)
        .unwrap();
    assert_eq!(read_child_back(&child), shown, "read again");
    drop(visit);
    parent.shutdown();
}
