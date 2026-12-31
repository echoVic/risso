use std::collections::HashSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, AtomicI32, Ordering},
    mpsc,
};
use std::time::Duration;

use orca_core::brand::launched_command_name;
use orca_core::cancel::CancelToken;
use orca_core::config::{HistoryMode, OutputFormat, RunConfig};
use orca_core::conversation::{Message, UserOrigin};
use orca_core::cost_types::UsageTotals;
use orca_core::event_schema::{EventFactory, RunStatus};
use orca_core::event_sink::{EventObserver, EventSink};
use orca_core::subagent_types::SubagentType;
use orca_core::thread_identity::TurnId;
#[cfg(test)]
use orca_core::tool_types;
use orca_mcp::McpElicitationHandler;
#[cfg(test)]
use orca_mcp::McpRegistry;
#[cfg(test)]
use orca_tools;

use crate::agent_common;
use crate::agent_loop::run_agent_loop;
use crate::background_turn::RuntimeTurnContinuation;
#[cfg(test)]
use crate::cost::CostTracker;
use crate::extension::ExtensionData;
#[cfg(test)]
use crate::hooks::HookRunner;
#[cfg(test)]
use crate::instructions::ProjectInstructions;
#[cfg(test)]
use crate::lifecycle::RuntimeTaskKind;
use crate::lifecycle::{
    AgentLoopContext, AgentLoopOutcome, RuntimeApprovalHandler, RuntimePermissionRequestHandler,
    RuntimeSessionLifecycle, RuntimeUserInputHandler, ThreadSteerHandle,
};
use crate::provider_stream::{RuntimeProviderSuspension, RuntimeProviderSuspensionControl};
use crate::runtime_conversation_bootstrap::AgentConversationContext;
use crate::runtime_execution_policy::RuntimeExecutionPolicyHandle;
use crate::runtime_host::{
    HeadlessInteractionCheckpoint, HeadlessOperationHandle, HeadlessSurfaceSession,
    HostedOperationWriter, RuntimeHost, RuntimeHostError, RuntimeThreadHandle,
    RuntimeThreadMutation, RuntimeThreadStartRequest,
};
use crate::runtime_surface::{
    FailureClass as SurfaceFailureClass, OperationTerminal as SurfaceOperationTerminal,
    SurfaceAllowDeny, SurfaceClientInteractionAnswer, SurfaceInteractionRequest,
    SurfaceMcpElicitationDecision, SurfacePermissionClientDecision, SurfaceUserInputDecision,
};
use crate::runtime_surface::{RuntimeProviderResponseIngress, RuntimeWorkflowLifecycleIngress};
use crate::session::{InteractiveSession, InteractiveSessionRuntimeParts};
use crate::tasks::{MainSessionTerminalUpdate, TaskRegistry};
use crate::terminal_service::TerminalService;
use crate::termination_signals::{
    TerminationSignal, TerminationSignalGuard, handle_termination_signals,
};
#[cfg(test)]
use crate::thread::RuntimeThread;
use crate::tool_invocation::AgentToolPolicyContext;
use crate::workflow_execution::{BackgroundWorkflowRun, observe_background_workflows};

const HOSTED_EVENT_RELAY_CAPACITY: usize = 1;
const HOSTED_EVENT_RELAY_POLL: Duration = Duration::from_millis(10);
const DEFAULT_HEADLESS_INTERACTION_TIMEOUT: Duration = Duration::from_secs(30);

pub trait HeadlessInteractionHandler: Send + Sync + 'static {
    fn handle(
        &self,
        checkpoint: &HeadlessInteractionCheckpoint,
    ) -> io::Result<SurfaceClientInteractionAnswer>;
}

impl<F> HeadlessInteractionHandler for F
where
    F: Fn(&HeadlessInteractionCheckpoint) -> io::Result<SurfaceClientInteractionAnswer>
        + Send
        + Sync
        + 'static,
{
    fn handle(
        &self,
        checkpoint: &HeadlessInteractionCheckpoint,
    ) -> io::Result<SurfaceClientInteractionAnswer> {
        self(checkpoint)
    }
}

#[derive(Clone)]
pub struct HeadlessInteractionTransport {
    handler: Arc<dyn HeadlessInteractionHandler>,
    timeout: Duration,
    callback_in_flight: Arc<AtomicBool>,
    callback_unavailable: Arc<AtomicBool>,
}

impl HeadlessInteractionTransport {
    /// Register the typed Headless callback. The runtime passes the complete
    /// request plus exact private selector and accepts only a typed answer.
    pub fn new(handler: impl HeadlessInteractionHandler) -> Self {
        Self {
            handler: Arc::new(handler),
            timeout: DEFAULT_HEADLESS_INTERACTION_TIMEOUT,
            callback_in_flight: Arc::new(AtomicBool::new(false)),
            callback_unavailable: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

struct HostedEventRelayWriter {
    tx: mpsc::SyncSender<HostedEventChunk>,
    buffer: Vec<u8>,
    coalesce_jsonl_deltas: bool,
}

struct HostedEventChunk {
    bytes: Vec<u8>,
    ack: mpsc::SyncSender<Result<(), HostedEventRelayError>>,
}

struct PendingHeadlessInteraction {
    checkpoint: HeadlessInteractionCheckpoint,
    answer_rx: mpsc::Receiver<io::Result<SurfaceClientInteractionAnswer>>,
    deadline: std::time::Instant,
}

#[derive(Clone, Debug)]
struct HostedEventRelayError {
    kind: io::ErrorKind,
    message: String,
}

impl HostedEventRelayError {
    fn from_io(error: &io::Error) -> Self {
        Self {
            kind: error.kind(),
            message: error.to_string(),
        }
    }

    fn into_io(self) -> io::Error {
        io::Error::new(self.kind, self.message)
    }
}

impl io::Write for HostedEventRelayWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        self.tx
            .send(HostedEventChunk {
                bytes: std::mem::take(&mut self.buffer),
                ack: ack_tx,
            })
            .map_err(|_| {
                io::Error::new(io::ErrorKind::BrokenPipe, "hosted event relay disconnected")
            })?;
        ack_rx
            .recv()
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "hosted event relay acknowledgement closed",
                )
            })?
            .map_err(HostedEventRelayError::into_io)
    }
}

impl HostedOperationWriter for HostedEventRelayWriter {
    fn coalesce_jsonl_deltas(&self) -> bool {
        self.coalesce_jsonl_deltas
    }

    fn finish_generation(&mut self, _commit_terminal: bool) -> io::Result<()> {
        self.flush()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ControllerRunOptions {
    pub wait_for_background_workflows: bool,
}

impl Default for ControllerRunOptions {
    fn default() -> Self {
        Self {
            wait_for_background_workflows: true,
        }
    }
}

impl ControllerRunOptions {
    fn for_run_config(config: &RunConfig) -> Self {
        Self {
            wait_for_background_workflows: config.output_format == OutputFormat::Jsonl
                || !config.budget.to_spec().is_unlimited(),
        }
    }
}

pub struct ThreadTurnExecutor<'a> {
    config: &'a RunConfig,
    session: &'a mut InteractiveSession,
    lifecycle: &'a mut RuntimeSessionLifecycle,
    thread_extensions: Option<Arc<ExtensionData>>,
    turn_extension_id: Option<String>,
}

pub struct ThreadTurnContext<'a> {
    cwd: PathBuf,
    prompt: String,
    memory_start: usize,
    file_write_baseline: std::collections::HashMap<String, u64>,
    workspace_baseline: crate::workspace_observation::Snapshot,
    parts: InteractiveSessionRuntimeParts<'a>,
}

pub struct ThreadTurnExecution<W: io::Write> {
    events: EventFactory,
    sink: EventSink<W>,
    cancel: CancelToken,
    background_workflows: Vec<BackgroundWorkflowRun>,
}

struct ThreadTurnMainSessionTask {
    registry: TaskRegistry,
    id: String,
    usage_before: UsageTotals,
    task_usage_before: UsageTotals,
}

struct PreparedThreadTurn<'a, 'session, W: io::Write> {
    config: &'a RunConfig,
    lifecycle: &'a mut RuntimeSessionLifecycle,
    request: &'a ThreadTurnRequest,
    context: ThreadTurnContext<'session>,
    cancel: &'a CancelToken,
    events: &'a mut EventFactory,
    sink: &'a mut EventSink<W>,
    background_workflows: &'a mut Vec<BackgroundWorkflowRun>,
    thread_extensions: Option<Arc<ExtensionData>>,
    turn_extension_id: Option<String>,
}

struct ThreadTurnCompletion {
    cwd: PathBuf,
    workspace_observation: serde_json::Value,
    memory_start: usize,
    status: RunStatus,
    end_reason: crate::lifecycle::TurnEndReason,
    error: Option<String>,
    usage: UsageTotals,
    main_session_task: Option<ThreadTurnMainSessionTask>,
    background_workflows: RuntimeBackgroundWorkflows,
    /// Typed operation terminal; the authoritative fact when present (budget
    /// stops carry `OperationTerminal::Stopped`).
    terminal: Option<orca_core::budget::OperationTerminal>,
    verification: Option<orca_core::verification::VerificationResult>,
    /// True when at least one successful file write (`edit`/`write_file`)
    /// was recorded during the turn.
    writes_applied: bool,
}

enum PreparedThreadTurnOutcome {
    Completed(ThreadTurnCompletion),
    ProviderSuspended {
        suspension: Box<RuntimeProviderSuspension>,
        background_workflows: RuntimeBackgroundWorkflows,
    },
}

pub enum ThreadTurnOutcome {
    Completed {
        status: RunStatus,
        end_reason: crate::lifecycle::TurnEndReason,
        background_workflows: RuntimeBackgroundWorkflows,
        /// Typed operation terminal; the authoritative fact when present.
        terminal: Option<orca_core::budget::OperationTerminal>,
        verification: Option<orca_core::verification::VerificationResult>,
        /// True when at least one successful file write was recorded.
        writes_applied: bool,
    },
    ProviderSuspended {
        suspension: Box<RuntimeProviderSuspension>,
        background_workflows: RuntimeBackgroundWorkflows,
    },
}

