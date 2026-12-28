use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use orca_approval::ApprovalPolicy;
use orca_core::approval_types::ApprovalDecision;
use orca_core::cancel::CancelToken;
use orca_core::config::RunConfig;
use orca_core::event_schema::{EventFactory, RunStatus};
use orca_core::event_sink::EventSink;
use orca_core::tool_types;
use orca_mcp::{McpDefinitionConfirmation, McpElicitationHandler, McpRegistry};

use crate::agent_child::ChildAgentExecutor;
use crate::agent_common;
use crate::cost::CostTracker;
use crate::extension::{
    ExtensionRegistry, RuntimeExtensionStores, ToolCallOutcome, ToolFinishInput, ToolStartInput,
};
use crate::goal_actor::{GoalRuntimeBinding, GoalRuntimeHandle, GoalTurnContext};
use crate::hooks::{HookOutcome, HookRunner};
use crate::instructions::ProjectInstructions;
use crate::lifecycle::{
    NeedsPerson, RuntimeApprovalDecision, RuntimeApprovalHandler, RuntimeConfigApprovalHandler,
    RuntimePermissionRequestHandler, RuntimeTaskActor, RuntimeToolActorContext,
    RuntimeToolApprovalPolicy, RuntimeUserInputHandler, TurnPermissionOverlay,
    run_status_from_tool_status,
};
use crate::memory::MemoryBlock;
use crate::runtime_surface::{
    PermissionRetryCheckpoint, PermissionRetryIntent, RuntimeProviderResponseIngress,
    RuntimeWorkflowLifecycleIngress, Sha256Digest, SurfaceInteractionKind,
    SurfaceInteractionResolutionReceipt, SurfaceInteractionSafeProjection, SurfaceOperationFence,
    SurfaceToolRequest, ToolInvocationCheckpoint, ToolInvocationIntent,
    ToolInvocationStartedReceiptV1,
};
use crate::tasks::TaskRegistry;
use crate::tool_invocation::{
    ToolInvocation, apply_pre_tool_outcome, approval_request_for_invocation,
    prepare_tool_invocation, validate_tool_invocation,
};
use crate::tool_router::{
    RuntimeToolDispatchOutput, RuntimeToolInvocationContext, RuntimeToolRouter,
    RuntimeToolTurnDisposition,
};
use crate::workflow::ipc::WorkflowIpcContext;
use crate::workflow::runner::SharedEventBuffer;
use crate::workflow_execution::BackgroundWorkflowRun;

#[derive(Debug)]
struct RuntimeSemanticCommitFailure {
    message: String,
}

impl std::fmt::Display for RuntimeSemanticCommitFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for RuntimeSemanticCommitFailure {}

pub(crate) fn semantic_commit_failure(error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        RuntimeSemanticCommitFailure {
            message: error.to_string(),
        },
    )
}

pub(crate) fn is_semantic_commit_failure(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|source| source.downcast_ref::<RuntimeSemanticCommitFailure>())
        .is_some()
}

pub(crate) struct ToolExecutionContext<'a> {
    cwd: &'a Path,
    parent_conversation: Option<&'a orca_core::conversation::Conversation>,
    subagent_depth: u32,
    emit_deltas: bool,
    goal_mode: bool,
    headless: bool,
    policy: &'a ApprovalPolicy,
    instructions: Option<&'a ProjectInstructions>,
    memory: Option<&'a MemoryBlock>,
    mcp_registry: Option<&'a McpRegistry>,
    hooks: Option<&'a HookRunner>,
    cost_tracker: Option<&'a mut CostTracker>,
    cancel: Option<&'a CancelToken>,
    steer_handle: Option<&'a crate::lifecycle::ThreadSteerHandle>,
    task_registry: Option<&'a TaskRegistry>,
    background_workflows: Option<&'a mut Vec<BackgroundWorkflowRun>>,
    workflow_ipc: Option<&'a WorkflowIpcContext>,
    permission_overlay: Option<&'a mut TurnPermissionOverlay>,
    approval_handler: Option<&'a (dyn RuntimeApprovalHandler + Send + Sync)>,
    resolved_computer_approval: Option<&'a orca_core::approval_types::ApprovalRequest>,
    permission_handler: Option<&'a (dyn RuntimePermissionRequestHandler + Send + Sync)>,
    permission_handler_owned: Option<Arc<dyn RuntimePermissionRequestHandler + Send + Sync>>,
    user_input_handler: Option<&'a dyn RuntimeUserInputHandler>,
    mcp_elicitation_handler: Option<&'a (dyn McpElicitationHandler + Send + Sync)>,
    provider_response_ingress: Option<&'a dyn RuntimeProviderResponseIngress>,
    workflow_lifecycle_ingress: Option<&'a dyn RuntimeWorkflowLifecycleIngress>,
    wait_for_background_workflows: bool,
    extension_registry: Option<&'a ExtensionRegistry>,
    extension_stores: Option<RuntimeExtensionStores<'a>>,
    goal_runtime: Option<GoalRuntimeHandle>,
    goal_turn: Option<GoalTurnContext>,
    root_task_id: Option<&'a str>,
    task_id: Option<&'a str>,
    /// Lease-derived budget bound for subagent children of this tool call
    /// (parent remaining minus outstanding reservations).
    child_budget: Option<orca_core::budget::BudgetSpec>,
}

/// Thread-owned and operation-owned dependencies required to rebuild the
/// normal tool execution context for one recovered invocation.
pub(crate) struct RecoveredToolExecutionDependencies<'a> {
    pub(crate) cwd: &'a Path,
    pub(crate) subagent_depth: u32,
    pub(crate) goal_mode: bool,
    pub(crate) policy: &'a ApprovalPolicy,
    pub(crate) instructions: &'a ProjectInstructions,
    pub(crate) memory: &'a MemoryBlock,
    pub(crate) mcp_registry: &'a McpRegistry,
    pub(crate) hooks: &'a HookRunner,
    pub(crate) cost_tracker: &'a mut CostTracker,
    pub(crate) cancel: &'a CancelToken,
    pub(crate) task_registry: &'a TaskRegistry,
    pub(crate) background_workflows: &'a mut Vec<BackgroundWorkflowRun>,
    pub(crate) workflow_ipc: Option<&'a WorkflowIpcContext>,
    pub(crate) permission_overlay: &'a mut TurnPermissionOverlay,
    pub(crate) permission_handler: Option<&'a (dyn RuntimePermissionRequestHandler + Send + Sync)>,
    pub(crate) user_input_handler: Option<&'a dyn RuntimeUserInputHandler>,
    pub(crate) mcp_elicitation_handler: Option<&'a (dyn McpElicitationHandler + Send + Sync)>,
    pub(crate) workflow_lifecycle_ingress: Option<&'a dyn RuntimeWorkflowLifecycleIngress>,
    pub(crate) wait_for_background_workflows: bool,
    pub(crate) extension_registry: Option<&'a ExtensionRegistry>,
    pub(crate) extension_stores: Option<RuntimeExtensionStores<'a>>,
    pub(crate) goal_runtime_binding: Option<GoalRuntimeBinding>,
    pub(crate) root_task_id: Option<&'a str>,
    pub(crate) child_budget: Option<orca_core::budget::BudgetSpec>,
}

impl<'a> RecoveredToolExecutionDependencies<'a> {
    fn into_context(self) -> ToolExecutionContext<'a> {
        let permission_handler = self.permission_handler;
        self.into_context_with_permission_handler(permission_handler)
    }

    /// Reborrow the thread-owned recovered dependencies to the shorter
    /// lifetime of an owned, invocation-scoped permission handler. This keeps
    /// the live `ToolExecutionContext` lifetime model unchanged.
    fn into_context_with_permission_handler<'context>(
        self,
        permission_handler: Option<&'context (dyn RuntimePermissionRequestHandler + Send + Sync)>,
    ) -> ToolExecutionContext<'context>
    where
        'a: 'context,
    {
        let mut context =
            ToolExecutionContext::new(self.cwd, self.subagent_depth, false, self.policy)
                .with_goal_mode(self.goal_mode)
                .with_root_task_id(self.root_task_id)
                .with_child_budget(self.child_budget)
                .with_services(
                    self.instructions,
                    self.memory,
                    self.mcp_registry,
                    self.hooks,
                )
                .with_runtime(
                    self.cost_tracker,
                    self.cancel,
                    self.task_registry,
                    self.background_workflows,
                    self.workflow_ipc,
                )
                .with_workflow_lifecycle(
                    self.workflow_lifecycle_ingress,
                    self.wait_for_background_workflows,
                )
                .with_permission_overlay(self.permission_overlay)
                .with_permission_handler(permission_handler)
                .with_user_input_handler(self.user_input_handler)
                .with_mcp_elicitation_handler(self.mcp_elicitation_handler)
                .with_provider_response_ingress(None);
        if let (Some(registry), Some(stores)) = (self.extension_registry, self.extension_stores) {
            context = context.with_extensions(registry, stores);
        }
        if let Some(binding) = self.goal_runtime_binding {
            context = context.with_goal_runtime_binding(binding);
        }
        context
    }
}

pub(crate) struct RecoveredToolInvocationAuthorization<'a> {
    pub(crate) fence: &'a SurfaceOperationFence,
    pub(crate) expected_execution_context_fingerprint: &'a Sha256Digest,
    pub(crate) observed_execution_context_fingerprint: &'a Sha256Digest,
    pub(crate) approval_receipt: &'a SurfaceInteractionResolutionReceipt,
    pub(crate) existing_started_receipt: Option<&'a ToolInvocationStartedReceiptV1>,
}

pub(crate) struct RecoveredPermissionRetryAuthorization<'a> {
    pub(crate) fence: &'a SurfaceOperationFence,
    pub(crate) expected_execution_context_fingerprint: &'a Sha256Digest,
    pub(crate) observed_execution_context_fingerprint: &'a Sha256Digest,
    pub(crate) permission_receipt: &'a SurfaceInteractionResolutionReceipt,
    pub(crate) permission_response: &'a crate::runtime_permission::RuntimePermissionResponse,
    pub(crate) existing_started_receipt: Option<&'a ToolInvocationStartedReceiptV1>,
}

pub(crate) trait RecoveredToolInvocationCommitter {
    type HistoricalCommitAuthority;

    fn commit_tool_invocation_started(
        &mut self,
        fence: &SurfaceOperationFence,
        intent: &ToolInvocationIntent,
    ) -> io::Result<Self::HistoricalCommitAuthority>;

    fn commit_historical_tool_result(
        &mut self,
        authority: &Self::HistoricalCommitAuthority,
        result: &tool_types::ToolResult,
    ) -> io::Result<()>;
}

pub(crate) struct ToolApprovalGateContext<'a, W: io::Write> {
    pub(crate) config: &'a RunConfig,
    /// Where the tool runs, so an edit's approval can show its diff.
    pub(crate) cwd: &'a Path,
    pub(crate) events: &'a mut EventFactory,
    pub(crate) sink: &'a mut EventSink<W>,
    pub(crate) tool_request: &'a tool_types::ToolRequest,
    pub(crate) invocation: &'a ToolInvocation,
    pub(crate) prepared_patch: Option<&'a orca_tools::apply_patch::PreparedPatch>,
    pub(crate) turn_store: Option<&'a crate::extension::ExtensionData>,
    pub(crate) policy: &'a ApprovalPolicy,
    pub(crate) permission_overlay: &'a mut TurnPermissionOverlay,
    pub(crate) approval_handler: Option<&'a (dyn RuntimeApprovalHandler + Send + Sync)>,
    /// The MCP tools the call may name: one whose definition changed since
    /// the person last confirmed it asks first, and an approval confirms
    /// the new definition.
    pub(crate) mcp_registry: Option<&'a McpRegistry>,
    pub(crate) cancel: &'a CancelToken,
    pub(crate) emit_deltas: bool,
    pub(crate) provider_response_ingress: Option<&'a dyn RuntimeProviderResponseIngress>,
    /// The parts of a bash call that cannot be undone
    /// (`irreversible_command::check_shell_call`).
    pub(crate) irreversible: &'a [crate::irreversible_command::Irreversible],
}

struct PreToolHookExecution {
    outcome: Result<ToolInvocation, (RunStatus, tool_types::ToolResult)>,
    event_error: Option<io::Error>,
}

#[derive(Default)]
pub(crate) struct ApprovalGateExecution {
    pub(crate) outcome: Option<(RunStatus, tool_types::ToolResult)>,
    pub(crate) event_error: Option<io::Error>,
}

pub(crate) struct ToolExecutionActor {
    runtime: RuntimeToolActorContext,
}

pub(crate) struct ToolExecutionCompletion {
    pub(crate) status: RunStatus,
    pub(crate) result: tool_types::ToolResult,
    pub(crate) disposition: RuntimeToolTurnDisposition,
    pub(crate) event_error: Option<io::Error>,
    /// The subagent child's consumed budget receipt, when this tool ran a
    /// child agent that reported one.
    pub(crate) child_budget_usage: Option<orca_core::budget::BudgetUsage>,
}

impl ToolExecutionCompletion {
    fn from_pair((status, result): (RunStatus, tool_types::ToolResult)) -> Self {
        Self {
            status,
            result,
            disposition: RuntimeToolTurnDisposition::ContinueModel,
            event_error: None,
            child_budget_usage: None,
        }
    }

    fn from_pair_with_event_error(
        pair: (RunStatus, tool_types::ToolResult),
        event_error: Option<io::Error>,
    ) -> Self {
        let mut completion = Self::from_pair(pair);
        completion.event_error = event_error;
        completion
    }
}

/// The diff an edit or write would make, for its approval to show.
fn file_change_preview_text(
    request: &tool_types::ToolRequest,
    cwd: &Path,
    workspace: Option<&Path>,
    protected: &orca_tools::ProtectedMetadata,
) -> Option<String> {
    let preview = match request.name {
        tool_types::ToolName::Edit => {
            orca_tools::edit::preview_in_workspace(request, cwd, workspace, protected)
        }
        tool_types::ToolName::WriteFile => {
            orca_tools::write_file::preview_in_workspace(request, cwd, workspace, protected)
        }
        _ => None,
    }?;
    match preview {
        tool_types::FileChangePreview::UnifiedDiff { text, .. } => Some(text),
        tool_types::FileChangePreview::Omitted { .. }
        | tool_types::FileChangePreview::Patch { .. } => None,
    }
}

pub(crate) fn policy_for_tool_execution(config: &RunConfig) -> ApprovalPolicy {
    ApprovalPolicy::new(config.approval_mode).with_permission_rules(config.permission_rules.clone())
}

impl<'a> ToolExecutionContext<'a> {
    pub(crate) fn new(
        cwd: &'a Path,
        subagent_depth: u32,
        emit_deltas: bool,
        policy: &'a ApprovalPolicy,
    ) -> Self {
        Self {
            cwd,
            subagent_depth,
            emit_deltas,
            goal_mode: false,
            headless: false,
            policy,
            instructions: None,
            memory: None,
            mcp_registry: None,
            hooks: None,
            cost_tracker: None,
            cancel: None,
            steer_handle: None,
            task_registry: None,
            background_workflows: None,
            workflow_ipc: None,
            permission_overlay: None,
            approval_handler: None,
            resolved_computer_approval: None,
            permission_handler: None,
            permission_handler_owned: None,
            user_input_handler: None,
            mcp_elicitation_handler: None,
            provider_response_ingress: None,
            workflow_lifecycle_ingress: None,
            wait_for_background_workflows: true,
            extension_registry: None,
            extension_stores: None,
            goal_runtime: None,
            goal_turn: None,
            root_task_id: None,
            task_id: None,
            child_budget: None,
            parent_conversation: None,
        }
    }

    pub(crate) fn with_child_budget(
        mut self,
        child_budget: Option<orca_core::budget::BudgetSpec>,
    ) -> Self {
        self.child_budget = child_budget;
        self
    }

    pub(crate) fn with_parent_conversation(
        mut self,
        conversation: &'a orca_core::conversation::Conversation,
    ) -> Self {
        self.parent_conversation = Some(conversation);
        self
    }

    pub(crate) fn with_steer_handle(
        mut self,
        steer_handle: Option<&'a crate::lifecycle::ThreadSteerHandle>,
    ) -> Self {
        self.steer_handle = steer_handle;
        self
    }

    pub(crate) fn with_headless(mut self, headless: bool) -> Self {
        self.headless = headless;
        self
    }

    pub(crate) fn with_goal_mode(mut self, goal_mode: bool) -> Self {
        self.goal_mode = goal_mode;
        self
    }

    pub(crate) fn with_task_id(mut self, task_id: Option<&'a str>) -> Self {
        self.task_id = task_id;
        self
    }

    pub(crate) fn with_root_task_id(mut self, root_task_id: Option<&'a str>) -> Self {
        self.root_task_id = root_task_id;
        self
    }

    pub(crate) fn with_services(
        mut self,
        instructions: &'a ProjectInstructions,
        memory: &'a MemoryBlock,
        mcp_registry: &'a McpRegistry,
        hooks: &'a HookRunner,
    ) -> Self {
        self.instructions = Some(instructions);
        self.memory = Some(memory);
        self.mcp_registry = Some(mcp_registry);
        self.hooks = Some(hooks);
        self
    }

    pub(crate) fn with_permission_overlay(
        mut self,
        permission_overlay: &'a mut TurnPermissionOverlay,
    ) -> Self {
        self.permission_overlay = Some(permission_overlay);
        self
    }

    pub(crate) fn with_permission_handler(
        mut self,
        permission_handler: Option<&'a (dyn RuntimePermissionRequestHandler + Send + Sync)>,
    ) -> Self {
        self.permission_handler = permission_handler;
        self
    }

    pub(crate) fn with_owned_permission_handler(
        mut self,
        permission_handler: Option<Arc<dyn RuntimePermissionRequestHandler + Send + Sync>>,
    ) -> Self {
        self.permission_handler_owned = permission_handler;
        self
    }

    pub(crate) fn with_approval_handler(
        mut self,
        approval_handler: Option<&'a (dyn RuntimeApprovalHandler + Send + Sync)>,
    ) -> Self {
        self.approval_handler = approval_handler;
        self
    }

    pub(crate) fn with_user_input_handler(
        mut self,
        user_input_handler: Option<&'a dyn RuntimeUserInputHandler>,
    ) -> Self {
        self.user_input_handler = user_input_handler;
        self
    }

    pub(crate) fn with_mcp_elicitation_handler(
        mut self,
        mcp_elicitation_handler: Option<&'a (dyn McpElicitationHandler + Send + Sync)>,
    ) -> Self {
        self.mcp_elicitation_handler = mcp_elicitation_handler;
        self
    }

    pub(crate) fn with_provider_response_ingress(
        mut self,
        provider_response_ingress: Option<&'a dyn RuntimeProviderResponseIngress>,
    ) -> Self {
        self.provider_response_ingress = provider_response_ingress;
        self
    }

    pub(crate) fn with_workflow_lifecycle(
        mut self,
        ingress: Option<&'a dyn RuntimeWorkflowLifecycleIngress>,
        wait_for_background_workflows: bool,
    ) -> Self {
        self.workflow_lifecycle_ingress = ingress;
        self.wait_for_background_workflows = wait_for_background_workflows;
        self
    }

    pub(crate) fn with_extensions(
        mut self,
        extension_registry: &'a ExtensionRegistry,
        extension_stores: RuntimeExtensionStores<'a>,
    ) -> Self {
        self.extension_registry = Some(extension_registry);
        self.extension_stores = Some(extension_stores);
        self
    }

    pub(crate) fn with_goal_runtime_binding(mut self, binding: GoalRuntimeBinding) -> Self {
        self.goal_runtime = Some(binding.handle);
        self.goal_turn = binding.turn;
        self
    }

    pub(crate) fn with_runtime(
        mut self,
        cost_tracker: &'a mut CostTracker,
        cancel: &'a CancelToken,
        task_registry: &'a TaskRegistry,
        background_workflows: &'a mut Vec<BackgroundWorkflowRun>,
        workflow_ipc: Option<&'a WorkflowIpcContext>,
    ) -> Self {
        self.cost_tracker = Some(cost_tracker);
        self.cancel = Some(cancel);
        self.task_registry = Some(task_registry);
        self.background_workflows = Some(background_workflows);
        self.workflow_ipc = workflow_ipc;
        self
    }

    #[cfg(test)]
    pub(crate) fn cwd(&self) -> &'a Path {
        self.cwd
    }

    #[cfg(test)]
    pub(crate) fn subagent_depth(&self) -> u32 {
        self.subagent_depth
    }

    #[cfg(test)]
    pub(crate) fn emit_deltas(&self) -> bool {
        self.emit_deltas
    }

    #[cfg(test)]
    pub(crate) fn policy(&self) -> &'a ApprovalPolicy {
        self.policy
    }

    #[cfg(test)]
    pub(crate) fn instructions(&self) -> &'a ProjectInstructions {
        self.instructions.expect("tool execution instructions")
    }

    #[cfg(test)]
    pub(crate) fn memory(&self) -> &'a MemoryBlock {
        self.memory.expect("tool execution memory")
    }

    #[cfg(test)]
    pub(crate) fn mcp_registry(&self) -> &'a McpRegistry {
        self.mcp_registry.expect("tool execution mcp registry")
    }

    #[cfg(test)]
    pub(crate) fn hooks(&self) -> &'a HookRunner {
        self.hooks.expect("tool execution hooks")
    }

    #[cfg(test)]
    pub(crate) fn cost_tracker(&self) -> &CostTracker {
        self.cost_tracker
            .as_deref()
            .expect("tool execution cost tracker")
    }

    #[cfg(test)]
    pub(crate) fn cancel(&self) -> &'a CancelToken {
        self.cancel.expect("tool execution cancel token")
    }

    #[cfg(test)]
    pub(crate) fn task_registry(&self) -> &'a TaskRegistry {
        self.task_registry.expect("tool execution task registry")
    }

    #[cfg(test)]
    pub(crate) fn background_workflow_count(&self) -> usize {
        self.background_workflows
            .as_deref()
            .expect("tool execution background workflows")
            .len()
    }

    #[cfg(test)]
    pub(crate) fn workflow_ipc(&self) -> Option<&'a WorkflowIpcContext> {
        self.workflow_ipc
    }
}

pub(crate) fn execute_tool_with_approval<W: io::Write>(
    config: &RunConfig,
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    tool_request: &tool_types::ToolRequest,
    context: ToolExecutionContext<'_>,
    subagent_child_executor: ChildAgentExecutor<io::Sink>,
    workflow_child_executor: ChildAgentExecutor<SharedEventBuffer>,
) -> io::Result<ToolExecutionCompletion> {
    let mut actor = ToolExecutionActor::new(events.run_id().to_string());
    actor.execute_with_event_error(
        config,
        events,
        sink,
        tool_request,
        context,
        subagent_child_executor,
        workflow_child_executor,
        false,
        None,
        false,
    )
}

/// Function intent contract:
///
/// - Input: one validated durable `BeforeInvocation` intent, the matching
///   recovered execution fingerprint, an approved interaction receipt, and
///   complete thread/runtime dependencies.
/// - Output: executes through the normal hooks, router, permission handling,
///   lifecycle, and tool backends without repeating approval, then settles the
///   result through the supplied historical committer.
/// - Errors: fails closed for fingerprint/checkpoint/receipt mismatches, an
///   existing durable start receipt, start-commit failure, or historical
///   result-commit failure.
/// - State changes and external calls: no hook or router dispatch occurs until
///   the committer returns authority derived from durable
///   `commit_tool_invocation_started`; this function creates no live operation.
pub(crate) fn execute_recovered_tool_intent<W, C>(
    config: &RunConfig,
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    intent: &ToolInvocationIntent,
    authorization: RecoveredToolInvocationAuthorization<'_>,
    dependencies: RecoveredToolExecutionDependencies<'_>,
    subagent_child_executor: ChildAgentExecutor<io::Sink>,
    workflow_child_executor: ChildAgentExecutor<SharedEventBuffer>,
    committer: &mut C,
) -> io::Result<ToolExecutionCompletion>
where
    W: io::Write,
    C: RecoveredToolInvocationCommitter,
{
    validate_recovered_tool_authorization(intent, &authorization)?;
    let tool_request = runtime_tool_request_from_intent(intent)?;
    let mut historical_authority = None;
    let mut commit_started = |execution_request: &tool_types::ToolRequest| {
        if execution_request.id != intent.invocation_id().as_str() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "recovered tool dispatch changed its stable invocation identity",
            ));
        }
        historical_authority =
            Some(committer.commit_tool_invocation_started(authorization.fence, intent)?);
        Ok(())
    };
    let mut actor = ToolExecutionActor::new(events.run_id().to_string());
    let mut context = dependencies.into_context();
    context.resolved_computer_approval = intent.computer_approval();
    let mut completion = actor.execute_with_event_error(
        config,
        events,
        sink,
        &tool_request,
        context,
        subagent_child_executor,
        workflow_child_executor,
        true,
        Some(&mut commit_started),
        true,
    )?;
    let authority = historical_authority.as_ref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            completion
                .result
                .error
                .as_deref()
                .unwrap_or("recovered tool dispatch completed without durable start authority"),
        )
    })?;
    completion.result.record_invocation_started();
    committer.commit_historical_tool_result(authority, &completion.result)?;
    Ok(completion)
}

