//! Live hosted child conversation focus and attachment fencing.
//!
//! A child focus is deliberately resolved from the parent's typed surface on
//! every request.  The TUI never accepts a child thread id from an action, so
//! a stale row cannot redirect the session to an unrelated runtime thread.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel as mpsc;
use orca_core::conversation::Message;
use orca_runtime::agent_child::is_delegated_child_context;
use orca_runtime::runtime_host::{RuntimeHostHandle, RuntimeThreadHandle};
use orca_runtime::surface::{
    AttachResult, FreshAttachRequest, RuntimeSurfaceClientHandle, RuntimeSurfaceHandle,
    SurfaceCapability, SurfaceEvent, SurfaceInteractionKind, SurfaceInteractionLifecycle,
    SurfaceOperationId, SurfaceRequestId, SurfaceSnapshot, SurfaceSubagentStatus,
    SurfaceSubscriptionItem, SurfaceTaskId,
};

use crate::attachment_routing::{
    AttachmentRouting, send_attached_event, spawn_attached_event_sender_with_routing,
};
use crate::hosted_session::{
    HistoryTarget, HostedConversation, hosted_projection_batch_from_snapshot,
};
use crate::operation_controller::TuiSurfaceTaskControl;
use crate::protocol::{ScheduleRunRequest, SessionAttachmentId, TuiEvent};
use crate::surface_projection::{SurfaceProjectionState, TuiSurfaceProjection};
use crate::types::SideParentStatus;

pub(crate) struct FocusedAgent {
    task_id: String,
    started_at_ms: Option<u64>,
}

impl FocusedAgent {
    pub(crate) fn from_parent(task_id: &str, parent: &SurfaceSnapshot) -> Self {
        let started_at_ms = parent
            .tasks
            .iter()
            .find(|row| row.task_id.as_str() == task_id)
            .and_then(|row| row.started_at)
            .and_then(|time| u64::try_from(time.get()).ok());
        Self {
            task_id: task_id.to_owned(),
            started_at_ms,
        }
    }

    pub(crate) fn projection(&self, child: &SurfaceSnapshot) -> TuiSurfaceProjection {
        TuiSurfaceProjection::for_child(child, self.started_at_ms)
    }
}

/// A controller-owned attachment pair for an interactive child.
///
/// The child handle is borrowed from the runtime host's live-thread table. It
/// is not reconstructed from a saved-session selector and is not owned by the
/// TUI transcript. The parent remains available so its exact attachment and
/// event sender can be restored on return.
pub(crate) struct HostedChildFocus {
    pub(crate) parent_thread: RuntimeThreadHandle,
    pub(crate) parent_event_tx: mpsc::Sender<TuiEvent>,
    pub(crate) parent_attachment: SessionAttachmentId,
    pub(crate) interactive: Option<(RuntimeThreadHandle, HostedChildEventBridge)>,
    task_id: String,
    bound_thread_id: String,
    pub(crate) child_event_tx: mpsc::Sender<TuiEvent>,
    pub(crate) child_attachment: SessionAttachmentId,
    pub(crate) schedule_run: Option<ScheduleRunRequest>,
}

impl HostedChildFocus {
    pub(crate) fn accepts_stop(
        &self,
        target: &crate::protocol::SubmissionTarget,
        id: &str,
    ) -> bool {
        use crate::protocol::MessageTarget;
        target.attachment == Some(self.child_attachment)
            && matches!(&target.destination, MessageTarget::Agent { owner, task_id, thread }
                if owner == self.parent_thread.thread_id() && task_id == id
                    && task_id == &self.task_id && thread == &self.bound_thread_id)
    }
}

/// Passive typed-surface subscription for a focused child's conversation. The
/// bridge owns no operation control; it only projects committed child batches
/// into the currently attached TUI sender. It follows the child from one
/// operation to the next: the one running when the child was focused, if any,
/// then each the child starts. It ends when it is stopped, when the TUI stops
/// receiving, or when the child's thread closes.
pub(crate) struct HostedChildEventBridge {
    roots: Vec<std::path::PathBuf>,
    main_mcp_subscription: Option<orca_mcp::McpChangeSubscription>,
    stop: Arc<AtomicBool>,
    started: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<JoinHandle<()>>,
    surface: RuntimeSurfaceHandle,
    client: RuntimeSurfaceClientHandle,
    control: TuiSurfaceTaskControl,
}

impl HostedChildEventBridge {
    fn prepare(
        thread: &RuntimeThreadHandle,
        agent: FocusedAgent,
        child_attachment: SessionAttachmentId,
        event_tx: mpsc::Sender<TuiEvent>,
        control: &TuiSurfaceTaskControl,
    ) -> Result<
        (
            Self,
            SurfaceProjectionState,
            HostedConversation,
            Vec<TuiEvent>,
        ),
        String,
    > {
        let surface = thread.surface();
        let attachment = match surface.attach_fresh(FreshAttachRequest {
            request_id: SurfaceRequestId::new(),
            role: orca_runtime::surface::SurfaceAttachmentRole::Tui,
            requested_capabilities: BTreeSet::from([
                SurfaceCapability::ReadSnapshot,
                SurfaceCapability::RespondGrantedInteraction,
            ]),
            interaction_capabilities: child_interaction_capabilities(),
        }) {
            AttachResult::FreshAttached { attachment } => attachment,
            AttachResult::Denied { reason } => {
                return Err(format!(
                    "child live transcript attachment denied: {reason:?}"
                ));
            }
            AttachResult::Unavailable { reason } => {
                return Err(format!(
                    "child live transcript attachment unavailable: {reason:?}"
                ));
            }
            AttachResult::ThreadClosed { .. } => {
                return Err("child live transcript thread is closed".to_string());
            }
            AttachResult::CursorAttached { .. }
            | AttachResult::SnapshotRequired { .. }
            | AttachResult::InvalidCursor { .. } => {
                return Err("child live transcript attachment was not fresh".to_string());
            }
        };
        let client = attachment.client.clone();
        let snapshot = attachment.baseline.snapshot.clone();
        let (initial_projection, conversation) =
            hosted_projection_batch_from_snapshot(thread, &snapshot, HistoryTarget::Conversation);
        let settings = &snapshot.settings.effective;
        let roots = if settings.workspace_roots.is_empty() {
            vec![settings.cwd.as_path().to_owned()]
        } else {
            settings
                .workspace_roots
                .iter()
                .map(|root| root.as_path().to_owned())
                .collect()
        };
        let mut projection = agent.projection(&snapshot);
        let operation_id = snapshot
            .foreground_operation
            .as_ref()
            .filter(|operation| operation.terminal.is_none())
            .map(|operation| operation.operation_id.clone());
        if let Some(operation_id) = operation_id.as_ref() {
            if let Err(error) =
                control.install_focused_child_surface(client.clone(), operation_id.clone())
            {
                detach_child_surface(&surface, &client);
                return Err(error.to_string());
            }
        }
        let initial_interactions = register_requested_interactions(&snapshot, control);
        let Some(subscription) = surface.claim_subscription(&attachment.subscription) else {
            detach_child_surface(&surface, &client);
            if let Some(operation_id) = operation_id.as_ref() {
                control.clear_focused_child_surface(operation_id);
            }
            return Err("child live transcript subscription unavailable".to_string());
        };
        let stop = Arc::new(AtomicBool::new(false));
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let stop_for_thread = Arc::clone(&stop);
        let started_for_thread = Arc::clone(&started);
        let surface_for_thread = surface.clone();
        let client_for_thread = client.clone();
        let control_for_thread = control.clone();
        let operation_id_for_thread = operation_id.clone();
        let queue = thread.subscribe_prompt_queue();
        let thread_id = thread.thread_id().to_owned();
        let handle = std::thread::Builder::new()
            .name(format!(
                "orca-child-surface-{}",
                thread.thread_id().chars().take(8).collect::<String>()
            ))
            .spawn(move || {
                run_child_surface_bridge(
                    ChildSurfaceReader {
                        subscription,
                        operation_id: operation_id_for_thread,
                        surface: surface_for_thread,
                        client: client_for_thread,
                        queue,
                        thread_id,
                        attachment: child_attachment,
                    },
                    &mut projection,
                    event_tx,
                    stop_for_thread,
                    started_for_thread,
                    control_for_thread,
                    agent,
                );
            })
            .map_err(|error| {
                detach_child_surface(&surface, &client);
                format!("failed to start child live transcript bridge: {error}")
            })?;
        Ok((
            Self {
                roots,
                main_mcp_subscription: None,
                stop,
                started,
                handle: Some(handle),
                surface,
                client,
                control: control.clone(),
            },
            initial_projection,
            conversation,
            initial_interactions,
        ))
    }