#[derive(Default)]
pub struct RuntimeBackgroundWorkflows(Vec<BackgroundWorkflowRun>);

impl RuntimeBackgroundWorkflows {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn from_vec(workflows: Vec<BackgroundWorkflowRun>) -> Self {
        Self(workflows)
    }

    pub(crate) fn into_inner(self) -> Vec<BackgroundWorkflowRun> {
        self.0
    }

    fn join_silently(self) {
        for workflow in self.0 {
            workflow.join_silently();
        }
    }
}

#[derive(Clone)]
pub struct ThreadTurnRequest {
    turn_id: TurnId,
    prompt: String,
    typed_parts: Option<orca_core::conversation::TypedParts>,
    images: Vec<orca_core::conversation::ImageInput>,
    prompt_placement: ThreadTurnPromptPlacement,
    tool_mode: ThreadTurnToolMode,
    goal_turn_origin: Option<orca_core::goal_runtime::GoalTurnOrigin>,
    main_session_task_id: Option<String>,
    root_task_id: Option<String>,
    options: ControllerRunOptions,
    emit_session_completed: bool,
    collect_completion_evidence: bool,
    steer_handle: Option<ThreadSteerHandle>,
    execution_policy: Option<RuntimeExecutionPolicyHandle>,
    approval_handler: Option<Arc<dyn RuntimeApprovalHandler + Send + Sync>>,
    permission_handler: Option<Arc<dyn RuntimePermissionRequestHandler + Send + Sync>>,
    user_input_handler: Option<Arc<dyn RuntimeUserInputHandler>>,
    mcp_elicitation_handler: Option<Arc<dyn McpElicitationHandler + Send + Sync>>,
    event_observer: Option<Arc<dyn EventObserver>>,
    continuation: Option<RuntimeTurnContinuation>,
    provider_suspension_control: Option<Arc<dyn RuntimeProviderSuspensionControl>>,
    provider_response_ingress: Option<Arc<dyn RuntimeProviderResponseIngress>>,
    workflow_lifecycle_ingress: Option<Arc<dyn RuntimeWorkflowLifecycleIngress>>,
    defer_cancel_terminal: bool,
    coalesce_jsonl_deltas: bool,
    started_by_person: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThreadTurnPromptPlacement {
    BacktrackableUser,
    PinnedUser,
    PinnedSystem,
    ExistingTurn,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThreadTurnToolMode {
    Standard,
    Headless,
    Goal,
}

impl<'a> ThreadTurnExecutor<'a> {
    pub fn new(
        config: &'a RunConfig,
        session: &'a mut InteractiveSession,
        lifecycle: &'a mut RuntimeSessionLifecycle,
    ) -> Self {
        let thread_extensions = session.runtime_extensions(lifecycle.run_id());
        Self {
            config,
            session,
            lifecycle,
            thread_extensions: Some(thread_extensions),
            turn_extension_id: None,
        }
    }

    pub(crate) fn new_with_thread_extensions(
        config: &'a RunConfig,
        session: &'a mut InteractiveSession,
        lifecycle: &'a mut RuntimeSessionLifecycle,
        thread_extensions: Arc<ExtensionData>,
        turn_extension_id: impl Into<String>,
    ) -> Self {
        Self {
            config,
            session,
            lifecycle,
            thread_extensions: Some(thread_extensions),
            turn_extension_id: Some(turn_extension_id.into()),
        }
    }

    pub fn run<W: io::Write>(&mut self, prompt: &str, writer: W) -> io::Result<RunStatus> {
        self.run_request(&ThreadTurnRequest::new(prompt), writer)
    }

    pub fn run_request<W: io::Write>(
        &mut self,
        request: &ThreadTurnRequest,
        writer: W,
    ) -> io::Result<RunStatus> {
        self.run_request_with_cancel(request, writer, CancelToken::new())
    }

    pub fn run_request_with_cancel<W: io::Write>(
        &mut self,
        request: &ThreadTurnRequest,
        writer: W,
        cancel: CancelToken,
    ) -> io::Result<RunStatus> {
        run_thread_turn_inner(
            self.config,
            self.session,
            self.lifecycle,
            request,
            writer,
            cancel,
            self.thread_extensions.clone(),
            self.turn_extension_id.clone(),
        )
    }

    pub fn run_request_with_event_factory<W: io::Write>(
        &mut self,
        request: &ThreadTurnRequest,
        writer: W,
        events: &mut EventFactory,
    ) -> io::Result<RunStatus> {
        self.run_request_with_event_factory_and_cancel(request, writer, events, CancelToken::new())
    }

    pub fn run_request_with_event_factory_and_cancel<W: io::Write>(
        &mut self,
        request: &ThreadTurnRequest,
        writer: W,
        events: &mut EventFactory,
        cancel: CancelToken,
    ) -> io::Result<RunStatus> {
        run_thread_turn_inner_with_events(
            self.config,
            self.session,
            self.lifecycle,
            request,
            writer,
            cancel,
            Some(events),
            self.thread_extensions.clone(),
            self.turn_extension_id.clone(),
        )
    }

    pub fn run_request_with_event_factory_and_cancel_outcome<W: io::Write>(
        &mut self,
        request: &ThreadTurnRequest,
        writer: W,
        events: &mut EventFactory,
        cancel: CancelToken,
    ) -> io::Result<ThreadTurnOutcome> {
        run_thread_turn_inner_with_events_outcome(
            self.config,
            self.session,
            self.lifecycle,
            request,
            writer,
            cancel,
            Some(events),
            self.thread_extensions.clone(),
            self.turn_extension_id.clone(),
        )
    }
}

impl<'a> ThreadTurnContext<'a> {
    pub fn prepare(
        config: &RunConfig,
        session: &'a mut InteractiveSession,
        request: &ThreadTurnRequest,
    ) -> io::Result<Self> {
        let cwd = config.cwd.clone().unwrap_or(std::env::current_dir()?);
        let prompt = request.prompt().to_string();
        let images = request.images().to_vec();
        if request.prompt_placement() != ThreadTurnPromptPlacement::ExistingTurn {
            session.wait_for_automatic_memory_snapshot();
        }
        let turn_start = session.begin_runtime_turn(
            request.turn_id().as_str(),
            request.prompt_placement() == ThreadTurnPromptPlacement::ExistingTurn,
            &cwd,
            request.collects_completion_evidence() && config.output_format == OutputFormat::Jsonl,
        )?;
        let mut parts = session.runtime_parts();
        if let Some(writer) = parts.writer.as_deref_mut() {
            writer.enter_turn(request.turn_id().clone());
        }
        parts
            .conversation
            .replace_mode_context(agent_common::mode_context(config.approval_mode));
        crate::memory::refresh_project_memory_context(
            parts.conversation,
            &cwd,
            &prompt,
            config.auto_memory && !matches!(config.history_mode, HistoryMode::Disabled),
            request.prompt_placement() == ThreadTurnPromptPlacement::ExistingTurn,
        );
        crate::skill_context::refresh_catalog(parts.conversation, &cwd);
        if request.prompt_placement() == ThreadTurnPromptPlacement::ExistingTurn {
            parts.conversation.continue_turn_external_reads();
        } else {
            parts.conversation.replace_skill_context(None);
            // A turn a person starts reads only the notices delivered since
            // the last one. A turn Risso starts (an alarm, a wake for finished
            // agents, a goal's next step, a finished workflow's result) keeps
            // what the last one read.
            let origin =
                if request.started_by_person() && !crate::runtime_host::written_by_risso(&prompt) {
                    parts.conversation.start_turn_external_reads();
                    UserOrigin::Prompt
                } else {
                    parts.conversation.continue_turn_external_reads();
                    UserOrigin::Risso
                };
            // An MCP resource a person mentioned is read by this turn.
            parts
                .conversation
                .note_external_reads(&crate::mentions::mentioned_resource_reads(&prompt));
            if let Some(note) =
                agent_common::plan_mode_switch_note(parts.conversation, config.approval_mode)
            {
                let note = Message::pinned_system(note);
                if let Some(writer) = parts.writer.as_deref_mut() {
                    writer.append_message(&note)?;
                }
                parts.conversation.messages.push(note);
            }
            // Saved with the prompt, so a reload can tell where a person
            // started a turn.
            let typed = request.typed_parts().cloned();
            let message = match request.prompt_placement() {
                ThreadTurnPromptPlacement::BacktrackableUser => {
                    Message::user_with_images(prompt.clone(), images)
                        .with_user_origin(origin)
                        .with_typed_parts(typed)
                }
                ThreadTurnPromptPlacement::PinnedUser => {
                    Message::pinned_user_with_images(prompt.clone(), images)
                        .with_user_origin(origin)
                        .with_typed_parts(typed)
                }
                ThreadTurnPromptPlacement::PinnedSystem => Message::pinned_system(prompt.clone()),
                ThreadTurnPromptPlacement::ExistingTurn => unreachable!(),
            };
            if let Some(writer) = parts.writer.as_deref_mut() {
                writer.append_message(&message)?;
            }
            parts.conversation.messages.push(message);
            crate::skill_context::append_mentions(
                parts.conversation,
                parts.writer.as_deref_mut(),
                &cwd,
                &prompt,
                request.typed_parts(),
            )?;
        }

        Ok(Self {
            cwd,
            prompt,
            memory_start: turn_start.message_index,
            file_write_baseline: turn_start.file_write_baseline,
            workspace_baseline: turn_start.workspace_baseline,
            parts,
        })
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }
}

impl<W: io::Write> ThreadTurnExecution<W> {
    pub fn new(
        lifecycle: &RuntimeSessionLifecycle,
        writer: W,
        output_format: OutputFormat,
    ) -> Self {
        Self::new_with_cancel(lifecycle, writer, output_format, CancelToken::new())
    }

    pub fn new_with_cancel(
        lifecycle: &RuntimeSessionLifecycle,
        writer: W,
        output_format: OutputFormat,
        cancel: CancelToken,
    ) -> Self {
        Self::new_with_cancel_and_observer(lifecycle, writer, output_format, cancel, None)
    }

    fn new_with_cancel_and_observer(
        lifecycle: &RuntimeSessionLifecycle,
        writer: W,
        output_format: OutputFormat,
        cancel: CancelToken,
        event_observer: Option<Arc<dyn EventObserver>>,
    ) -> Self {
        Self::new_with_events(
            EventFactory::new(lifecycle.run_id().to_string()),
            writer,
            output_format,
            cancel,
            event_observer,
        )
    }

    fn new_with_events(
        events: EventFactory,
        writer: W,
        output_format: OutputFormat,
        cancel: CancelToken,
        event_observer: Option<Arc<dyn EventObserver>>,
    ) -> Self {
        Self {
            events,
            sink: EventSink::new(writer, output_format).with_optional_observer(event_observer),
            cancel,
            background_workflows: Vec::new(),
        }
    }

    pub fn run_id(&self) -> &str {
        self.events.run_id()
    }

    pub fn background_workflow_count(&self) -> usize {
        self.background_workflows.len()
    }
}

impl ThreadTurnMainSessionTask {
    fn from_request(
        request: &ThreadTurnRequest,
        registry: &TaskRegistry,
        usage_before: UsageTotals,
    ) -> Option<Self> {
        request.main_session_task_id().map(|id| Self {
            registry: registry.clone(),
            id: id.to_string(),
            usage_before,
            task_usage_before: registry
                .get(id)
                .and_then(|task| task.usage)
                .unwrap_or_default(),
        })
    }

    fn emit_current<W: io::Write>(
        &self,
        events: &mut EventFactory,
        sink: &mut EventSink<W>,
    ) -> io::Result<()> {
        let task = self
            .registry
            .list()
            .into_iter()
            .find(|task| task.id == self.id)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("main-session task '{}' not found", self.id),
                )
            })?;
        sink.emit(events.task_status_updated(&task))
    }

    fn emit_all<W: io::Write>(
        &self,
        events: &mut EventFactory,
        sink: &mut EventSink<W>,
    ) -> io::Result<()> {
        sink.emit(events.workflow_tasks_updated(&self.registry.list()))
    }

    fn finish(&self, status: RunStatus, error: Option<&str>, usage: UsageTotals) -> io::Result<()> {
        let usage = add_task_usage(
            self.task_usage_before,
            task_usage_delta(self.usage_before, usage),
        );
        let result = match status {
            RunStatus::Success => self
                .registry
                .apply_main_session_terminal_update(
                    &self.id,
                    MainSessionTerminalUpdate::Completed {
                        result: status.as_str().to_string(),
                    },
                    Some(usage),
                )
                .map(|_| ()),
            RunStatus::Cancelled => {
                self.registry
                    .stop_with_usage(&self.id, status.as_str().to_string(), Some(usage))
            }
            RunStatus::Failed
            | RunStatus::ApprovalRequired
            | RunStatus::VerificationFailed
            | RunStatus::Blocked { .. } => self
                .registry
                .apply_main_session_terminal_update(
                    &self.id,
                    MainSessionTerminalUpdate::Failed {
                        error: error.unwrap_or(status.as_str()).to_string(),
                    },
                    Some(usage),
                )
                .map(|_| ()),
        };
        result.map_err(io::Error::other)
    }

    fn finish_and_emit<W: io::Write>(
        &self,
        status: RunStatus,
        error: Option<&str>,
        usage: UsageTotals,
        events: &mut EventFactory,
        sink: &mut EventSink<W>,
    ) -> io::Result<()> {
        self.finish(status, error, usage)?;
        self.emit_current(events, sink)
    }
}