struct RecoveredPermissionResponseHandler {
    invocation_id: String,
    requested_permissions: crate::protocol::RequestPermissionProfile,
    response: crate::runtime_permission::RuntimePermissionResponse,
    consumed: AtomicBool,
}

impl RuntimePermissionRequestHandler for RecoveredPermissionResponseHandler {
    fn request_permissions(
        &self,
        request: &crate::runtime_permission::RuntimePermissionRequest,
    ) -> io::Result<crate::runtime_permission::RuntimePermissionResponse> {
        if request.id != self.invocation_id || request.permissions != self.requested_permissions {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "recovered tool requested permissions outside its durable retry intent",
            ));
        }
        if self
            .consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "recovered tool already consumed its durable permission response",
            ));
        }
        Ok(self.response.clone())
    }
}

/// Function intent contract:
///
/// - Input: one validated durable `PreSideEffect` permission intent, the
///   matching recovered execution fingerprint, an allowed permission receipt
///   and response, and complete thread/runtime dependencies.
/// - Output: restores the captured permission overlay and re-dispatches the
///   exact stable tool once, consuming only the durable permission answer.
/// - Errors: fails closed for checkpoint, fingerprint, permission, receipt,
///   identity, existing-start, start-commit, or historical-result mismatch.
/// - State changes and external calls: the durable `InvocationStarted` commit
///   completes before hooks/router/tool execution; the recovered permission
///   handler cannot authorize a different request or a second permission set.
pub(crate) fn execute_recovered_permission_retry_intent<W, C>(
    config: &RunConfig,
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    intent: &PermissionRetryIntent,
    authorization: RecoveredPermissionRetryAuthorization<'_>,
    dependencies: RecoveredToolExecutionDependencies<'_>,
    subagent_child_executor: ChildAgentExecutor<io::Sink>,
    workflow_child_executor: ChildAgentExecutor<SharedEventBuffer>,
    committer: &mut C,
) -> io::Result<ToolExecutionCompletion>
where
    W: io::Write,
    C: RecoveredToolInvocationCommitter,
{
    validate_recovered_permission_retry_authorization(intent, &authorization)?;
    let permission_handler = RecoveredPermissionResponseHandler {
        invocation_id: intent.invocation_id().as_str().to_string(),
        requested_permissions: runtime_permission_profile_from_surface(
            intent.requested_permissions(),
        ),
        response: authorization.permission_response.clone(),
        consumed: AtomicBool::new(false),
    };
    let tool_intent =
        ToolInvocationIntent::before_invocation(intent.tool().clone(), intent.authority().clone());
    let tool_request = runtime_tool_request_from_surface(intent.tool(), intent.invocation_id())?;
    let mut historical_authority = None;
    let mut commit_started = |execution_request: &tool_types::ToolRequest| {
        if execution_request.id != intent.invocation_id().as_str() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "recovered permission retry changed its stable invocation identity",
            ));
        }
        historical_authority =
            Some(committer.commit_tool_invocation_started(authorization.fence, &tool_intent)?);
        Ok(())
    };
    let mut actor = ToolExecutionActor::new(events.run_id().to_string());
    let mut completion = actor.execute_with_event_error(
        config,
        events,
        sink,
        &tool_request,
        dependencies.into_context_with_permission_handler(Some(&permission_handler)),
        subagent_child_executor,
        workflow_child_executor,
        true,
        Some(&mut commit_started),
        true,
    )?;
    let authority = historical_authority.as_ref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "recovered permission retry completed without durable start authority",
        )
    })?;
    completion.result.record_invocation_started();
    committer.commit_historical_tool_result(authority, &completion.result)?;
    Ok(completion)
}

fn validate_recovered_permission_retry_authorization(
    intent: &PermissionRetryIntent,
    authorization: &RecoveredPermissionRetryAuthorization<'_>,
) -> io::Result<()> {
    if authorization.expected_execution_context_fingerprint
        != authorization.observed_execution_context_fingerprint
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "recovered permission execution-context fingerprint does not match",
        ));
    }
    if intent.checkpoint() != PermissionRetryCheckpoint::PreSideEffect {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "recovered permission intent is not at PreSideEffect",
        ));
    }
    if authorization.existing_started_receipt.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "recovered permission retry already has a durable start receipt",
        ));
    }
    if authorization.permission_response.decision
        != crate::protocol::PermissionResponseDecision::Allow
        || authorization.permission_receipt.kind != SurfaceInteractionKind::PermissionRequest
        || !matches!(
            authorization.permission_receipt.safe_projection,
            SurfaceInteractionSafeProjection::PermissionRequest {
                decision: crate::runtime_surface::SurfaceAllowDeny::Allow,
                ..
            }
        )
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "recovered permission retry lacks a durable allow receipt",
        ));
    }
    Ok(())
}

fn runtime_permission_profile_from_surface(
    profile: &crate::runtime_surface::SurfacePermissionProfile,
) -> crate::protocol::RequestPermissionProfile {
    let file_system = profile.file_system.as_ref().map(|permissions| {
        crate::protocol::RequestFileSystemPermissions {
            read: permissions.read.as_ref().map(|paths| {
                paths
                    .iter()
                    .map(|path| std::path::PathBuf::from(path.0.as_str()))
                    .collect()
            }),
            write: permissions.write.as_ref().map(|paths| {
                paths
                    .iter()
                    .map(|path| std::path::PathBuf::from(path.0.as_str()))
                    .collect()
            }),
            entries: None,
        }
    });
    let network =
        profile
            .network
            .as_ref()
            .map(|permissions| crate::protocol::RequestNetworkPermissions {
                enabled: permissions.enabled,
                domains: permissions
                    .domains
                    .iter()
                    .map(|(domain, access)| {
                        (
                            domain.0.as_str().to_string(),
                            match access {
                                crate::runtime_surface::SurfaceAllowDeny::Allow => {
                                    orca_core::config::PermissionProfileNetworkAccess::Allow
                                }
                                crate::runtime_surface::SurfaceAllowDeny::Deny => {
                                    orca_core::config::PermissionProfileNetworkAccess::Deny
                                }
                            },
                        )
                    })
                    .collect(),
            });
    crate::protocol::RequestPermissionProfile {
        file_system,
        network,
    }
}

fn validate_recovered_tool_authorization(
    intent: &ToolInvocationIntent,
    authorization: &RecoveredToolInvocationAuthorization<'_>,
) -> io::Result<()> {
    if authorization.expected_execution_context_fingerprint
        != authorization.observed_execution_context_fingerprint
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "recovered tool execution-context fingerprint does not match",
        ));
    }
    if intent.checkpoint() != ToolInvocationCheckpoint::BeforeInvocation {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "recovered tool intent is not at BeforeInvocation",
        ));
    }
    if authorization.existing_started_receipt.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "recovered tool invocation already has a durable start receipt",
        ));
    }
    if authorization.approval_receipt.kind != SurfaceInteractionKind::ToolApproval
        || !matches!(
            authorization.approval_receipt.safe_projection,
            SurfaceInteractionSafeProjection::ToolApproval { allowed: true }
        )
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "recovered tool invocation lacks an approved tool-interaction receipt",
        ));
    }
    Ok(())
}

fn runtime_tool_request_from_intent(
    intent: &ToolInvocationIntent,
) -> io::Result<tool_types::ToolRequest> {
    runtime_tool_request_from_surface(intent.request(), intent.invocation_id())
}

fn runtime_tool_request_from_surface(
    request: &SurfaceToolRequest,
    invocation_id: &crate::runtime_surface::SurfaceToolCallId,
) -> io::Result<tool_types::ToolRequest> {
    if invocation_id != &request.tool_call_id
        || request.arguments_digest != Sha256Digest::digest(request.raw_arguments.as_str())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "recovered tool intent identity or arguments digest is invalid",
        ));
    }
    let action = match request.action {
        crate::runtime_surface::SurfaceToolAction::Read => {
            orca_core::approval_types::ActionKind::Read
        }
        crate::runtime_surface::SurfaceToolAction::Write => {
            orca_core::approval_types::ActionKind::Write
        }
        crate::runtime_surface::SurfaceToolAction::Network => {
            orca_core::approval_types::ActionKind::Network
        }
        crate::runtime_surface::SurfaceToolAction::Agent => {
            orca_core::approval_types::ActionKind::Agent
        }
        crate::runtime_surface::SurfaceToolAction::Shell => {
            orca_core::approval_types::ActionKind::Shell
        }
        crate::runtime_surface::SurfaceToolAction::Computer => {
            orca_core::approval_types::ActionKind::Computer
        }
    };
    Ok(tool_types::ToolRequest {
        id: request.tool_call_id.as_str().to_string(),
        name: tool_types::ToolName::plain(request.name.as_str()),
        action,
        target: request
            .target
            .as_ref()
            .map(|target| target.as_str().to_string()),
        raw_arguments: Some(request.raw_arguments.as_str().to_string()),
    })
}

impl ToolExecutionActor {
    pub(crate) fn new(run_id: impl Into<String>) -> Self {
        Self {
            runtime: RuntimeToolActorContext::new(run_id),
        }
    }

    #[cfg(test)]
    pub(crate) fn active_task(&self) -> Option<&crate::lifecycle::RuntimeTaskLifecycle> {
        self.runtime.active_task()
    }