    fn start(&self) {
        let (started, wake) = &*self.started;
        if let Ok(mut value) = started.lock() {
            *value = true;
            wake.notify_one();
        }
    }

    fn follow_main_catalog(
        &mut self,
        parent: &RuntimeThreadHandle,
        sender: mpsc::Sender<TuiEvent>,
    ) {
        let registry = parent.mcp_registry();
        let order = Mutex::new(());
        let report = Arc::new(move |registry: &orca_mcp::McpRegistry| {
            let _order = order
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ = sender.send(TuiEvent::MainMcpCatalogWhileVisiting(
                crate::surface_projection::McpCatalogView::from_registry(registry),
            ));
        });
        self.main_mcp_subscription = Some(registry.subscribe(report.clone()));
        report(&registry);
    }

    pub(crate) fn stop(&mut self) {
        self.main_mcp_subscription = None;
        self.stop.store(true, Ordering::Release);
        self.start();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.control.clear_any_focused_child_surface();
    }
}

impl Drop for HostedChildEventBridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.start();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        // The worker normally detaches on exit. This is idempotent and also
        // covers a panic before the worker reaches its cleanup path.
        detach_child_surface(&self.surface, &self.client);
        self.control.clear_any_focused_child_surface();
    }
}

struct ChildSurfaceReader {
    subscription: orca_runtime::surface::SurfaceSubscriptionReceiver,
    operation_id: Option<SurfaceOperationId>,
    surface: RuntimeSurfaceHandle,
    client: RuntimeSurfaceClientHandle,
    queue: tokio::sync::watch::Receiver<orca_runtime::prompt_queue::PromptQueueSnapshot>,
    thread_id: String,
    attachment: SessionAttachmentId,
}

fn run_child_surface_bridge(
    reader: ChildSurfaceReader,
    projection: &mut TuiSurfaceProjection,
    event_tx: mpsc::Sender<TuiEvent>,
    stop: Arc<AtomicBool>,
    started: Arc<(Mutex<bool>, Condvar)>,
    control: TuiSurfaceTaskControl,
    agent: FocusedAgent,
) {
    let ChildSurfaceReader {
        mut subscription,
        operation_id,
        surface,
        mut client,
        mut queue,
        thread_id,
        attachment,
    } = reader;
    let publish_queue = |snapshot| {
        send_event(
            &event_tx,
            TuiEvent::ChildQueueUpdated {
                thread_id: thread_id.clone(),
                attachment,
                snapshot,
                edit: None,
            },
        )
    };
    let (started_guard, wake) = &*started;
    let mut started_guard = match started_guard.lock() {
        Ok(guard) => guard,
        Err(_) => {
            detach_child_surface(&surface, &client);
            control.clear_any_focused_child_surface();
            return;
        }
    };
    while !*started_guard && !stop.load(Ordering::Acquire) {
        let result = wake.wait_timeout(started_guard, Duration::from_millis(100));
        started_guard = match result {
            Ok((guard, _)) => guard,
            Err(_) => {
                detach_child_surface(&surface, &client);
                control.clear_any_focused_child_surface();
                return;
            }
        };
    }
    drop(started_guard);
    if stop.load(Ordering::Acquire) {
        detach_child_surface(&surface, &client);
        control.clear_any_focused_child_surface();
        return;
    }

    if publish_queue(queue.borrow_and_update().clone()).is_err() {
        detach_child_surface(&surface, &client);
        control.clear_any_focused_child_surface();
        return;
    }
    for event in projection.hydrate_open_streams() {
        if event_tx.send(event).is_err() {
            detach_child_surface(&surface, &client);
            control.clear_any_focused_child_surface();
            return;
        }
    }
    // The child's operation being followed, if any. The view stays open
    // between operations: a child just created has none yet, and one that
    // finished a turn starts another when it is sent a follow-up.
    let mut followed = operation_id;
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        if matches!(queue.has_changed(), Ok(true))
            && publish_queue(queue.borrow_and_update().clone()).is_err()
        {
            break;
        }
        let Some(item) = subscription.recv_timeout(Duration::from_millis(50)) else {
            continue;
        };
        let end = match item {
            SurfaceSubscriptionItem::Batch { batch } => {
                // Followed before the batch is projected: the projection
                // shows a turn's start and end only for the operation it is
                // focused on, and the child's requests are registered only
                // for the operation installed for it.
                if followed.is_none()
                    && let Some(next) = operation_started_in(&batch)
                {
                    projection.focus_operation(next.clone());
                    // This fails only once the controller is shutting down;
                    // the view, and this bridge with it, goes with it.
                    let _ = control.install_focused_child_surface(client.clone(), next.clone());
                    followed = Some(next);
                }
                let mut end = false;
                for envelope in batch.events.as_slice() {
                    if let SurfaceEvent::Interaction(
                        orca_runtime::surface::InteractionPatch::Requested { interaction },
                    ) = &envelope.event
                        && let Some(event) = control.register_surface_interaction(interaction)
                        && event_tx.send(event).is_err()
                    {
                        end = true;
                        break;
                    }
                }
                match projection.project_typed_batch(&batch) {
                    Ok(events) => {
                        for mut event in events {
                            if let TuiEvent::TurnStarted { started_at_ms, .. } = &mut event {
                                *started_at_ms = agent.started_at_ms;
                            }
                            if event_tx.send(event).is_err() {
                                end = true;
                                break;
                            }
                        }
                    }
                    Err(error) => {
                        let _ = event_tx.send(TuiEvent::Error(format!(
                            "child live transcript projection failed: {error:?}"
                        )));
                        end = true;
                    }
                }
                if let Some(ended) =
                    followed.take_if(|operation_id| operation_ended_in(&batch, operation_id))
                {
                    control.clear_focused_child_surface(&ended);
                }
                end
            }
            SurfaceSubscriptionItem::ProviderRetry {
                operation_id,
                retry,
            } => projection
                .project_provider_retry(&operation_id, retry)
                .is_some_and(|event| event_tx.send(event).is_err()),
            SurfaceSubscriptionItem::Gap { required } => {
                match recover_child_surface(
                    &surface,
                    &mut client,
                    &mut subscription,
                    &mut followed,
                    &mut *projection,
                    &agent,
                    &event_tx,
                    &control,
                ) {
                    Ok(()) => publish_queue(queue.borrow_and_update().clone()).is_err(),
                    Err(error) => {
                        let _ = event_tx.send(TuiEvent::Error(format!(
                            "child live transcript recovery failed after {:?}: {error}",
                            required.reason
                        )));
                        true
                    }
                }
            }
            SurfaceSubscriptionItem::Sealed { .. } => {
                // A child whose last operation ended closes its thread when
                // it is finished: that is the end of its conversation.
                if followed.is_some() {
                    let _ = event_tx.send(TuiEvent::Error(
                        "child live transcript ended before the conversation completed".to_string(),
                    ));
                }
                true
            }
        };
        if end {
            break;
        }
    }
    detach_child_surface(&surface, &client);
    control.clear_any_focused_child_surface();
}