fn task_usage_delta(before: UsageTotals, after: UsageTotals) -> UsageTotals {
    after.minus(before)
}

fn add_task_usage(base: UsageTotals, delta: UsageTotals) -> UsageTotals {
    base.plus(delta)
}

impl<'a, 'session, W: io::Write> PreparedThreadTurn<'a, 'session, W> {
    fn execute(self) -> io::Result<PreparedThreadTurnOutcome> {
        let Self {
            config,
            lifecycle,
            request,
            context,
            cancel,
            events,
            sink,
            background_workflows,
            thread_extensions,
            turn_extension_id,
        } = self;
        let ThreadTurnContext {
            cwd,
            prompt,
            memory_start,
            file_write_baseline,
            workspace_baseline,
            parts,
        } = context;
        let main_session_task = ThreadTurnMainSessionTask::from_request(
            request,
            parts.task_registry,
            parts.cost_tracker.totals(),
        );
        if let Some(task) = main_session_task.as_ref()
            && let Err(error) = task.emit_current(events, sink)
        {
            task.finish(
                RunStatus::Failed,
                Some(&error.to_string()),
                parts.cost_tracker.totals(),
            )?;
            return Err(error);
        }

        let agent_policy = thread_extensions
            .as_ref()
            .and_then(|extensions| extensions.get::<crate::agent_controller::AgentThreadPolicy>());
        let default_subagent_type = SubagentType::General;
        let subagent_type = agent_policy
            .as_ref()
            .map(|policy| &policy.subagent_type)
            .unwrap_or(&default_subagent_type);
        let subagent_depth = agent_policy.as_ref().map_or(0, |policy| policy.depth);
        let role_tools = agent_policy
            .as_ref()
            .map(|policy| crate::child_agent_entrypoints::role_tool_ceiling(&policy.subagent_type));
        let role_label = format!("role '{}' tool policy", subagent_type.identifier());
        let tool_policy = request
            .tool_mode()
            .policy()
            .replace_allowed_tools(role_tools.as_deref(), &role_label)
            .with_delegation(
                config
                    .subagents
                    .delegation
                    .for_child(subagent_depth, config.subagents.max_depth),
            );
        let agent_usage_before = parts.cost_tracker.totals();
        let mut agent_admission = agent_policy
            .as_ref()
            .map(|policy| {
                crate::agent_controller::AgentTurnAdmission::acquire(
                    policy,
                    parts.task_registry,
                    config.subagents.limits,
                    &prompt,
                    request.root_task_id(),
                    cancel,
                )
            })
            .transpose()?;
        let loop_context =
            AgentLoopContext::new(&cwd, &prompt, subagent_depth, true, subagent_type)
                .with_turn_id(request.turn_id().clone())
                .with_task_id(
                    agent_admission
                        .as_ref()
                        .map(|admission| admission.task_id.as_str()),
                )
                .with_deferred_cancel_terminal(request.defer_cancel_terminal())
                .with_root_task_id(request.root_task_id())
                .with_services(
                    parts.instructions,
                    parts.memory,
                    parts.mcp_registry,
                    parts.hooks,
                );
        let loop_context = if let (Some(thread_extensions), Some(turn_extension_id)) =
            (thread_extensions, turn_extension_id)
        {
            loop_context.with_runtime_thread_extensions(
                parts.cost_tracker,
                cancel,
                parts.task_registry,
                thread_extensions,
                turn_extension_id,
            )
        } else {
            loop_context.with_runtime(parts.cost_tracker, cancel, parts.task_registry)
        };
        let loop_context = if let Some(continuation) = request.continuation().cloned() {
            loop_context.with_turn_continuation(continuation)
        } else {
            loop_context
        }
        .with_owned_permission_handler(request.permission_handler_arc())
        .with_execution_policy(request.execution_policy())
        .with_provider_suspension_control(request.provider_suspension_control())
        .with_provider_response_ingress(request.provider_response_ingress())
        .with_workflow_lifecycle_ingress(request.workflow_lifecycle_ingress())
        .with_wait_for_background_workflows(request.options().wait_for_background_workflows);
        let turn_result = (|| -> io::Result<AgentLoopOutcome> {
            run_agent_loop(
                config,
                loop_context
                    .with_execution(background_workflows, None, Some(lifecycle))
                    .with_steer_handle(request.steer_handle())
                    .with_approval_handler(request.approval_handler())
                    .with_permission_handler(request.permission_handler())
                    .with_user_input_handler(request.user_input_handler())
                    .with_mcp_elicitation_handler(request.mcp_elicitation_handler()),
                events,
                sink,
                AgentConversationContext::borrowed(
                    parts.conversation,
                    parts.writer,
                    parts.recorded,
                ),
                tool_policy,
            )
        })();
        let usage = parts.cost_tracker.totals();
        let result = match turn_result {
            Ok(AgentLoopOutcome::ProviderSuspended(suspension)) => {
                if let Some(admission) = agent_admission.as_mut() {
                    admission.suspend();
                }
                return Ok(PreparedThreadTurnOutcome::ProviderSuspended {
                    suspension: Box::new(suspension),
                    background_workflows: RuntimeBackgroundWorkflows::from_vec(std::mem::take(
                        background_workflows,
                    )),
                });
            }
            Ok(AgentLoopOutcome::Completed(result)) => result,
            Err(error) => {
                if let Some(task) = main_session_task.as_ref() {
                    task.finish_and_emit(
                        RunStatus::Failed,
                        Some(&error.to_string()),
                        usage,
                        events,
                        sink,
                    )?;
                }
                return Err(error);
            }
        };
        if let Some(admission) = agent_admission.as_mut() {
            admission.finish(&result, task_usage_delta(agent_usage_before, usage))?;
        }
        let completion =
            (|| -> io::Result<(
                RunStatus,
                crate::lifecycle::TurnEndReason,
                Option<String>,
                Option<orca_core::verification::VerificationResult>,
            )> {
                let status = result.status.clone();
                let mut end_reason = result.reason;
                lifecycle.finish_task(status.clone());
                if request.options().wait_for_background_workflows {
                    observe_background_workflows(
                        true,
                        events,
                        sink,
                        background_workflows,
                        parts.task_registry,
                        cancel,
                        request.workflow_lifecycle_ingress(),
                    )?;
                }
                let (status, verification) = run_verifier_if_needed(
                    status,
                    config.verifier.as_deref(),
                    &cwd,
                    events,
                    sink,
                )?;
                if status != result.status {
                    // Verifier (or another post-loop step) changed the terminal
                    // status; the original end reason no longer describes it.
                    end_reason = crate::lifecycle::TurnEndReason::Unclassified;
                }
                Ok((status, end_reason, result.error, verification))
            })();
        let (status, end_reason, error, verification) = match completion {
            Ok(completion) => completion,
            Err(error) => {
                if let Some(task) = main_session_task.as_ref() {
                    task.finish_and_emit(
                        RunStatus::Failed,
                        Some(&error.to_string()),
                        usage,
                        events,
                        sink,
                    )?;
                }
                return Err(error);
            }
        };

        let background_workflows =
            RuntimeBackgroundWorkflows::from_vec(std::mem::take(background_workflows));
        Ok(PreparedThreadTurnOutcome::Completed(ThreadTurnCompletion {
            workspace_observation: workspace_baseline.compare(&if request
                .collects_completion_evidence()
                && config.output_format == OutputFormat::Jsonl
            {
                crate::workspace_observation::Snapshot::capture(&cwd)
            } else {
                Default::default()
            }),
            cwd,
            memory_start,
            status,
            end_reason,
            error,
            usage,
            main_session_task,
            background_workflows,
            terminal: Some(result.terminal),
            verification,
            writes_applied: request
                .root_task_id()
                .map(|root| {
                    parts
                        .task_registry
                        .task_tree_writes_applied(root, &file_write_baseline)
                })
                .transpose()
                .map_err(io::Error::other)?
                .unwrap_or(false)
                || turn_writes_applied(
                    parts
                        .conversation
                        .messages
                        .get(memory_start..)
                        .unwrap_or_default(),
                ),
        }))
    }
}