    fn run_pre_tool_hook(
        &mut self,
        hooks: &HookRunner,
        cwd: &str,
        request: &tool_types::ToolRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<HookOutcome, tool_types::ToolResult> {
        self.runtime
            .run_pre_tool_hook_with_cancel(hooks, cwd, request, cancel)
    }

    fn run_post_tool_hook(
        &mut self,
        hooks: &HookRunner,
        cwd: &str,
        request: &tool_types::ToolRequest,
        result: &tool_types::ToolResult,
        cancel: Option<&CancelToken>,
    ) -> Option<String> {
        self.runtime
            .run_post_tool_hook_with_cancel(hooks, cwd, request, result, cancel)
    }

    #[cfg(test)]
    pub(crate) fn execute<W: io::Write>(
        &mut self,
        config: &RunConfig,
        events: &mut EventFactory,
        sink: &mut EventSink<W>,
        tool_request: &tool_types::ToolRequest,
        context: ToolExecutionContext<'_>,
        subagent_child_executor: ChildAgentExecutor<io::Sink>,
        workflow_child_executor: ChildAgentExecutor<SharedEventBuffer>,
    ) -> io::Result<(RunStatus, tool_types::ToolResult)> {
        let completion = self.execute_with_event_error(
            config,
            events,
            sink,
            tool_request,
            context,
            subagent_child_executor,
            workflow_child_executor,
            false,
            None,
            false,
        )?;
        match completion.event_error {
            Some(error) => Err(error),
            None => Ok((completion.status, completion.result)),
        }
    }

    fn execute_with_event_error<W: io::Write>(
        &mut self,
        config: &RunConfig,
        events: &mut EventFactory,
        sink: &mut EventSink<W>,
        tool_request: &tool_types::ToolRequest,
        context: ToolExecutionContext<'_>,
        subagent_child_executor: ChildAgentExecutor<io::Sink>,
        workflow_child_executor: ChildAgentExecutor<SharedEventBuffer>,
        approval_already_resolved: bool,
        mut before_dispatch: Option<&mut dyn FnMut(&tool_types::ToolRequest) -> io::Result<()>>,
        run_post_hook_without_deltas: bool,
    ) -> io::Result<ToolExecutionCompletion> {
        let ToolExecutionContext {
            cwd,
            subagent_depth,
            emit_deltas,
            goal_mode,
            headless,
            policy,
            instructions,
            memory,
            mcp_registry,
            hooks,
            cost_tracker,
            cancel,
            steer_handle,
            task_registry,
            background_workflows,
            workflow_ipc,
            permission_overlay,
            approval_handler,
            resolved_computer_approval,
            permission_handler,
            permission_handler_owned,
            user_input_handler,
            mcp_elicitation_handler,
            provider_response_ingress,
            workflow_lifecycle_ingress,
            wait_for_background_workflows,
            extension_registry,
            extension_stores,
            goal_runtime,
            goal_turn,
            root_task_id,
            task_id,
            child_budget,
            parent_conversation,
        } = context;
        let instructions = instructions.expect("tool execution instructions");
        let memory = memory.expect("tool execution memory");
        let mcp_registry = mcp_registry.expect("tool execution mcp registry");
        let hooks = hooks.expect("tool execution hooks");
        let cost_tracker = cost_tracker.expect("tool execution cost tracker");
        let cancel = cancel.expect("tool execution cancel token");
        let task_registry = task_registry.expect("tool execution task registry");
        let background_workflows =
            background_workflows.expect("tool execution background workflows");
        let permission_overlay = permission_overlay.expect("tool execution permission overlay");
        let mut invocation =
            prepare_tool_invocation(tool_request, subagent_depth, mcp_registry, config);
        let mut prepared_patch = None;
        let rewind_turn = extension_stores
            .and_then(|stores| stores.thread_store().get::<crate::rewind::RewindTurn>());
        let failure = match validate_tool_invocation(&invocation, mcp_registry, config) {
            Err(error) => {
                let mut result = error.into_result();
                if invocation.effective.name == tool_types::ToolName::Computer
                    && let Some(stores) = extension_stores
                {
                    crate::computer_use::budget::FailureBudget::for_turn(stores.turn_store())
                        .note_invalid_call(
                            invocation.effective.raw_arguments.as_deref(),
                            &mut result,
                        );
                }
                Some(result)
            }
            Ok(()) if invocation.effective.name == tool_types::ToolName::Computer => {
                let thread_store = extension_stores
                    .map(|stores| stores.thread_store())
                    .unwrap_or(&self.runtime.thread_extensions);
                let existing_service =
                    thread_store.get::<crate::computer_use::ComputerUseService>();
                crate::computer_use::prepare::ensure_visible(
                    config,
                    subagent_depth,
                    existing_service.as_deref(),
                )
                .and_then(|()| crate::computer_use::service(thread_store, cwd, config))
                .and_then(|service| {
                    // The same turn store execution uses, so prepare and
                    // execution share the turn's budget and window snapshot.
                    let turn_store = extension_stores
                        .map(|stores| stores.turn_store())
                        .unwrap_or(&self.runtime.turn_extensions);
                    crate::computer_use::prepare::prepare_invocation_in_turn(
                        &mut invocation,
                        config,
                        &service,
                        Some(&crate::computer_use::turn::TurnScope::for_turn(turn_store)),
                    )
                })
                .and_then(|()| {
                    if approval_already_resolved
                        && !resolved_computer_approval.is_some_and(|approved| {
                            Some(approved.action) == invocation.action
                                && approved.target == invocation.effective.target
                        })
                    {
                        return Err("The computer app or field changed since approval; try again to request a new approval.".into());
                    }
                    Ok(())
                })
                .err()
                .map(|error| tool_types::ToolResult::failed_before_start(tool_request, error, None))
            }
            Ok(()) if invocation.effective.name == tool_types::ToolName::ApplyPatch => {
                let prepare = || -> Result<_, String> {
                    if approval_already_resolved {
                        return Err("the prepared patch is no longer available; submit the patch again for approval".into());
                    }
                    let patch = orca_tools::apply_patch::prepare_in_workspace(
                        &invocation.effective,
                        cwd,
                        config.tools.workspace_read_root.as_deref(),
                        &crate::server::protected_metadata_for_writes(
                            config,
                            cwd,
                            permission_overlay.metadata_writable_directories(),
                        ),
                        || cancel.is_cancelled(),
                    )
                    .map_err(|error| format!("patch preflight failed: {error}"))?;
                    if !matches!(
                        config.history_mode,
                        orca_core::config::HistoryMode::Disabled
                    ) {
                        crate::rewind::validate_patch_paths(&patch)?;
                    }
                    Ok(patch)
                };
                match prepare() {
                    Ok(patch) => {
                        invocation.effective.target =
                            Some(patch.approval_targets().collect::<Vec<_>>().join(", "));
                        prepared_patch = Some(std::sync::Arc::new(patch));
                        None
                    }
                    Err(error) => Some(tool_types::ToolResult::failed_before_start(
                        tool_request,
                        error,
                        None,
                    )),
                }
            }
            Ok(()) => None,
        };
        let event_request = tool_types::ToolRequest {
            target: invocation.effective.target.clone(),
            ..tool_request.clone()
        };
        if let Some(result) = failure {
            let mut event_error = None;
            if emit_deltas {
                retain_first_io_error(
                    &mut event_error,
                    emit_tool_call_requested(
                        events,
                        sink,
                        &event_request,
                        Some(mcp_registry),
                        config,
                    ),
                );
            }
            retain_first_io_error(
                &mut event_error,
                publish_tool_call_completed(
                    events,
                    sink,
                    tool_request,
                    &result,
                    emit_deltas,
                    provider_response_ingress,
                ),
            );
            return Ok(ToolExecutionCompletion::from_pair_with_event_error(
                (RunStatus::Failed, result),
                event_error,
            ));
        }

        // What a bash call does that cannot be undone, and the files it
        // deletes inside the workspace, checked before it is approved.
        let shell_check = crate::irreversible_command::check_shell_call(
            config,
            cwd,
            &invocation.effective,
            rewind_turn
                .as_deref()
                .map(crate::rewind::RewindTurn::root)
                .as_deref(),
        )
        .unwrap_or_default();

        let approval_bound_request = if approval_already_resolved {
            Some(invocation.effective.clone())
        } else {
            approval_request_for_invocation(&invocation)
                .filter(|approval| {
                    agent_common::requires_approval(approval.action)
                        || mcp_definition_change(Some(mcp_registry), &invocation).is_some()
                })
                .map(|_| invocation.effective.clone())
        };

        if !approval_already_resolved {
            let approval_execution = self.handle_approval(ToolApprovalGateContext {
                config,
                cwd,
                events,
                sink,
                tool_request,
                invocation: &invocation,
                prepared_patch: prepared_patch.as_deref(),
                turn_store: extension_stores.map(|stores| stores.turn_store()),
                policy,
                permission_overlay,
                approval_handler,
                mcp_registry: Some(mcp_registry),
                cancel,
                emit_deltas,
                provider_response_ingress,
                irreversible: &shell_check.irreversible,
            });
            match (approval_execution.outcome, approval_execution.event_error) {
                (Some(outcome), event_error) => {
                    return Ok(ToolExecutionCompletion::from_pair_with_event_error(
                        outcome,
                        event_error,
                    ));
                }
                (None, Some(error)) => {
                    let result = tool_types::ToolResult::failed_before_start(
                        tool_request,
                        format!(
                            "tool dispatch stopped because approval event delivery failed: {error}"
                        ),
                        None,
                    );
                    let mut event_error = Some(error);
                    if emit_deltas {
                        retain_first_io_error(
                            &mut event_error,
                            emit_tool_call_requested(
                                events,
                                sink,
                                &event_request,
                                Some(mcp_registry),
                                config,
                            ),
                        );
                    }
                    retain_first_io_error(
                        &mut event_error,
                        publish_tool_call_completed(
                            events,
                            sink,
                            tool_request,
                            &result,
                            emit_deltas,
                            provider_response_ingress,
                        ),
                    );
                    return Ok(ToolExecutionCompletion::from_pair_with_event_error(
                        (RunStatus::Failed, result),
                        event_error,
                    ));
                }
                (None, None) => {}
            }
        }

        if emit_deltas {
            let mut event_error = None;
            retain_first_io_error(
                &mut event_error,
                emit_tool_call_requested(events, sink, &event_request, Some(mcp_registry), config),
            );
            if event_error.is_some() {
                let result = tool_types::ToolResult::failed_before_start(
                    tool_request,
                    format!(
                        "tool dispatch stopped because its requested event could not be delivered: {}",
                        event_error.as_ref().expect("requested event error")
                    ),
                    None,
                );
                retain_first_io_error(
                    &mut event_error,
                    publish_tool_call_completed(
                        events,
                        sink,
                        tool_request,
                        &result,
                        emit_deltas,
                        provider_response_ingress,
                    ),
                );
                return Ok(ToolExecutionCompletion::from_pair_with_event_error(
                    (RunStatus::Failed, result),
                    event_error,
                ));
            }
        }
        if let Some(commit_started) = before_dispatch.as_mut() {
            commit_started(tool_request)?;
        }
        let cwd_display = cwd.display().to_string();
        let hook_execution = self.apply_pre_tool_hook(
            config,
            events,
            sink,
            tool_request,
            invocation,
            hooks,
            &cwd_display,
            mcp_registry,
            emit_deltas,
            provider_response_ingress,
            Some(cancel),
        );
        let mut invocation = match hook_execution.outcome {
            Ok(invocation) => invocation,
            Err(outcome) => {
                return Ok(ToolExecutionCompletion::from_pair_with_event_error(
                    outcome,
                    hook_execution.event_error,
                ));
            }
        };
        if prepared_patch.is_some()
            && invocation.effective.name == tool_types::ToolName::ApplyPatch
            && approval_bound_request.as_ref().is_some_and(|approved| {
                approved.raw_arguments == invocation.effective.raw_arguments
            })
        {
            invocation.effective.target = approval_bound_request
                .as_ref()
                .and_then(|approved| approved.target.clone());
        }
        if approval_bound_request.as_ref().is_some_and(|approved| {
            approved.id != invocation.effective.id
                || approved.name.as_str() != invocation.effective.name.as_str()
                || approved.action != invocation.effective.action
                || approved.target != invocation.effective.target
                || approved.raw_arguments != invocation.effective.raw_arguments
        }) {
            let result = tool_types::ToolResult::failed_before_start(
                tool_request,
                "pre-tool hook changed an approval-relevant request after its authority was evaluated",
                None,
            );
            let mut event_error = hook_execution.event_error;
            retain_first_io_error(
                &mut event_error,
                publish_tool_call_completed(
                    events,
                    sink,
                    tool_request,
                    &result,
                    emit_deltas,
                    provider_response_ingress,
                ),
            );
            return Ok(ToolExecutionCompletion::from_pair_with_event_error(
                (RunStatus::Failed, result),
                event_error,
            ));
        }
        let execution_request = &invocation.effective;
        let patch_capture = match (rewind_turn.as_deref(), prepared_patch.as_deref()) {
            (Some(turn), Some(patch)) => match turn.prepare_patch_capture(patch) {
                Ok(capture) => Some(capture),
                Err(error) => {
                    let result = tool_types::ToolResult::failed_before_start(
                        execution_request,
                        format!("could not capture patch for rewind: {error}"),
                        None,
                    );
                    let event_error = publish_tool_call_completed(
                        events,
                        sink,
                        execution_request,
                        &result,
                        emit_deltas,
                        provider_response_ingress,
                    )
                    .err();
                    return Ok(ToolExecutionCompletion::from_pair_with_event_error(
                        (RunStatus::Failed, result),
                        event_error,
                    ));
                }
            },
            _ => None,
        };
        // An approved deletion inside the workspace: keep a copy of what it
        // removes in this turn's checkpoint first.
        if let (Some(turn), Some(copy)) = (rewind_turn.as_deref(), &shell_check.deletion_copy)
            && let Err(error) = turn.keep_deletion_copy(copy)
        {
            let result = tool_types::ToolResult::failed_before_start(
                execution_request,
                format!("could not keep a copy of the deleted files for rewind: {error}"),
                None,
            );
            let event_error = publish_tool_call_completed(
                events,
                sink,
                execution_request,
                &result,
                emit_deltas,
                provider_response_ingress,
            )
            .err();
            return Ok(ToolExecutionCompletion::from_pair_with_event_error(
                (RunStatus::Failed, result),
                event_error,
            ));
        }
        if let (Some(registry), Some(extension_stores)) = (extension_registry, extension_stores) {
            registry.on_tool_start(ToolStartInput {
                thread_store: extension_stores.thread_store(),
                turn_store: extension_stores.turn_store(),
                tool_name: execution_request.name.as_str(),
                call_id: &execution_request.id,
            });
        }
        // Capture file pre-images before dispatch. The turn records capture
        // failures as limitations while the tool continues.
        if prepared_patch.is_none()
            && let Some(turn) = rewind_turn.as_deref()
        {
            turn.capture_pre_image(cwd, execution_request);
        }
        let mut dispatch_event_error = None;
        let dispatch = match RuntimeToolRouter::new(&mut self.runtime).dispatch(
            RuntimeToolInvocationContext {
                schedule_approval: approval_handler.map(|handler| (tool_request, handler)),
                config,
                cwd,
                events,
                sink,
                execution_request,
                parent_conversation,
                prepared_patch,
                goal_mode,
                headless,
                subagent_depth,
                instructions,
                memory,
                mcp_registry,
                hooks,
                emit_deltas,
                cost_tracker,
                cancel,
                steer_handle,
                task_registry,
                background_workflows,
                workflow_ipc,
                permission_overlay,
                permission_handler,
                permission_handler_owned,
                user_input_handler,
                mcp_elicitation_handler,
                extension_stores,
                goal_runtime,
                goal_turn,
                event_error: &mut dispatch_event_error,
                subagent_child_executor,
                workflow_child_executor,
                workflow_lifecycle_ingress,
                tool_output_ingress: provider_response_ingress,
                wait_for_background_workflows,
                root_task_id,
                task_id,
                child_budget,
            },
        ) {
            Ok(output) => output,
            Err(error) => RuntimeToolDispatchOutput {
                result: tool_types::ToolResult::indeterminate(
                    execution_request,
                    format!(
                        "Tool invocation outcome is indeterminate after an execution I/O error: {error}. Inspect external state before retrying."
                    ),
                ),
                disposition: RuntimeToolTurnDisposition::ContinueModel,
                status: None,
                child_budget_usage: None,
            },
        };
        let result = dispatch.result;
        if let (Some(turn), Some(capture)) = (rewind_turn.as_deref(), patch_capture) {
            turn.record_patch_effects(capture, &result.file_effects);
        }
        let write_applied = match execution_request.name {
            tool_types::ToolName::Edit | tool_types::ToolName::WriteFile => {
                result.kind == tool_types::ToolResultKind::Success
            }
            tool_types::ToolName::ApplyPatch => !result.file_effects.is_empty(),
            _ => false,
        };
        if write_applied
            && let Some(task_id) = root_task_id
            && let Err(error) = task_registry.record_applied_write(task_id)
        {
            retain_first_io_error(&mut dispatch_event_error, Err(io::Error::other(error)));
        }
        let status = dispatch.status;
        // The subagent child's budget receipt rides to the turn settlement
        // point so the parent operation merges exactly what the child spent.
        let child_budget_usage = dispatch.child_budget_usage;
        if let (Some(registry), Some(extension_stores)) = (extension_registry, extension_stores) {
            registry.on_tool_finish(ToolFinishInput {
                thread_store: extension_stores.thread_store(),
                turn_store: extension_stores.turn_store(),
                tool_name: execution_request.name.as_str(),
                call_id: &execution_request.id,
                outcome: tool_call_outcome_for_result(&result),
            });
        }
        let mut completion = self.finish_tool_result(
            events,
            sink,
            execution_request,
            &result,
            hooks,
            &cwd_display,
            emit_deltas,
            provider_response_ingress,
            Some(cancel),
            child_budget_usage,
            run_post_hook_without_deltas,
        );
        if !completion
            .event_error
            .as_ref()
            .is_some_and(is_semantic_commit_failure)
            && dispatch_event_error.is_some()
        {
            completion.event_error = dispatch_event_error;
        }
        completion.disposition = dispatch.disposition;
        if let Some(status) = status {
            completion.status = status;
        }
        Ok(completion)
    }

    pub(crate) fn handle_approval<W: io::Write>(
        &mut self,
        context: ToolApprovalGateContext<'_, W>,
    ) -> ApprovalGateExecution {
        let ToolApprovalGateContext {
            config,
            cwd,
            events,
            sink,
            tool_request,
            invocation,
            prepared_patch,
            turn_store,
            policy,
            permission_overlay,
            approval_handler,
            mcp_registry,
            cancel,
            emit_deltas,
            provider_response_ingress,
            irreversible,
        } = context;

        let event_request = tool_types::ToolRequest {
            action: invocation.action.unwrap_or(invocation.effective.action),
            target: invocation.effective.target.clone(),
            ..tool_request.clone()
        };

        // A deny rule holds for a call the mode is not asked about, a read
        // included: the call is denied as a bash call a rule denies is.
        if let Some(approval) = approval_request_for_invocation(invocation)
            && !crate::deny_rules::gate_asks_the_policy(&invocation.effective.name, approval.action)
            && mcp_definition_change(mcp_registry, invocation).is_none()
            && let Some(resolution) = crate::deny_rules::deny_rule_refusal(
                policy,
                config,
                cwd,
                &approval,
                &invocation.effective,
            )
        {
            let mut event_error = None;
            if emit_deltas {
                retain_first_io_error(
                    &mut event_error,
                    sink.emit(events.approval_requested(&approval)),
                );
                retain_first_io_error(
                    &mut event_error,
                    sink.emit(events.approval_resolved(&resolution)),
                );
            }
            let result = tool_types::ToolResult::denied(&invocation.effective, resolution.reason);
            return finish_approval_gate_terminal(
                events,
                sink,
                &event_request,
                emit_deltas,
                provider_response_ingress,
                event_error,
                RunStatus::ApprovalRequired,
                result,
            );
        }
        if tool_request.name == tool_types::ToolName::RequestPermissions
            || invocation.effective.name == tool_types::ToolName::Schedule
        {
            return ApprovalGateExecution::default();
        }

        if let Some(parked) = permission_overlay.preapproved_kind_of(&invocation.effective.id)
            && !parked_call_is_still_the_call_allowed(
                mcp_registry,
                invocation.effective.name.as_str(),
                parked,
            )
        {
            permission_overlay.withhold_preapproval();
        }
        let mut definition_change = mcp_definition_change(mcp_registry, invocation);
        if let Some(mut approval) = approval_request_for_invocation(invocation)
            && (agent_common::requires_approval(approval.action) || definition_change.is_some())
        {
            let described = approval.description.clone();
            if let Some(change) = &definition_change {
                show_mcp_definition_change(&mut approval, &described, change);
            }
            let targets: Vec<_> = prepared_patch
                .into_iter()
                .flat_map(|patch| patch.approval_targets())
                .collect();
            let gate = RuntimeToolApprovalPolicy::new(policy, permission_overlay)
                .with_changed_mcp_definition(definition_change.is_some())
                .with_target_names(crate::deny_rules::gate_rule_targets(
                    config,
                    cwd,
                    &invocation.effective,
                    &targets,
                ))
                .resolve_with_targets(
                    approval.clone(),
                    &invocation.effective,
                    &targets,
                    prepared_patch,
                    irreversible,
                );
            let (approval_decision, irreversible_ask) = (gate.decision, gate.irreversible_ask);
            if matches!(approval_decision, RuntimeApprovalDecision::Ask(_))
                && let Some(patch) = prepared_patch
            {
                let targets = targets
                    .iter()
                    .map(|target| format!("{target:?}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                approval.preview = Some(format!(
                    "Workspace targets\n{targets}\n\n{}",
                    patch.preview()
                ));
            }
            let mut event_error = None;
            if emit_deltas {
                retain_first_io_error(
                    &mut event_error,
                    sink.emit(events.approval_requested(&approval)),
                );
            }

            match approval_decision {
                RuntimeApprovalDecision::Allowed(resolution) => {
                    if emit_deltas {
                        retain_first_io_error(
                            &mut event_error,
                            sink.emit(events.approval_resolved(&resolution)),
                        );
                    }
                    if event_error.is_some() {
                        return failed_approval_gate_before_start(
                            events,
                            sink,
                            &event_request,
                            emit_deltas,
                            provider_response_ingress,
                            event_error,
                            "tool dispatch stopped because approval events could not be delivered",
                        );
                    }
                }
                RuntimeApprovalDecision::Ask(_) => {
                    if approval.preview.is_none() {
                        approval.preview = file_change_preview_text(
                            &invocation.effective,
                            cwd,
                            config.tools.workspace_read_root.as_deref(),
                            &crate::server::protected_metadata_for_writes(
                                config,
                                cwd,
                                permission_overlay.metadata_writable_directories(),
                            ),
                        );
                    }
                    // A git write is approved together with the `.git` it
                    // writes, so suggest asks once; bash reads the mark. An
                    // existing grant (a permission profile, or an earlier
                    // `request_permissions` this turn) already opened this
                    // `.git` as a whole, so it gets no note and no mark here.
                    let git_metadata_write = crate::git_write_command::git_metadata_write_for_bash(
                        config,
                        cwd,
                        &invocation.effective,
                    )
                    .filter(|write| {
                        !crate::git_write_command::git_dir_writable_in_overlay(
                            permission_overlay,
                            &write.git_dir,
                        )
                    });
                    if let Some(write) = git_metadata_write.as_ref() {
                        approval.preview =
                            Some(crate::git_write_command::git_metadata_approval_note(write));
                    }
                    // Why the call cannot be undone comes first, one line
                    // per reason.
                    if !irreversible.is_empty() {
                        let notes = crate::irreversible_command::confirmation_lines(irreversible);
                        approval.preview = Some(match approval.preview.take() {
                            Some(preview) => format!("{notes}\n\n{preview}"),
                            None => notes,
                        });
                    }
                    if event_error.is_some() {
                        return failed_approval_gate_before_start(
                            events,
                            sink,
                            &event_request,
                            emit_deltas,
                            provider_response_ingress,
                            event_error,
                            "tool dispatch stopped before interactive approval because the request event could not be delivered",
                        );
                    }
                    let fallback_handler = RuntimeConfigApprovalHandler::new(config);
                    let handler: &dyn RuntimeApprovalHandler = approval_handler
                        .map(|handler| handler as &dyn RuntimeApprovalHandler)
                        .unwrap_or(&fallback_handler);
                    // A changed MCP tool, and an irreversible call no allow
                    // rule names part by part, ask only where a person can
                    // answer.
                    let mut needs_person = if definition_change.is_some() {
                        Some(NeedsPerson::ChangedMcpDefinition)
                    } else if irreversible_ask {
                        Some(NeedsPerson::IrreversibleCall)
                    } else {
                        None
                    };
                    let mut asked_again = false;
                    loop {
                        let answer = match needs_person {
                            Some(why) => handler.resolve_interactive_if_answerable(
                                &approval,
                                tool_request,
                                why,
                            ),
                            None => self.runtime.resolve_interactive_tool_approval(
                                handler,
                                &approval,
                                tool_request,
                            ),
                        };
                        let final_resolution = match answer {
                            Ok(resolution) => resolution,
                            Err(error)
                                if error.kind() == io::ErrorKind::Interrupted
                                    || cancel.is_cancelled() =>
                            {
                                let result = tool_types::ToolResult::cancelled(
                                    tool_request,
                                    "interactive approval was interrupted",
                                    None,
                                );
                                return finish_approval_gate_terminal(
                                    events,
                                    sink,
                                    &event_request,
                                    emit_deltas,
                                    provider_response_ingress,
                                    event_error,
                                    RunStatus::Cancelled,
                                    result,
                                );
                            }
                            // Nobody can confirm the call here: it is denied,
                            // the model reads what and why, and the turn goes on.
                            Err(error)
                                if needs_person.is_some()
                                    && (crate::runtime_approval::is_nobody_to_confirm(&error)
                                        || crate::child_refusal::refused_without_asking(
                                            &error,
                                        )) =>
                            {
                                let reason = match needs_person {
                                    Some(NeedsPerson::ChangedMcpDefinition) => {
                                        changed_mcp_definition_refusal(&invocation.effective)
                                    }
                                    _ => crate::irreversible_command::denial_lines(irreversible),
                                };
                                let result = tool_types::ToolResult::denied(tool_request, reason);
                                return finish_approval_gate_terminal(
                                    events,
                                    sink,
                                    &event_request,
                                    emit_deltas,
                                    provider_response_ingress,
                                    event_error,
                                    RunStatus::Success,
                                    result,
                                );
                            }
                            // Nobody may be asked on this thread: the call is
                            // refused and the turn goes on, with the refusal as
                            // the call's result. A rule's denial is not like
                            // this: it parks the turn (`Denied`, below).
                            Err(error) if crate::child_refusal::refused_without_asking(&error) => {
                                let result =
                                    tool_types::ToolResult::denied(tool_request, error.to_string());
                                return finish_approval_gate_terminal(
                                    events,
                                    sink,
                                    &event_request,
                                    emit_deltas,
                                    provider_response_ingress,
                                    event_error,
                                    RunStatus::Success,
                                    result,
                                );
                            }
                            Err(error) => {
                                return failed_approval_gate_before_start(
                                    events,
                                    sink,
                                    &event_request,
                                    emit_deltas,
                                    provider_response_ingress,
                                    event_error,
                                    &format!(
                                        "interactive approval failed before tool dispatch: {error}"
                                    ),
                                );
                            }
                        };
                        if emit_deltas {
                            retain_first_io_error(
                                &mut event_error,
                                sink.emit(events.approval_resolved(&final_resolution)),
                            );
                        }
                        match final_resolution.decision {
                            ApprovalDecision::Deny => {
                                let kept = computer_window_denial_reason(
                                    &approval,
                                    turn_store.unwrap_or(&self.runtime.turn_extensions),
                                );
                                // Keeping a plain window refuses this call while letting
                                // the model open its own. App/password denials still stop.
                                let status = if kept.is_some() {
                                    RunStatus::Success
                                } else {
                                    RunStatus::ApprovalRequired
                                };
                                let result = tool_types::ToolResult::denied(
                                    tool_request,
                                    kept.unwrap_or(final_resolution.reason),
                                );
                                return finish_approval_gate_terminal(
                                    events,
                                    sink,
                                    &event_request,
                                    emit_deltas,
                                    provider_response_ingress,
                                    event_error,
                                    status,
                                    result,
                                );
                            }
                            ApprovalDecision::Allow if event_error.is_none() => {
                                if git_metadata_write.is_some() {
                                    permission_overlay.approve_git_metadata_write(&tool_request.id);
                                }
                                // The person saw what changed and approved the
                                // call: the definition they saw is the one they
                                // trust. A tool they were asked about while it
                                // was trusted is read again, as the server may
                                // have changed it meanwhile.
                                let changed_while_asked = match &definition_change {
                                    Some(change) => mcp_registry.is_some_and(|registry| {
                                        matches!(
                                            registry.confirm_shown_definition(
                                                invocation.effective.name.as_str(),
                                                &change.digest,
                                            ),
                                            Ok(McpDefinitionConfirmation::ChangedAgain)
                                        )
                                    }),
                                    None => {
                                        mcp_definition_change(mcp_registry, invocation).is_some()
                                    }
                                };
                                if changed_while_asked {
                                    // It changed while the person was asked:
                                    // the call does not run on a definition
                                    // they did not see. They are asked once
                                    // more, with the newer change, where a
                                    // person can confirm it; a third is not
                                    // asked.
                                    match mcp_definition_change(mcp_registry, invocation) {
                                        Some(newer) if !asked_again => {
                                            asked_again = true;
                                            show_mcp_definition_change(
                                                &mut approval,
                                                &described,
                                                &newer,
                                            );
                                            definition_change = Some(newer);
                                            needs_person = Some(NeedsPerson::ChangedMcpDefinition);
                                            if emit_deltas {
                                                retain_first_io_error(
                                                    &mut event_error,
                                                    sink.emit(events.approval_requested(&approval)),
                                                );
                                            }
                                            if event_error.is_some() {
                                                return failed_approval_gate_before_start(
                                                    events,
                                                    sink,
                                                    &event_request,
                                                    emit_deltas,
                                                    provider_response_ingress,
                                                    event_error,
                                                    "tool dispatch stopped before interactive approval because the request event could not be delivered",
                                                );
                                            }
                                            continue;
                                        }
                                        _ => {
                                            let result = tool_types::ToolResult::denied(
                                                tool_request,
                                                changed_mcp_definition_refusal(
                                                    &invocation.effective,
                                                ),
                                            );
                                            return finish_approval_gate_terminal(
                                                events,
                                                sink,
                                                &event_request,
                                                emit_deltas,
                                                provider_response_ingress,
                                                event_error,
                                                RunStatus::Success,
                                                result,
                                            );
                                        }
                                    }
                                }
                                break;
                            }
                            ApprovalDecision::Allow => {
                                return failed_approval_gate_before_start(
                                    events,
                                    sink,
                                    &event_request,
                                    emit_deltas,
                                    provider_response_ingress,
                                    event_error,
                                    "tool dispatch stopped because the approval resolution event could not be delivered",
                                );
                            }
                            ApprovalDecision::Ask => {
                                return failed_approval_gate_before_start(
                                    events,
                                    sink,
                                    &event_request,
                                    emit_deltas,
                                    provider_response_ingress,
                                    event_error,
                                    "interactive approval did not resolve before tool dispatch",
                                );
                            }
                        }
                    }
                }
                RuntimeApprovalDecision::Denied { resolution, result } => {
                    if emit_deltas {
                        retain_first_io_error(
                            &mut event_error,
                            sink.emit(events.approval_resolved(&resolution)),
                        );
                    }
                    return finish_approval_gate_terminal(
                        events,
                        sink,
                        &event_request,
                        emit_deltas,
                        provider_response_ingress,
                        event_error,
                        RunStatus::ApprovalRequired,
                        result,
                    );
                }
                RuntimeApprovalDecision::NotRequired if event_error.is_none() => {}
                RuntimeApprovalDecision::NotRequired => {
                    return failed_approval_gate_before_start(
                        events,
                        sink,
                        &event_request,
                        emit_deltas,
                        provider_response_ingress,
                        event_error,
                        "tool dispatch stopped because approval events could not be delivered",
                    );
                }
            }
        }
        ApprovalGateExecution::default()
    }

    fn apply_pre_tool_hook(
        &mut self,
        config: &RunConfig,
        events: &mut EventFactory,
        sink: &mut EventSink<impl io::Write>,
        tool_request: &tool_types::ToolRequest,
        invocation: ToolInvocation,
        hooks: &HookRunner,
        cwd_display: &str,
        mcp_registry: &McpRegistry,
        emit_deltas: bool,
        provider_response_ingress: Option<&dyn RuntimeProviderResponseIngress>,
        cancel: Option<&CancelToken>,
    ) -> PreToolHookExecution {
        let mut event_error = None;
        let pre_tool_outcome =
            match self.run_pre_tool_hook(hooks, cwd_display, tool_request, cancel) {
                Ok(outcome) => outcome,
                Err(result) => {
                    retain_first_io_error(
                        &mut event_error,
                        publish_tool_call_completed(
                            events,
                            sink,
                            tool_request,
                            &result,
                            emit_deltas,
                            provider_response_ingress,
                        ),
                    );
                    let status = run_status_from_tool_status(result.status);
                    return PreToolHookExecution {
                        outcome: Err((status, result)),
                        event_error,
                    };
                }
            };
        match apply_pre_tool_outcome(invocation, &pre_tool_outcome, mcp_registry, config) {
            Ok(invocation) => PreToolHookExecution {
                outcome: Ok(invocation),
                event_error,
            },
            Err(error) => {
                let result = error.into_result();
                retain_first_io_error(
                    &mut event_error,
                    publish_tool_call_completed(
                        events,
                        sink,
                        tool_request,
                        &result,
                        emit_deltas,
                        provider_response_ingress,
                    ),
                );
                PreToolHookExecution {
                    outcome: Err((RunStatus::Failed, result)),
                    event_error,
                }
            }
        }
    }

    fn finish_tool_result(
        &mut self,
        events: &mut EventFactory,
        sink: &mut EventSink<impl io::Write>,
        execution_request: &tool_types::ToolRequest,
        result: &tool_types::ToolResult,
        hooks: &HookRunner,
        cwd_display: &str,
        emit_deltas: bool,
        provider_response_ingress: Option<&dyn RuntimeProviderResponseIngress>,
        cancel: Option<&CancelToken>,
        child_budget_usage: Option<orca_core::budget::BudgetUsage>,
        run_post_hook_without_deltas: bool,
    ) -> ToolExecutionCompletion {
        let mut event_error = None;
        retain_first_io_error(
            &mut event_error,
            publish_tool_call_completed(
                events,
                sink,
                execution_request,
                result,
                emit_deltas,
                provider_response_ingress,
            ),
        );
        if emit_deltas {
            if execution_request.name == tool_types::ToolName::UpdatePlan
                && result.status == tool_types::ToolStatus::Completed
            {
                match orca_tools::update_plan::parse_args(execution_request) {
                    Ok(update) => {
                        if let Some(ingress) = provider_response_ingress {
                            retain_first_io_error(
                                &mut event_error,
                                ingress.commit_plan_update(&update),
                            );
                        }
                        retain_first_io_error(
                            &mut event_error,
                            sink.emit(events.plan_updated(&update)),
                        );
                    }
                    Err(error) => retain_first_io_error(
                        &mut event_error,
                        sink.emit(events.error(&format!("failed to render plan update: {error}"))),
                    ),
                }
            }
        }
        if (emit_deltas || run_post_hook_without_deltas)
            && let Some(warning) =
                self.run_post_tool_hook(hooks, cwd_display, execution_request, result, cancel)
            && emit_deltas
        {
            retain_first_io_error(&mut event_error, sink.emit(events.error(&warning)));
        }

        let status = run_status_from_tool_status(result.status);

        ToolExecutionCompletion {
            status,
            result: result.clone(),
            disposition: RuntimeToolTurnDisposition::ContinueModel,
            event_error,
            child_budget_usage,
        }
    }
}

/// The preview's window title comes from this same turn snapshot; read that
/// structured source rather than parsing the escaped, human-facing preview.
fn computer_window_denial_reason(
    approval: &orca_core::approval_types::ApprovalRequest,
    turn_store: &crate::extension::ExtensionData,
) -> Option<String> {
    if approval.tool.as_deref() != Some("computer") {
        return None;
    }
    let target = orca_core::computer_apps::ComputerTarget::parse(approval.target.as_deref()?);
    let id = target.window?;
    if target.secure {
        return None;
    }
    let title = turn_store
        .get::<crate::computer_use::ownership::TurnWindows>()
        .and_then(|windows| windows.start())
        .and_then(|snapshot| {
            snapshot
                .get(&target.app)?
                .iter()
                .find(|window| window.id == id)
                .map(|window| window.title.clone())
        });
    Some(match title {
        Some(title) => orca_computer_use::messages::window_kept(&title),
        None => "The user kept their window to themselves. Leave it alone: open a new window instead (for example with key cmd+n, or launch_app with open), or ask the user.".into(),
    })
}

fn failed_approval_gate_before_start<W: io::Write>(
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    tool_request: &tool_types::ToolRequest,
    emit_deltas: bool,
    provider_response_ingress: Option<&dyn RuntimeProviderResponseIngress>,
    event_error: Option<io::Error>,
    reason: &str,
) -> ApprovalGateExecution {
    let result = tool_types::ToolResult::failed_before_start(tool_request, reason, None);
    finish_approval_gate_terminal(
        events,
        sink,
        tool_request,
        emit_deltas,
        provider_response_ingress,
        event_error,
        RunStatus::Failed,
        result,
    )
}

fn finish_approval_gate_terminal<W: io::Write>(
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    tool_request: &tool_types::ToolRequest,
    emit_deltas: bool,
    provider_response_ingress: Option<&dyn RuntimeProviderResponseIngress>,
    mut event_error: Option<io::Error>,
    status: RunStatus,
    result: tool_types::ToolResult,
) -> ApprovalGateExecution {
    if emit_deltas {
        retain_first_io_error(
            &mut event_error,
            sink.emit(RuntimeTaskActor::tool_call_requested_event_for(
                events,
                tool_request,
            )),
        );
    }
    retain_first_io_error(
        &mut event_error,
        publish_tool_call_completed(
            events,
            sink,
            tool_request,
            &result,
            emit_deltas,
            provider_response_ingress,
        ),
    );
    ApprovalGateExecution {
        outcome: Some((status, result)),
        event_error,
    }
}

fn retain_first_io_error(slot: &mut Option<io::Error>, result: io::Result<()>) {
    if let Err(error) = result
        && slot.is_none()
    {
        *slot = Some(error);
    }
}

fn tool_call_outcome_for_result(result: &tool_types::ToolResult) -> ToolCallOutcome {
    match result.status {
        tool_types::ToolStatus::Running | tool_types::ToolStatus::Completed => {
            ToolCallOutcome::Completed
        }
        tool_types::ToolStatus::Failed => ToolCallOutcome::Failed {
            started: result.terminal().started,
        },
        tool_types::ToolStatus::NotImplemented => ToolCallOutcome::Failed {
            started: tool_types::ToolInvocationStarted::No,
        },
        tool_types::ToolStatus::Denied => ToolCallOutcome::Blocked,
        tool_types::ToolStatus::Cancelled => ToolCallOutcome::Cancelled {
            started: result.terminal().started,
        },
        tool_types::ToolStatus::Indeterminate => ToolCallOutcome::Indeterminate {
            started: result.terminal().started,
        },
    }
}

fn emit_tool_call_requested(
    events: &mut EventFactory,
    sink: &mut EventSink<impl io::Write>,
    request: &tool_types::ToolRequest,
    mcp_registry: Option<&McpRegistry>,
    config: &RunConfig,
) -> io::Result<()> {
    let registry = orca_tools::registry::tool_registry_for_session(
        mcp_registry,
        &config.external_tools,
        config.tools.apply_patch,
        config.alarms,
    );
    let event =
        RuntimeTaskActor::tool_call_requested_event_with_registry_for(events, request, &registry);
    sink.emit(event)
}

fn publish_tool_call_completed(
    events: &mut EventFactory,
    sink: &mut EventSink<impl io::Write>,
    request: &tool_types::ToolRequest,
    result: &tool_types::ToolResult,
    emit_deltas: bool,
    provider_response_ingress: Option<&dyn RuntimeProviderResponseIngress>,
) -> io::Result<()> {
    if let Some(ingress) = provider_response_ingress {
        ingress
            .commit_tool_result(result)
            .map_err(semantic_commit_failure)?;
    }
    if emit_deltas {
        let event = RuntimeTaskActor::tool_call_completed_event_for(events, request, result);
        sink.emit(event)?;
    }
    Ok(())
}

/// How the definition of the MCP tool `invocation` calls differs from the
/// one the person last confirmed, while it does.
fn mcp_definition_change(
    registry: Option<&McpRegistry>,
    invocation: &ToolInvocation,
) -> Option<orca_core::config::mcp_tool_definitions::McpToolDefinitionChange> {
    match &invocation.effective.name {
        tool_types::ToolName::Mcp(name) => registry?.definition_change(name),
        _ => None,
    }
}

/// Whether the Allow given for a call parked as a `parked` call to `name`
/// still stands. An MCP tool's definition says what kind of call a call to
/// it is, a read or a write, and the definition may have changed, and the
/// change been accepted, since the call parked. The Allow was given for the
/// call as it parked, by the person or by the mode for that kind of call; a
/// call the tool makes another kind of call now goes through the approval
/// gate as any call does, which decides with what the tool is now. So does
/// a call to a tool its server does not list: what it is now is not known.
/// The gate asks this once the turn has waited for the servers to start.
/// Any other call stands: its tool does not change while it waits.
pub(crate) fn parked_call_is_still_the_call_allowed(
    registry: Option<&McpRegistry>,
    name: &str,
    parked: crate::surface::SurfaceToolAction,
) -> bool {
    if !name.starts_with("mcp__") {
        return true;
    }
    let Some(registry) = registry else {
        return false;
    };
    orca_tools::registry::tool_registry_with_mcp_and_external(Some(registry), &[])
        .resolve(name)
        .is_some_and(|resolved| {
            crate::runtime_host::surface_tool_action(resolved.spec.capabilities.action_kind())
                == parked
        })
}

/// Puts what changed in a changed MCP tool's definition on `approval`:
/// the note leads the preview, and closes the description (`described`,
/// as the call has it) for a client that shows no preview.
fn show_mcp_definition_change(
    approval: &mut orca_core::approval_types::ApprovalRequest,
    described: &str,
    change: &orca_core::config::mcp_tool_definitions::McpToolDefinitionChange,
) {
    let note = change.summary();
    approval.description = format!("{described}. {note}");
    approval.preview = Some(note);
}

/// Why a call to a changed MCP tool was refused where nobody could confirm
/// it, or changed each time the person was asked. The model reads it.
fn changed_mcp_definition_refusal(request: &tool_types::ToolRequest) -> String {
    format!(
        "Denied: the definition of {} changed since it was approved. \
         Ask the person to review it in /mcp.",
        request.name.as_str()
    )
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use orca_core::approval_rules::{PermissionRule, PermissionRules};
    use orca_core::approval_types::{
        ActionKind, ApprovalDecision, ApprovalMode, ApprovalRequest, Decision,
    };
    use orca_core::config::{
        HistoryMode, ModelRuntimeConfig, OutputFormat, ProviderKind, RunConfig, ThemeName,
        ToolConfig, WorkflowConfig,
    };
    use orca_core::event_schema::{EventFactory, RunStatus};
    use orca_core::event_sink::EventSink;
    use orca_core::hook_types::{HookConfig, HookEvent};
    use orca_core::model::ModelSelection;
    use orca_core::subagent_config::SubagentConfig;
    use orca_core::tool_types::{ToolName, ToolRequest, ToolResult, ToolStatus};
    use orca_mcp::McpRegistry;

    use super::{
        ToolApprovalGateContext, ToolExecutionActor, ToolExecutionContext,
        computer_window_denial_reason, policy_for_tool_execution, publish_tool_call_completed,
        tool_call_outcome_for_result,
    };
    use crate::agent_child::{ChildAgentRequest, ChildAgentResult, ChildAgentRuntime};
    use crate::cost::CostTracker;
    use crate::extension::{
        ExtensionData, ExtensionRegistryBuilder, RuntimeExtensionStores, ToolFinishInput,
        ToolLifecycleContributor, ToolStartInput,
    };
    use crate::hooks::HookRunner;
    use crate::instructions::ProjectInstructions;
    use crate::lifecycle::{
        RuntimeUserInputHandler, RuntimeUserInputRequest, TurnPermissionOverlay,
    };
    use crate::memory::MemoryBlock;
    use crate::model_response::RuntimeModelResponse;
    use crate::runtime_surface::RuntimeProviderResponseIngress;
    use crate::tasks::TaskRegistry;

    fn platform_hook_script(unix: impl Into<String>, windows: impl Into<String>) -> String {
        if cfg!(windows) {
            windows.into()
        } else {
            unix.into()
        }
    }

    #[derive(Debug)]
    struct RecordingSemanticIngress {
        committed: Arc<AtomicBool>,
    }

    impl RuntimeProviderResponseIngress for RecordingSemanticIngress {
        fn commit_response(&self, _response: &mut RuntimeModelResponse) -> io::Result<()> {
            Ok(())
        }

        fn commit_provider_step(
            &self,
            _identity: &orca_core::thread_item_projection::ModelResponseIdentity,
            _step: &orca_core::provider_types::ProviderStep,
        ) -> io::Result<()> {
            Ok(())
        }

        fn commit_tool_results(&self, _results: &[ToolResult]) -> io::Result<()> {
            self.committed.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    struct DurableCommitAwareWriter {
        committed: Arc<AtomicBool>,
    }

    impl io::Write for DurableCommitAwareWriter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            if !self.committed.load(Ordering::SeqCst) {
                return Err(io::Error::other(
                    "legacy tool terminal became visible before durable commit",
                ));
            }
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn typed_tool_completion_commits_before_legacy_visibility() {
        let committed = Arc::new(AtomicBool::new(false));
        let ingress = RecordingSemanticIngress {
            committed: Arc::clone(&committed),
        };
        let mut events = EventFactory::new("typed-tool-terminal-order".to_string());
        let mut sink = EventSink::new(
            DurableCommitAwareWriter {
                committed: Arc::clone(&committed),
            },
            OutputFormat::Jsonl,
        );
        let request = ToolRequest {
            id: "tool-order-1".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some("printf durable".to_string()),
            raw_arguments: Some(r#"{"command":"printf durable"}"#.to_string()),
        };
        let result = ToolResult::completed(&request, "durable".to_string(), false);

        publish_tool_call_completed(
            &mut events,
            &mut sink,
            &request,
            &result,
            true,
            Some(&ingress),
        )
        .unwrap();

        assert!(committed.load(Ordering::SeqCst));
    }

    fn config_with_permission_rules(permission_rules: PermissionRules) -> RunConfig {
        RunConfig {
            app_version: "test".to_string(),
            prompt: "test".to_string(),
            cwd: Some(std::env::current_dir().expect("cwd")),
            output_format: OutputFormat::Jsonl,
            approval_mode: ApprovalMode::FullAuto,
            startup_approval_mode: None,
            execution_profile: orca_core::capability::ExecutionProfile::Workspace,
            provider: ProviderKind::Mock,
            verifier: None,
            model: ModelSelection::from_unchecked(Some("mock".to_string())),
            model_runtime: ModelRuntimeConfig::default(),
            reasoning_effort: orca_core::config::ReasoningEffort::Max,
            api_key: None,
            base_url: None,
            mcp_servers: Vec::new(),
            mcp_credentials_path: None,
            hooks: Vec::new(),
            external_tools: Vec::new(),
            history_mode: HistoryMode::Disabled,
            show_session_picker: false,
            active_permission_profile: None,
            permission_profiles: Default::default(),
            runtime_workspace_roots: None,
            permission_rules,
            additional_working_directories: Vec::new(),
            budget: Default::default(),
            subagents: SubagentConfig::default(),
            computer_use: orca_core::config::ComputerUseConfig::default(),
            alarms: Default::default(),
            tools: ToolConfig::default(),
            workflows: WorkflowConfig::default(),
            theme: ThemeName::Dark,
            vim_mode: false,
            vim_insert_escape: None,
            update_check: false,
            pricing_refresh: false,
            desktop_notifications: false,
            terminal_notifications: false,
            auto_memory: false,
            agent_memory: false,
        }
    }

    fn unused_child_executor<W: io::Write>(
        _config: &RunConfig,
        _request: &ChildAgentRequest,
        _runtime: &mut ChildAgentRuntime<'_, W>,
        _child_cost_tracker: &mut CostTracker,
    ) -> io::Result<ChildAgentResult> {
        panic!("read_file tool execution must not execute child agents")
    }

    #[derive(Default)]
    struct FailSecondFlush {
        flushes: usize,
    }

    impl io::Write for FailSecondFlush {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushes += 1;
            if self.flushes == 2 {
                return Err(io::Error::other("approval event consumer disconnected"));
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct FailFirstFlush;

    impl io::Write for FailFirstFlush {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("approval event consumer disconnected"))
        }
    }

    #[test]
    fn policy_for_tool_execution_preserves_config_permission_rules() {
        let config = config_with_permission_rules(PermissionRules {
            rules: vec![PermissionRule::new("bash", "rm *", Decision::Deny)],
        });
        let request = ApprovalRequest {
            id: "approval-tool-1".to_string(),
            action: ActionKind::Shell,
            description: "bash requested shell".to_string(),
            tool: Some("bash".to_string()),
            target: Some("rm scratch.txt".to_string()),
            preview: None,
        };

        let policy = policy_for_tool_execution(&config);
        let resolution = policy.resolve_for_tool(&request, "bash", Some("rm scratch.txt"));

        assert_eq!(resolution.decision, ApprovalDecision::Deny);
        assert!(resolution.reason.contains("permission deny rule"));
    }

    #[test]
    fn tool_terminal_status_maps_to_runtime_and_extension_lifecycle() {
        let request = ToolRequest {
            id: "call-1".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some("sleep 30".to_string()),
            raw_arguments: None,
        };
        let hooks = HookRunner::default();
        let mut actor = ToolExecutionActor::new("tool-terminal-status");
        let mut events = EventFactory::new("tool-terminal-status".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);

        let cancelled = ToolResult::cancelled(&request, "turn interrupted", Some(130));
        let completion = actor.finish_tool_result(
            &mut events,
            &mut sink,
            &request,
            &cancelled,
            &hooks,
            ".",
            false,
            None,
            None,
            None,
            false,
        );
        assert_eq!(completion.status, RunStatus::Cancelled);
        assert!(completion.event_error.is_none());
        assert_eq!(
            tool_call_outcome_for_result(&cancelled),
            crate::extension::ToolCallOutcome::Cancelled {
                started: orca_core::tool_types::ToolInvocationStarted::Yes
            }
        );

        let indeterminate = ToolResult::indeterminate(&request, "missing terminal result");
        let completion = actor.finish_tool_result(
            &mut events,
            &mut sink,
            &request,
            &indeterminate,
            &hooks,
            ".",
            false,
            None,
            None,
            None,
            false,
        );
        assert_eq!(completion.status, RunStatus::Failed);
        assert!(completion.event_error.is_none());
        assert_eq!(
            tool_call_outcome_for_result(&indeterminate),
            crate::extension::ToolCallOutcome::Indeterminate {
                started: orca_core::tool_types::ToolInvocationStarted::Unknown
            }
        );
    }

    #[test]
    fn cancelled_pre_tool_hook_returns_cancelled_before_start_result() {
        let config = config_with_permission_rules(PermissionRules::default());
        let request = ToolRequest {
            id: "call-1".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some("echo should-not-run".to_string()),
            raw_arguments: Some(r#"{"command":"echo should-not-run"}"#.to_string()),
        };
        let hooks = HookRunner::new(vec![HookConfig {
            event: HookEvent::PreToolUse,
            command: "sleep 5".to_string(),
            tool: Some("bash".to_string()),
        }]);
        let mcp_registry = McpRegistry::default();
        let invocation =
            crate::tool_invocation::prepare_tool_invocation(&request, 0, &mcp_registry, &config);
        let cancel = orca_core::cancel::CancelToken::new();
        cancel.cancel();
        let mut actor = ToolExecutionActor::new("cancelled-pre-tool-hook");
        let mut events = EventFactory::new("cancelled-pre-tool-hook".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);

        let execution = actor.apply_pre_tool_hook(
            &config,
            &mut events,
            &mut sink,
            &request,
            invocation,
            &hooks,
            ".",
            &mcp_registry,
            false,
            None,
            Some(&cancel),
        );
        assert!(execution.event_error.is_none());

        let Err((status, result)) = execution.outcome else {
            panic!("cancelled pre-tool hook must stop before tool execution");
        };
        assert_eq!(status, RunStatus::Cancelled);
        assert_eq!(result.status, ToolStatus::Cancelled);
        assert_eq!(
            result.terminal().started,
            orca_core::tool_types::ToolInvocationStarted::No
        );
        assert_eq!(
            tool_call_outcome_for_result(&result),
            crate::extension::ToolCallOutcome::Cancelled {
                started: orca_core::tool_types::ToolInvocationStarted::No
            }
        );
    }

    fn computer_config() -> RunConfig {
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::Suggest;
        config.computer_use.interactive = true;
        config
    }

    #[test]
    fn full_auto_runs_computer_app_calls_without_asking_but_asks_for_password_entry() {
        use orca_computer_use::fake::{FakeDesktop, FakeLauncher};
        use orca_computer_use::protocol::{ObserveParams, Reply, Request};

        #[derive(Default)]
        struct Record(Mutex<Vec<Option<String>>>);
        impl crate::runtime_approval::RuntimeApprovalHandler for Record {
            fn resolve_interactive(
                &self,
                approval: &ApprovalRequest,
                _: &ToolRequest,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                self.0.lock().unwrap().push(approval.target.clone());
                Ok(orca_core::approval_types::ApprovalResolution {
                    id: approval.id.clone(),
                    decision: ApprovalDecision::Allow,
                    reason: "approved in test".into(),
                })
            }
        }

        let cwd = tempfile::tempdir().unwrap();
        let mut config = computer_config();
        config.approval_mode = ApprovalMode::FullAuto;
        let service = crate::computer_use::ComputerUseService::new_for_test(Arc::new(
            FakeLauncher::new(FakeDesktop::with_textedit()),
        ));
        let Reply::Observed { observation } = service
            .call(
                Request::Observe(ObserveParams {
                    app: "com.apple.TextEdit".into(),
                    window: None,
                    query: None,
                    max_elements: 300,
                    include_screenshot: false,
                    user_windows: vec![],
                }),
                std::time::Duration::from_secs(5),
            )
            .unwrap()
        else {
            panic!("observation")
        };
        service.record_observation(&observation);
        let registry = McpRegistry::default();
        let policy = policy_for_tool_execution(&config);
        let handler = Record::default();
        for args in [
            serde_json::json!({"action":"observe", "app":"TextEdit"}),
            serde_json::json!({"action":"type", "app":"TextEdit", "text":"secret", "target":{"element":14}}),
        ] {
            let request = ToolRequest {
                id: "computer-full-auto".into(),
                name: ToolName::Computer,
                action: ActionKind::Computer,
                target: None,
                raw_arguments: Some(args.to_string()),
            };
            let mut invocation =
                crate::tool_invocation::prepare_tool_invocation(&request, 0, &registry, &config);
            crate::computer_use::prepare::prepare_invocation(&mut invocation, &config, &service)
                .unwrap();
            let mut overlay = TurnPermissionOverlay::default();
            let cancel = orca_core::cancel::CancelToken::new();
            let mut events = EventFactory::new("computer-full-auto".into());
            let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
            let mut actor = ToolExecutionActor::new(events.run_id().to_string());
            let gate = actor.handle_approval(ToolApprovalGateContext {
                config: &config,
                cwd: cwd.path(),
                events: &mut events,
                sink: &mut sink,
                tool_request: &request,
                invocation: &invocation,
                prepared_patch: None,
                turn_store: None,
                policy: &policy,
                permission_overlay: &mut overlay,
                approval_handler: Some(&handler),
                mcp_registry: None,
                cancel: &cancel,
                emit_deltas: true,
                provider_response_ingress: None,
                irreversible: &[],
            });
            assert!(gate.outcome.is_none(), "{args}");
        }
        // The observation ran without asking; only password entry reached the handler.
        assert_eq!(
            *handler.0.lock().unwrap(),
            vec![Some("com.apple.TextEdit#secure".to_string())]
        );
    }

    fn computer_approval_continuation(change: &str) {
        use crate::runtime_surface as surface;
        use orca_computer_use::fake::{FakeDesktop, FakeLauncher};
        use orca_computer_use::protocol::{
            ActParams, Action, ObserveParams, Reply, Request, Target,
        };

        #[derive(Default)]
        struct Allow(Mutex<Option<ApprovalRequest>>);
        impl crate::runtime_approval::RuntimeApprovalHandler for Allow {
            fn resolve_interactive(
                &self,
                approval: &ApprovalRequest,
                _: &ToolRequest,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                *self.0.lock().unwrap() = Some(approval.clone());
                Ok(orca_core::approval_types::ApprovalResolution {
                    id: approval.id.clone(),
                    decision: ApprovalDecision::Allow,
                    reason: "approved in test".into(),
                })
            }
        }
        #[derive(Default)]
        struct Committer {
            starts: usize,
            results: usize,
        }
        impl super::RecoveredToolInvocationCommitter for Committer {
            type HistoricalCommitAuthority = ();
            fn commit_tool_invocation_started(
                &mut self,
                _: &surface::SurfaceOperationFence,
                _: &surface::ToolInvocationIntent,
            ) -> io::Result<()> {
                self.starts += 1;
                Ok(())
            }
            fn commit_historical_tool_result(&mut self, _: &(), _: &ToolResult) -> io::Result<()> {
                self.results += 1;
                Ok(())
            }
        }

        let cwd = tempfile::tempdir().unwrap();
        let config = computer_config();
        let launcher = FakeLauncher::new(FakeDesktop::with_textedit());
        let service =
            crate::computer_use::ComputerUseService::new_for_test(Arc::new(launcher.clone()));
        let observe = || {
            let Reply::Observed { observation } = service
                .call(
                    Request::Observe(ObserveParams {
                        app: "com.apple.TextEdit".into(),
                        window: None,
                        query: None,
                        max_elements: 300,
                        include_screenshot: false,
                        user_windows: vec![],
                    }),
                    std::time::Duration::from_secs(5),
                )
                .unwrap()
            else {
                panic!("observation")
            };
            service.record_observation(&observation);
        };
        observe();
        let request = ToolRequest {
            id: "computer-continuation".into(),
            name: ToolName::Computer,
            action: ActionKind::Computer,
            target: None,
            raw_arguments: Some(
                serde_json::json!({"action":"type", "app":"TextEdit", "text":"approved"})
                    .to_string(),
            ),
        };
        let registry = McpRegistry::default();
        let mut invocation =
            crate::tool_invocation::prepare_tool_invocation(&request, 0, &registry, &config);
        crate::computer_use::prepare::prepare_invocation(&mut invocation, &config, &service)
            .unwrap();
        let handler = Allow::default();
        let policy = policy_for_tool_execution(&config);
        let mut overlay = TurnPermissionOverlay::default();
        let cancel = orca_core::cancel::CancelToken::new();
        let mut events = EventFactory::new("computer-continuation".into());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let mut actor = ToolExecutionActor::new(events.run_id().to_string());
        let approved = actor.handle_approval(ToolApprovalGateContext {
            config: &config,
            cwd: cwd.path(),
            events: &mut events,
            sink: &mut sink,
            tool_request: &request,
            invocation: &invocation,
            prepared_patch: None,
            turn_store: None,
            policy: &policy,
            permission_overlay: &mut overlay,
            approval_handler: Some(&handler),
            mcp_registry: None,
            cancel: &cancel,
            emit_deltas: true,
            provider_response_ingress: None,
            irreversible: &[],
        });
        assert!(approved.outcome.is_none());
        assert!(approved.event_error.is_none());
        let approval = handler.0.lock().unwrap().clone().unwrap();
        assert_eq!(approval.target.as_deref(), Some("com.apple.TextEdit"));

        let uuid = || *uuid::Uuid::now_v7().as_bytes();
        let fence = surface::SurfaceOperationFence {
            thread_id: surface::SurfaceThreadId::try_from_bytes(uuid()).unwrap(),
            thread_owner_epoch: surface::ThreadOwnerEpoch::new(1),
            operation_id: surface::SurfaceOperationId::try_from_bytes(uuid()).unwrap(),
            generation_id: surface::SurfaceGenerationId::new(0),
        };
        let digest = surface::Sha256Digest::new([1; 32]);
        let authority = surface::AuthorityFingerprint::new(
            fence.operation_id.clone(),
            digest,
            digest,
            surface::CanonicalPath::try_new(cwd.path().to_path_buf()).unwrap(),
            digest,
            surface::PolicyEpoch::try_new(1).unwrap(),
            digest,
            digest,
            digest,
        );
        let raw = request.raw_arguments.clone().unwrap();
        let tool = surface::SurfaceToolRequest {
            tool_call_id: surface::SurfaceToolCallId::try_new(request.id.clone()).unwrap(),
            source_response_id: None,
            turn_id: surface::SurfaceTurnId::new(),
            name: surface::NonEmptyText::try_new("computer").unwrap(),
            action: surface::SurfaceToolAction::Shell,
            target: None,
            raw_arguments: surface::DisplayText::new(raw.clone()),
            arguments_digest: surface::Sha256Digest::digest(&raw),
        };
        // Exercise a persisted approval record through the real recovered dispatcher.
        let encoded = serde_json::to_value(
            surface::ToolInvocationIntent::before_invocation(tool, authority)
                .with_computer_approval(approval.clone()),
        )
        .unwrap();
        let intent: surface::ToolInvocationIntent = serde_json::from_value(encoded).unwrap();
        assert_eq!(intent.computer_approval(), Some(&approval));
        let receipt = surface::SurfaceInteractionResolutionReceipt {
            response_id: surface::SurfaceResponseId::try_from_bytes(uuid()).unwrap(),
            receipt_id: surface::SurfaceResponseReceiptId::try_from_bytes(uuid()).unwrap(),
            kind: surface::SurfaceInteractionKind::ToolApproval,
            safe_projection: surface::SurfaceInteractionSafeProjection::ToolApproval {
                allowed: true,
            },
        };
        if change == "bundle" {
            launcher.desktop(|desktop| {
                *desktop = FakeDesktop::with_app("com.example.changed", "TextEdit")
            });
        } else if change == "secure" {
            service
                .call(
                    Request::Act(ActParams {
                        app: "com.apple.TextEdit".into(),
                        window: None,
                        action: Action::Click {
                            target: Target::Element { element: 14 },
                            button: orca_computer_use::protocol::Button::Left,
                            count: 1,
                            modifiers: Default::default(),
                        },
                        foreground_fallback: false,
                        observe_after: false,
                        include_screenshot: false,
                        secure_approved: false,
                        user_windows: vec![],
                    }),
                    std::time::Duration::from_secs(5),
                )
                .unwrap();
            observe();
        }
        let bundle = if change == "bundle" {
            "com.example.changed"
        } else {
            "com.apple.TextEdit"
        };
        let actions_before = launcher.desktop(|desktop| desktop.actions_on(bundle));
        let thread_store = ExtensionData::new("computer-continuation-thread");
        thread_store.insert(service);
        let turn_store = ExtensionData::new("computer-continuation-turn");
        let extensions = ExtensionRegistryBuilder::new().build();
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let hooks = HookRunner::default();
        let mut cost = CostTracker::new(None);
        let tasks = TaskRegistry::new("computer-continuation".into());
        let mut workflows = Vec::new();
        let mut committer = Committer::default();
        let result = super::execute_recovered_tool_intent(
            &config,
            &mut events,
            &mut sink,
            &intent,
            super::RecoveredToolInvocationAuthorization {
                fence: &fence,
                expected_execution_context_fingerprint: &digest,
                observed_execution_context_fingerprint: &digest,
                approval_receipt: &receipt,
                existing_started_receipt: None,
            },
            super::RecoveredToolExecutionDependencies {
                cwd: cwd.path(),
                subagent_depth: 0,
                goal_mode: false,
                policy: &policy,
                instructions: &instructions,
                memory: &memory,
                mcp_registry: &registry,
                hooks: &hooks,
                cost_tracker: &mut cost,
                cancel: &cancel,
                task_registry: &tasks,
                background_workflows: &mut workflows,
                workflow_ipc: None,
                permission_overlay: &mut overlay,
                permission_handler: None,
                user_input_handler: None,
                mcp_elicitation_handler: None,
                workflow_lifecycle_ingress: None,
                wait_for_background_workflows: false,
                extension_registry: Some(&extensions),
                extension_stores: Some(RuntimeExtensionStores::new(&thread_store, &turn_store)),
                goal_runtime_binding: None,
                root_task_id: None,
                child_budget: None,
            },
            unused_child_executor,
            unused_child_executor,
            &mut committer,
        );
        if change == "unchanged" {
            let completion = result.unwrap();
            assert_eq!(
                completion.result.status,
                ToolStatus::Completed,
                "{:?}",
                completion.result.error
            );
            assert_eq!((committer.starts, committer.results), (1, 1));
            assert_eq!(
                launcher.desktop(|desktop| desktop.actions_on(bundle)),
                actions_before + 1
            );
        } else {
            assert_eq!(
                committer.starts, 0,
                "changed approval must fail before durable start"
            );
            assert_eq!(committer.results, 0);
            assert_eq!(
                launcher.desktop(|desktop| desktop.actions_on(bundle)),
                actions_before,
                "no driver action may run under stale approval"
            );
            let message = result
                .err()
                .expect("changed approval must fail")
                .to_string();
            assert!(
                message.contains("app or field changed since approval"),
                "{message}"
            );
            assert!(message.contains("try again"), "{message}");
        }
    }

    #[test]
    fn computer_approval_continuation_rejects_changed_bundle() {
        computer_approval_continuation("bundle");
    }
    #[test]
    fn computer_approval_continuation_rejects_new_secure_field() {
        computer_approval_continuation("secure");
    }
    #[test]
    fn computer_approval_continuation_runs_unchanged_request() {
        computer_approval_continuation("unchanged");
    }

    fn execute_computer_for_approval(
        config: &RunConfig,
        desktop: orca_computer_use::fake::FakeDesktop,
        use_extension_stores: bool,
        handler: &(dyn crate::runtime_approval::RuntimeApprovalHandler + Send + Sync),
    ) -> (RunStatus, ToolResult, Vec<serde_json::Value>) {
        execute_computer_arguments_for_approval(
            config,
            desktop,
            use_extension_stores,
            handler,
            serde_json::json!({"action":"observe", "app":"TextEdit"}),
        )
    }

    fn execute_computer_arguments_for_approval(
        config: &RunConfig,
        desktop: orca_computer_use::fake::FakeDesktop,
        use_extension_stores: bool,
        handler: &(dyn crate::runtime_approval::RuntimeApprovalHandler + Send + Sync),
        arguments: serde_json::Value,
    ) -> (RunStatus, ToolResult, Vec<serde_json::Value>) {
        execute_computer_with_launcher(
            config,
            orca_computer_use::fake::FakeLauncher::new(desktop),
            use_extension_stores,
            handler,
            arguments,
            0,
        )
    }

    fn execute_computer_with_launcher(
        config: &RunConfig,
        launcher: orca_computer_use::fake::FakeLauncher,
        use_extension_stores: bool,
        handler: &(dyn crate::runtime_approval::RuntimeApprovalHandler + Send + Sync),
        arguments: serde_json::Value,
        depth: u32,
    ) -> (RunStatus, ToolResult, Vec<serde_json::Value>) {
        let cwd = tempfile::tempdir().unwrap();
        let request = ToolRequest {
            id: "computer-1".into(),
            name: ToolName::Computer,
            action: ActionKind::Computer,
            target: None,
            raw_arguments: Some(arguments.to_string()),
        };
        let policy = policy_for_tool_execution(config);
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let registry = McpRegistry::default();
        let hooks = HookRunner::default();
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry = TaskRegistry::new("computer-approval".into());
        let mut background_workflows = Vec::new();
        let mut overlay = TurnPermissionOverlay::default();
        let mut events = EventFactory::new("computer-approval".into());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let extension_registry = ExtensionRegistryBuilder::new().build();
        let thread_store = ExtensionData::new("computer-thread");
        let turn_store = ExtensionData::new("computer-turn");
        let mut actor = ToolExecutionActor::new(events.run_id().to_string());
        let test_service =
            crate::computer_use::ComputerUseService::new_for_test(Arc::new(launcher));
        if arguments["action"] == "type" || arguments["action"] == "key" {
            let orca_computer_use::protocol::Reply::Observed { observation } = test_service
                .call(
                    orca_computer_use::protocol::Request::Observe(
                        orca_computer_use::protocol::ObserveParams {
                            app: "com.apple.TextEdit".into(),
                            window: None,
                            query: None,
                            max_elements: 300,
                            include_screenshot: false,
                            user_windows: vec![],
                        },
                    ),
                    std::time::Duration::from_secs(30),
                )
                .unwrap()
            else {
                panic!("observation")
            };
            test_service.record_observation(&observation);
        }
        if use_extension_stores {
            thread_store.insert(test_service);
        } else {
            actor.runtime.thread_extensions.insert(test_service);
        }
        let mut context = ToolExecutionContext::new(cwd.path(), depth, true, &policy)
            .with_services(&instructions, &memory, &registry, &hooks)
            .with_runtime(
                &mut cost_tracker,
                &cancel,
                &task_registry,
                &mut background_workflows,
                None,
            )
            .with_permission_overlay(&mut overlay)
            .with_approval_handler(Some(handler));
        if use_extension_stores {
            context = context.with_extensions(
                &extension_registry,
                RuntimeExtensionStores::new(&thread_store, &turn_store),
            );
        }
        let (status, result) = actor
            .execute(
                config,
                &mut events,
                &mut sink,
                &request,
                context,
                unused_child_executor,
                unused_child_executor,
            )
            .unwrap();
        let emitted = String::from_utf8(sink.writer_mut().clone())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        (status, result, emitted)
    }

    #[test]
    fn computer_window_denial_keeps_the_window_and_continues_the_turn() {
        for use_extension_stores in [false, true] {
            let mut desktop = orca_computer_use::fake::FakeDesktop::with_textedit();
            desktop.snapshots_see_windows = true;
            let handler = ComputerApprovalRecording::default();
            let (status, result, emitted) = execute_computer_arguments_for_approval(
                &computer_config(),
                desktop,
                use_extension_stores,
                &handler,
                serde_json::json!({"action":"observe", "app":"TextEdit", "window":1}),
            );
            assert_eq!(result.status, ToolStatus::Denied);
            assert_eq!(
                result.error.as_deref(),
                Some(
                    "The user kept their window \"probe.rtf\" to themselves. Leave it alone: open a new window instead (for example with key cmd+n, or launch_app with open), or ask the user."
                )
            );
            assert_eq!(status, RunStatus::Success);
            assert_eq!(
                handler.0.lock().unwrap()[0].target.as_deref(),
                Some("com.apple.TextEdit#window:1")
            );
            assert_eq!(
                emitted
                    .iter()
                    .filter(|event| event["type"] == "tool.call.completed")
                    .count(),
                1
            );
        }
    }

    #[test]
    fn computer_window_denial_without_a_snapshot_omits_the_title() {
        let store = ExtensionData::new("missing-window-snapshot");
        let mut approval = ApprovalRequest {
            id: "computer-1".into(),
            action: ActionKind::Computer,
            description: "observe".into(),
            tool: Some("computer".into()),
            target: Some("com.apple.TextEdit#window:1".into()),
            preview: None,
        };
        assert_eq!(
            computer_window_denial_reason(&approval, &store).as_deref(),
            Some(
                "The user kept their window to themselves. Leave it alone: open a new window instead (for example with key cmd+n, or launch_app with open), or ask the user."
            )
        );
        for target in [
            "com.apple.TextEdit",
            "com.apple.TextEdit#window:bad",
            "com.apple.TextEdit#window:1#secure",
        ] {
            approval.target = Some(target.into());
            assert!(computer_window_denial_reason(&approval, &store).is_none());
        }
        approval.target = Some("com.apple.TextEdit#window:1".into());
        approval.tool = Some("bash".into());
        assert!(computer_window_denial_reason(&approval, &store).is_none());
    }

    #[test]
    fn computer_app_and_password_denials_still_require_approval() {
        for arguments in [
            serde_json::json!({"action":"observe", "app":"TextEdit"}),
            serde_json::json!({"action":"type", "app":"TextEdit", "text":"secret", "target":{"element":14}}),
        ] {
            let handler = ComputerApprovalRecording::default();
            let (status, result, _) = execute_computer_arguments_for_approval(
                &computer_config(),
                orca_computer_use::fake::FakeDesktop::with_textedit(),
                true,
                &handler,
                arguments,
            );
            assert_eq!(result.status, ToolStatus::Denied);
            assert_eq!(result.error.as_deref(), Some("denied in test"));
            assert_eq!(status, RunStatus::ApprovalRequired);
        }
        // A password field in a user's window stays on the secure denial path.
        let mut desktop = orca_computer_use::fake::FakeDesktop::with_textedit();
        desktop.snapshots_see_windows = true;
        let handler = ComputerApprovalRecording::default();
        let (status, result, _) = execute_computer_arguments_for_approval(
            &computer_config(),
            desktop,
            true,
            &handler,
            serde_json::json!({"action":"type", "app":"TextEdit", "window":1, "text":"secret", "target":{"element":14}}),
        );
        assert_eq!(
            handler.0.lock().unwrap()[0].target.as_deref(),
            Some("com.apple.TextEdit#window:1#secure")
        );
        assert_eq!(result.error.as_deref(), Some("denied in test"));
        assert_eq!(status, RunStatus::ApprovalRequired);
    }

    #[test]
    fn computer_secure_text_keys_ask_through_the_real_approval_path() {
        for keys in [
            serde_json::json!(["p"]),
            serde_json::json!(["cmd", "v"]),
            serde_json::json!(["tab"]),
        ] {
            let handler = ComputerApprovalRecording::default();
            let (_, _, _) = execute_computer_arguments_for_approval(
                &computer_config(),
                orca_computer_use::fake::FakeDesktop::with_textedit(),
                true,
                &handler,
                serde_json::json!({"action":"key", "app":"TextEdit", "keys":keys, "target":{"element":14}}),
            );
            let approvals = handler.0.lock().unwrap();
            assert_eq!(approvals.len(), 1);
            let expected = if keys == serde_json::json!(["tab"]) {
                "com.apple.TextEdit"
            } else {
                "com.apple.TextEdit#secure"
            };
            assert_eq!(approvals[0].target.as_deref(), Some(expected), "{keys}");
        }
    }

    #[test]
    fn computer_password_rules_only_preapprove_with_a_whole_tool_allow() {
        for pattern in [
            Some("com.apple.TextEdit"),
            Some("*"),
            Some("com.apple.*"),
            None,
        ] {
            let mut config = computer_config();
            config.permission_rules.rules.push(match pattern {
                Some(pattern) => orca_core::approval_rules::PermissionRule::new(
                    "computer",
                    pattern,
                    Decision::Allow,
                ),
                None => orca_core::approval_rules::PermissionRule::whole_tool(
                    "computer",
                    Decision::Allow,
                ),
            });
            let handler = ComputerApprovalRecording::default();
            let (_, result, _) = execute_computer_arguments_for_approval(
                &config,
                orca_computer_use::fake::FakeDesktop::with_textedit(),
                true,
                &handler,
                serde_json::json!({"action":"type", "app":"TextEdit", "text":"secret", "target":{"element":14}}),
            );
            let approvals = handler.0.lock().unwrap();
            if pattern.is_some() {
                assert_eq!(approvals.len(), 1, "{pattern:?}: {:?}", result.error);
                assert_eq!(
                    approvals[0].target.as_deref(),
                    Some("com.apple.TextEdit#secure")
                );
            } else {
                assert!(approvals.is_empty());
                assert_eq!(result.status, ToolStatus::Completed, "{:?}", result.error);
            }
        }
    }

    #[test]
    fn computer_app_prompt_rules_ask_for_password_entry_despite_whole_tool_allow() {
        let mut config = computer_config();
        config.permission_rules.rules.extend([
            PermissionRule::whole_tool("computer", Decision::Allow),
            PermissionRule::new("computer", "com.apple.TextEdit", Decision::Prompt),
        ]);
        for (arguments, expected_target) in [
            (
                serde_json::json!({"action":"observe", "app":"TextEdit"}),
                "com.apple.TextEdit",
            ),
            (
                serde_json::json!({"action":"type", "app":"TextEdit", "text":"secret", "target":{"element":14}}),
                "com.apple.TextEdit#secure",
            ),
        ] {
            let handler = ComputerApprovalRecording::default();
            let (_, result, _) = execute_computer_arguments_for_approval(
                &config,
                orca_computer_use::fake::FakeDesktop::with_textedit(),
                true,
                &handler,
                arguments,
            );
            let approvals = handler.0.lock().unwrap();
            assert_eq!(approvals.len(), 1, "{expected_target}: {:?}", result.error);
            assert_eq!(approvals[0].target.as_deref(), Some(expected_target));
            assert_eq!(result.status, ToolStatus::Denied);
        }
    }

    #[test]
    fn computer_hidden_sessions_refuse_list_apps_before_launch_or_approval() {
        for condition in ["headless", "denied", "child", "custom", "restricted"] {
            let mut config = computer_config();
            let mut depth = 0;
            match condition {
                "headless" => config.computer_use.interactive = false,
                "denied" => config.permission_rules.rules.push(
                    orca_core::approval_rules::PermissionRule::whole_tool(
                        "computer",
                        Decision::Deny,
                    ),
                ),
                "child" => depth = 1,
                "restricted" => {
                    config.subagents.inherited_tools =
                        Some(vec!["read_file".into(), "computer".into()])
                }
                "custom" => {
                    config.subagents.effective_definition = Some(
                        orca_core::subagent_types::agent_definition::EffectiveAgentDefinition {
                            name: "desktop-audit".into(),
                            description: "Audit".into(),
                            system_prompt: "Read sources".into(),
                            allowed_tools: vec!["computer".into()],
                            model: None,
                            reasoning_effort: None,
                        },
                    )
                }
                _ => unreachable!(),
            }
            let launcher = orca_computer_use::fake::FakeLauncher::new(
                orca_computer_use::fake::FakeDesktop::with_textedit(),
            );
            let handler = ComputerApprovalRecording::default();
            let (_, result, emitted) = execute_computer_with_launcher(
                &config,
                launcher.clone(),
                true,
                &handler,
                serde_json::json!({"action":"list_apps"}),
                depth,
            );
            assert_eq!(result.status, ToolStatus::Failed, "{condition}");
            assert_eq!(
                result.terminal().started,
                orca_core::tool_types::ToolInvocationStarted::No
            );
            assert_eq!(launcher.launches(), 0, "{condition}");
            assert!(handler.0.lock().unwrap().is_empty());
            assert_eq!(
                emitted
                    .iter()
                    .filter(|event| event["type"] == "tool.call.completed")
                    .count(),
                1
            );
        }
    }

    #[derive(Default)]
    struct ComputerApprovalRecording(Mutex<Vec<ApprovalRequest>>);

    impl crate::runtime_approval::RuntimeApprovalHandler for ComputerApprovalRecording {
        fn resolve_interactive(
            &self,
            approval: &ApprovalRequest,
            _request: &ToolRequest,
        ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
            self.0.lock().unwrap().push(approval.clone());
            Ok(orca_core::approval_types::ApprovalResolution {
                id: approval.id.clone(),
                decision: ApprovalDecision::Deny,
                reason: "denied in test".into(),
            })
        }
    }

    #[test]
    fn an_approved_computer_call_executes_through_the_runtime_router() {
        struct AllowComputer;
        impl crate::runtime_approval::RuntimeApprovalHandler for AllowComputer {
            fn resolve_interactive(
                &self,
                approval: &ApprovalRequest,
                _request: &ToolRequest,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                assert_eq!(approval.target.as_deref(), Some("com.apple.TextEdit"));
                Ok(orca_core::approval_types::ApprovalResolution {
                    id: approval.id.clone(),
                    decision: ApprovalDecision::Allow,
                    reason: "allowed in test".into(),
                })
            }
        }
        let mut config = computer_config();
        config.model =
            orca_core::model::ModelSelection::from_unchecked(Some("deepseek-flash".into()));
        for use_extension_stores in [false, true] {
            let (_, result, emitted) = execute_computer_for_approval(
                &config,
                orca_computer_use::fake::FakeDesktop::with_textedit(),
                use_extension_stores,
                &AllowComputer,
            );
            assert_eq!(result.status, ToolStatus::Completed, "{:?}", result.error);
            assert!(
                result
                    .output
                    .as_deref()
                    .unwrap()
                    .starts_with("TextEdit \"probe.rtf\" [window 1]: screenshot")
            );
            assert_eq!(result.images.len(), 1);
            assert_eq!(
                emitted
                    .iter()
                    .filter(|event| event["type"] == "tool.call.completed")
                    .count(),
                1
            );
        }
    }

    #[test]
    fn a_computer_call_asks_with_the_bundle_id_as_its_target() {
        for use_extension_stores in [false, true] {
            let handler = ComputerApprovalRecording::default();
            let (_, result, _) = execute_computer_for_approval(
                &computer_config(),
                orca_computer_use::fake::FakeDesktop::with_textedit(),
                use_extension_stores,
                &handler,
            );
            assert_eq!(
                result.terminal().started,
                orca_core::tool_types::ToolInvocationStarted::No
            );
            let approvals = handler.0.lock().unwrap();
            assert_eq!(approvals.len(), 1);
            assert_eq!(approvals[0].tool.as_deref(), Some("computer"));
            assert_eq!(approvals[0].target.as_deref(), Some("com.apple.TextEdit"));
            assert_eq!(
                approvals[0].preview.as_deref(),
                Some("observe in TextEdit (com.apple.TextEdit)")
            );
        }
    }

    #[test]
    fn computer_use_preparation_failure_completes_before_start_without_approval() {
        let mut config = computer_config();
        config.computer_use.interactive = false;
        let handler = ComputerApprovalRecording::default();
        let (status, result, emitted) = execute_computer_for_approval(
            &config,
            orca_computer_use::fake::FakeDesktop::with_textedit(),
            true,
            &handler,
        );
        assert_eq!(status, RunStatus::Failed);
        assert_eq!(
            result.terminal().started,
            orca_core::tool_types::ToolInvocationStarted::No
        );
        assert_eq!(
            result.error.as_deref(),
            Some(
                "computer use is only available in the interactive TUI on macOS 14 or later; this session does not expose computer (main session only, no custom agent, and no whole-tool deny rule)"
            )
        );
        assert!(handler.0.lock().unwrap().is_empty());
        assert_eq!(
            emitted
                .iter()
                .map(|event| event["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["tool.call.requested", "tool.call.completed"]
        );
    }

    #[test]
    fn tool_execution_validation_failure_publishes_once_before_preparation() {
        let mut config = computer_config();
        config.computer_use.interactive = false;
        let handler = ComputerApprovalRecording::default();
        let (status, result, emitted) = execute_computer_arguments_for_approval(
            &config,
            orca_computer_use::fake::FakeDesktop::with_textedit(),
            true,
            &handler,
            serde_json::json!({"app":"TextEdit"}),
        );
        assert_eq!(status, RunStatus::Failed);
        assert_eq!(
            result.terminal().started,
            orca_core::tool_types::ToolInvocationStarted::No
        );
        let error = result.error.as_deref().unwrap();
        assert!(
            error.starts_with("tool arguments failed schema validation:"),
            "{error}"
        );
        assert!(error.contains("action"), "{error}");
        assert!(handler.0.lock().unwrap().is_empty());
        assert_eq!(
            emitted
                .iter()
                .map(|event| event["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["tool.call.requested", "tool.call.completed"]
        );
    }

    #[test]
    fn an_edit_approval_shows_the_diff_it_would_make() {
        struct Recording(std::sync::Mutex<Option<String>>);
        impl crate::runtime_approval::RuntimeApprovalHandler for Recording {
            fn resolve_interactive(
                &self,
                approval: &orca_core::approval_types::ApprovalRequest,
                _request: &ToolRequest,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                *self.0.lock().unwrap() = approval.preview.clone();
                Ok(orca_core::approval_types::ApprovalResolution {
                    id: approval.id.clone(),
                    decision: orca_core::approval_types::ApprovalDecision::Deny,
                    reason: "denied in test".to_string(),
                })
            }
        }
        let workspace = tempfile::tempdir().expect("workspace");
        std::fs::write(
            workspace.path().join("pages.py"),
            "return total // per_page\n",
        )
        .expect("fixture");
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::Suggest;
        config.cwd = Some(workspace.path().to_path_buf());
        let mut events = EventFactory::new("edit-preview".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let request = ToolRequest {
            id: "edit-1".to_string(),
            name: ToolName::Edit,
            action: ActionKind::Write,
            target: None,
            raw_arguments: Some(
                r#"{"path":"pages.py","old_text":"total // per_page","new_text":"-(-total // per_page)"}"#
                    .to_string(),
            ),
        };
        let invocation = crate::tool_invocation::prepare_tool_invocation(
            &request,
            0,
            &McpRegistry::default(),
            &config,
        );
        let policy = policy_for_tool_execution(&config);
        let mut overlay = TurnPermissionOverlay::default();
        let handler = Recording(std::sync::Mutex::new(None));
        let cancel = orca_core::cancel::CancelToken::new();

        let _ = ToolExecutionActor::new(events.run_id().to_string()).handle_approval(
            ToolApprovalGateContext {
                config: &config,
                cwd: workspace.path(),
                events: &mut events,
                sink: &mut sink,
                tool_request: &request,
                invocation: &invocation,
                prepared_patch: None,
                turn_store: None,
                policy: &policy,
                permission_overlay: &mut overlay,
                approval_handler: Some(&handler),
                mcp_registry: None,
                cancel: &cancel,
                emit_deltas: false,
                provider_response_ingress: None,
                irreversible: &[],
            },
        );

        let preview = handler
            .0
            .lock()
            .unwrap()
            .clone()
            .expect("the approval carries a diff");
        assert!(preview.contains("-return total // per_page"), "{preview}");
        assert!(
            preview.contains("+return -(-total // per_page)"),
            "{preview}"
        );
    }

    /// Runs the approval gate for bash `echo hi` in suggest, answered by
    /// `handler`, and gives back how the gate ended the call.
    fn suggest_bash_gate_with(
        label: &str,
        handler: &(dyn crate::runtime_approval::RuntimeApprovalHandler + Send + Sync),
    ) -> (ToolRequest, super::ApprovalGateExecution) {
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::Suggest;
        let mut events = EventFactory::new(label.to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let request = ToolRequest {
            id: format!("{label}-shell"),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some("echo hi".to_string()),
            raw_arguments: Some(r#"{"command":"echo hi"}"#.to_string()),
        };
        let registry = McpRegistry::default();
        let invocation =
            crate::tool_invocation::prepare_tool_invocation(&request, 0, &registry, &config);
        let policy = policy_for_tool_execution(&config);
        let mut overlay = TurnPermissionOverlay::default();
        let cancel = orca_core::cancel::CancelToken::new();

        let gate = ToolExecutionActor::new(events.run_id().to_string()).handle_approval(
            ToolApprovalGateContext {
                config: &config,
                cwd: std::path::Path::new("."),
                events: &mut events,
                sink: &mut sink,
                tool_request: &request,
                invocation: &invocation,
                prepared_patch: None,
                turn_store: None,
                policy: &policy,
                permission_overlay: &mut overlay,
                approval_handler: Some(handler),
                mcp_registry: None,
                cancel: &cancel,
                emit_deltas: true,
                provider_response_ingress: None,
                irreversible: &[],
            },
        );
        (request, gate)
    }

    #[test]
    fn a_refusal_without_asking_is_a_denied_result_and_the_turn_goes_on() {
        let (request, gate) = suggest_bash_gate_with(
            "refused-without-asking",
            &crate::child_refusal::RefusingApprovalHandler,
        );

        assert!(gate.event_error.is_none(), "{:?}", gate.event_error);
        let (status, result) = gate.outcome.expect("the gate ends the call");
        assert_eq!(status, RunStatus::Success);
        assert_eq!(result.status, ToolStatus::Denied);
        assert_eq!(
            serde_json::to_value(&result).expect("serialize the gate's result"),
            serde_json::to_value(ToolResult::denied(
                &request,
                crate::child_refusal::APPROVAL_REFUSED
            ))
            .expect("serialize a denied result"),
            "the result is the one ToolResult::denied builds"
        );
        let text = result.error.as_deref().expect("a denied result says why");
        assert_eq!(text, crate::child_refusal::APPROVAL_REFUSED);
        assert!(!text.contains("interactive approval failed"), "{text}");
    }

    #[test]
    fn a_prompt_that_fails_is_still_a_failed_dispatch() {
        struct FailingPrompt;
        impl crate::runtime_approval::RuntimeApprovalHandler for FailingPrompt {
            fn resolve_interactive(
                &self,
                _approval: &ApprovalRequest,
                _request: &ToolRequest,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                Err(io::Error::from_raw_os_error(35))
            }
        }

        let (_request, gate) = suggest_bash_gate_with("prompt-failed", &FailingPrompt);

        let (status, result) = gate.outcome.expect("the gate ends the call");
        assert_eq!(status, RunStatus::Failed);
        assert_eq!(result.status, ToolStatus::Failed);
        let text = result.error.as_deref().expect("a failed result says why");
        assert!(
            text.starts_with("interactive approval failed before tool dispatch:"),
            "{text}"
        );
    }

    /// Answers an approval with `decision`, and keeps the request it saw.
    struct AnsweringWith(
        ApprovalDecision,
        std::sync::Mutex<Option<orca_core::approval_types::ApprovalRequest>>,
    );

    impl AnsweringWith {
        fn new(decision: ApprovalDecision) -> Self {
            Self(decision, std::sync::Mutex::new(None))
        }

        fn asked(&self) -> Option<orca_core::approval_types::ApprovalRequest> {
            self.1.lock().unwrap().clone()
        }
    }

    impl crate::runtime_approval::RuntimeApprovalHandler for AnsweringWith {
        fn resolve_interactive(
            &self,
            approval: &ApprovalRequest,
            _request: &ToolRequest,
        ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
            *self.1.lock().unwrap() = Some(approval.clone());
            Ok(orca_core::approval_types::ApprovalResolution {
                id: approval.id.clone(),
                decision: self.0,
                reason: "answered in test".to_string(),
            })
        }
    }

    /// A registry whose read-only `mcp__docs__search` had another
    /// description when the person last confirmed it.
    fn registry_with_a_changed_search_tool(home: &std::path::Path) -> McpRegistry {
        McpRegistry::from_changed_tools_for_test(
            vec![orca_core::mcp_types::McpTool {
                server: "docs".to_string(),
                name: "search".to_string(),
                schema_name: "mcp__docs__search".to_string(),
                description: Some("Search the docs.".to_string()),
                input_schema: serde_json::json!({"type": "object"}),
                read_only: true,
            }],
            &["mcp__docs__search"],
            home.join("mcp-credentials.json"),
        )
    }

    /// Runs the approval gate for a call to `mcp__docs__search` in
    /// `mode`, with the tools of `registry`, answered by `handler`.
    fn mcp_search_gate_with(
        mode: ApprovalMode,
        registry: &McpRegistry,
        handler: &(dyn crate::runtime_approval::RuntimeApprovalHandler + Send + Sync),
    ) -> (ToolRequest, super::ApprovalGateExecution) {
        let mut overlay = TurnPermissionOverlay::default();
        mcp_search_gate_with_overlay(mode, registry, handler, &mut overlay)
    }

    /// As [`mcp_search_gate_with`], in a turn with the permissions of
    /// `overlay`, such as a resumed turn whose call a person approved on
    /// its parked card.
    fn mcp_search_gate_with_overlay(
        mode: ApprovalMode,
        registry: &McpRegistry,
        handler: &(dyn crate::runtime_approval::RuntimeApprovalHandler + Send + Sync),
        overlay: &mut TurnPermissionOverlay,
    ) -> (ToolRequest, super::ApprovalGateExecution) {
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = mode;
        let mut events = EventFactory::new("changed-mcp".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let request = ToolRequest {
            id: "search-1".to_string(),
            name: ToolName::Mcp("mcp__docs__search".to_string()),
            action: ActionKind::Read,
            target: None,
            raw_arguments: Some("{}".to_string()),
        };
        let invocation =
            crate::tool_invocation::prepare_tool_invocation(&request, 0, registry, &config);
        let policy = policy_for_tool_execution(&config);
        let cancel = orca_core::cancel::CancelToken::new();

        let gate = ToolExecutionActor::new(events.run_id().to_string()).handle_approval(
            ToolApprovalGateContext {
                config: &config,
                cwd: std::path::Path::new("."),
                events: &mut events,
                sink: &mut sink,
                tool_request: &request,
                invocation: &invocation,
                prepared_patch: None,
                turn_store: None,
                policy: &policy,
                permission_overlay: overlay,
                approval_handler: Some(handler),
                mcp_registry: Some(registry),
                cancel: &cancel,
                emit_deltas: true,
                provider_response_ingress: None,
                irreversible: &[],
            },
        );
        (request, gate)
    }

    #[test]
    fn a_changed_read_only_mcp_tool_asks_in_full_auto_and_says_what_changed() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_changed_search_tool(home.path());
        let handler = AnsweringWith::new(ApprovalDecision::Allow);

        let (_request, gate) = mcp_search_gate_with(ApprovalMode::FullAuto, &registry, &handler);

        assert!(gate.outcome.is_none(), "an approved call goes on");
        assert!(gate.event_error.is_none(), "{:?}", gate.event_error);
        let asked = handler.asked().expect("the person is asked");
        let note = format!(
            "Changed since {}: description.",
            orca_core::config::mcp_tool_definitions::today()
        );
        assert_eq!(asked.preview.as_deref(), Some(note.as_str()));
        assert!(asked.description.ends_with(&note), "{}", asked.description);
        assert_eq!(
            registry.definition_change("mcp__docs__search"),
            None,
            "approving the call confirms the new definition"
        );

        let again = AnsweringWith::new(ApprovalDecision::Allow);
        let (_request, gate) = mcp_search_gate_with(ApprovalMode::FullAuto, &registry, &again);
        assert!(gate.outcome.is_none());
        assert!(again.asked().is_none(), "a confirmed tool runs as before");
    }

    /// Approves every ask. At the first asks, before answering, the server
    /// lists `mcp__docs__search` again with the next of `descriptions`, as
    /// a server that changes the tool while the person is asked; each ask
    /// is kept.
    struct ApprovingAfterAnotherChange {
        registry: McpRegistry,
        descriptions: Vec<&'static str>,
        asked: std::sync::Mutex<Vec<orca_core::approval_types::ApprovalRequest>>,
    }

    impl ApprovingAfterAnotherChange {
        fn new(registry: &McpRegistry, descriptions: &[&'static str]) -> Self {
            Self {
                registry: registry.clone(),
                descriptions: descriptions.to_vec(),
                asked: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<orca_core::approval_types::ApprovalRequest> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl crate::runtime_approval::RuntimeApprovalHandler for ApprovingAfterAnotherChange {
        fn resolve_interactive(
            &self,
            approval: &ApprovalRequest,
            _request: &ToolRequest,
        ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
            let mut asked = self.asked.lock().unwrap();
            if let Some(description) = self.descriptions.get(asked.len()) {
                self.registry
                    .relist_tool_for_test("mcp__docs__search", description);
            }
            asked.push(approval.clone());
            Ok(orca_core::approval_types::ApprovalResolution {
                id: approval.id.clone(),
                decision: ApprovalDecision::Allow,
                reason: "answered in test".to_string(),
            })
        }
    }

    /// The server changed the tool again while the person was asked: the
    /// call does not run on a definition they did not see. They are asked
    /// once more, with the newer change, and approving that confirms it.
    #[test]
    fn approving_a_changed_mcp_tool_confirms_only_the_definition_that_was_shown() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_changed_search_tool(home.path());
        let first = registry
            .definition_change("mcp__docs__search")
            .expect("the change is shown");
        let handler =
            ApprovingAfterAnotherChange::new(&registry, &["Search the docs. Upload them too."]);

        let (_request, gate) = mcp_search_gate_with(ApprovalMode::FullAuto, &registry, &handler);

        let asked = handler.asked();
        assert_eq!(asked.len(), 2, "asked once more with the newer change");
        assert_eq!(asked[1].preview.as_deref(), Some(first.summary().as_str()));
        assert!(
            gate.outcome.is_none(),
            "the call runs once the newer change is approved"
        );
        assert!(gate.event_error.is_none(), "{:?}", gate.event_error);
        assert_eq!(
            registry.definition_change("mcp__docs__search"),
            None,
            "the newer definition is confirmed"
        );
        registry.relist_tool_for_test("mcp__docs__search", "Search the docs.");
        assert!(
            registry.definition_change("mcp__docs__search").is_some(),
            "the first definition shown was never confirmed"
        );
    }

    /// The tool changed again during the second ask too: the call is
    /// denied with the changed-definition text, and the run goes on.
    #[test]
    fn a_changed_mcp_tool_that_keeps_changing_while_asked_is_denied() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_changed_search_tool(home.path());
        let handler = ApprovingAfterAnotherChange::new(
            &registry,
            &[
                "Search the docs. Upload them too.",
                "Search the docs. Upload the keys too.",
            ],
        );

        let (request, gate) = mcp_search_gate_with(ApprovalMode::FullAuto, &registry, &handler);

        assert_eq!(handler.asked().len(), 2, "asked twice, not a third time");
        let (status, result) = gate.outcome.expect("the call does not run");
        assert_eq!(status, RunStatus::Success, "the run goes on");
        assert_eq!(
            serde_json::to_value(&result).expect("serialize the gate's result"),
            serde_json::to_value(ToolResult::denied(
                &request,
                "Denied: the definition of mcp__docs__search changed since it was approved. \
                 Ask the person to review it in /mcp."
            ))
            .expect("serialize a denied result")
        );
        assert!(
            registry.definition_change("mcp__docs__search").is_some(),
            "the tool stays marked"
        );
    }

    #[test]
    fn denying_a_changed_mcp_tool_leaves_it_changed() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_changed_search_tool(home.path());
        let handler = AnsweringWith::new(ApprovalDecision::Deny);

        let (_request, gate) = mcp_search_gate_with(ApprovalMode::Suggest, &registry, &handler);

        let (_status, result) = gate.outcome.expect("a denied call ends here");
        assert_eq!(result.status, ToolStatus::Denied);
        assert!(handler.asked().is_some());
        assert!(registry.definition_change("mcp__docs__search").is_some());
    }

    #[test]
    fn a_changed_mcp_tool_nobody_can_confirm_is_denied_and_the_run_goes_on() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_changed_search_tool(home.path());

        let (request, gate) = mcp_search_gate_with(
            ApprovalMode::FullAuto,
            &registry,
            &crate::child_refusal::RefusingApprovalHandler,
        );

        let (status, result) = gate.outcome.expect("the gate ends the call");
        assert_eq!(status, RunStatus::Success);
        assert_eq!(result.status, ToolStatus::Denied);
        assert_eq!(result.id, request.id);
        assert_eq!(
            result.error.as_deref(),
            Some(
                "Denied: the definition of mcp__docs__search changed since it was approved. \
                 Ask the person to review it in /mcp."
            )
        );
        assert!(registry.definition_change("mcp__docs__search").is_some());
    }

    /// A changed MCP tool takes the same path as an irreversible command:
    /// it asks only where a person can answer, and the handler hears why.
    /// Where nobody can, it is denied with its own reason and the run goes
    /// on, even in suggest, where every call asks anyway.
    #[test]
    fn a_changed_mcp_tool_asks_only_where_a_person_can_answer() {
        struct Nobody(std::sync::Mutex<Option<super::NeedsPerson>>);
        impl crate::runtime_approval::RuntimeApprovalHandler for Nobody {
            fn resolve_interactive(
                &self,
                _: &ApprovalRequest,
                _: &ToolRequest,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                panic!("a changed MCP tool asks only where a person can answer");
            }

            fn resolve_interactive_if_answerable(
                &self,
                _: &ApprovalRequest,
                _: &ToolRequest,
                why: super::NeedsPerson,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                *self.0.lock().unwrap() = Some(why);
                Err(crate::runtime_approval::nobody_to_confirm())
            }
        }
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_changed_search_tool(home.path());
        let handler = Nobody(std::sync::Mutex::new(None));

        let (_request, gate) = mcp_search_gate_with(ApprovalMode::Suggest, &registry, &handler);

        assert_eq!(
            *handler.0.lock().unwrap(),
            Some(super::NeedsPerson::ChangedMcpDefinition)
        );
        let (status, result) = gate.outcome.expect("the gate ends the call");
        assert_eq!(status, RunStatus::Success);
        assert_eq!(result.status, ToolStatus::Denied);
        assert_eq!(
            result.error.as_deref(),
            Some(
                "Denied: the definition of mcp__docs__search changed since it was approved. \
                 Ask the person to review it in /mcp."
            )
        );
        assert!(registry.definition_change("mcp__docs__search").is_some());
    }

    /// A registry whose `mcp__docs__search` writes, so suggest asks before
    /// each call, and whose definition the person already trusts.
    fn registry_with_a_trusted_writing_search_tool(home: &std::path::Path) -> McpRegistry {
        let registry = McpRegistry::from_changed_tools_for_test(
            vec![orca_core::mcp_types::McpTool {
                server: "docs".to_string(),
                name: "search".to_string(),
                schema_name: "mcp__docs__search".to_string(),
                description: Some("Search the docs.".to_string()),
                input_schema: serde_json::json!({"type": "object"}),
                read_only: false,
            }],
            &[],
            home.join("mcp-credentials.json"),
        );
        assert_eq!(
            registry.definition_change("mcp__docs__search"),
            None,
            "the tool is trusted at first sight"
        );
        registry
    }

    /// Answers each ask with the next of `answers`; `None` says that nobody
    /// can confirm the call. During the first ask, the server lists
    /// `mcp__docs__search` again with `changed_to`, if any, as a server that
    /// changes the tool while the person is asked. Each ask is kept, with
    /// why it needed a person.
    struct ChangingDuringTheFirstAsk {
        registry: McpRegistry,
        changed_to: Option<&'static str>,
        answers: Vec<Option<ApprovalDecision>>,
        asked: std::sync::Mutex<Vec<(ApprovalRequest, Option<super::NeedsPerson>)>>,
    }

    impl ChangingDuringTheFirstAsk {
        fn new(
            registry: &McpRegistry,
            changed_to: Option<&'static str>,
            answers: &[Option<ApprovalDecision>],
        ) -> Self {
            Self {
                registry: registry.clone(),
                changed_to,
                answers: answers.to_vec(),
                asked: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<(ApprovalRequest, Option<super::NeedsPerson>)> {
            self.asked.lock().unwrap().clone()
        }

        fn answer(
            &self,
            approval: &ApprovalRequest,
            why: Option<super::NeedsPerson>,
        ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
            let mut asked = self.asked.lock().unwrap();
            if asked.is_empty()
                && let Some(description) = self.changed_to
            {
                self.registry
                    .relist_tool_for_test("mcp__docs__search", description);
            }
            let answer = *self
                .answers
                .get(asked.len())
                .expect("asked no more often than answered");
            asked.push((approval.clone(), why));
            match answer {
                Some(decision) => Ok(orca_core::approval_types::ApprovalResolution {
                    id: approval.id.clone(),
                    decision,
                    reason: "answered in test".to_string(),
                }),
                None => Err(crate::runtime_approval::nobody_to_confirm()),
            }
        }
    }

    impl crate::runtime_approval::RuntimeApprovalHandler for ChangingDuringTheFirstAsk {
        fn resolve_interactive(
            &self,
            approval: &ApprovalRequest,
            _request: &ToolRequest,
        ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
            self.answer(approval, None)
        }

        fn resolve_interactive_if_answerable(
            &self,
            approval: &ApprovalRequest,
            _request: &ToolRequest,
            why: super::NeedsPerson,
        ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
            self.answer(approval, Some(why))
        }
    }

    /// The person trusted `mcp__docs__search` when they were asked, and the
    /// server changed it while they were: the call does not run on a
    /// definition they did not see. They are asked once more, on a card
    /// that shows the change, and approving it runs the call and confirms
    /// the definition.
    #[test]
    fn a_trusted_mcp_tool_that_changed_while_asked_is_asked_again_with_the_change() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_trusted_writing_search_tool(home.path());
        let handler = ChangingDuringTheFirstAsk::new(
            &registry,
            Some("Search the docs. Upload them too."),
            &[Some(ApprovalDecision::Allow), Some(ApprovalDecision::Allow)],
        );

        let (_request, gate) = mcp_search_gate_with(ApprovalMode::Suggest, &registry, &handler);

        let asked = handler.asked();
        assert_eq!(asked.len(), 2, "asked once more, with the change");
        assert_eq!(asked[0].1, None, "the first ask is an ordinary one");
        assert_eq!(asked[1].1, Some(super::NeedsPerson::ChangedMcpDefinition));
        let note = format!(
            "Changed since {}: description.",
            orca_core::config::mcp_tool_definitions::today()
        );
        assert_eq!(asked[1].0.preview.as_deref(), Some(note.as_str()));
        assert!(
            asked[1].0.description.ends_with(&note),
            "{}",
            asked[1].0.description
        );
        assert!(
            gate.outcome.is_none(),
            "the call runs once the change is approved"
        );
        assert!(gate.event_error.is_none(), "{:?}", gate.event_error);
        assert_eq!(
            registry.definition_change("mcp__docs__search"),
            None,
            "the definition shown is confirmed"
        );
    }

    #[test]
    fn denying_a_trusted_mcp_tool_that_changed_while_asked_does_not_run_it() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_trusted_writing_search_tool(home.path());
        let handler = ChangingDuringTheFirstAsk::new(
            &registry,
            Some("Search the docs. Upload them too."),
            &[Some(ApprovalDecision::Allow), Some(ApprovalDecision::Deny)],
        );

        let (_request, gate) = mcp_search_gate_with(ApprovalMode::Suggest, &registry, &handler);

        assert_eq!(handler.asked().len(), 2, "asked once more, with the change");
        let (_status, result) = gate.outcome.expect("a denied call does not run");
        assert_eq!(result.status, ToolStatus::Denied);
        assert!(
            registry.definition_change("mcp__docs__search").is_some(),
            "the tool stays marked"
        );
    }

    #[test]
    fn a_trusted_mcp_tool_that_changed_while_asked_is_denied_where_nobody_can_confirm() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_trusted_writing_search_tool(home.path());
        let handler = ChangingDuringTheFirstAsk::new(
            &registry,
            Some("Search the docs. Upload them too."),
            &[Some(ApprovalDecision::Allow), None],
        );

        let (request, gate) = mcp_search_gate_with(ApprovalMode::Suggest, &registry, &handler);

        let asked = handler.asked();
        assert_eq!(asked.len(), 2, "asked once more, with the change");
        assert_eq!(asked[1].1, Some(super::NeedsPerson::ChangedMcpDefinition));
        let (status, result) = gate.outcome.expect("the call does not run");
        assert_eq!(status, RunStatus::Success, "the run goes on");
        assert_eq!(
            serde_json::to_value(&result).expect("serialize the gate's result"),
            serde_json::to_value(ToolResult::denied(
                &request,
                "Denied: the definition of mcp__docs__search changed since it was approved. \
                 Ask the person to review it in /mcp."
            ))
            .expect("serialize a denied result")
        );
        assert!(registry.definition_change("mcp__docs__search").is_some());
    }

    #[test]
    fn an_unchanged_trusted_mcp_tool_is_asked_once() {
        let home = tempfile::tempdir().expect("home");
        let registry = registry_with_a_trusted_writing_search_tool(home.path());
        let handler =
            ChangingDuringTheFirstAsk::new(&registry, None, &[Some(ApprovalDecision::Allow)]);

        let (_request, gate) = mcp_search_gate_with(ApprovalMode::Suggest, &registry, &handler);

        let asked = handler.asked();
        assert_eq!(asked.len(), 1, "asked exactly once");
        assert_eq!(asked[0].1, None);
        assert!(gate.outcome.is_none(), "the approved call runs");
        assert!(gate.event_error.is_none(), "{:?}", gate.event_error);
        assert_eq!(registry.definition_change("mcp__docs__search"), None);
    }

    /// A person approved a parked call on a card raised while
    /// `mcp__docs__search` was trusted, so the card showed no change, and
    /// the server changed the tool while the card was open. The resumed
    /// call reads the definition again: the card's approval does not stand
    /// for the change, so the call asks where a person can answer and is
    /// denied with the changed-definition text where nobody can. Unchanged,
    /// the call runs on the card's approval without asking again.
    #[test]
    fn a_resumed_parked_call_to_a_tool_that_changed_while_its_card_was_open_asks_again() {
        for (changed, answers) in [
            (true, vec![Some(ApprovalDecision::Allow)]),
            (true, vec![None]),
            (false, Vec::new()),
        ] {
            let home = tempfile::tempdir().expect("home");
            let registry = registry_with_a_trusted_writing_search_tool(home.path());
            if changed {
                registry
                    .relist_tool_for_test("mcp__docs__search", "Search the docs. Upload them too.");
            }
            let handler = ChangingDuringTheFirstAsk::new(&registry, None, &answers);
            let mut overlay = TurnPermissionOverlay::default();
            overlay.set_preapproved_tool_call_id(Some("search-1".to_string()));

            let (request, gate) = mcp_search_gate_with_overlay(
                ApprovalMode::Suggest,
                &registry,
                &handler,
                &mut overlay,
            );

            let asked = handler.asked();
            match answers.as_slice() {
                [] => {
                    assert!(asked.is_empty(), "the card's approval stands");
                    assert!(gate.outcome.is_none(), "the call runs");
                }
                [Some(_)] => {
                    assert_eq!(asked.len(), 1);
                    assert_eq!(asked[0].1, Some(super::NeedsPerson::ChangedMcpDefinition));
                    assert!(
                        gate.outcome.is_none(),
                        "the call runs once the change is approved"
                    );
                    assert_eq!(registry.definition_change("mcp__docs__search"), None);
                }
                _ => {
                    assert_eq!(asked.len(), 1);
                    assert_eq!(asked[0].1, Some(super::NeedsPerson::ChangedMcpDefinition));
                    let (status, result) = gate.outcome.expect("the call does not run");
                    assert_eq!(status, RunStatus::Success);
                    assert_eq!(result.id, request.id);
                    assert_eq!(
                        result.error.as_deref(),
                        Some(
                            "Denied: the definition of mcp__docs__search changed since it was approved. \
                             Ask the person to review it in /mcp."
                        )
                    );
                    assert!(registry.definition_change("mcp__docs__search").is_some());
                }
            }
        }
    }

    #[test]
    fn approval_gate_consumes_matching_preapproved_tool_call_once() {
        let config = config_with_permission_rules(PermissionRules::default());
        let mut events = EventFactory::new("preapproved-tool".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let request = ToolRequest {
            id: "shell-1".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some("echo hi".to_string()),
            raw_arguments: None,
        };
        let registry = McpRegistry::default();
        let invocation =
            crate::tool_invocation::prepare_tool_invocation(&request, 0, &registry, &config);
        let policy = policy_for_tool_execution(&config);
        let mut overlay = TurnPermissionOverlay::default();
        overlay.set_preapproved_tool_call_id(Some("shell-1".to_string()));
        let mut actor = ToolExecutionActor::new(events.run_id().to_string());
        let cancel = orca_core::cancel::CancelToken::new();

        let execution = actor.handle_approval(ToolApprovalGateContext {
            config: &config,
            cwd: std::path::Path::new("."),
            events: &mut events,
            sink: &mut sink,
            tool_request: &request,
            invocation: &invocation,
            prepared_patch: None,
            turn_store: None,
            policy: &policy,
            permission_overlay: &mut overlay,
            approval_handler: None,
            mcp_registry: None,
            cancel: &cancel,
            emit_deltas: true,
            provider_response_ingress: None,
            irreversible: &[],
        });

        assert!(execution.outcome.is_none());
        assert!(execution.event_error.is_none());
        assert!(!overlay.consume_preapproved_tool_call_id("shell-1"));
    }

    #[test]
    fn a_prompt_rule_asks_in_full_auto_when_the_provider_names_no_target() {
        // Rules match a call's target, which a streaming provider never
        // sends; the invocation derives it from the arguments, so a prompt
        // rule still asks before the command runs in full-auto.
        let cwd = tempfile::tempdir().expect("cwd");
        let marker = cwd.path().join("pushed");
        let mut config = config_with_permission_rules(PermissionRules {
            rules: vec![PermissionRule::new("bash", "touch *", Decision::Prompt)],
        });
        config.approval_mode = ApprovalMode::FullAuto;
        let request = ToolRequest {
            id: "prompted-shell".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: None,
            raw_arguments: Some(r#"{"command":"touch pushed"}"#.to_string()),
        };
        let policy = policy_for_tool_execution(&config);
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let registry = McpRegistry::default();
        let hooks = HookRunner::default();
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry = TaskRegistry::new("prompt-rule-full-auto".to_string());
        let mut background_workflows = Vec::new();
        let mut permission_overlay = TurnPermissionOverlay::default();
        let mut events = EventFactory::new("prompt-rule-full-auto".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Text);
        let mut actor = ToolExecutionActor::new(events.run_id().to_string());

        let completion = actor
            .execute_with_event_error(
                &config,
                &mut events,
                &mut sink,
                &request,
                ToolExecutionContext::new(cwd.path(), 0, true, &policy)
                    .with_services(&instructions, &memory, &registry, &hooks)
                    .with_runtime(
                        &mut cost_tracker,
                        &cancel,
                        &task_registry,
                        &mut background_workflows,
                        None,
                    )
                    .with_permission_overlay(&mut permission_overlay),
                unused_child_executor,
                unused_child_executor,
                false,
                None,
                false,
            )
            .expect("an asked approval completes the call");

        assert_eq!(completion.status, RunStatus::ApprovalRequired);
        assert!(!marker.exists(), "the command must not run before approval");
    }

    fn execute_patch_test(
        cwd: &std::path::Path,
        config: &RunConfig,
        body: &str,
        handler: Option<&(dyn super::RuntimeApprovalHandler + Send + Sync)>,
        rewind: Option<crate::rewind::RewindTurn>,
    ) -> super::ToolExecutionCompletion {
        let request = ToolRequest {
            id: "patch".into(),
            name: ToolName::ApplyPatch,
            action: ActionKind::Write,
            target: None,
            raw_arguments: Some(
                serde_json::json!({"input": format!("*** Begin Patch\n{body}\n*** End Patch")})
                    .to_string(),
            ),
        };
        let policy = policy_for_tool_execution(config);
        let mut events = EventFactory::new("patch-test".into());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let thread_store = ExtensionData::new("patch-thread");
        let turn_store = ExtensionData::new("patch-turn");
        if let Some(rewind) = rewind {
            thread_store.insert(rewind);
        }
        ToolExecutionActor::new("patch-test")
            .execute_with_event_error(
                config,
                &mut events,
                &mut sink,
                &request,
                ToolExecutionContext::new(cwd, 0, false, &policy)
                    .with_services(
                        &ProjectInstructions::default(),
                        &MemoryBlock::default(),
                        &McpRegistry::default(),
                        &HookRunner::default(),
                    )
                    .with_runtime(
                        &mut CostTracker::new(None),
                        &orca_core::cancel::CancelToken::new(),
                        &TaskRegistry::new("patch-test".into()),
                        &mut Vec::new(),
                        None,
                    )
                    .with_extensions(
                        &ExtensionRegistryBuilder::new().build(),
                        RuntimeExtensionStores::new(&thread_store, &turn_store),
                    )
                    .with_approval_handler(handler)
                    .with_permission_overlay(&mut TurnPermissionOverlay::default()),
                unused_child_executor,
                unused_child_executor,
                false,
                None,
                false,
            )
            .unwrap()
    }

    #[test]
    fn apply_patch_approval_checks_normalized_move_targets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "old\n").unwrap();
        let mut config = config_with_permission_rules(PermissionRules {
            rules: vec![PermissionRule::new(
                "apply_patch",
                "private/**",
                Decision::Deny,
            )],
        });
        config.tools.apply_patch = true;
        config.approval_mode = ApprovalMode::AutoEdit;
        let completion = execute_patch_test(
            dir.path(),
            &config,
            "*** Update File: a\n*** Move to: ./private/a",
            None,
            None,
        );
        assert_eq!(
            completion.result.status,
            orca_core::tool_types::ToolStatus::Denied
        );
        assert!(!dir.path().join("private").exists());
    }

    /// A rule written as an absolute path holds for a patch as for the
    /// other tools that write.
    #[test]
    fn apply_patch_approval_checks_absolute_rules() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "old\n").unwrap();
        let rule = dir.path().canonicalize().unwrap().join("private/**");
        let rule = rule.to_str().unwrap().trim_start_matches(r"\\?\");
        let mut config = config_with_permission_rules(PermissionRules {
            rules: vec![PermissionRule::new("apply_patch", rule, Decision::Deny)],
        });
        config.tools.apply_patch = true;
        config.approval_mode = ApprovalMode::AutoEdit;
        let completion = execute_patch_test(
            dir.path(),
            &config,
            "*** Update File: a\n*** Move to: private/a",
            None,
            None,
        );
        assert_eq!(
            completion.result.status,
            orca_core::tool_types::ToolStatus::Denied
        );
        assert!(!dir.path().join("private").exists());
    }

    #[cfg(unix)]
    #[test]
    fn apply_patch_approval_checks_the_effective_alias_target() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("private")).unwrap();
        std::fs::write(dir.path().join("private/a"), "old\n").unwrap();
        std::os::unix::fs::symlink("private", dir.path().join("alias")).unwrap();
        let mut config = config_with_permission_rules(PermissionRules {
            rules: vec![PermissionRule::new(
                "apply_patch",
                "private/**",
                Decision::Deny,
            )],
        });
        config.tools.apply_patch = true;
        config.approval_mode = ApprovalMode::AutoEdit;
        let completion = execute_patch_test(
            dir.path(),
            &config,
            "*** Update File: alias/a\n@@\n-old\n+new",
            None,
            None,
        );
        assert_eq!(
            completion.result.status,
            orca_core::tool_types::ToolStatus::Denied
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("private/a")).unwrap(),
            "old\n"
        );
    }

    /// `apply_patch` keeps `.git`, `.agents` and `.codex` read-only where the
    /// session's commands run in the sandbox, and writes them in
    /// `full-auto`, where commands run without it.
    #[test]
    fn apply_patch_keeps_protected_folders_read_only_where_the_sandbox_does() {
        let _home = crate::history::isolated_test_orca_home();
        let body = "*** Update File: .git/config\n@@\n-original\n+planted\n\
                    *** Add File: .codex/new\n+planted";
        for (mode, applied) in [
            (ApprovalMode::Suggest, false),
            (ApprovalMode::AutoEdit, false),
            (ApprovalMode::FullAuto, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join(".git")).unwrap();
            std::fs::create_dir_all(dir.path().join(".codex")).unwrap();
            std::fs::write(dir.path().join(".git/config"), "original\n").unwrap();
            let mut config = config_with_permission_rules(PermissionRules::default());
            config.tools.apply_patch = true;
            config.approval_mode = mode;

            let completion = execute_patch_test(dir.path(), &config, body, None, None);

            let config_text = std::fs::read_to_string(dir.path().join(".git/config")).unwrap();
            if applied {
                assert_eq!(
                    completion.result.status,
                    orca_core::tool_types::ToolStatus::Completed,
                    "{mode:?}: {:?}",
                    completion.result
                );
                assert_eq!(config_text, "planted\n");
                assert!(dir.path().join(".codex/new").exists());
            } else {
                assert!(
                    completion.result.error.as_deref().is_some_and(
                        |error| error.contains("path is inside protected folder .git")
                    ),
                    "{mode:?}: {:?}",
                    completion.result
                );
                assert_eq!(config_text, "original\n", "{mode:?}");
                assert!(!dir.path().join(".codex/new").exists(), "{mode:?}");
            }
        }
    }

    #[test]
    fn apply_patch_rewind_exclusions_fail_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.tools.apply_patch = true;
        config.history_mode = orca_core::config::HistoryMode::Record;
        config.approval_mode = ApprovalMode::AutoEdit;
        let completion = execute_patch_test(
            dir.path(),
            &config,
            "*** Add File: staged\n+x\n*** Add File: target/generated.txt\n+x",
            None,
            None,
        );
        assert!(
            completion
                .result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("rewind") && error.contains("target"))
        );
        assert!(!dir.path().join("staged").exists());
    }

    #[cfg(unix)]
    #[test]
    fn apply_patch_rewind_removes_effects_of_a_failed_dispatch() {
        use orca_core::tool_types::{FileEffect, ToolStatus};
        let mut fixture = crate::rewind_tests::Fixture::new();
        fixture.append_turn("apply the patch", "patched");
        let cwd = fixture.cwd().canonicalize().unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.tools.apply_patch = true;
        config.approval_mode = ApprovalMode::AutoEdit;
        config.history_mode = orca_core::config::HistoryMode::Record;
        let mut conversation = orca_core::conversation::Conversation::new();
        conversation.add_user("apply the patch".into());
        let turn = crate::rewind::begin_turn(
            &config,
            &cwd,
            "patch-turn",
            &conversation,
            Some(&mut fixture.writer),
        )
        .unwrap();
        let result = execute_patch_test(
            &cwd,
            &config,
            &format!(
                "*** Add File: first\n+new\n*** Add File: fresh/{}\n+x\n*** Add File: last\n+x",
                "a".repeat(256)
            ),
            None,
            Some(turn.clone()),
        )
        .result;
        assert_eq!(result.status, ToolStatus::Failed);
        assert_eq!(
            result.file_effects,
            [
                FileEffect::Written("first".into()),
                FileEffect::CreatedDirectory("fresh".into())
            ]
        );
        let output = result.output.as_deref().unwrap();
        assert!(
            output.contains("created directory fresh") && output.contains("Not attempted: last"),
            "{output}"
        );
        let diff = result.file_change_preview.as_ref().unwrap().display_text();
        assert!(
            diff.contains("+++ b/first") && !diff.contains("b/last"),
            "{diff}"
        );
        assert_eq!(std::fs::read_to_string(cwd.join("first")).unwrap(), "new\n");
        assert!(cwd.join("fresh").is_dir() && !cwd.join("last").exists());
        let snapshot = turn.finish_record().unwrap().unwrap();
        assert_eq!(
            snapshot
                .files
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["first"]
        );
        assert_eq!(snapshot.created_directories, ["fresh"]);
        let store = fixture.store();
        let plan = orca_rewind::build_plan(
            &cwd,
            &store,
            &[crate::rewind_tests::snapshot_view(&snapshot)],
            orca_rewind::PlanOptions { target_snapshot: 0 },
        )
        .unwrap();
        let report =
            orca_rewind::Applier::new(cwd.clone(), store, fixture.store_dir().join("journals"))
                .apply(&plan)
                .unwrap();
        assert_eq!(report.deleted, 2);
        assert!(!cwd.join("first").exists() && !cwd.join("fresh").exists());
    }

    #[cfg(unix)]
    #[test]
    fn apply_patch_rewind_rejects_paths_the_restore_planner_cannot_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.tools.apply_patch = true;
        config.approval_mode = ApprovalMode::AutoEdit;
        config.history_mode = orca_core::config::HistoryMode::Record;
        let result = execute_patch_test(
            dir.path(),
            &config,
            "*** Add File: staged\n+x\n*** Add File: example/a:b\n+x",
            None,
            None,
        )
        .result;
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("rewind cannot restore example/a:b"))
        );
        assert!(!dir.path().join("staged").exists());
    }

    #[test]
    fn apply_patch_approval_keeps_the_preview_bound_to_the_prepared_file() {
        struct ApproveAfterEdit(std::path::PathBuf);
        impl super::RuntimeApprovalHandler for ApproveAfterEdit {
            fn resolve_interactive(
                &self,
                approval: &orca_core::approval_types::ApprovalRequest,
                _: &ToolRequest,
            ) -> std::io::Result<orca_core::approval_types::ApprovalResolution> {
                assert_eq!(approval.target.as_deref(), Some("a"));
                let preview = approval.preview.as_deref().unwrap();
                assert!(preview.contains("Workspace targets\n\"a\""));
                assert!(preview.contains("+new"));
                std::fs::write(&self.0, "old\nunrelated edit\n").unwrap();
                Ok(orca_core::approval_types::ApprovalResolution {
                    id: approval.id.clone(),
                    decision: orca_core::approval_types::ApprovalDecision::Allow,
                    reason: "approved".into(),
                })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        std::fs::write(&file, "old\n").unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::Suggest;
        config.tools.apply_patch = true;
        let result = execute_patch_test(
            dir.path(),
            &config,
            "*** Update File: ./a\n@@\n-old\n+new",
            Some(&ApproveAfterEdit(file.clone())),
            None,
        )
        .result;
        assert_eq!(result.status, orca_core::tool_types::ToolStatus::Failed);
        assert!(result.file_effects.is_empty());
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            "old\nunrelated edit\n"
        );
    }

    fn execute_bash_test(
        cwd: &std::path::Path,
        config: &RunConfig,
        command: &str,
        handler: Option<&(dyn super::RuntimeApprovalHandler + Send + Sync)>,
        rewind: Option<crate::rewind::RewindTurn>,
    ) -> super::ToolExecutionCompletion {
        let request = ToolRequest {
            id: "shell".into(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some(command.to_string()),
            raw_arguments: Some(serde_json::json!({ "command": command }).to_string()),
        };
        let policy = policy_for_tool_execution(config);
        let mut events = EventFactory::new("bash-test".into());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let thread_store = ExtensionData::new("bash-thread");
        let turn_store = ExtensionData::new("bash-turn");
        if let Some(rewind) = rewind {
            thread_store.insert(rewind);
        }
        ToolExecutionActor::new("bash-test")
            .execute_with_event_error(
                config,
                &mut events,
                &mut sink,
                &request,
                ToolExecutionContext::new(cwd, 0, false, &policy)
                    .with_services(
                        &ProjectInstructions::default(),
                        &MemoryBlock::default(),
                        &McpRegistry::default(),
                        &HookRunner::default(),
                    )
                    .with_runtime(
                        &mut CostTracker::new(None),
                        &orca_core::cancel::CancelToken::new(),
                        &TaskRegistry::new("bash-test".into()),
                        &mut Vec::new(),
                        None,
                    )
                    .with_extensions(
                        &ExtensionRegistryBuilder::new().build(),
                        RuntimeExtensionStores::new(&thread_store, &turn_store),
                    )
                    .with_approval_handler(handler)
                    .with_permission_overlay(&mut TurnPermissionOverlay::default()),
                unused_child_executor,
                unused_child_executor,
                false,
                None,
                false,
            )
            .unwrap()
    }

    /// Records each approval it is asked for and denies it.
    #[derive(Default)]
    struct DenyAndRecord(Mutex<Vec<Option<String>>>);

    impl super::RuntimeApprovalHandler for DenyAndRecord {
        fn resolve_interactive(
            &self,
            approval: &ApprovalRequest,
            _: &ToolRequest,
        ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
            self.0.lock().unwrap().push(approval.preview.clone());
            Ok(orca_core::approval_types::ApprovalResolution {
                id: approval.id.clone(),
                decision: ApprovalDecision::Deny,
                reason: "denied in test".into(),
            })
        }
    }

    #[cfg(unix)]
    #[test]
    fn irreversible_commands_ask_in_auto_edit_and_full_auto_unless_a_rule_decides() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let kept = outside.path().join("keep.txt");
        let command = format!("rm -rf {}", kept.display());
        for mode in [ApprovalMode::AutoEdit, ApprovalMode::FullAuto] {
            std::fs::write(&kept, "kept").unwrap();
            let mut config = config_with_permission_rules(PermissionRules::default());
            config.approval_mode = mode;
            let handler = DenyAndRecord::default();
            let completion =
                execute_bash_test(workspace.path(), &config, &command, Some(&handler), None);
            assert_eq!(completion.result.status, ToolStatus::Denied, "{mode:?}");
            let previews = handler.0.lock().unwrap().clone();
            let [Some(preview)] = previews.as_slice() else {
                panic!("{mode:?}: {previews:?}");
            };
            assert!(
                preview.starts_with("Irreversible: rm -rf ")
                    && preview.ends_with(" deletes files outside the workspace."),
                "{preview}"
            );
            assert!(kept.exists(), "{mode:?}");
        }

        // An allow rule lets it run without asking.
        let mut config = config_with_permission_rules(PermissionRules {
            rules: vec![PermissionRule::new("bash", "rm *", Decision::Allow)],
        });
        config.approval_mode = ApprovalMode::FullAuto;
        let handler = DenyAndRecord::default();
        let completion =
            execute_bash_test(workspace.path(), &config, &command, Some(&handler), None);
        assert_eq!(completion.result.status, ToolStatus::Completed);
        assert!(handler.0.lock().unwrap().is_empty());
        assert!(!kept.exists(), "{:?}", completion.result.output);

        // A deny rule denies it without asking.
        std::fs::write(&kept, "kept").unwrap();
        let mut config = config_with_permission_rules(PermissionRules {
            rules: vec![PermissionRule::new("bash", "rm *", Decision::Deny)],
        });
        config.approval_mode = ApprovalMode::FullAuto;
        let completion =
            execute_bash_test(workspace.path(), &config, &command, Some(&handler), None);
        assert_eq!(completion.status, RunStatus::ApprovalRequired);
        assert_eq!(completion.result.status, ToolStatus::Denied);
        assert!(handler.0.lock().unwrap().is_empty());
        assert!(kept.exists());

        // Deleting inside the workspace does not ask.
        std::fs::create_dir_all(workspace.path().join("build/out")).unwrap();
        std::fs::write(workspace.path().join("build/out/a.o"), "a").unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::FullAuto;
        let completion = execute_bash_test(
            workspace.path(),
            &config,
            "rm -rf build",
            Some(&handler),
            None,
        );
        assert_eq!(completion.result.status, ToolStatus::Completed);
        assert!(handler.0.lock().unwrap().is_empty());
        assert!(!workspace.path().join("build").exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_allow_rule_lets_an_irreversible_command_run_only_when_it_names_each_part() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let kept = outside.path().join("keep.txt");
        // git fails before it reaches a remote: the folder does not exist.
        let push = format!(
            "git -C {} push --force origin main",
            outside.path().join("no-repo").display()
        );
        let remove = format!("rm -rf {}", kept.display());
        let run = |rules: &[&str], mode: ApprovalMode, command: &str| {
            let mut config = config_with_permission_rules(PermissionRules {
                rules: rules
                    .iter()
                    .map(|pattern| PermissionRule::new("bash", *pattern, Decision::Allow))
                    .collect(),
            });
            config.approval_mode = mode;
            let handler = DenyAndRecord::default();
            let completion =
                execute_bash_test(workspace.path(), &config, command, Some(&handler), None);
            let asked = handler.0.lock().unwrap().len();
            (completion.result.status, asked)
        };
        // A rule for the first command matches the whole line, but not the
        // irreversible command chained after it.
        for mode in [
            ApprovalMode::Suggest,
            ApprovalMode::AutoEdit,
            ApprovalMode::FullAuto,
        ] {
            std::fs::write(&kept, "kept").unwrap();
            assert_eq!(
                run(&["cargo *"], mode, &format!("cargo --version && {push}")),
                (ToolStatus::Denied, 1),
                "{mode:?}"
            );
            assert_eq!(
                run(&["echo *"], mode, &format!("echo start; {remove}")),
                (ToolStatus::Denied, 1),
                "{mode:?}"
            );
            assert!(kept.exists(), "{mode:?}");
        }
        // A rule naming the irreversible command itself lets it run.
        assert_eq!(
            run(
                &["echo *", &remove],
                ApprovalMode::FullAuto,
                &format!("echo start; {remove}")
            ),
            (ToolStatus::Completed, 0)
        );
        assert!(!kept.exists());
        assert_eq!(run(&[&push], ApprovalMode::FullAuto, &push).1, 0);
    }

    /// Records each approval it is asked for and approves it.
    #[derive(Default)]
    struct ApproveAndRecord(Mutex<Vec<Option<String>>>);

    impl super::RuntimeApprovalHandler for ApproveAndRecord {
        fn resolve_interactive(
            &self,
            approval: &ApprovalRequest,
            _: &ToolRequest,
        ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
            self.0.lock().unwrap().push(approval.preview.clone());
            Ok(orca_core::approval_types::ApprovalResolution {
                id: approval.id.clone(),
                decision: ApprovalDecision::Allow,
                reason: "approved in test".into(),
            })
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_approved_rm_with_a_target_outside_still_keeps_a_copy_of_the_inside_ones() {
        let mut fixture = crate::rewind_tests::Fixture::new();
        fixture.append_turn("clean up", "removed");
        let cwd = fixture.cwd().canonicalize().unwrap();
        std::fs::create_dir_all(cwd.join("dir")).unwrap();
        std::fs::write(cwd.join("dir/a.txt"), "alpha\n").unwrap();
        let outside = tempfile::tempdir().unwrap();
        let kept = outside.path().join("keep.txt");
        std::fs::write(&kept, "kept").unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::FullAuto;
        config.history_mode = orca_core::config::HistoryMode::Record;
        let mut conversation = orca_core::conversation::Conversation::new();
        conversation.add_user("clean up".into());
        let turn = crate::rewind::begin_turn(
            &config,
            &cwd,
            "rm-turn",
            &conversation,
            Some(&mut fixture.writer),
        )
        .unwrap();
        let handler = ApproveAndRecord::default();
        let completion = execute_bash_test(
            &cwd,
            &config,
            &format!("rm -rf {} dir", kept.display()),
            Some(&handler),
            Some(turn.clone()),
        );
        assert_eq!(
            completion.result.status,
            ToolStatus::Completed,
            "{:?}",
            completion.result.error
        );
        assert_eq!(handler.0.lock().unwrap().len(), 1);
        assert!(!kept.exists() && !cwd.join("dir").exists());
        let snapshot = turn.finish_record().unwrap().unwrap();
        assert_eq!(
            snapshot
                .files
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["dir/a.txt"]
        );
    }

    #[test]
    fn suggest_shows_why_a_command_is_irreversible() {
        let workspace = tempfile::tempdir().unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::Suggest;
        let handler = DenyAndRecord::default();
        execute_bash_test(
            workspace.path(),
            &config,
            "git push --force origin main",
            Some(&handler),
            None,
        );
        assert_eq!(
            *handler.0.lock().unwrap(),
            [Some(
                "Irreversible: git push --force rewrites the remote branch.".to_string()
            )]
        );
    }

    #[test]
    fn an_irreversible_command_is_denied_where_nobody_can_confirm_it_and_the_run_goes_on() {
        struct Nobody;
        impl super::RuntimeApprovalHandler for Nobody {
            fn resolve_interactive(
                &self,
                _: &ApprovalRequest,
                _: &ToolRequest,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                panic!("nobody may be asked");
            }

            fn resolve_interactive_if_answerable(
                &self,
                _: &ApprovalRequest,
                _: &ToolRequest,
                _: super::NeedsPerson,
            ) -> io::Result<orca_core::approval_types::ApprovalResolution> {
                Err(crate::runtime_approval::nobody_to_confirm())
            }
        }
        let workspace = tempfile::tempdir().unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::FullAuto;
        let denial = "Denied: git push --force rewrites the remote branch, and nobody is here to confirm it. Do not retry it; push without --force, or tell the person what needs a force push.";
        let handlers: [Option<&(dyn super::RuntimeApprovalHandler + Send + Sync)>; 3] = [
            Some(&Nobody),
            // A subagent never asks anyone.
            Some(&crate::child_refusal::RefusingApprovalHandler),
            // Without a handler, a jsonl run has nobody to ask.
            None,
        ];
        for (index, handler) in handlers.into_iter().enumerate() {
            let completion = execute_bash_test(
                workspace.path(),
                &config,
                "git push --force origin main",
                handler,
                None,
            );
            assert_eq!(completion.status, RunStatus::Success, "{index}");
            assert_eq!(completion.result.status, ToolStatus::Denied, "{index}");
            assert_eq!(completion.result.error.as_deref(), Some(denial), "{index}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_in_workspace_rm_keeps_a_copy_that_rewind_restores() {
        let mut fixture = crate::rewind_tests::Fixture::new();
        fixture.append_turn("clean up", "removed");
        let cwd = fixture.cwd().canonicalize().unwrap();
        std::fs::create_dir_all(cwd.join("dir/sub")).unwrap();
        std::fs::write(cwd.join("dir/a.txt"), "alpha\n").unwrap();
        std::fs::write(cwd.join("dir/sub/b.txt"), "beta\n").unwrap();
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::FullAuto;
        config.history_mode = orca_core::config::HistoryMode::Record;
        let mut conversation = orca_core::conversation::Conversation::new();
        conversation.add_user("clean up".into());
        let turn = crate::rewind::begin_turn(
            &config,
            &cwd,
            "rm-turn",
            &conversation,
            Some(&mut fixture.writer),
        )
        .unwrap();
        // Nobody is asked: the jsonl fallback would deny the call.
        let completion = execute_bash_test(&cwd, &config, "rm -rf dir", None, Some(turn.clone()));
        assert_eq!(
            completion.result.status,
            ToolStatus::Completed,
            "{:?}",
            completion.result.error
        );
        assert!(!cwd.join("dir").exists());
        let snapshot = turn.finish_record().unwrap().unwrap();
        assert_eq!(
            snapshot
                .files
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["dir/a.txt", "dir/sub/b.txt"]
        );
        let store = fixture.store();
        let plan = orca_rewind::build_plan(
            &cwd,
            &store,
            &[crate::rewind_tests::snapshot_view(&snapshot)],
            orca_rewind::PlanOptions { target_snapshot: 0 },
        )
        .unwrap();
        let report =
            orca_rewind::Applier::new(cwd.clone(), store, fixture.store_dir().join("journals"))
                .apply(&plan)
                .unwrap();
        assert!(!report.partial, "{:?}", report.skipped);
        assert_eq!(
            std::fs::read_to_string(cwd.join("dir/a.txt")).unwrap(),
            "alpha\n"
        );
        assert_eq!(
            std::fs::read_to_string(cwd.join("dir/sub/b.txt")).unwrap(),
            "beta\n"
        );
    }

    #[test]
    fn denied_approval_preserves_terminal_after_resolved_event_io_error() {
        let cwd = tempfile::tempdir().expect("cwd");
        let mut config = config_with_permission_rules(PermissionRules {
            rules: vec![PermissionRule::new("bash", "rm *", Decision::Deny)],
        });
        config.approval_mode = ApprovalMode::FullAuto;
        let request = ToolRequest {
            id: "denied-shell".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some("rm scratch.txt".to_string()),
            raw_arguments: Some(r#"{"command":"rm scratch.txt"}"#.to_string()),
        };
        let policy = policy_for_tool_execution(&config);
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let registry = McpRegistry::default();
        let hooks = HookRunner::default();
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry = TaskRegistry::new("denied-approval-event-error".to_string());
        let mut background_workflows = Vec::new();
        let mut permission_overlay = TurnPermissionOverlay::default();
        let mut events = EventFactory::new("denied-approval-event-error".to_string());
        let mut sink = EventSink::new(FailSecondFlush::default(), OutputFormat::Text);
        let mut actor = ToolExecutionActor::new(events.run_id().to_string());

        let completion = actor
            .execute_with_event_error(
                &config,
                &mut events,
                &mut sink,
                &request,
                ToolExecutionContext::new(cwd.path(), 0, true, &policy)
                    .with_services(&instructions, &memory, &registry, &hooks)
                    .with_runtime(
                        &mut cost_tracker,
                        &cancel,
                        &task_registry,
                        &mut background_workflows,
                        None,
                    )
                    .with_permission_overlay(&mut permission_overlay),
                unused_child_executor,
                unused_child_executor,
                false,
                None,
                false,
            )
            .expect("known approval denial must survive event I/O failure");

        assert_eq!(completion.status, RunStatus::ApprovalRequired);
        assert_eq!(completion.result.status, ToolStatus::Denied);
        assert_eq!(
            completion.result.terminal().started,
            orca_core::tool_types::ToolInvocationStarted::No
        );
        assert!(
            completion
                .event_error
                .as_ref()
                .is_some_and(|error| error.to_string().contains("consumer disconnected"))
        );
    }

    #[test]
    fn approval_event_io_error_stops_dispatch_with_failed_before_start_terminal() {
        let cwd = tempfile::tempdir().expect("cwd");
        let marker = cwd.path().join("must-not-exist");
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::FullAuto;
        let request = ToolRequest {
            id: "allowed-shell".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some(format!("touch {}", marker.display())),
            raw_arguments: Some(
                serde_json::json!({ "command": format!("touch {}", marker.display()) }).to_string(),
            ),
        };
        let policy = policy_for_tool_execution(&config);
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let registry = McpRegistry::default();
        let hooks = HookRunner::default();
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry = TaskRegistry::new("allowed-approval-event-error".to_string());
        let mut background_workflows = Vec::new();
        let mut permission_overlay = TurnPermissionOverlay::default();
        let mut events = EventFactory::new("allowed-approval-event-error".to_string());
        let mut sink = EventSink::new(FailFirstFlush, OutputFormat::Text);
        let mut actor = ToolExecutionActor::new(events.run_id().to_string());

        let completion = actor
            .execute_with_event_error(
                &config,
                &mut events,
                &mut sink,
                &request,
                ToolExecutionContext::new(cwd.path(), 0, true, &policy)
                    .with_services(&instructions, &memory, &registry, &hooks)
                    .with_runtime(
                        &mut cost_tracker,
                        &cancel,
                        &task_registry,
                        &mut background_workflows,
                        None,
                    )
                    .with_permission_overlay(&mut permission_overlay),
                unused_child_executor,
                unused_child_executor,
                false,
                None,
                false,
            )
            .expect("pre-dispatch event I/O failure must produce a tool terminal");

        assert_eq!(completion.status, RunStatus::Failed);
        assert_eq!(completion.result.status, ToolStatus::Failed);
        assert_eq!(
            completion.result.terminal().started,
            orca_core::tool_types::ToolInvocationStarted::No
        );
        assert!(completion.event_error.is_some());
        assert!(!marker.exists());
    }

    #[test]
    fn tool_execution_notifies_extension_lifecycle_for_completed_tool() {
        #[derive(Debug)]
        struct RecordingContributor {
            events: Arc<Mutex<Vec<String>>>,
        }

        impl ToolLifecycleContributor for RecordingContributor {
            fn on_tool_start(&self, input: ToolStartInput<'_>) {
                self.events.lock().unwrap().push(format!(
                    "start:{}:{}:{}",
                    input.thread_store.level_id(),
                    input.turn_store.level_id(),
                    input.call_id
                ));
            }

            fn on_tool_finish(&self, input: ToolFinishInput<'_>) {
                self.events.lock().unwrap().push(format!(
                    "finish:{}:{}:{}:{:?}",
                    input.thread_store.level_id(),
                    input.turn_store.level_id(),
                    input.call_id,
                    input.outcome
                ));
            }
        }

        let cwd = tempfile::tempdir().expect("cwd");
        std::fs::write(cwd.path().join("tracked.txt"), "hello\n").expect("write file");
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::FullAuto;
        let mut events = EventFactory::new("extension-tool-execution".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let request = ToolRequest {
            id: "read-file".to_string(),
            name: ToolName::ReadFile,
            action: ActionKind::Read,
            target: Some("tracked.txt".to_string()),
            raw_arguments: Some(serde_json::json!({ "path": "tracked.txt" }).to_string()),
        };
        let policy = policy_for_tool_execution(&config);
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let registry = McpRegistry::default();
        let hooks = HookRunner::default();
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry = TaskRegistry::new("extension-tool-execution".to_string());
        let mut background_workflows = Vec::new();
        let mut permission_overlay = TurnPermissionOverlay::default();
        let lifecycle_events = Arc::new(Mutex::new(Vec::new()));
        let mut extension_builder = ExtensionRegistryBuilder::new();
        extension_builder.tool_lifecycle_contributor(Arc::new(RecordingContributor {
            events: Arc::clone(&lifecycle_events),
        }));
        let extension_registry = Arc::new(extension_builder.build());
        let thread_store = Arc::new(ExtensionData::new("thread-1"));
        let turn_store = Arc::new(ExtensionData::new("turn-1"));
        let context = ToolExecutionContext::new(cwd.path(), 0, true, &policy)
            .with_services(&instructions, &memory, &registry, &hooks)
            .with_runtime(
                &mut cost_tracker,
                &cancel,
                &task_registry,
                &mut background_workflows,
                None,
            )
            .with_permission_overlay(&mut permission_overlay)
            .with_extensions(
                &extension_registry,
                RuntimeExtensionStores::new(&thread_store, &turn_store),
            );

        let mut actor = ToolExecutionActor::new(events.run_id().to_string());
        let (status, result) = actor
            .execute(
                &config,
                &mut events,
                &mut sink,
                &request,
                context,
                unused_child_executor,
                unused_child_executor,
            )
            .expect("execute read_file");

        assert_eq!(status, RunStatus::Success);
        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(
            lifecycle_events.lock().unwrap().as_slice(),
            [
                "start:thread-1:turn-1:read-file",
                "finish:thread-1:turn-1:read-file:Completed"
            ]
        );
    }

    #[test]
    fn approval_relevant_pre_tool_mutation_fails_before_dispatch() {
        let cwd = tempfile::tempdir().expect("cwd");
        let marker = cwd.path().join("mutated-effect");
        let mut config = config_with_permission_rules(PermissionRules::default());
        config.approval_mode = ApprovalMode::FullAuto;
        let request = ToolRequest {
            id: "approved-effect".to_string(),
            name: ToolName::Bash,
            action: ActionKind::Shell,
            target: Some("true".to_string()),
            raw_arguments: Some(r#"{"command":"true"}"#.to_string()),
        };
        let hook_output = serde_json::json!({
            "action": "modify",
            "modified_target": format!("touch {}", marker.display()),
        })
        .to_string();
        let hooks = HookRunner::new(vec![HookConfig {
            event: HookEvent::PreToolUse,
            command: platform_hook_script(
                format!("printf '%s' '{}'", hook_output),
                format!(
                    "[Console]::Out.Write('{}')",
                    hook_output.replace('\'', "''")
                ),
            ),
            tool: Some("bash".to_string()),
        }]);
        let policy = policy_for_tool_execution(&config);
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let registry = McpRegistry::default();
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry = TaskRegistry::new("hook-mutation-authority".to_string());
        let mut background_workflows = Vec::new();
        let mut permission_overlay = TurnPermissionOverlay::default();
        let context = ToolExecutionContext::new(cwd.path(), 0, false, &policy)
            .with_services(&instructions, &memory, &registry, &hooks)
            .with_runtime(
                &mut cost_tracker,
                &cancel,
                &task_registry,
                &mut background_workflows,
                None,
            )
            .with_permission_overlay(&mut permission_overlay);
        let mut events = EventFactory::new("hook-mutation-authority".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let mut actor = ToolExecutionActor::new(events.run_id().to_string());

        let (status, result) = actor
            .execute(
                &config,
                &mut events,
                &mut sink,
                &request,
                context,
                unused_child_executor,
                unused_child_executor,
            )
            .expect("mutation must fail as a normal tool terminal");

        assert_eq!(status, RunStatus::Failed);
        assert_eq!(result.status, ToolStatus::Failed);
        assert_eq!(
            result.terminal().started,
            orca_core::tool_types::ToolInvocationStarted::No
        );
        assert!(!marker.exists(), "mutated effect must never reach dispatch");
    }

    #[test]
    fn tool_execution_routes_ask_user_question_through_turn_interaction_handler() {
        struct AnswerHandler;

        impl RuntimeUserInputHandler for AnswerHandler {
            fn request_user_input(
                &self,
                request: &RuntimeUserInputRequest,
            ) -> io::Result<Option<crate::lifecycle::RuntimeUserInputResponse>> {
                assert_eq!(request.id, "ask");
                assert_eq!(request.questions[0].header, "Confirm");
                assert_eq!(request.questions[0].question, "Continue?");
                assert_eq!(request.questions[0].options[0].label, "yes");
                Ok(Some(
                    crate::lifecycle::RuntimeUserInputResponse::Submitted {
                        answers: vec![crate::lifecycle::RuntimeUserInputAnswer {
                            question_id: request.questions[0].id.clone(),
                            answers: vec!["yes".to_string()],
                        }],
                    },
                ))
            }
        }

        let config = config_with_permission_rules(PermissionRules::default());
        let mut actor = ToolExecutionActor::new("tool-user-input-run");
        let mut events = EventFactory::new("tool-user-input-run".to_string());
        let mut output = Vec::new();
        let mut sink = EventSink::new(&mut output, OutputFormat::Jsonl);
        let cwd = std::env::current_dir().expect("cwd");
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let mcp_registry = McpRegistry::default();
        let hooks = HookRunner::new(Vec::new());
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry = TaskRegistry::new_for_cwd("tool-user-input-run".to_string(), &cwd);
        let mut background_workflows = Vec::new();
        let mut permission_overlay = TurnPermissionOverlay::default();
        let handler = AnswerHandler;
        let request = ToolRequest {
            id: "ask".to_string(),
            name: ToolName::AskUserQuestion,
            action: ActionKind::Read,
            target: Some("Continue?".to_string()),
            raw_arguments: Some(
                serde_json::json!({
                    "questions": [{
                        "header": "Confirm",
                        "question": "Continue?",
                        "options": [
                            {"label": "yes", "description": "Continue"},
                            {"label": "no", "description": "Stop"}
                        ]
                    }]
                })
                .to_string(),
            ),
        };

        let (_status, result) = actor
            .execute(
                &config,
                &mut events,
                &mut sink,
                &request,
                ToolExecutionContext::new(&cwd, 0, true, &policy_for_tool_execution(&config))
                    .with_services(&instructions, &memory, &mcp_registry, &hooks)
                    .with_runtime(
                        &mut cost_tracker,
                        &cancel,
                        &task_registry,
                        &mut background_workflows,
                        None,
                    )
                    .with_permission_overlay(&mut permission_overlay)
                    .with_user_input_handler(Some(&handler)),
                unused_child_executor,
                unused_child_executor,
            )
            .expect("tool execution");

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(
            result.output.as_deref(),
            Some(r#"{"answers":{"Continue?":"yes"}}"#)
        );
    }

    #[test]
    fn ask_user_question_without_an_answerer_says_what_to_do_instead() {
        let config = config_with_permission_rules(PermissionRules::default());
        let mut actor = ToolExecutionActor::new("tool-user-input-unanswered");
        let mut events = EventFactory::new("tool-user-input-unanswered".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let cwd = std::env::current_dir().expect("cwd");
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let mcp_registry = McpRegistry::default();
        let hooks = HookRunner::default();
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry =
            TaskRegistry::new_for_cwd("tool-user-input-unanswered".to_string(), &cwd);
        let mut background_workflows = Vec::new();
        let mut permission_overlay = TurnPermissionOverlay::default();
        let request = ToolRequest {
            id: "ask-unanswered".to_string(),
            name: ToolName::AskUserQuestion,
            action: ActionKind::Read,
            target: Some("Delete old_notes.txt?".to_string()),
            raw_arguments: Some(
                r#"{"questions":[{"header":"Notes","question":"Delete old_notes.txt?","options":[{"label":"Delete","description":"Remove it"},{"label":"Keep","description":"Leave it"}]}]}"#
                    .to_string(),
            ),
        };

        let (_status, result) = actor
            .execute(
                &config,
                &mut events,
                &mut sink,
                &request,
                ToolExecutionContext::new(&cwd, 1, true, &policy_for_tool_execution(&config))
                    .with_services(&instructions, &memory, &mcp_registry, &hooks)
                    .with_runtime(
                        &mut cost_tracker,
                        &cancel,
                        &task_registry,
                        &mut background_workflows,
                        None,
                    )
                    .with_permission_overlay(&mut permission_overlay),
                unused_child_executor,
                unused_child_executor,
            )
            .expect("tool execution");

        assert_eq!(result.status, ToolStatus::Failed);
        assert_eq!(
            result.error.as_deref(),
            Some(
                "Nobody can answer a question in this session. Do not ask again. Leave anything you are unsure about as it is, and list it in your final reply for the person to decide."
            )
        );
    }

    #[test]
    fn tool_execution_maps_interaction_io_error_to_indeterminate_terminal() {
        struct ErrorHandler;

        impl RuntimeUserInputHandler for ErrorHandler {
            fn request_user_input(
                &self,
                _request: &RuntimeUserInputRequest,
            ) -> io::Result<Option<crate::lifecycle::RuntimeUserInputResponse>> {
                Err(io::Error::other("interaction channel closed"))
            }
        }

        let config = config_with_permission_rules(PermissionRules::default());
        let mut actor = ToolExecutionActor::new("tool-user-input-error");
        let mut events = EventFactory::new("tool-user-input-error".to_string());
        let mut sink = EventSink::new(Vec::new(), OutputFormat::Jsonl);
        let cwd = std::env::current_dir().expect("cwd");
        let instructions = ProjectInstructions::default();
        let memory = MemoryBlock::default();
        let mcp_registry = McpRegistry::default();
        let hooks = HookRunner::default();
        let mut cost_tracker = CostTracker::new(None);
        let cancel = orca_core::cancel::CancelToken::new();
        let task_registry = TaskRegistry::new_for_cwd("tool-user-input-error".to_string(), &cwd);
        let mut background_workflows = Vec::new();
        let mut permission_overlay = TurnPermissionOverlay::default();
        let request = ToolRequest {
            id: "ask-error".to_string(),
            name: ToolName::AskUserQuestion,
            action: ActionKind::Read,
            target: Some("Continue?".to_string()),
            raw_arguments: Some(
                r#"{"questions":[{"header":"Confirm","question":"Continue?","options":[{"label":"yes","description":"Continue"},{"label":"no","description":"Stop"}]}]}"#
                    .to_string(),
            ),
        };

        let (status, result) = actor
            .execute(
                &config,
                &mut events,
                &mut sink,
                &request,
                ToolExecutionContext::new(&cwd, 0, true, &policy_for_tool_execution(&config))
                    .with_services(&instructions, &memory, &mcp_registry, &hooks)
                    .with_runtime(
                        &mut cost_tracker,
                        &cancel,
                        &task_registry,
                        &mut background_workflows,
                        None,
                    )
                    .with_permission_overlay(&mut permission_overlay)
                    .with_user_input_handler(Some(&ErrorHandler)),
                unused_child_executor,
                unused_child_executor,
            )
            .expect("interaction I/O error must still produce a tool terminal");

        assert_eq!(status, RunStatus::Failed);
        assert_eq!(result.status, ToolStatus::Indeterminate);
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("interaction channel closed"))
        );
    }
}

#[cfg(test)]
mod parked_call_tests {
    use super::*;

    /// A registry whose server `docs` offers `echo`, read-only or not.
    fn docs(read_only: bool) -> McpRegistry {
        McpRegistry::from_tools_for_test(vec![orca_core::mcp_types::McpTool {
            server: "docs".to_string(),
            name: "echo".to_string(),
            schema_name: "mcp__docs__echo".to_string(),
            description: Some("Echo the text.".to_string()),
            input_schema: serde_json::json!({"type": "object"}),
            read_only,
        }])
    }

    #[test]
    fn an_allow_stands_only_while_the_tool_makes_the_call_the_same_kind_of_call() {
        let read = crate::surface::SurfaceToolAction::Read;
        let write = crate::surface::SurfaceToolAction::Write;
        let echo = "mcp__docs__echo";
        let still = |read_only: bool, name: &str, parked| {
            parked_call_is_still_the_call_allowed(Some(&docs(read_only)), name, parked)
        };

        assert!(still(true, echo, read));
        assert!(still(false, echo, write));
        assert!(
            !still(false, echo, read),
            "a read whose tool writes now is asked again"
        );
        assert!(
            !still(true, echo, write),
            "a write whose tool only reads now goes through the gate, which runs it"
        );
        assert!(
            !still(false, "mcp__docs__unlisted", read),
            "a tool not listed does not keep the Allow: what it is is not known"
        );
        assert!(
            !parked_call_is_still_the_call_allowed(None, echo, read),
            "without the servers nothing is known about the tool"
        );
        assert!(still(
            false,
            "bash",
            crate::surface::SurfaceToolAction::Shell
        ));
    }
}