/// The first operation `batch` requests or admits: the one the child starts.
fn operation_started_in(
    batch: &orca_runtime::surface::SurfaceCommitBatch,
) -> Option<SurfaceOperationId> {
    batch
        .events
        .as_slice()
        .iter()
        .find_map(|envelope| match &envelope.event {
            SurfaceEvent::Operation(orca_runtime::surface::OperationPatch::Requested {
                operation,
            }) if operation.terminal.is_none() => Some(operation.operation_id.clone()),
            SurfaceEvent::Operation(orca_runtime::surface::OperationPatch::Admitted {
                operation_id,
                ..
            }) => Some(operation_id.clone()),
            _ => None,
        })
}

fn operation_ended_in(
    batch: &orca_runtime::surface::SurfaceCommitBatch,
    operation_id: &SurfaceOperationId,
) -> bool {
    batch.events.as_slice().iter().any(|envelope| {
        matches!(
            &envelope.event,
            SurfaceEvent::Operation(orca_runtime::surface::OperationPatch::Terminal { record })
                if &record.operation_id == operation_id
        )
    })
}

fn child_interaction_capabilities() -> BTreeSet<SurfaceInteractionKind> {
    BTreeSet::from([
        SurfaceInteractionKind::ToolApproval,
        SurfaceInteractionKind::PermissionRequest,
        SurfaceInteractionKind::UserInput,
        SurfaceInteractionKind::McpElicitation,
    ])
}

fn register_requested_interactions(
    snapshot: &SurfaceSnapshot,
    control: &TuiSurfaceTaskControl,
) -> Vec<TuiEvent> {
    snapshot
        .interactions
        .iter()
        .filter(|interaction| {
            interaction.lifecycle == SurfaceInteractionLifecycle::Requested
                && !crate::surface_client::snapshot_operation_is_terminal(
                    snapshot,
                    &interaction.fence.operation_id,
                )
        })
        .filter_map(|interaction| control.register_surface_interaction(interaction))
        .collect()
}

fn recover_child_surface(
    surface: &RuntimeSurfaceHandle,
    client: &mut RuntimeSurfaceClientHandle,
    subscription: &mut orca_runtime::surface::SurfaceSubscriptionReceiver,
    operation_id: &mut Option<SurfaceOperationId>,
    projection: &mut TuiSurfaceProjection,
    agent: &FocusedAgent,
    event_tx: &mpsc::Sender<TuiEvent>,
    control: &TuiSurfaceTaskControl,
) -> Result<(), String> {
    detach_child_surface(surface, client);
    let attachment = match surface.attach_fresh(FreshAttachRequest {
        request_id: SurfaceRequestId::new(),
        role: orca_runtime::surface::SurfaceAttachmentRole::Tui,
        requested_capabilities: BTreeSet::from([
            SurfaceCapability::ReadSnapshot,
            SurfaceCapability::RespondGrantedInteraction,
        ]),
        interaction_capabilities: child_interaction_capabilities(),
    }) {
        AttachResult::FreshAttached { attachment } => attachment,
        AttachResult::Denied { reason } => return Err(format!("attachment denied: {reason:?}")),
        AttachResult::Unavailable { reason } => {
            return Err(format!("attachment unavailable: {reason:?}"));
        }
        AttachResult::ThreadClosed { .. } => return Err("child thread closed".to_string()),
        AttachResult::CursorAttached { .. }
        | AttachResult::SnapshotRequired { .. }
        | AttachResult::InvalidCursor { .. } => {
            return Err("fresh attachment was not returned".to_string());
        }
    };
    let snapshot = attachment.baseline.snapshot;
    // The child may be between operations; the view then follows none until
    // the child starts its next one.
    let next_operation = snapshot
        .foreground_operation
        .as_ref()
        .filter(|operation| operation.terminal.is_none())
        .map(|operation| operation.operation_id.clone());
    let projection_state = SurfaceProjectionState::from_surface_snapshot(&snapshot);
    let conversation = HostedConversation::from_snapshot(
        &snapshot,
        HistoryTarget::Conversation,
        &projection_state,
    );
    if let Some(previous) = operation_id.take() {
        control.clear_focused_child_surface(&previous);
    }
    *client = attachment.client.clone();
    if let Some(next_operation) = next_operation.as_ref()
        && let Err(error) =
            control.install_focused_child_surface(attachment.client.clone(), next_operation.clone())
    {
        detach_child_surface(surface, &attachment.client);
        return Err(error.to_string());
    }
    *operation_id = next_operation;
    *projection = agent.projection(&snapshot);
    send_event(
        event_tx,
        TuiEvent::ChildProjectionReset {
            task_id: agent.task_id.clone(),
            main_status: None,
            projection: Box::new(projection_state),
            input_context: None,
        },
    )?;
    send_event(event_tx, conversation.into_event(None))?;
    for event in projection.hydrate_open_streams() {
        send_event(event_tx, event)?;
    }
    for event in register_requested_interactions(&snapshot, control) {
        send_event(event_tx, event)?;
    }
    let Some(next_subscription) = surface.claim_subscription(&attachment.subscription) else {
        detach_child_surface(surface, &attachment.client);
        return Err("recovered child subscription unavailable".to_string());
    };
    *subscription = next_subscription;
    Ok(())
}

fn send_event(event_tx: &mpsc::Sender<TuiEvent>, event: TuiEvent) -> Result<(), String> {
    event_tx
        .send(event)
        .map_err(|_| "TUI event receiver closed".to_string())
}

pub(crate) fn project_hosted_child_attached(
    task_id: String,
    parent: &SurfaceSnapshot,
    projection: SurfaceProjectionState,
    conversation: HostedConversation,
    attachment: SessionAttachmentId,
    root_event_tx: &mpsc::Sender<TuiEvent>,
    input_context: Option<crate::protocol::ChildInputContext>,
) -> Result<(), String> {
    send_attached_event(
        root_event_tx,
        attachment,
        TuiEvent::ChildProjectionReset {
            task_id,
            main_status: Some(main_status_for_child(parent)),
            projection: Box::new(projection),
            input_context,
        },
    )
    .map_err(|error| error.to_string())?;
    send_attached_event(root_event_tx, attachment, conversation.into_event(None))
        .map_err(|error| error.to_string())?;
    send_attached_event(
        root_event_tx,
        attachment,
        TuiEvent::MainMcpCatalogWhileVisiting(
            crate::surface_projection::McpCatalogView::from_surface(&parent.mcp_catalog),
        ),
    )
    .map_err(|error| error.to_string())
}

fn detach_child_surface(surface: &RuntimeSurfaceHandle, client: &RuntimeSurfaceClientHandle) {
    let _ = surface.detach(
        client,
        orca_runtime::surface::DetachRequest {
            request_id: SurfaceRequestId::new(),
        },
    );
}

fn main_status_for_child(snapshot: &SurfaceSnapshot) -> SideParentStatus {
    let Some(operation) = snapshot
        .foreground_operation
        .as_ref()
        .filter(|operation| operation.terminal.is_none())
    else {
        return SideParentStatus::Idle;
    };
    let mut status = SideParentStatus::Running;
    for interaction in &snapshot.interactions {
        if interaction.fence.operation_id != operation.operation_id
            || interaction.lifecycle != SurfaceInteractionLifecycle::Requested
        {
            continue;
        }
        match interaction.kind {
            SurfaceInteractionKind::UserInput => return SideParentStatus::NeedsInput,
            SurfaceInteractionKind::ToolApproval
            | SurfaceInteractionKind::PermissionRequest
            | SurfaceInteractionKind::McpElicitation => status = SideParentStatus::NeedsApproval,
            SurfaceInteractionKind::BackgroundApproval => {}
        }
    }
    status
}

pub(crate) struct FinishedTask {
    attachment: SessionAttachmentId,
    task_id: String,
    bound_thread_id: String,
}

pub(crate) fn ended(status: orca_core::task_types::TaskStatus) -> bool {
    use orca_core::task_types::TaskStatus::*;
    matches!(status, Completed | Failed | Cancelled | Stopped | Blocked)
}