/// A successful file-writing tool result is the transcript's durable signal
/// that a write landed. The live task receipt also covers partial patches.
fn turn_writes_applied(messages: &[Message]) -> bool {
    let write_tool_call_ids = messages
        .iter()
        .filter_map(|message| match message {
            Message::Assistant { tool_calls, .. } => Some(tool_calls),
            _ => None,
        })
        .flatten()
        .filter(|call| {
            matches!(
                orca_core::tool_types::ToolName::from_str(call.function_name.as_str()),
                Some(
                    orca_core::tool_types::ToolName::Edit
                        | orca_core::tool_types::ToolName::WriteFile
                        | orca_core::tool_types::ToolName::ApplyPatch
                )
            )
        })
        .map(|call| call.id.as_str())
        .collect::<HashSet<_>>();
    !write_tool_call_ids.is_empty()
        && messages.iter().any(|message| {
            matches!(
                message,
                Message::Tool {
                    tool_call_id,
                    terminal: Some(terminal),
                    ..
                } if terminal.kind == orca_core::tool_types::ToolResultKind::Success
                    && write_tool_call_ids.contains(tool_call_id.as_str())
            )
        })
}

fn exec_resume_command() -> String {
    format!("{} exec resume", launched_command_name())
}

impl ThreadTurnCompletion {
    fn add_completion_context(
        &self,
        draft: &mut orca_core::event_schema::EventDraft,
        session: &InteractiveSession,
        request: &ThreadTurnRequest,
        transcript_committed: bool,
    ) -> io::Result<()> {
        let resumable = transcript_committed && session.session_id().is_some();
        draft.payload["resumable"] = serde_json::json!(resumable);
        if resumable {
            draft
                .payload
                .as_object_mut()
                .unwrap()
                .remove("resume_unavailable_reason");
            draft.payload["resume"] = serde_json::json!({
                "session_id": session.session_id(), "command": exec_resume_command(),
            });
        } else {
            draft.payload["resume_unavailable_reason"] =
                serde_json::json!(if session.history_requested() {
                    "history_write_failed"
                } else {
                    "history_disabled"
                });
        }
        draft.payload["workspace_observation"] = self.workspace_observation.clone();
        let blockers = request
            .root_task_id()
            .or_else(|| self.main_session_task.as_ref().map(|task| task.id.as_str()))
            .map(|root| session.task_registry().task_tree_blockers(root))
            .transpose()
            .map_err(io::Error::other)?
            .unwrap_or_default();
        let mut blockers = blockers;
        if let Some(orca_core::budget::OperationTerminal::Blocked { blocker, .. }) =
            self.terminal.as_ref()
        {
            if let Some(root) = request
                .root_task_id()
                .or_else(|| self.main_session_task.as_ref().map(|t| t.id.as_str()))
            {
                blockers.retain(|b| b["task_id"].as_str() != Some(root));
                let mut value = serde_json::to_value(blocker).map_err(io::Error::other)?;
                value["task_id"] = serde_json::json!(root);
                value["parent_task_id"] = serde_json::Value::Null;
                value["resolution"] = serde_json::json!("unresolved");
                blockers.push(value);
            }
        }
        draft.payload["blockers"] = serde_json::json!(blockers);
        Ok(())
    }

    fn commit<W: io::Write>(
        self,
        config: &RunConfig,
        session: &mut InteractiveSession,
        request: &ThreadTurnRequest,
        cancel: &CancelToken,
        events: &mut EventFactory,
        sink: &mut EventSink<W>,
    ) -> io::Result<RunStatus> {
        // Legacy statuses that predate typed terminals keep their transcript
        // status: ApprovalRequired and VerificationFailed are distinct
        // outcomes with their own exit codes, not generic runtime failures.
        // Budget stops (and every other terminal) use the typed terminal.
        if let Some(terminal) = self.terminal.as_ref()
            && matches!(
                self.status,
                RunStatus::ApprovalRequired | RunStatus::VerificationFailed
            )
            && !matches!(
                terminal,
                orca_core::budget::OperationTerminal::Stopped { .. }
            )
        {
            let transcript_committed =
                session.complete_with_error_durable(self.status.as_str(), self.error.as_deref());
            if let Some(task) = self.main_session_task.as_ref() {
                task.finish_and_emit(
                    self.status.clone(),
                    self.error.as_deref(),
                    self.usage,
                    events,
                    sink,
                )?;
                task.emit_all(events, sink)?;
            }
            let mut draft = events.session_completed_with_verification(
                self.status.clone(),
                session.session_id(),
                self.verification.as_ref(),
                self.writes_applied,
            );
            self.add_completion_context(&mut draft, session, request, transcript_committed)?;
            session.record_completion_context(&draft.payload);
            if request.emit_session_completed() {
                sink.emit(draft)?;
            }
            return Ok(self.status);
        }
        let transcript_committed = if let Some(terminal) = self.terminal.as_ref() {
            session.complete_with_terminal_durable(terminal)
        } else {
            session.complete_with_error_durable(self.status.as_str(), self.error.as_deref())
        };
        if let Some(task) = self.main_session_task.as_ref() {
            task.finish_and_emit(
                self.status.clone(),
                self.error.as_deref(),
                self.usage,
                events,
                sink,
            )?;
            task.emit_all(events, sink)?;
        }
        let mut draft = if let Some(terminal) = self.terminal.as_ref() {
            events.session_completed_terminal_with_verification(
                terminal,
                session.session_id(),
                self.verification.as_ref(),
                self.writes_applied,
            )
        } else {
            events.session_completed(
                self.status.clone(),
                session.session_id(),
                self.writes_applied,
            )
        };
        self.add_completion_context(&mut draft, session, request, transcript_committed)?;
        session.record_completion_context(&draft.payload);
        if request.emit_session_completed() {
            sink.emit(draft)?;
        }
        if crate::memory::automatic_memory_capture_is_eligible(
            config,
            self.status.clone(),
            transcript_committed,
            request.emit_session_completed(),
            !session.conversation().external_reads().is_empty(),
        ) {
            if let Err(error) = session.enqueue_automatic_memory_turn(
                config,
                &self.cwd,
                self.memory_start,
                request.turn_id().as_str(),
                cancel,
            ) {
                eprintln!("risso: warning: automatic memory extraction failed: {error}");
            }
        }
        Ok(self.status)
    }
}

impl PreparedThreadTurnOutcome {
    fn commit<W: io::Write>(
        self,
        config: &RunConfig,
        session: &mut InteractiveSession,
        request: &ThreadTurnRequest,
        cancel: &CancelToken,
        events: &mut EventFactory,
        sink: &mut EventSink<W>,
    ) -> io::Result<ThreadTurnOutcome> {
        match self {
            Self::Completed(mut completion) => {
                let background_workflows = std::mem::take(&mut completion.background_workflows);
                let end_reason = completion.end_reason;
                let terminal = completion.terminal.clone();
                let verification = completion.verification.clone();
                let writes_applied = completion.writes_applied;
                completion
                    .commit(config, session, request, cancel, events, sink)
                    .map(|status| ThreadTurnOutcome::Completed {
                        status,
                        end_reason,
                        background_workflows,
                        terminal,
                        verification,
                        writes_applied,
                    })
            }
            Self::ProviderSuspended {
                suspension,
                background_workflows,
            } => Ok(ThreadTurnOutcome::ProviderSuspended {
                suspension,
                background_workflows,
            }),
        }
    }
}

impl ThreadTurnOutcome {
    fn into_completed(self) -> io::Result<RunStatus> {
        match self {
            Self::Completed {
                status,
                end_reason: _,
                background_workflows,
                terminal,
                ..
            } => {
                background_workflows.join_silently();
                // The typed terminal's exit code is authoritative for budget
                // stops (4); plain statuses keep the legacy mapping.
                Ok(terminal
                    .map(|terminal| terminal.exit_code())
                    .map_or(status.clone(), |_| status))
            }
            Self::ProviderSuspended {
                suspension,
                background_workflows,
            } => {
                background_workflows.join_silently();
                drop(suspension);
                Err(io::Error::other(
                    "provider turn suspended without a suspension-aware caller",
                ))
            }
        }
    }
}