impl FinishedTask {
    pub(crate) fn for_view(
        state: &crate::types::AppState,
        rows: &[orca_core::task_types::BackgroundTaskSummary],
    ) -> Option<Self> {
        if state.finished_child {
            return None;
        }
        let task_id = state.conversation_target().task_id()?;
        let row = rows
            .iter()
            .find(|row| row.id == task_id && ended(row.status))?;
        Some(Self {
            attachment: state.active_session_attachment?,
            task_id: row.id.clone(),
            bound_thread_id: row.subagent_child_thread_id.clone()?,
        })
    }
}

pub(crate) enum HostedChildAction {
    Finished(FinishedTask),
    Focus {
        task_id: String,
        expected_revision: u64,
    },
    ScheduleRun(ScheduleRunRequest),
    Return,
}

/// Handle a typed live-child action and update the controller's active thread
/// and attachment sender. This function is intentionally the only place where
/// the runtime-owned child thread id is resolved.
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_hosted_child_action(
    action: HostedChildAction,
    thread: &mut Option<RuntimeThreadHandle>,
    focus: &mut Option<HostedChildFocus>,
    side_active: bool,
    host: &RuntimeHostHandle,
    root_event_tx: &mpsc::Sender<TuiEvent>,
    event_tx: &mut mpsc::Sender<TuiEvent>,
    session_attachment: &mut SessionAttachmentId,
    attachment_routing: &Arc<Mutex<AttachmentRouting>>,
    control: &TuiSurfaceTaskControl,
) {
    match action {
        HostedChildAction::Finished(FinishedTask {
            attachment,
            task_id,
            bound_thread_id,
        }) => {
            let Some(current) = focus.as_mut().filter(|current| {
                current.child_attachment == attachment
                    && current.task_id == task_id
                    && current.bound_thread_id == bound_thread_id
                    && current.interactive.is_some()
            }) else {
                return;
            };
            let Ok(parent) = read_parent_snapshot(&current.parent_thread) else {
                return;
            };
            let Ok(binding) = child_binding(&parent, &task_id, 0) else {
                return;
            };
            let Some(revision) = finished_revision(&parent, &task_id) else {
                return;
            };
            if binding.child_thread_id != bound_thread_id {
                return;
            }
            let (child, bridge) = current.interactive.take().unwrap();
            drop(bridge);
            show_finished_child(
                current,
                &parent,
                revision,
                Some(&child),
                attachment_routing,
                root_event_tx,
                control,
            );
        }
        HostedChildAction::Focus {
            task_id,
            expected_revision,
        } => focus_child(
            task_id,
            expected_revision,
            None,
            thread,
            focus,
            side_active,
            host,
            root_event_tx,
            event_tx,
            session_attachment,
            attachment_routing,
            control,
        ),
        HostedChildAction::ScheduleRun(request) => {
            let Some(parent) = thread.as_ref().cloned().filter(|parent| {
                !side_active
                    && focus.is_none()
                    && request.attachment == Some(*session_attachment)
                    && request.owner.as_deref() == Some(parent.thread_id())
            }) else {
                return;
            };
            let Some(store) = parent.schedules() else {
                return;
            };
            let live = store
                .view()
                .live
                .into_iter()
                .find(|run| run.task_id == request.task_id && run.run_id == request.run_id);
            if let Some(run) = live
                && parent
                    .task_registry()
                    .get_cached(&run.agent_task_id)
                    .is_some_and(|row| !ended(row.status))
            {
                focus_child(
                    run.agent_task_id,
                    0,
                    Some(request),
                    thread,
                    focus,
                    side_active,
                    host,
                    root_event_tx,
                    event_tx,
                    session_attachment,
                    attachment_routing,
                    control,
                );
                return;
            }
            let session = match store.run_record(&request.task_id, &request.run_id) {
                Ok(Some(record)) => record.run_session,
                Ok(None) => None,
                Err(error) => {
                    reject(event_tx, &error.to_string());
                    return;
                }
            };
            let Some(session) = session.filter(|id| uuid::Uuid::parse_str(id).is_ok()) else {
                return;
            };
            let Ok(snapshot) = read_parent_snapshot(&parent) else {
                return;
            };
            let saved = crate::hosted_session::load_saved_history_fallback(&session)
                .ok()
                .filter(|saved| {
                    saved.meta.session_id == session
                        && saved.meta.parent_id.as_deref() == Some(parent.thread_id())
                });
            let conversation = if saved.is_some() {
                let mut conversation =
                    cold_conversation(parent.thread_id(), &session, saved, Vec::new);
                finish_conversation(&mut conversation, RUN_READ_ONLY);
                conversation
            } else {
                HostedConversation {
                    messages: vec![crate::transcript_state::ChatMessage::System {
                        text: "This run's conversation was removed by risso storage.".into(),
                        expanded: false,
                    }],
                    agent_lines: Default::default(),
                    plan: None,
                }
            };
            let mut finished = HostedChildFocus {
                parent_thread: parent,
                parent_event_tx: event_tx.clone(),
                parent_attachment: *session_attachment,
                interactive: None,
                task_id: request.run_id.clone(),
                bound_thread_id: session,
                child_event_tx: event_tx.clone(),
                child_attachment: *session_attachment,
                schedule_run: Some(request),
            };
            present_finished_child(
                &mut finished,
                &snapshot,
                None,
                conversation,
                None,
                attachment_routing,
                root_event_tx,
                control,
            );
            *focus = Some(finished);
        }
        HostedChildAction::Return => return_to_parent(
            thread,
            focus,
            root_event_tx,
            event_tx,
            session_attachment,
            attachment_routing,
            control,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn focus_child(
    task_id: String,
    expected_revision: u64,
    schedule_run: Option<ScheduleRunRequest>,
    thread: &mut Option<RuntimeThreadHandle>,
    focus: &mut Option<HostedChildFocus>,
    side_active: bool,
    host: &RuntimeHostHandle,
    root_event_tx: &mpsc::Sender<TuiEvent>,
    event_tx: &mut mpsc::Sender<TuiEvent>,
    session_attachment: &mut SessionAttachmentId,
    attachment_routing: &Arc<Mutex<AttachmentRouting>>,
    control: &TuiSurfaceTaskControl,
) {
    if side_active {
        reject(
            event_tx,
            "live child focus is unavailable in a side conversation",
        );
        return;
    }
    if focus.is_some() {
        reject(event_tx, "a live child conversation is already focused");
        return;
    }
    let Some(parent_thread) = thread.as_ref().cloned() else {
        reject(
            event_tx,
            "focus a main conversation before selecting a child",
        );
        return;
    };

    let parent_snapshot = match read_parent_snapshot(&parent_thread) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            reject(event_tx, &format!("failed to read parent surface: {error}"));
            return;
        }
    };
    let scheduled = orca_runtime::tasks::TaskRecord::is_scheduled_run_id(&task_id);
    let (first_run, binding) = match if scheduled {
        scheduled_child_binding(&parent_thread, &task_id).map(|(run, binding)| (Some(run), binding))
    } else {
        child_binding(&parent_snapshot, &task_id, expected_revision).map(|binding| (None, binding))
    } {
        Ok(binding) => binding,
        Err(error) => {
            reject(event_tx, &error);
            return;
        }
    };

    // Never resume a child to focus it. A finished child may be read from
    // disk after its binding has been checked again.
    let child_thread = host.resolve_live_thread(&binding.child_thread_id).ok();
    if child_thread
        .as_ref()
        .is_some_and(|child| child.parent_thread_id() != Some(parent_thread.thread_id()))
    {
        reject(
            event_tx,
            "the selected child is not owned by this conversation",
        );
        return;
    }

    // The host lookup can race the child's terminal commit. Read the parent
    // surface again and require the task to be bound to the same thread
    // before changing what is on screen.
    let current_snapshot = match read_parent_snapshot(&parent_thread) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            reject(
                event_tx,
                &format!("failed to recheck parent surface: {error}"),
            );
            return;
        }
    };
    let mut live_run = None;
    let decision = if scheduled {
        scheduled_child_binding(&parent_thread, &task_id).map(|(run, binding)| {
            live_run = Some(run);
            (binding, ChildOpen::Interactive)
        })
    } else {
        resolve_child_open(&current_snapshot, &task_id, expected_revision)
    };
    let (current_binding, open) = match decision {
        Ok(decision) => decision,
        Err(error) => {
            reject(event_tx, &error);
            return;
        }
    };
    if current_binding.child_thread_id != binding.child_thread_id
        || first_run.as_ref().map(|run| &run.run_id) != live_run.as_ref().map(|run| &run.run_id)
    {
        reject(
            event_tx,
            "child focus became stale: the bound conversation changed",
        );
        return;
    }

    let parent_attachment = *session_attachment;
    let parent_event_tx = event_tx.clone();
    if let ChildOpen::Finished { revision } = open {
        let mut finished = HostedChildFocus {
            parent_thread,
            parent_event_tx,
            parent_attachment,
            interactive: None,
            task_id,
            bound_thread_id: binding.child_thread_id,
            child_event_tx: event_tx.clone(),
            child_attachment: parent_attachment,
            schedule_run: None,
        };
        show_finished_child(
            &mut finished,
            &current_snapshot,
            revision,
            child_thread.as_ref(),
            attachment_routing,
            root_event_tx,
            control,
        );
        *focus = Some(finished);
        return;
    }
    let Some(child_thread) = child_thread else {
        reject(
            event_tx,
            "the selected child no longer has a live conversation",
        );
        return;
    };
    let child_attachment = AttachmentRouting::allocate_next(attachment_routing);
    let child_event_tx = spawn_attached_event_sender_with_routing(
        root_event_tx.clone(),
        child_attachment,
        Some(attachment_routing.clone()),
    );
    let agent = live_run.as_ref().map_or_else(
        || FocusedAgent::from_parent(&task_id, &current_snapshot),
        |run| FocusedAgent {
            task_id: task_id.clone(),
            started_at_ms: u64::try_from(run.started_at_ms).ok(),
        },
    );
    let (mut child_bridge, child_projection, child_messages, child_interactions) =
        match HostedChildEventBridge::prepare(
            &child_thread,
            agent,
            child_attachment,
            child_event_tx.clone(),
            control,
        ) {
            Ok(batch) => batch,
            Err(error) => {
                reject(event_tx, &error);
                return;
            }
        };

    #[cfg(test)]
    let defer_bridge_start = BEFORE_CHILD_RESET
        .take()
        .is_some_and(|before_reset| before_reset(&child_bridge));
    AttachmentRouting::switch_attachment(
        attachment_routing,
        root_event_tx,
        child_attachment,
        Some(parent_attachment),
        false,
    );
    if let Some(request) = &schedule_run {
        let _ = send_attached_event(
            root_event_tx,
            child_attachment,
            TuiEvent::ScheduleRunOpened(request.clone()),
        );
    }
    *thread = Some(child_thread.clone());
    *event_tx = child_event_tx.clone();
    *session_attachment = child_attachment;

    if let Err(error) = project_hosted_child_attached(
        task_id.clone(),
        &current_snapshot,
        child_projection,
        child_messages,
        child_attachment,
        root_event_tx,
        Some(crate::protocol::ChildInputContext {
            owner: parent_thread.thread_id().to_owned(),
            thread_id: child_thread.thread_id().to_owned(),
            surface: child_thread.typed_surface(),
            roots: child_bridge.roots.clone(),
            scheduled_label: live_run
                .as_ref()
                .map(crate::surface_projection::scheduled_run_label),
        }),
    ) {
        // Projection is the commit point for a focus transition. If the
        // child snapshot cannot be installed, restore the parent attachment
        // and leave the controller's active-thread state untouched.
        AttachmentRouting::switch_attachment(
            attachment_routing,
            root_event_tx,
            parent_attachment,
            None,
            true,
        );
        *thread = Some(parent_thread.clone());
        *event_tx = parent_event_tx.clone();
        *session_attachment = parent_attachment;
        *focus = None;
        reject(
            event_tx,
            &format!("failed to project child conversation: {error}"),
        );
        return;
    }
    if let Some(status) = control
        .pending_queue_interactions(parent_thread.thread_id())
        .iter()
        .find_map(crate::attachment_routing::side_parent_status_for_event)
    {
        let _ = send_attached_event(
            root_event_tx,
            child_attachment,
            TuiEvent::SideParentStatusChanged(status),
        );
    }
    child_bridge.follow_main_catalog(&parent_thread, child_event_tx.clone());
    *focus = Some(HostedChildFocus {
        parent_thread,
        parent_event_tx,
        parent_attachment,
        task_id,
        bound_thread_id: binding.child_thread_id,
        child_event_tx,
        child_attachment,
        interactive: Some((child_thread, child_bridge)),
        schedule_run,
    });
    // Start the relay only after the child reset is queued so hydration and
    // live child events cannot race ahead of the visible focus transition.
    for interaction in child_interactions {
        let _ = send_attached_event(root_event_tx, child_attachment, interaction);
    }
    if let Some(current) = focus.as_ref()
        && let Some((_, bridge)) = &current.interactive
    {
        #[cfg(test)]
        if !defer_bridge_start {
            bridge.start();
        }
        #[cfg(not(test))]
        bridge.start();
        if let Ok(parent) = read_parent_snapshot(&current.parent_thread)
            && finished_revision(&parent, &current.task_id).is_some()
        {
            let _ = send_attached_event(
                root_event_tx,
                current.child_attachment,
                TuiEvent::BackgroundTasksUpdated(
                    crate::surface_projection::workflow_task_summaries(&parent),
                ),
            );
        }
    }
}