impl ThreadTurnRequest {
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            turn_id: TurnId::new(),
            prompt: prompt.into(),
            typed_parts: None,
            images: Vec::new(),
            prompt_placement: ThreadTurnPromptPlacement::BacktrackableUser,
            tool_mode: ThreadTurnToolMode::Standard,
            goal_turn_origin: None,
            main_session_task_id: None,
            root_task_id: None,
            options: ControllerRunOptions::default(),
            emit_session_completed: true,
            collect_completion_evidence: false,
            steer_handle: None,
            execution_policy: None,
            approval_handler: None,
            permission_handler: None,
            user_input_handler: None,
            mcp_elicitation_handler: None,
            event_observer: None,
            continuation: None,
            provider_suspension_control: None,
            provider_response_ingress: None,
            workflow_lifecycle_ingress: None,
            defer_cancel_terminal: false,
            coalesce_jsonl_deltas: false,
            started_by_person: true,
        }
    }

    /// Whether a person started the turn, rather than Risso (an alarm, a
    /// wake for finished agents, a goal's next step).
    pub fn with_started_by_person(mut self, started: bool) -> Self {
        self.started_by_person = started;
        self
    }

    pub fn started_by_person(&self) -> bool {
        use orca_core::goal_runtime::GoalTurnOrigin;
        self.started_by_person
            && !matches!(
                self.goal_turn_origin,
                Some(GoalTurnOrigin::Continuation | GoalTurnOrigin::WorkflowNotification)
            )
    }

    pub(crate) fn with_jsonl_delta_coalescing(mut self, enabled: bool) -> Self {
        self.coalesce_jsonl_deltas = enabled;
        self
    }

    fn event_sink<W: io::Write>(&self, writer: W, format: OutputFormat) -> EventSink<W> {
        let sink =
            EventSink::new(writer, format).with_optional_observer(self.event_observer().cloned());
        if self.coalesce_jsonl_deltas {
            sink.with_jsonl_delta_coalescing()
        } else {
            sink
        }
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    /// What of the prompt a person typed, when not all of it. It is saved
    /// with the prompt, and only it may invoke a skill.
    pub fn with_typed_parts(mut self, typed: Option<orca_core::conversation::TypedParts>) -> Self {
        self.typed_parts = typed;
        self
    }

    pub fn typed_parts(&self) -> Option<&orca_core::conversation::TypedParts> {
        self.typed_parts.as_ref()
    }

    pub fn with_images(mut self, images: Vec<orca_core::conversation::ImageInput>) -> Self {
        self.images = images;
        self
    }

    pub fn images(&self) -> &[orca_core::conversation::ImageInput] {
        &self.images
    }

    pub fn turn_id(&self) -> &TurnId {
        &self.turn_id
    }

    pub fn with_turn_id(mut self, turn_id: TurnId) -> Self {
        self.turn_id = turn_id;
        self
    }

    pub fn options(&self) -> ControllerRunOptions {
        self.options
    }

    pub fn with_options(mut self, options: ControllerRunOptions) -> Self {
        self.options = options;
        self
    }

    pub fn with_prompt_placement(mut self, placement: ThreadTurnPromptPlacement) -> Self {
        self.prompt_placement = placement;
        self
    }

    pub fn prompt_placement(&self) -> ThreadTurnPromptPlacement {
        self.prompt_placement
    }

    pub fn with_tool_mode(mut self, tool_mode: ThreadTurnToolMode) -> Self {
        self.tool_mode = tool_mode;
        self
    }

    pub fn tool_mode(&self) -> ThreadTurnToolMode {
        self.tool_mode
    }

    pub fn with_goal_turn_origin(
        mut self,
        origin: orca_core::goal_runtime::GoalTurnOrigin,
    ) -> Self {
        self.goal_turn_origin = Some(origin);
        self
    }

    pub fn goal_turn_origin(&self) -> Option<orca_core::goal_runtime::GoalTurnOrigin> {
        self.goal_turn_origin
    }

    pub fn with_main_session_task_id(mut self, task_id: impl Into<String>) -> Self {
        self.main_session_task_id = Some(task_id.into());
        self
    }

    pub fn main_session_task_id(&self) -> Option<&str> {
        self.main_session_task_id.as_deref()
    }

    pub(crate) fn with_root_task_id(mut self, root_task_id: impl Into<String>) -> Self {
        self.root_task_id = Some(root_task_id.into());
        self
    }

    pub(crate) fn root_task_id(&self) -> Option<&str> {
        self.root_task_id.as_deref()
    }

    pub fn with_wait_for_background_workflows(mut self, wait: bool) -> Self {
        self.options.wait_for_background_workflows = wait;
        self
    }

    pub fn with_session_completed_event(mut self, emit: bool) -> Self {
        self.emit_session_completed = emit;
        self
    }

    pub(crate) fn with_completion_evidence(mut self, collect: bool) -> Self {
        self.collect_completion_evidence = collect;
        self
    }

    fn collects_completion_evidence(&self) -> bool {
        self.emit_session_completed || self.collect_completion_evidence
    }

    pub fn emit_session_completed(&self) -> bool {
        self.emit_session_completed
    }

    pub fn with_steer_handle(mut self, handle: ThreadSteerHandle) -> Self {
        self.steer_handle = Some(handle);
        self
    }

    pub(crate) fn with_execution_policy(mut self, policy: RuntimeExecutionPolicyHandle) -> Self {
        self.execution_policy = Some(policy);
        self
    }

    pub(crate) fn execution_policy(&self) -> Option<&RuntimeExecutionPolicyHandle> {
        self.execution_policy.as_ref()
    }

    pub fn with_permission_handler(
        mut self,
        handler: Arc<dyn RuntimePermissionRequestHandler + Send + Sync>,
    ) -> Self {
        self.permission_handler = Some(handler);
        self
    }

    pub fn with_approval_handler(
        mut self,
        handler: Arc<dyn RuntimeApprovalHandler + Send + Sync>,
    ) -> Self {
        self.approval_handler = Some(handler);
        self
    }

    pub fn with_user_input_handler(mut self, handler: Arc<dyn RuntimeUserInputHandler>) -> Self {
        self.user_input_handler = Some(handler);
        self
    }

    pub fn with_threaded_user_input_handler(
        mut self,
        handler: Arc<dyn RuntimeUserInputHandler + Send + Sync>,
    ) -> Self {
        self.user_input_handler = Some(handler);
        self
    }

    pub fn with_mcp_elicitation_handler(
        mut self,
        handler: Arc<dyn McpElicitationHandler + Send + Sync>,
    ) -> Self {
        self.mcp_elicitation_handler = Some(handler);
        self
    }

    pub fn with_event_observer(mut self, observer: Arc<dyn EventObserver>) -> Self {
        self.event_observer = Some(observer);
        self
    }

    pub fn with_provider_suspension_control(
        mut self,
        control: Arc<dyn RuntimeProviderSuspensionControl>,
    ) -> Self {
        self.provider_suspension_control = Some(control);
        self
    }

    pub fn with_provider_response_ingress(
        mut self,
        ingress: Arc<dyn RuntimeProviderResponseIngress>,
    ) -> Self {
        self.provider_response_ingress = Some(ingress);
        self
    }

    pub fn with_workflow_lifecycle_ingress(
        mut self,
        ingress: Arc<dyn RuntimeWorkflowLifecycleIngress>,
    ) -> Self {
        self.workflow_lifecycle_ingress = Some(ingress);
        self
    }

    pub fn with_continuation(mut self, continuation: RuntimeTurnContinuation) -> Self {
        self.continuation = Some(continuation);
        self.prompt_placement = ThreadTurnPromptPlacement::ExistingTurn;
        self
    }

    pub fn with_existing_turn_prompt(mut self) -> Self {
        self.prompt_placement = ThreadTurnPromptPlacement::ExistingTurn;
        self
    }

    pub(crate) fn with_deferred_cancel_terminal(mut self, defer: bool) -> Self {
        self.defer_cancel_terminal = defer;
        self
    }

    fn defer_cancel_terminal(&self) -> bool {
        self.defer_cancel_terminal
    }

    pub fn steer_handle(&self) -> Option<&ThreadSteerHandle> {
        self.steer_handle.as_ref()
    }

    pub fn permission_handler(
        &self,
    ) -> Option<&(dyn RuntimePermissionRequestHandler + Send + Sync)> {
        self.permission_handler.as_deref()
    }

    pub(crate) fn permission_handler_arc(
        &self,
    ) -> Option<Arc<dyn RuntimePermissionRequestHandler + Send + Sync>> {
        self.permission_handler.clone()
    }

    pub fn approval_handler(&self) -> Option<&(dyn RuntimeApprovalHandler + Send + Sync)> {
        self.approval_handler.as_deref()
    }

    pub fn user_input_handler(&self) -> Option<&dyn RuntimeUserInputHandler> {
        self.user_input_handler.as_deref()
    }

    pub fn mcp_elicitation_handler(&self) -> Option<&(dyn McpElicitationHandler + Send + Sync)> {
        self.mcp_elicitation_handler.as_deref()
    }

    pub fn event_observer(&self) -> Option<&Arc<dyn EventObserver>> {
        self.event_observer.as_ref()
    }

    pub fn provider_response_ingress(&self) -> Option<&dyn RuntimeProviderResponseIngress> {
        self.provider_response_ingress.as_deref()
    }

    pub fn workflow_lifecycle_ingress(&self) -> Option<&dyn RuntimeWorkflowLifecycleIngress> {
        self.workflow_lifecycle_ingress.as_deref()
    }

    pub fn continuation(&self) -> Option<&RuntimeTurnContinuation> {
        self.continuation.as_ref()
    }

    pub fn provider_suspension_control(&self) -> Option<&dyn RuntimeProviderSuspensionControl> {
        self.provider_suspension_control.as_deref()
    }
}

impl ThreadTurnToolMode {
    fn policy(self) -> AgentToolPolicyContext<'static> {
        match self {
            Self::Standard => AgentToolPolicyContext::unrestricted(),
            Self::Headless => AgentToolPolicyContext::headless(),
            Self::Goal => AgentToolPolicyContext::goal_mode(),
        }
    }
}

/// SIGINT/SIGTERM handling for one headless run, in effect before the runtime
/// starts.
///
/// The headless entry point used to keep the default disposition: SIGINT (Ctrl-C
/// in a wrapper script) and SIGTERM (CI cancel, job timeout) killed the process
/// outright, so task-owned child commands survived the agent and the session
/// stream ended without a terminal record. The runtime already stops those
/// commands and commits a terminal when an operation is interrupted — the path
/// `task_stop`, budget deadlines and ordinary session end all use — so a signal
/// now trips that cancellation instead of the default handler. The handler is
/// in effect before the run starts anything: a signal that comes while the
/// runtime starts, before there is a thread to interrupt, is recorded, and
/// stops the run once the run hands over what stops it.
struct TerminationSignalHandler {
    interrupt: Arc<Mutex<RunInterrupt>>,
    _signals: Option<TerminationSignalGuard>,
}

/// Where a run stands with its signal handler.
enum RunInterrupt {
    /// No signal yet, and nothing handed over to stop the run.
    Waiting,
    /// What stops the run, called when a signal comes.
    Attached(Box<dyn FnOnce() + Send>),
    /// A signal came: what is handed over from now on is called at once.
    Signalled,
}

impl TerminationSignalHandler {
    /// Registers the handlers on a thread of its own and returns once they are in
    /// effect, or once registering failed, leaving no handler.
    ///
    /// `interrupted` records the signal that arrived so the run reports the
    /// conventional exit code, and `finished` is set once the terminal record and
    /// the output are committed, which retires the grace period. A second signal
    /// always exits immediately (see [`handle_termination_signals`]).
    fn install(interrupted: Arc<AtomicI32>, finished: Arc<AtomicBool>) -> Self {
        let interrupt = Arc::new(Mutex::new(RunInterrupt::Waiting));
        let on_signal = {
            let interrupt = Arc::clone(&interrupt);
            move |signal: TerminationSignal| {
                interrupted.store(signal.number(), Ordering::SeqCst);
                let _ = writeln!(
                    io::stderr(),
                    "risso: received {}; stopping the running operation",
                    signal.name()
                );
                let attached = std::mem::replace(
                    &mut *lock_run_interrupt(&interrupt),
                    RunInterrupt::Signalled,
                );
                if let RunInterrupt::Attached(stop) = attached {
                    stop();
                }
            }
        };
        let signals = handle_termination_signals(
            &[TerminationSignal::Interrupt, TerminationSignal::Terminate],
            finished,
            on_signal,
            || {},
        );
        Self {
            interrupt,
            _signals: signals,
        }
    }

    /// Hands over what stops the run: called at once if a signal already came,
    /// else when one comes.
    fn attach(&self, interrupt: Box<dyn FnOnce() + Send>) {
        let mut state = lock_run_interrupt(&self.interrupt);
        if matches!(*state, RunInterrupt::Signalled) {
            drop(state);
            interrupt();
        } else {
            *state = RunInterrupt::Attached(interrupt);
        }
    }
}

fn lock_run_interrupt(interrupt: &Mutex<RunInterrupt>) -> MutexGuard<'_, RunInterrupt> {
    interrupt.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stops the turn of a headless run for its signal handler, exactly once. The
/// run checks for a signal before it sends its prompt, but one can still come
/// between that check and the turn's start, when there is no turn to stop yet:
/// the turn is then stopped as soon as it starts.
struct TurnStop {
    state: Mutex<TurnStopState>,
}

struct TurnStopState {
    requested: bool,
    started: bool,
    /// Taken by the one call that stops the turn.
    stop: Option<Box<dyn FnOnce() + Send>>,
}

impl TurnStop {
    fn new(stop: impl FnOnce() + Send + 'static) -> Self {
        Self {
            state: Mutex::new(TurnStopState {
                requested: false,
                started: false,
                stop: Some(Box::new(stop)),
            }),
        }
    }

    /// The signal's side: stop the turn, now or once it starts.
    fn request(&self) {
        let mut state = self.lock();
        state.requested = true;
        Self::stop_when_due(state);
    }

    /// The run's side: its turn has started.
    fn turn_started(&self) {
        let mut state = self.lock();
        state.started = true;
        Self::stop_when_due(state);
    }

    fn stop_when_due(mut state: MutexGuard<'_, TurnStopState>) {
        if state.requested
            && state.started
            && let Some(stop) = state.stop.take()
        {
            drop(state);
            stop();
        }
    }

    fn lock(&self) -> MutexGuard<'_, TurnStopState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Exit code the wrapper expects when `interrupted` recorded a signal: 128 plus
/// its number.
fn interrupted_exit_code(interrupted: &AtomicI32) -> Option<i32> {
    match interrupted.load(Ordering::SeqCst) {
        0 => None,
        signal => Some(128 + signal),
    }
}

pub fn run(config: RunConfig) -> i32 {
    let stdout = io::stdout();
    let options = ControllerRunOptions::for_run_config(&config);
    match run_inner(config, stdout.lock(), options, None, true) {
        Ok(exit_code) => exit_code,
        Err(error) => {
            eprintln!("risso: {error}");
            RunStatus::Failed.exit_code()
        }
    }
}

pub fn run_to_writer<W: io::Write>(config: RunConfig, writer: W) -> i32 {
    let options = ControllerRunOptions::for_run_config(&config);
    run_to_writer_with_options(config, writer, options)
}

pub fn run_to_writer_with_options<W: io::Write>(
    config: RunConfig,
    writer: W,
    options: ControllerRunOptions,
) -> i32 {
    match run_inner(config, writer, options, None, false) {
        Ok(exit_code) => exit_code,
        Err(error) => {
            eprintln!("risso: {error}");
            RunStatus::Failed.exit_code()
        }
    }
}

/// Run one Headless operation with a typed runtime-surface interaction
/// transport. Existing run/run_to_writer callers remain non-interactive.
pub fn run_to_writer_with_headless_transport<W: io::Write>(
    config: RunConfig,
    writer: W,
    options: ControllerRunOptions,
    transport: HeadlessInteractionTransport,
) -> i32 {
    match run_inner(config, writer, options, Some(transport), false) {
        Ok(exit_code) => exit_code,
        Err(error) => {
            eprintln!("risso: {error}");
            RunStatus::Failed.exit_code()
        }
    }
}

fn run_inner<W: io::Write>(
    config: RunConfig,
    writer: W,
    _options: ControllerRunOptions,
    transport: Option<HeadlessInteractionTransport>,
    coalesce_stdout_deltas: bool,
) -> io::Result<i32> {
    let interrupted = Arc::new(AtomicI32::new(0));
    let finished = Arc::new(AtomicBool::new(false));
    // In effect before the run starts any process or session: a signal from
    // here on stops the run through its cleanup, not the default disposition.
    let signals =
        TerminationSignalHandler::install(Arc::clone(&interrupted), Arc::clone(&finished));
    let exit_code = run_headless(
        config,
        writer,
        transport,
        &signals,
        &interrupted,
        coalesce_stdout_deltas,
    );
    // Its terminal record and output are committed, or past committing: the
    // grace period has nothing left to wait for, whichever way the run ended.
    finished.store(true, Ordering::SeqCst);
    exit_code
}

fn run_headless<W: io::Write>(
    mut config: RunConfig,
    mut writer: W,
    transport: Option<HeadlessInteractionTransport>,
    signals: &TerminationSignalHandler,
    interrupted: &AtomicI32,
    coalesce_stdout_deltas: bool,
) -> io::Result<i32> {
    config.tools.headless_exec = transport.is_none();
    // The instruction is delivered byte-exact: trimming here silently rewrote every prompt
    // that ended with a newline (all Terminal-Bench instructions do). `orca exec` now rejects
    // a whitespace-only argument before this point, so the placeholder is only reachable for
    // programmatic callers that genuinely pass an empty prompt.
    let prompt = if config.prompt.is_empty() {
        "(empty prompt)".to_string()
    } else {
        config.prompt.clone()
    };

    let host = RuntimeHost::start().map_err(runtime_host_io_error)?;
    let mut start_request = RuntimeThreadStartRequest::new(config.clone(), prompt.as_str());
    if matches!(config.history_mode, HistoryMode::Disabled) {
        start_request = start_request.with_ephemeral_non_catalogued_one_shot(
            crate::runtime_surface::FirstOperationCompletionPolicy::Terminal,
        );
    }
    let thread = host
        .start_thread_with_request(start_request)
        .map_err(runtime_host_io_error)?;
    let turn_stop = Arc::new(TurnStop::new({
        let thread = thread.clone();
        move || {
            if let Err(error) = thread.interrupt_active() {
                let _ = writeln!(
                    io::stderr(),
                    "risso: could not stop the running operation: {error}"
                );
            }
        }
    }));
    signals.attach(Box::new({
        let turn_stop = Arc::clone(&turn_stop);
        move || turn_stop.request()
    }));
    // Machine consumers of `--output-format jsonl` treat a non-empty stderr as
    // a failed run, so the warnings travel in `session.started.warnings` there
    // (the ACP surface surfaces the same list). Text mode keeps them on stderr.
    if config.output_format != OutputFormat::Jsonl {
        for error in thread.startup_warnings() {
            eprintln!("risso: warning: {error}");
        }
        // Wait before attaching the reporter so startup warnings print first.
        if thread
            .mcp_registry()
            .wait_for_startup(&|| interrupted_exit_code(interrupted).is_some())
        {
            thread.on_mcp_warnings(|warnings| {
                for warning in warnings {
                    eprintln!("risso: warning: {warning}");
                }
            });
        }
    }
    if let Some(exit_code) = interrupted_exit_code(interrupted) {
        // The signal came before the turn: stop here instead of starting
        // work the operator has already cancelled.
        return stop_before_the_turn(host, &thread, &config, writer, exit_code);
    }
    let mut headless = thread.attach_headless_surface(transport.is_some())?;
    let (relay_tx, relay_rx) = mpsc::sync_channel(HOSTED_EVENT_RELAY_CAPACITY);
    let operation = headless.start_turn_with_output(
        &prompt,
        HostedEventRelayWriter {
            tx: relay_tx,
            buffer: Vec::new(),
            coalesce_jsonl_deltas: coalesce_stdout_deltas
                && config.output_format == OutputFormat::Jsonl
                && transport.is_none(),
        },
    )?;
    turn_stop.turn_started();
    let terminal = drain_headless_events(
        &operation,
        &mut headless,
        transport.as_ref(),
        config.output_format == OutputFormat::Jsonl,
        relay_rx,
        &mut writer,
    );
    let shutdown = match host.shutdown() {
        Ok(()) | Err(RuntimeHostError::ThreadUnavailable) => Ok(()),
        Err(error) => Err(runtime_host_io_error(error)),
    };
    let terminal = terminal?;
    let status = headless_operation_status(&terminal);
    // A signal-requested cancellation reports the conventional signal code,
    // whatever status the interrupted operation happened to reach.
    let exit_code = interrupted_exit_code(interrupted)
        .unwrap_or_else(|| headless_operation_exit_code(&terminal));
    shutdown?;
    if config.desktop_notifications {
        let _ =
            crate::notify::notify_for(&config, "Risso", &format!("Session {}", status.as_str()));
    }
    if config.output_format == OutputFormat::Text
        && status != RunStatus::Success
        && let Some(session_id) = thread.session_id()
    {
        let answer = if matches!(&status, RunStatus::Blocked { blocker } if blocker.question.is_some())
        {
            " \"<your answer>\""
        } else {
            ""
        };
        writeln!(
            writer,
            "To continue this session, run: {} {session_id}{answer}",
            exec_resume_command()
        )?;
    }
    Ok(exit_code)
}

/// Ends a run that a signal stopped before its turn: the prompt is never sent.
/// The run's MCP servers stop first, those still connecting too, then its
/// thread closes, and the run is recorded as cancelled the way a cancelled
/// turn is: in its session when that is recorded, and at the end of its
/// output, after a `session.started` that opens the stream as usual.
fn stop_before_the_turn<W: io::Write>(
    host: RuntimeHost,
    thread: &RuntimeThreadHandle,
    config: &RunConfig,
    mut writer: W,
    exit_code: i32,
) -> io::Result<i32> {
    thread.mcp_registry().close();
    let terminal = orca_core::budget::OperationTerminal::Cancelled {
        reason: orca_core::budget::CancelReason::User,
        checkpoint_id: None,
    };
    let _ = thread.mutate(RuntimeThreadMutation::RecordTerminal(terminal.clone()));
    // On the thread's own sequence, as a turn's events are: a resumed
    // session's go on from its earlier runs' instead of starting over.
    let mut events = thread
        .fork_events()
        .unwrap_or_else(|_| EventFactory::new(thread.thread_id().to_string()));
    let cwd = match &config.cwd {
        Some(cwd) => cwd.clone(),
        None => std::env::current_dir()?,
    };
    let mut sink = EventSink::new(&mut writer, config.output_format);
    let emitted = sink
        .emit(events.session_started(
            &cwd.display().to_string(),
            config.approval_mode.as_str(),
            config.provider.as_str(),
            config.verifier.as_deref(),
            thread.startup_warnings(),
        ))
        .and_then(|()| {
            // No turn ran, so no file-writing tool could have succeeded.
            sink.emit(events.session_completed_terminal(&terminal, thread.session_id(), false))
        });
    drop(sink);
    let _ = host.shutdown();
    emitted?;
    if config.output_format == OutputFormat::Text
        && let Some(session_id) = thread.session_id()
    {
        writeln!(
            writer,
            "To continue this session, run: {} {session_id}",
            exec_resume_command()
        )?;
    }
    Ok(exit_code)
}

fn drain_headless_events<W: io::Write>(
    operation: &HeadlessOperationHandle,
    session: &mut HeadlessSurfaceSession,
    transport: Option<&HeadlessInteractionTransport>,
    preserve_jsonl_session_boundary: bool,
    relay_rx: mpsc::Receiver<HostedEventChunk>,
    writer: &mut W,
) -> io::Result<crate::runtime_surface::OperationTerminalAtCursor> {
    let mut pending = None;
    let mut session_started_written = !preserve_jsonl_session_boundary;
    let mut before_session_started = Vec::new();
    loop {
        if let Some(transport) = transport {
            if pending.is_none()
                && let Some(checkpoint) = session.try_next_interaction()?
            {
                if transport.callback_unavailable.load(Ordering::Acquire)
                    || transport.callback_in_flight.swap(true, Ordering::AcqRel)
                {
                    let answer = fail_closed_headless_answer(&checkpoint)?;
                    session.respond_interaction(&checkpoint, answer)?;
                } else {
                    let handler = Arc::clone(&transport.handler);
                    let callback_in_flight = Arc::clone(&transport.callback_in_flight);
                    let callback_checkpoint = checkpoint.clone();
                    let (answer_tx, answer_rx) = mpsc::sync_channel(1);
                    std::thread::spawn(move || {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            handler.handle(&callback_checkpoint)
                        }))
                        .unwrap_or_else(|_| {
                            Err(io::Error::other("Headless interaction handler panicked"))
                        });
                        callback_in_flight.store(false, Ordering::Release);
                        let _ = answer_tx.send(result);
                    });
                    pending = Some(PendingHeadlessInteraction {
                        checkpoint,
                        answer_rx,
                        deadline: std::time::Instant::now() + transport.timeout,
                    });
                }
            }
            if let Some(active) = pending.as_ref() {
                let answer = match active.answer_rx.try_recv() {
                    Ok(Ok(answer)) if headless_answer_matches(&active.checkpoint, &answer) => {
                        Some(answer)
                    }
                    Ok(Ok(_)) | Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                        Some(fail_closed_headless_answer(&active.checkpoint)?)
                    }
                    Err(mpsc::TryRecvError::Empty)
                        if std::time::Instant::now() >= active.deadline =>
                    {
                        transport
                            .callback_unavailable
                            .store(true, Ordering::Release);
                        Some(fail_closed_headless_answer(&active.checkpoint)?)
                    }
                    Err(mpsc::TryRecvError::Empty) => None,
                };
                if let Some(answer) = answer {
                    let active = pending.take().expect("pending Headless interaction exists");
                    session.respond_interaction(&active.checkpoint, answer)?;
                }
            }
        }
        match relay_rx.recv_timeout(HOSTED_EVENT_RELAY_POLL) {
            Ok(chunk) => {
                if !session_started_written
                    && !headless_chunk_contains_session_started(&chunk.bytes)
                {
                    before_session_started.push(chunk.bytes);
                    let _ = chunk.ack.send(Ok(()));
                    continue;
                }
                let result = writer.write_all(&chunk.bytes).and_then(|()| writer.flush());
                if result.is_ok() && !session_started_written {
                    session_started_written = true;
                    for bytes in before_session_started.drain(..) {
                        writer.write_all(&bytes)?;
                    }
                    writer.flush()?;
                }
                let acknowledgement = result
                    .as_ref()
                    .map(|()| ())
                    .map_err(HostedEventRelayError::from_io);
                let _ = chunk.ack.send(acknowledgement);
                result?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {}
        }
        if let Some(terminal) = operation.try_terminal()? {
            return Ok(terminal);
        }
    }
}