pub(crate) const READ_ONLY: &str = "This agent has finished. Its conversation is read-only.";
pub(crate) const RUN_READ_ONLY: &str = "This run has ended. Its conversation is read-only.";
const CHECKPOINT: &str =
    "This agent's conversation could not be loaded. Showing its last checkpoint.";

#[cfg(test)]
type BeforeChildReset = Box<dyn FnOnce(&HostedChildEventBridge) -> bool>;
#[cfg(test)]
thread_local! { static BEFORE_CHILD_RESET: std::cell::Cell<Option<BeforeChildReset>> = const { std::cell::Cell::new(None) }; }

fn finished_revision(parent: &SurfaceSnapshot, task_id: &str) -> Option<u64> {
    parent
        .tasks
        .iter()
        .find(|task| {
            task.task_id.as_str() == task_id
                && ended(crate::surface_projection::task_status(task.status))
        })
        .map(|task| task.revision.get())
}

fn show_finished_child(
    focus: &mut HostedChildFocus,
    parent: &SurfaceSnapshot,
    revision: u64,
    live: Option<&RuntimeThreadHandle>,
    routing: &Arc<Mutex<AttachmentRouting>>,
    root: &mpsc::Sender<TuiEvent>,
    control: &TuiSurfaceTaskControl,
) {
    let live_view = live.and_then(|child| {
        let snapshot = read_parent_snapshot(child).ok()?;
        let (projection, conversation) =
            hosted_projection_batch_from_snapshot(child, &snapshot, HistoryTarget::Conversation);
        Some((Some(Box::new(projection)), conversation))
    });
    let (projection, mut conversation, closed_queue) = match live_view {
        Some((projection, conversation))
            if sole_task_binding(&focus.parent_thread, &focus.task_id, &focus.bound_thread_id) =>
        {
            // Finishing retires the live event sender. Read the watch directly
            // so a close published before the task ends survives that switch.
            let queue = live
                .map(|child| child.subscribe_prompt_queue().borrow().clone())
                .filter(|snapshot| snapshot.closed.is_some());
            (projection, conversation, queue)
        }
        Some(_) => (
            None,
            checkpoint_conversation(task_checkpoint(
                &focus.parent_thread,
                &focus.task_id,
                revision,
            )),
            None,
        ),
        None => (
            None,
            saved_or_checkpoint(
                &focus.parent_thread,
                &focus.task_id,
                revision,
                &focus.bound_thread_id,
            ),
            None,
        ),
    };
    let notice = if focus.schedule_run.is_some() {
        RUN_READ_ONLY
    } else {
        READ_ONLY
    };
    finish_conversation(&mut conversation, notice);
    present_finished_child(
        focus,
        parent,
        projection,
        conversation,
        closed_queue,
        routing,
        root,
        control,
    );
}

fn finish_conversation(conversation: &mut HostedConversation, notice: &str) {
    for message in &mut conversation.messages {
        if let crate::transcript_state::ChatMessage::Diagnostic(diagnostic) = message {
            diagnostic.for_read_only_child();
        }
    }
    conversation
        .messages
        .push(crate::transcript_state::ChatMessage::System {
            text: notice.to_owned(),
            expanded: false,
        });
}

#[allow(clippy::too_many_arguments)]
fn present_finished_child(
    focus: &mut HostedChildFocus,
    parent: &SurfaceSnapshot,
    projection: Option<Box<SurfaceProjectionState>>,
    conversation: HostedConversation,
    closed_queue: Option<orca_runtime::prompt_queue::PromptQueueSnapshot>,
    routing: &Arc<Mutex<AttachmentRouting>>,
    root: &mpsc::Sender<TuiEvent>,
    control: &TuiSurfaceTaskControl,
) {
    let attachment = AttachmentRouting::allocate_next(routing);
    focus.child_attachment = attachment;
    focus.child_event_tx =
        spawn_attached_event_sender_with_routing(root.clone(), attachment, Some(routing.clone()));
    AttachmentRouting::switch_attachment(
        routing,
        root,
        attachment,
        Some(focus.parent_attachment),
        false,
    );
    if let Some(request) = &focus.schedule_run {
        let _ = send_attached_event(
            root,
            attachment,
            TuiEvent::ScheduleRunOpened(request.clone()),
        );
    }
    // Keep parent events ordered with the reset. Main may have finished while
    // we were loading the child's transcript from the earlier snapshot.
    {
        let Ok(_routing) = routing.lock() else {
            return;
        };
        let main_status = control
            .pending_queue_interactions(focus.parent_thread.thread_id())
            .iter()
            .find_map(crate::attachment_routing::side_parent_status_for_event)
            .unwrap_or_else(|| {
                let latest = read_parent_snapshot(&focus.parent_thread).ok();
                main_status_for_child(latest.as_ref().unwrap_or(parent))
            });
        let _ = send_attached_event(
            root,
            attachment,
            TuiEvent::FinishedChildProjection {
                task_id: focus.task_id.clone(),
                main_status,
                projection,
                closed_queue,
            },
        );
    }
    let _ = send_attached_event(root, attachment, conversation.into_event(None));
    let _ = send_attached_event(
        root,
        attachment,
        TuiEvent::MainMcpCatalogWhileVisiting(
            crate::surface_projection::McpCatalogView::from_surface(&parent.mcp_catalog),
        ),
    );
}

fn saved_or_checkpoint(
    parent: &RuntimeThreadHandle,
    task_id: &str,
    revision: u64,
    child_id: &str,
) -> HostedConversation {
    let saved = crate::hosted_session::load_saved_history_fallback(child_id)
        .ok()
        .filter(|_| sole_task_binding(parent, task_id, child_id));
    cold_conversation(parent.thread_id(), child_id, saved, || {
        task_checkpoint(parent, task_id, revision)
    })
}

fn sole_task_binding(parent: &RuntimeThreadHandle, task_id: &str, child_id: &str) -> bool {
    let registry = parent.task_registry();
    // An unavailable capacity means the registry snapshot could not be read; list masks that error.
    if registry.session_id() != parent.thread_id()
        || !registry
            .execution_scope(&Default::default())
            .capacity()
            .available
    {
        return false;
    }
    !registry
        .list()
        .iter()
        .any(|row| row.id != task_id && row.subagent_child_thread_id.as_deref() == Some(child_id))
        && registry
            .summary(task_id)
            .is_some_and(|row| row.subagent_child_thread_id.as_deref() == Some(child_id))
}

fn task_checkpoint(
    parent: &RuntimeThreadHandle,
    task_id: &str,
    revision: u64,
) -> Vec<orca_runtime::surface::TaskTranscriptItem> {
    let request = crate::protocol::TaskTranscriptRequest {
        task_id: task_id.to_string(),
        expected_revision: revision,
    };
    match crate::surface_client::read_task_transcript(&parent.typed_surface(), &request) {
        crate::protocol::TaskTranscriptResult::Found(record)
            if record.task_id.as_str() == task_id && record.checkpoint_revision != 0 =>
        {
            record.items
        }
        _ => Vec::new(),
    }
}

fn cold_conversation(
    parent_id: &str,
    child_id: &str,
    transcript: Option<orca_runtime::history::SessionTranscript>,
    checkpoint: impl FnOnce() -> Vec<orca_runtime::surface::TaskTranscriptItem>,
) -> HostedConversation {
    if let Some(mut saved) = transcript.filter(|saved| {
        saved.meta.session_id == child_id && saved.meta.parent_id.as_deref() == Some(parent_id)
    }) {
        let replay =
            crate::hosted_session::HistoryReplay::with_saved_diffs(saved.saved_tool_diffs());
        let terminal = saved
            .semantic_events
            .iter()
            .rev()
            .find(|event| event.event_type == orca_core::event_schema::EventType::SessionCompleted)
            .and_then(|event| event.payload.get("terminal"))
            .and_then(|terminal| {
                serde_json::from_value::<orca_core::budget::OperationTerminal>(terminal.clone())
                    .ok()
            });
        let cancellation = match terminal {
            Some(orca_core::budget::OperationTerminal::Cancelled {
                reason: orca_core::budget::CancelReason::User,
                ..
            }) => crate::diagnostics::TuiDiagnostic::from_surface_terminal(
                &orca_runtime::surface::OperationTerminal::Cancelled {
                    reason: orca_runtime::surface::CancelReason::User,
                },
            )
            .map(crate::transcript_state::ChatMessage::Diagnostic),
            _ => None,
        };
        saved.messages.retain(|message| {
            !matches!(message, Message::User { content, .. } if is_delegated_child_context(content))
        });
        let mut messages = replay.convert_all(saved.messages);
        messages.extend(cancellation);
        return HostedConversation {
            messages,
            plan: saved.plan,
            agent_lines: Default::default(),
        };
    }
    checkpoint_conversation(checkpoint())
}

fn checkpoint_conversation(
    items: Vec<orca_runtime::surface::TaskTranscriptItem>,
) -> HostedConversation {
    use crate::transcript_state::ChatMessage;
    use orca_core::tool_types::ToolStatus;
    use orca_runtime::surface::{TaskTranscriptItem, TaskTranscriptToolStatus};
    let mut messages = vec![ChatMessage::System {
        text: CHECKPOINT.to_owned(),
        expanded: false,
    }];
    for item in items {
        let row = match item {
            TaskTranscriptItem::User { content } => ChatMessage::User(content.as_str().to_owned()),
            TaskTranscriptItem::Assistant { content } => {
                ChatMessage::Assistant(content.as_str().to_owned())
            }
            TaskTranscriptItem::ToolCall { id, name } => checkpoint_tool(
                id.as_str(),
                name.as_str(),
                ToolStatus::Running.as_str().into(),
                None,
            ),
            TaskTranscriptItem::ToolResult {
                id,
                content,
                status,
            } => {
                let status = match status {
                    TaskTranscriptToolStatus::Completed => ToolStatus::Completed,
                    TaskTranscriptToolStatus::Failed => ToolStatus::Failed,
                    TaskTranscriptToolStatus::Denied => ToolStatus::Denied,
                    TaskTranscriptToolStatus::NotImplemented => ToolStatus::NotImplemented,
                    TaskTranscriptToolStatus::Cancelled => ToolStatus::Cancelled,
                    TaskTranscriptToolStatus::Indeterminate => ToolStatus::Indeterminate,
                }
                .as_str()
                .to_owned();
                let output = Some(content.as_str().to_owned());
                let call = messages.iter_mut().rev().find(|message| {
                    matches!(message, ChatMessage::ToolCall { id: call, .. } if call == id.as_str())
                });
                if let Some(ChatMessage::ToolCall {
                    status: old,
                    output: text,
                    ..
                }) = call
                {
                    *old = status;
                    *text = output;
                    continue;
                }
                checkpoint_tool(id.as_str(), "tool", status, output)
            }
        };
        messages.push(row);
    }
    HostedConversation {
        messages,
        plan: None,
        agent_lines: Default::default(),
    }
}