fn headless_chunk_contains_session_started(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).ok().is_some_and(|text| {
        text.lines().any(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .is_some_and(|event| event["type"] == "session.started")
        })
    })
}

fn headless_answer_matches(
    checkpoint: &HeadlessInteractionCheckpoint,
    answer: &SurfaceClientInteractionAnswer,
) -> bool {
    matches!(
        (&checkpoint.interaction.request, answer),
        (
            SurfaceInteractionRequest::ToolApproval { .. },
            SurfaceClientInteractionAnswer::ToolApproval { .. }
        ) | (
            SurfaceInteractionRequest::PermissionRequest { .. },
            SurfaceClientInteractionAnswer::PermissionRequest { .. }
        ) | (
            SurfaceInteractionRequest::UserInput { .. }
                | SurfaceInteractionRequest::UserQuestionnaire { .. },
            SurfaceClientInteractionAnswer::UserInput { .. }
        ) | (
            SurfaceInteractionRequest::McpElicitation { .. },
            SurfaceClientInteractionAnswer::McpElicitation { .. }
        )
    )
}

fn fail_closed_headless_answer(
    checkpoint: &HeadlessInteractionCheckpoint,
) -> io::Result<SurfaceClientInteractionAnswer> {
    match &checkpoint.interaction.request {
        SurfaceInteractionRequest::ToolApproval { .. } => {
            Ok(SurfaceClientInteractionAnswer::ToolApproval {
                decision: SurfaceAllowDeny::Deny,
            })
        }
        SurfaceInteractionRequest::PermissionRequest { permissions, .. } => {
            Ok(SurfaceClientInteractionAnswer::PermissionRequest {
                decision: SurfacePermissionClientDecision::Deny {
                    scope: crate::runtime_surface::PermissionGrantScope::Turn,
                    permissions: permissions.clone(),
                    strict_auto_review: false,
                },
            })
        }
        SurfaceInteractionRequest::UserInput { .. }
        | SurfaceInteractionRequest::UserQuestionnaire { .. } => {
            Ok(SurfaceClientInteractionAnswer::UserInput {
                decision: SurfaceUserInputDecision::Cancel,
            })
        }
        SurfaceInteractionRequest::McpElicitation { .. } => {
            Ok(SurfaceClientInteractionAnswer::McpElicitation {
                decision: SurfaceMcpElicitationDecision::Decline,
            })
        }
        SurfaceInteractionRequest::BackgroundApproval { .. } => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Headless transport does not accept background approvals",
        )),
    }
}

fn headless_operation_status(
    terminal: &crate::runtime_surface::OperationTerminalAtCursor,
) -> RunStatus {
    match &terminal.terminal {
        SurfaceOperationTerminal::Succeeded { .. } => RunStatus::Success,
        SurfaceOperationTerminal::Cancelled { .. } => RunStatus::Cancelled,
        SurfaceOperationTerminal::Failed {
            class: SurfaceFailureClass::LegacyApprovalRequired,
            ..
        } => RunStatus::ApprovalRequired,
        SurfaceOperationTerminal::Failed {
            class: SurfaceFailureClass::Verification,
            ..
        } => RunStatus::VerificationFailed,
        SurfaceOperationTerminal::Blocked { blocker, .. } => RunStatus::Blocked {
            blocker: blocker.clone(),
        },
        _ => RunStatus::Failed,
    }
}

fn headless_operation_exit_code(
    terminal: &crate::runtime_surface::OperationTerminalAtCursor,
) -> i32 {
    match terminal.terminal {
        SurfaceOperationTerminal::BudgetExhausted { .. } => 4,
        SurfaceOperationTerminal::Blocked { .. } => 5,
        _ => headless_operation_status(terminal).exit_code(),
    }
}

fn runtime_host_io_error(error: RuntimeHostError) -> io::Error {
    io::Error::other(error)
}

pub fn run_thread_turn_to_writer<W: io::Write>(
    config: &RunConfig,
    session: &mut InteractiveSession,
    lifecycle: &mut RuntimeSessionLifecycle,
    prompt: &str,
    writer: W,
    options: ControllerRunOptions,
) -> io::Result<RunStatus> {
    ThreadTurnExecutor::new(config, session, lifecycle).run_request(
        &ThreadTurnRequest::new(prompt).with_options(options),
        writer,
    )
}

pub fn run_thread_turn_to_writer_with_cancel<W: io::Write>(
    config: &RunConfig,
    session: &mut InteractiveSession,
    lifecycle: &mut RuntimeSessionLifecycle,
    prompt: &str,
    writer: W,
    options: ControllerRunOptions,
    cancel: CancelToken,
) -> io::Result<RunStatus> {
    run_thread_turn_inner(
        config,
        session,
        lifecycle,
        &ThreadTurnRequest::new(prompt).with_options(options),
        writer,
        cancel,
        None,
        None,
    )
}

fn run_thread_turn_inner<W: io::Write>(
    config: &RunConfig,
    session: &mut InteractiveSession,
    lifecycle: &mut RuntimeSessionLifecycle,
    request: &ThreadTurnRequest,
    writer: W,
    cancel: CancelToken,
    thread_extensions: Option<Arc<ExtensionData>>,
    turn_extension_id: Option<String>,
) -> io::Result<RunStatus> {
    run_thread_turn_inner_with_events(
        config,
        session,
        lifecycle,
        request,
        writer,
        cancel,
        None,
        thread_extensions,
        turn_extension_id,
    )
}

fn run_thread_turn_inner_with_events<W: io::Write>(
    config: &RunConfig,
    session: &mut InteractiveSession,
    lifecycle: &mut RuntimeSessionLifecycle,
    request: &ThreadTurnRequest,
    writer: W,
    cancel: CancelToken,
    events: Option<&mut EventFactory>,
    thread_extensions: Option<Arc<ExtensionData>>,
    turn_extension_id: Option<String>,
) -> io::Result<RunStatus> {
    run_thread_turn_inner_with_events_outcome(
        config,
        session,
        lifecycle,
        request,
        writer,
        cancel,
        events,
        thread_extensions,
        turn_extension_id,
    )?
    .into_completed()
}

fn run_thread_turn_inner_with_events_outcome<W: io::Write>(
    config: &RunConfig,
    session: &mut InteractiveSession,
    lifecycle: &mut RuntimeSessionLifecycle,
    request: &ThreadTurnRequest,
    writer: W,
    cancel: CancelToken,
    events: Option<&mut EventFactory>,
    thread_extensions: Option<Arc<ExtensionData>>,
    turn_extension_id: Option<String>,
) -> io::Result<ThreadTurnOutcome> {
    let mut turn_config = config.clone();
    turn_config
        .tools
        .workspace_read_root
        .get_or_insert_with(|| session.workspace_read_root.clone());
    if turn_config.workflows.user_directory.is_none() {
        turn_config
            .workflows
            .user_directory
            .clone_from(&session.user_workflow_directory);
    }
    let config = &turn_config;
    let thread_extensions =
        Some(thread_extensions.unwrap_or_else(|| session.runtime_extensions(lifecycle.run_id())));
    let turn_extension_id =
        Some(turn_extension_id.unwrap_or_else(|| request.turn_id().as_str().to_string()));
    drain_turn_start_notices(session, thread_extensions.as_deref())?;
    let mut context = ThreadTurnContext::prepare(config, session, request)?;
    // File checkpoints are captured per backtrackable user turn. The capture is
    // registered on the thread extension store because the tool dispatch path
    // does not see the session but must record pre-images before writes run.
    // Both interactive and headless (pinned-prompt) turns open a checkpoint;
    // `PinnedSystem` and continuations carry no new user message and must not
    // attribute a snapshot to an earlier turn.
    let rewind_turn = if matches!(
        request.prompt_placement(),
        ThreadTurnPromptPlacement::BacktrackableUser | ThreadTurnPromptPlacement::PinnedUser
    ) {
        crate::rewind::begin_turn(
            config,
            &context.cwd,
            request.turn_id().as_str(),
            context.parts.conversation,
            context.parts.writer.as_deref_mut(),
        )
    } else {
        None
    };
    if let (Some(turn), Some(extensions)) = (rewind_turn.as_ref(), thread_extensions.as_deref()) {
        extensions.insert(turn.clone());
    }
    let rewind_extensions = thread_extensions.clone();
    if let Some(events) = events {
        let mut sink = request.event_sink(writer, config.output_format);
        let mut background_workflows = Vec::new();
        let outcome = PreparedThreadTurn {
            config,
            lifecycle,
            request,
            context,
            cancel: &cancel,
            events,
            sink: &mut sink,
            background_workflows: &mut background_workflows,
            thread_extensions,
            turn_extension_id,
        }
        .execute();
        let outcome = match outcome {
            Ok(outcome) => outcome.commit(config, session, request, &cancel, events, &mut sink),
            Err(error) => Err(error),
        };
        finish_rewind_turn(rewind_turn, rewind_extensions.as_deref(), session);
        if request.coalesce_jsonl_deltas {
            sink.finish()?;
        }
        return outcome;
    }

    let mut execution = ThreadTurnExecution {
        events: EventFactory::new(lifecycle.run_id().to_string()),
        sink: request.event_sink(writer, config.output_format),
        cancel,
        background_workflows: Vec::new(),
    };
    let outcome = PreparedThreadTurn {
        config,
        lifecycle,
        request,
        context,
        cancel: &execution.cancel,
        events: &mut execution.events,
        sink: &mut execution.sink,
        background_workflows: &mut execution.background_workflows,
        thread_extensions,
        turn_extension_id,
    }
    .execute();
    let outcome = match outcome {
        Ok(outcome) => outcome.commit(
            config,
            session,
            request,
            &execution.cancel,
            &mut execution.events,
            &mut execution.sink,
        ),
        Err(error) => Err(error),
    };
    finish_rewind_turn(rewind_turn, rewind_extensions.as_deref(), session);
    if request.coalesce_jsonl_deltas {
        execution.sink.finish()?;
    }
    outcome
}

/// Ends the turn's checkpoint capture and unregisters it from the extension
/// store. A failed snapshot write is logged, never surfaced as a turn failure.
fn finish_rewind_turn(
    rewind_turn: Option<crate::rewind::RewindTurn>,
    thread_extensions: Option<&ExtensionData>,
    session: &mut InteractiveSession,
) {
    let Some(turn) = rewind_turn else {
        return;
    };
    if let Some(extensions) = thread_extensions {
        extensions.remove::<crate::rewind::RewindTurn>();
    }
    if let Err(error) = turn.finish(session) {
        tracing::warn!(%error, "rewind file checkpoint was not saved");
    }
}

fn drain_turn_start_notices(
    session: &mut InteractiveSession,
    thread_extensions: Option<&ExtensionData>,
) -> io::Result<()> {
    // A delegated thread resolves its child-result owner at admission. Its
    // loop delivers both kinds of notice once that owner is available.
    if thread_extensions
        .and_then(ExtensionData::get::<crate::agent_controller::AgentThreadPolicy>)
        .is_some()
        || (session.session_id().is_some() && session.writer_mut().is_none())
    {
        return Ok(());
    }
    let alarms = thread_extensions.and_then(ExtensionData::get::<Arc<crate::AlarmStore>>);
    let service = thread_extensions.and_then(ExtensionData::get::<TerminalService>);
    let schedules =
        thread_extensions.and_then(ExtensionData::get::<Arc<crate::schedules::ScheduleStore>>);
    let feed = thread_extensions
        .and_then(ExtensionData::get::<Arc<crate::schedules::delivery::DeliveryFeed>>);
    let surface = thread_extensions.and_then(ExtensionData::get::<crate::surface::SurfaceHub>);
    let workflow_results = thread_extensions
        .and_then(ExtensionData::get::<crate::workflow_notice::WorkflowResultNotices>);
    let parts = session.runtime_parts();
    // The turn has not started: it reads these once it clears the last one's.
    crate::runtime_turn_loop::deliver_boundary_notices(
        parts.conversation,
        parts.writer,
        parts.task_registry,
        None,
        crate::schedules::delivery::NoticeReader::NextTurn,
        crate::runtime_turn_loop::BoundaryNoticeSources {
            alarms: alarms.as_deref().map(Arc::as_ref),
            schedules: schedules.as_deref().map(Arc::as_ref),
            feed: feed.as_deref().map(Arc::as_ref),
            terminal: service.as_deref(),
            surface: surface.as_deref(),
            workflow_results: workflow_results.as_deref(),
        },
        |_| Ok(()),
    )?;
    Ok(())
}

#[cfg(test)]
fn canonical_action_for_tool(
    tool_request: &tool_types::ToolRequest,
    mcp_registry: &McpRegistry,
    external_tools: &[orca_core::external_config::ExternalToolConfig],
) -> orca_core::approval_types::ActionKind {
    orca_tools::canonical_action_kind_with_mcp_and_external(
        tool_request,
        Some(mcp_registry),
        external_tools,
    )
}

/// Runs the verifier, when one is set and the run succeeded, in `cwd`: the
/// turn's workspace, where its tools ran.
fn run_verifier_if_needed(
    status: RunStatus,
    verifier: Option<&str>,
    cwd: &Path,
    events: &mut EventFactory,
    sink: &mut EventSink<impl io::Write>,
) -> io::Result<(
    RunStatus,
    Option<orca_core::verification::VerificationResult>,
)> {
    if status != RunStatus::Success {
        return Ok((status, None));
    }

    let Some(command) = verifier else {
        return Ok((status, None));
    };

    sink.emit(events.verification_started(command))?;
    let result = orca_core::verification::run(command, cwd);
    let success = result.success;
    sink.emit(events.verification_completed(&result))?;

    if success {
        Ok((RunStatus::Success, Some(result)))
    } else {
        Ok((RunStatus::VerificationFailed, Some(result)))
    }
}

#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;