fn checkpoint_tool(
    id: &str,
    name: &str,
    status: String,
    output: Option<String>,
) -> crate::transcript_state::ChatMessage {
    crate::transcript_state::ChatMessage::ToolCall {
        id: id.into(),
        name: name.into(),
        target: None,
        status,
        output,
        diff: None,
        kind: None,
        memory_heading: None,
        expanded: false,
    }
}

fn return_to_parent(
    thread: &mut Option<RuntimeThreadHandle>,
    focus: &mut Option<HostedChildFocus>,
    root_event_tx: &mpsc::Sender<TuiEvent>,
    event_tx: &mut mpsc::Sender<TuiEvent>,
    session_attachment: &mut SessionAttachmentId,
    attachment_routing: &Arc<Mutex<AttachmentRouting>>,
    control: &TuiSurfaceTaskControl,
) {
    let Some(mut child_focus) = focus.take() else {
        return;
    };
    let projected = snapshot_for_return(
        attachment_routing,
        root_event_tx,
        child_focus.parent_attachment,
        || {
            read_parent_snapshot(&child_focus.parent_thread)
                .map_err(|error| format!("failed to return to parent conversation: {error}"))
        },
    )
    .and_then(|parent_snapshot| {
        project_returned_main(
            &child_focus.parent_thread,
            &parent_snapshot,
            child_focus.parent_attachment,
            root_event_tx,
            control,
            attachment_routing,
        )
        .map_err(|error| format!("failed to project parent conversation: {error}"))
    });
    if let Err(error) = projected {
        // Restore the child attachment as the active route before returning;
        // otherwise the focus record and event routing would disagree.
        // Keeping the focus record lets a subsequent return retry without
        // accepting a raw thread id.
        AttachmentRouting::switch_attachment(
            attachment_routing,
            root_event_tx,
            child_focus.child_attachment,
            Some(child_focus.parent_attachment),
            false,
        );
        AttachmentRouting::cancel_deferred_parent_events(attachment_routing, root_event_tx);
        reject(event_tx, &error);
        *focus = Some(child_focus);
        return;
    }
    *thread = Some(child_focus.parent_thread.clone());
    *event_tx = child_focus.parent_event_tx.clone();
    *session_attachment = child_focus.parent_attachment;
    if let Some((_, bridge)) = child_focus.interactive.as_mut() {
        bridge.stop();
    }
    AttachmentRouting::release_deferred_parent_events(attachment_routing, root_event_tx);
    let _ = send_attached_event(
        root_event_tx,
        child_focus.parent_attachment,
        TuiEvent::ChildFocusChanged { task_id: None },
    );
    if let Some(request) = child_focus.schedule_run {
        let _ = send_attached_event(
            root_event_tx,
            child_focus.parent_attachment,
            TuiEvent::ScheduleRunReturned(request),
        );
    }
}

fn reject(event_tx: &mpsc::Sender<TuiEvent>, message: &str) {
    let _ = event_tx.send(TuiEvent::OperationRejected(message.to_string()));
}

pub(crate) fn snapshot_for_return(
    routing: &Arc<Mutex<AttachmentRouting>>,
    sender: &mpsc::Sender<TuiEvent>,
    attachment: SessionAttachmentId,
    read: impl FnOnce() -> Result<SurfaceSnapshot, String>,
) -> Result<SurfaceSnapshot, String> {
    routing
        .lock()
        .map_err(|error| error.to_string())?
        .defer_parent(attachment);
    let snapshot = read()?;
    AttachmentRouting::switch_attachment_deferred(routing, sender, attachment, None);
    Ok(snapshot)
}

pub(crate) fn project_returned_main(
    thread: &RuntimeThreadHandle,
    snapshot: &SurfaceSnapshot,
    attachment: SessionAttachmentId,
    sender: &mpsc::Sender<TuiEvent>,
    control: &TuiSurfaceTaskControl,
    routing: &Arc<Mutex<AttachmentRouting>>,
) -> Result<(), String> {
    project_returned_main_with_label(thread, snapshot, attachment, sender, control, routing, None)
}

pub(crate) fn project_returned_main_with_label(
    thread: &RuntimeThreadHandle,
    snapshot: &SurfaceSnapshot,
    attachment: SessionAttachmentId,
    sender: &mpsc::Sender<TuiEvent>,
    control: &TuiSurfaceTaskControl,
    routing: &Arc<Mutex<AttachmentRouting>>,
    label: Option<&str>,
) -> Result<(), String> {
    let (projection, conversation) =
        hosted_projection_batch_from_snapshot(thread, snapshot, HistoryTarget::Conversation);
    let owner = snapshot
        .foreground_operation
        .as_ref()
        .filter(|owner| owner.terminal.is_none());
    let recovery = owner.and_then(|owner| {
        control
            .follow_recovery(&owner.operation_id)
            .map(|message| (&owner.operation_id, message))
    });
    let requests = register_requested_interactions(snapshot, control);
    let reader_live = owner
        .and_then(|owner| control.main_reader(&owner.operation_id))
        .is_some_and(|reader| reader.seed(&snapshot.cursor));
    let seed = routing
        .lock()
        .map_err(|error| error.to_string())?
        .snapshot_projected(
            attachment,
            snapshot,
            &requests,
            recovery.map(|(owner, _)| owner.clone()),
            reader_live,
        );
    send_attached_event(
        sender,
        attachment,
        TuiEvent::ReturnedMainProjection(Box::new(projection), seed),
    )
    .map_err(|error| error.to_string())?;
    send_attached_event(sender, attachment, conversation.into_event(label))
        .map_err(|error| error.to_string())?;
    send_attached_event(
        sender,
        attachment,
        TuiEvent::BackgroundReplySnapshot(snapshot.cursor.clone()),
    )
    .map_err(|error| error.to_string())?;
    if let Some(generation) = snapshot
        .foreground_operation
        .as_ref()
        .or_else(|| snapshot.operation_history.last())
        .and_then(|operation| operation.generations.last())
    {
        send_attached_event(
            sender,
            attachment,
            TuiEvent::RuntimeTurnRestored(generation.logical_turn_id.clone()),
        )
        .map_err(|error| error.to_string())?;
    }
    let mut streams =
        TuiSurfaceProjection::for_conversation(snapshot, main_started_at_ms(thread, snapshot));
    for event in streams.hydrate_conversation() {
        send_attached_event(sender, attachment, event).map_err(|error| error.to_string())?;
    }
    send_attached_event(
        sender,
        attachment,
        TuiEvent::MentionRuntimeReady(thread.typed_surface()),
    )
    .map_err(|error| error.to_string())?;
    if let Ok(queue) = thread.prompt_queue(orca_runtime::prompt_queue::PromptQueueAction::List) {
        send_attached_event(sender, attachment, TuiEvent::PromptQueueUpdated(queue))
            .map_err(|error| error.to_string())?;
    }
    send_attached_event(
        sender,
        attachment,
        TuiEvent::AlarmsUpdated(thread.alarms().map(|store| store.view())),
    )
    .map_err(|error| error.to_string())?;
    send_attached_event(
        sender,
        attachment,
        TuiEvent::SchedulesUpdated(thread.schedules().map(|store| store.view())),
    )
    .map_err(|error| error.to_string())?;
    if let Some((owner, message)) = recovery {
        send_attached_event(
            sender,
            attachment,
            TuiEvent::TerminalRecoveryNeeded(message.into()).at_operation_cursor(
                true,
                &snapshot.cursor,
                owner,
            ),
        )
        .map_err(|error| error.to_string())?;
    }
    for event in requests {
        send_attached_event(sender, attachment, event).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn main_started_at_ms(thread: &RuntimeThreadHandle, snapshot: &SurfaceSnapshot) -> Option<u64> {
    let operation = snapshot
        .foreground_operation
        .as_ref()
        .filter(|op| op.terminal.is_none())?;
    let generation_start = |generation: &orca_runtime::surface::GenerationRecord| {
        let task_id = operation
            .agent_loop_turns
            .iter()
            .filter(|turn| turn.fence == generation.fence)
            .find_map(|turn| turn.admitted_main_task_id.as_ref())?;
        let start = snapshot
            .tasks
            .iter()
            .find(|row| {
                &row.task_id == task_id
                    && row.task_type == orca_runtime::surface::SurfaceTaskType::MainSession
            })
            .and_then(|row| row.started_at)
            .map(|time| time.get())
            .or_else(|| {
                // Remove the cache fallback once admission publishes the main task's start on the surface.
                thread
                    .task_registry()
                    .get_cached(task_id.as_str())
                    .filter(|row| row.task_type == orca_core::task_types::TaskType::MainSession)
                    .and_then(|row| row.started_at_ms)
            })?;
        u64::try_from(start).ok()
    };
    let (first, later) = operation.generations.split_first()?;
    generation_start(first).or_else(|| later.iter().rev().find_map(generation_start))
}

fn read_parent_snapshot(thread: &RuntimeThreadHandle) -> Result<SurfaceSnapshot, String> {
    crate::surface_actions::TuiSurfaceActions::new(thread.typed_surface())
        .read_snapshot()
        .map_err(|error| error.to_string())
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ChildBinding {
    child_thread_id: String,
}

#[derive(Debug, Eq, PartialEq)]
enum ChildOpen {
    Finished { revision: u64 },
    Interactive,
}

fn resolve_child_open(
    snapshot: &SurfaceSnapshot,
    task_id: &str,
    expected_revision: u64,
) -> Result<(ChildBinding, ChildOpen), String> {
    let binding = child_binding(snapshot, task_id, expected_revision)
        .map_err(|error| format!("child focus became stale: {error}"))?;
    if let Some(revision) = finished_revision(snapshot, task_id) {
        return Ok((binding, ChildOpen::Finished { revision }));
    }
    let bound_id = snapshot
        .tasks
        .iter()
        .find(|task| task.task_id.as_str() == task_id)
        .and_then(|task| task.subagent_id.as_ref());
    if snapshot.subagents.iter().any(|agent| {
        agent.task_id.as_str() == task_id
            && Some(&agent.subagent_id) == bound_id
            && agent.status == SurfaceSubagentStatus::Running
    }) {
        Ok((binding, ChildOpen::Interactive))
    } else {
        Err("the selected child is no longer running".to_owned())
    }
}

pub(crate) fn scheduled_run(
    thread: &RuntimeThreadHandle,
    task_id: &str,
) -> Option<orca_runtime::schedules::LiveRun> {
    thread
        .schedules()?
        .view()
        .live
        .into_iter()
        .find(|run| run.agent_task_id == task_id)
}

fn scheduled_child_binding(
    parent: &RuntimeThreadHandle,
    task_id: &str,
) -> Result<(orca_runtime::schedules::LiveRun, ChildBinding), String> {
    let run = scheduled_run(parent, task_id)
        .ok_or_else(|| "the selected child is no longer running".to_owned())?;
    let child_thread_id = run
        .thread_id
        .clone()
        .ok_or_else(|| "the selected child has no live conversation".to_owned())?;
    Ok((run, ChildBinding { child_thread_id }))
}

pub(crate) fn validate_message_binding(
    parent: &RuntimeThreadHandle,
    task_id: &str,
    bound_thread: &str,
) -> Result<String, String> {
    let stale = || "the conversation is unavailable".to_owned();
    if orca_runtime::tasks::TaskRecord::is_scheduled_run_id(task_id) {
        let run = scheduled_run(parent, task_id)
            .ok_or_else(|| crate::hosted_view::FINISHED_AGENT.to_owned())?;
        if run.thread_id.as_deref() != Some(bound_thread) {
            return Err(stale());
        }
        return Ok(crate::surface_projection::scheduled_run_label(&run));
    }
    let snapshot = read_parent_snapshot(parent).map_err(|_| stale())?;
    let binding = child_binding(&snapshot, task_id, 0).map_err(|_| stale())?;
    if binding.child_thread_id != bound_thread {
        return Err(stale());
    }
    match resolve_child_open(&snapshot, task_id, 0) {
        Ok((_, ChildOpen::Interactive)) => {
            let task = snapshot
                .tasks
                .iter()
                .find(|task| task.task_id.as_str() == task_id)
                .ok_or_else(stale)?;
            Ok(crate::surface_projection::task_name(&snapshot, task)
                .unwrap_or(task.description.as_str())
                .to_owned())
        }
        Ok((_, ChildOpen::Finished { .. })) => Err(crate::hosted_view::FINISHED_AGENT.to_owned()),
        Err(_) => Err(stale()),
    }
}

fn child_binding(
    snapshot: &SurfaceSnapshot,
    task_id: &str,
    expected_revision: u64,
) -> Result<ChildBinding, String> {
    let task_id = SurfaceTaskId::try_new(task_id.to_string())
        .map_err(|_| "invalid child task identity".to_string())?;
    let task = snapshot
        .tasks
        .iter()
        .find(|task| task.task_id == task_id)
        .ok_or_else(|| "the selected child task is no longer present".to_string())?;
    // A child that is writing moves its task's revision several times a
    // second, so the revision seen at the click is behind by the time this
    // runs. The task is the same task: its identity and the thread it is
    // bound to are what must hold, and `focus_child` reads the binding twice
    // to see that the thread did not change. Only a snapshot from before the
    // click is stale.
    if task.revision.get() < expected_revision {
        return Err(format!(
            "the selected child task is stale (expected revision {expected_revision})"
        ));
    }
    let subagent_id = task
        .subagent_id
        .as_ref()
        .ok_or_else(|| "the selected task is not a delegated child".to_string())?;
    let subagent = snapshot
        .subagents
        .iter()
        .find(|subagent| &subagent.subagent_id == subagent_id && subagent.task_id == task_id)
        .ok_or_else(|| "the selected child has no surface binding".to_string())?;
    let child_thread_id = subagent
        .child_thread_id
        .as_ref()
        .ok_or_else(|| "the selected child has no live conversation".to_string())?;
    Ok(ChildBinding {
        child_thread_id: uuid::Uuid::from_bytes(*child_thread_id.as_bytes()).to_string(),
    })
}

/// The focused child is runtime-owned; the controller only has a borrowed
/// handle. Shutdown still settles the active child before the parent when the
/// TUI itself exits, matching the side-conversation lifecycle contract.
pub(crate) fn shutdown_attached_child_on_controller_exit(focus: HostedChildFocus) {
    if let Some((child, _)) = focus.interactive {
        let _ = child.shutdown_with_timeout(Duration::from_secs(5));
    }
    let _ = focus
        .parent_thread
        .shutdown_with_timeout(Duration::from_secs(5));
}

/// A view with a live child on screen, for tests of what a message does
/// there. The child is a thread of a runtime host, as the bridge reads
/// nothing but a thread's surface.
#[cfg(test)]
#[path = "hosted_child_live_test_support.rs"]
pub(crate) mod live_child_for_test;

#[cfg(test)]
#[path = "hosted_child_tests.rs"]
pub(crate) mod tests;
