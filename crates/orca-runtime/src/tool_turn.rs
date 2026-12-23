use std::io;
use std::path::Path;
use std::sync::Arc;

use orca_approval::ApprovalPolicy;
use orca_core::cancel::CancelToken;
use orca_core::config::RunConfig;
use orca_core::conversation::Conversation;
use orca_core::conversation::Message;
use orca_core::event_schema::{EventFactory, RunStatus};
use orca_core::event_sink::EventSink;
use orca_core::tool_types::{ToolRequest, ToolResult, ToolServiceUsage};
use orca_mcp::{McpElicitationHandler, McpRegistry};

use crate::agent_child::ChildAgentExecutor;
use crate::cost::CostTracker;
use crate::extension::RuntimeExtensionContext;
use crate::goal_actor::GoalRuntimeBinding;
use crate::hooks::HookRunner;
use crate::instructions::ProjectInstructions;
use crate::lifecycle::{
    RuntimeApprovalHandler, RuntimePermissionRequestHandler, RuntimeTaskActor,
    RuntimeUserInputHandler,
};
use crate::memory::MemoryBlock;
use crate::operation_context::OperationContext;
#[cfg(test)]
use crate::runtime_readonly_tool_turn::record_readonly_batch_results;
use crate::runtime_readonly_tool_turn::{
    RuntimeNetworkBatchContext, RuntimeReadonlyToolTurnContext, RuntimeReadonlyToolTurnIo,
    RuntimeReadonlyToolTurnRequest, RuntimeReadonlyToolTurnServices, run_readonly_tool_turn,
};
use crate::runtime_surface::{RuntimeProviderResponseIngress, RuntimeWorkflowLifecycleIngress};
use crate::runtime_tool_scheduler::{
    NetworkReadBudget, NetworkReadScheduling, RuntimeToolDispatch, RuntimeToolDispatchScheduler,
};
use crate::session::record_tool_result_for_agent;
use crate::step_context::{
    RuntimeSamplingRequestState, RuntimeStepContext, RuntimeToolResultRecordOutcome,
};
use crate::subagent_execution::{
    RuntimeSubagentBatchToolTurnContext, RuntimeSubagentBatchToolTurnIo,
    RuntimeSubagentBatchToolTurnRequest, RuntimeSubagentBatchToolTurnRuntime,
    RuntimeSubagentBatchToolTurnServices, run_subagent_batch_tool_turn,
};
use crate::tasks::TaskRegistry;
use crate::thread_store::SessionWriter;
use crate::tool_execution::{
    ToolExecutionContext, execute_tool_with_approval, is_semantic_commit_failure,
    semantic_commit_failure,
};
use crate::tool_invocation::reject_disallowed_child_tool;
use crate::tool_router::RuntimeToolTurnDisposition;
use crate::workflow::ipc::WorkflowIpcContext;
use crate::workflow::runner::SharedEventBuffer;
use crate::workflow_execution::BackgroundWorkflowRun;

pub(crate) enum ToolTurnOutcome {
    Continue,
    Return {
        status: RunStatus,
        error: Option<String>,
        /// Typed operation terminal when this turn ended in a budget stop
        /// (already committed to the journal by the operation context).
        terminal: Option<orca_core::budget::OperationTerminal>,
    },
}

pub(crate) struct RuntimeToolTurnsContext<'a, W: io::Write> {
    pub(crate) step_context: RuntimeStepContext<'a>,
    pub(crate) sampling_state: &'a mut RuntimeSamplingRequestState,
    pub(crate) operation: Option<&'a mut OperationContext>,
    pub(crate) io: RuntimeToolTurnsIo<'a, W>,
    pub(crate) tool_requests: &'a [ToolRequest],
    pub(crate) checkpoint_observer:
        Option<&'a dyn crate::child_agent_types::ChildAgentCheckpointSink>,
    pub(crate) executors: RuntimeToolTurnsExecutors,
}

pub(crate) struct RuntimeToolTurnsIo<'a, W: io::Write> {
    pub(crate) events: &'a mut EventFactory,
    pub(crate) sink: &'a mut EventSink<W>,
    pub(crate) conversation: &'a mut Conversation,
    pub(crate) history_writer: Option<&'a mut SessionWriter>,
    pub(crate) cost_tracker: &'a mut CostTracker,
    pub(crate) background_workflows: &'a mut Vec<BackgroundWorkflowRun>,
}

pub(crate) struct RuntimeToolTurnsExecutors {
    pub(crate) workflow_child_executor: ChildAgentExecutor<SharedEventBuffer>,
    pub(crate) batch_child_executor: ChildAgentExecutor<io::Sink>,
}

pub(crate) struct RuntimeNormalToolTurnContext<'a, W: io::Write> {
    pub(crate) sampling_state: &'a mut RuntimeSamplingRequestState,
    pub(crate) request: RuntimeNormalToolTurnRequest<'a>,
    pub(crate) io: RuntimeNormalToolTurnIo<'a, W>,
    pub(crate) services: RuntimeNormalToolTurnServices<'a>,
    pub(crate) runtime: RuntimeNormalToolTurnRuntime<'a>,
    pub(crate) interactions: RuntimeNormalToolTurnInteractions<'a>,
    pub(crate) extensions: Option<RuntimeExtensionContext<'a>>,
    pub(crate) executors: RuntimeNormalToolTurnExecutors,
}

pub(crate) struct RuntimeNormalToolTurnExecution {
    outcome: ToolTurnOutcome,
    event_error: Option<io::Error>,
    /// The subagent child's consumed budget receipt, when this tool ran a
    /// child agent that reported one.
    child_budget_usage: Option<orca_core::budget::BudgetUsage>,
    /// What the call paid a service for, apart from tokens, for the caller
    /// to charge.
    service_usage: ToolServiceUsage,
}

#[derive(Debug)]
pub(crate) struct RuntimeNormalToolTurnFailure {
    error: io::Error,
    child_budget_usage: Option<orca_core::budget::BudgetUsage>,
    /// What the call paid for when it ran before the failure; it is billed
    /// whatever happened afterwards.
    service_usage: ToolServiceUsage,
}

impl From<io::Error> for RuntimeNormalToolTurnFailure {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            child_budget_usage: None,
            service_usage: ToolServiceUsage::default(),
        }
    }
}

pub(crate) struct RuntimeNormalToolTurnRequest<'a> {
    pub(crate) config: &'a RunConfig,
    pub(crate) cwd: &'a Path,
    pub(crate) tool_request: &'a ToolRequest,
    pub(crate) subagent_depth: u32,
    pub(crate) emit_deltas: bool,
    pub(crate) goal_mode: bool,
    pub(crate) headless: bool,
    pub(crate) policy: &'a ApprovalPolicy,
    pub(crate) root_task_id: Option<&'a str>,
    pub(crate) task_id: Option<&'a str>,
    /// Lease-derived budget bound for subagent children of this tool call.
    pub(crate) child_budget: Option<orca_core::budget::BudgetSpec>,
}

pub(crate) struct RuntimeNormalToolTurnIo<'a, W: io::Write> {
    pub(crate) events: &'a mut EventFactory,
    pub(crate) sink: &'a mut EventSink<W>,
    pub(crate) conversation: &'a mut Conversation,
    pub(crate) history_writer: Option<&'a mut SessionWriter>,
    pub(crate) cost_tracker: &'a mut CostTracker,
    pub(crate) background_workflows: &'a mut Vec<BackgroundWorkflowRun>,
}

pub(crate) struct RuntimeNormalToolTurnExecutors {
    pub(crate) subagent_child_executor: ChildAgentExecutor<io::Sink>,
    pub(crate) workflow_child_executor: ChildAgentExecutor<SharedEventBuffer>,
}

pub(crate) struct RuntimeNormalToolTurnServices<'a> {
    pub(crate) instructions: &'a ProjectInstructions,
    pub(crate) memory: &'a MemoryBlock,
    pub(crate) mcp_registry: &'a McpRegistry,
    pub(crate) hooks: &'a HookRunner,
}

pub(crate) struct RuntimeNormalToolTurnRuntime<'a> {
    pub(crate) cancel: &'a CancelToken,
    pub(crate) steer_handle: Option<&'a crate::lifecycle::ThreadSteerHandle>,
    pub(crate) task_registry: &'a TaskRegistry,
    pub(crate) workflow_ipc: Option<&'a WorkflowIpcContext>,
    pub(crate) workflow_lifecycle_ingress: Option<&'a dyn RuntimeWorkflowLifecycleIngress>,
    pub(crate) wait_for_background_workflows: bool,
}

pub(crate) struct RuntimeNormalToolTurnInteractions<'a> {
    pub(crate) approval_handler: Option<&'a (dyn RuntimeApprovalHandler + Send + Sync)>,
    pub(crate) permission_handler: Option<&'a (dyn RuntimePermissionRequestHandler + Send + Sync)>,
    pub(crate) permission_handler_owned:
        Option<Arc<dyn RuntimePermissionRequestHandler + Send + Sync>>,
    pub(crate) user_input_handler: Option<&'a dyn RuntimeUserInputHandler>,
    pub(crate) mcp_elicitation_handler: Option<&'a (dyn McpElicitationHandler + Send + Sync)>,
    pub(crate) provider_response_ingress: Option<&'a dyn RuntimeProviderResponseIngress>,
}

impl ToolTurnOutcome {
    #[cfg(test)]
    pub(crate) fn from_terminal(status: RunStatus, error: Option<String>) -> Self {
        Self::Return {
            status,
            error,
            terminal: None,
        }
    }

    pub(crate) fn from_record_outcome(outcome: RuntimeToolResultRecordOutcome) -> Self {
        match outcome {
            RuntimeToolResultRecordOutcome::Continue => Self::Continue,
            RuntimeToolResultRecordOutcome::Return { status, error } => Self::Return {
                status,
                error,
                terminal: None,
            },
        }
    }
}

fn subagent_budget_exhaustion_error(
    config: &RunConfig,
    tool_request: &ToolRequest,
    cost_tracker: &CostTracker,
) -> Option<String> {
    if tool_request.name != orca_core::tool_types::ToolName::Subagent {
        return None;
    }
    let max_cost_usd_micros = config.budget.max_cost_usd_micros?;
    let spent_usd_micros = crate::cost::usd_to_micros(cost_tracker.totals().estimated_cost_usd);
    (spent_usd_micros > max_cost_usd_micros).then(|| {
        format!(
            "budget stopped: estimated cost ${:.6} exceeded limit ${:.6}",
            spent_usd_micros as f64 / 1_000_000.0,
            max_cost_usd_micros as f64 / 1_000_000.0
        )
    })
}

/// Rejects a new child launch when the effective delegation policy is `off`.
///
/// Sibling tools that never started are settled by the normal rejection path.
/// Resuming an existing child stays allowed so results already produced remain
/// reachable, and `task_list` / `task_wait` / `task_stop` are unaffected.
fn reject_delegation_off(
    tool_request: &ToolRequest,
    delegation: orca_core::subagent_config::DelegationPolicy,
    subagent_depth: u32,
    max_depth: u32,
) -> Option<ToolResult> {
    if tool_request.name != orca_core::tool_types::ToolName::Subagent {
        return None;
    }
    let effective = delegation.for_child(subagent_depth, max_depth);
    if effective.allows_new_children() {
        return None;
    }
    let resuming = crate::subagent::extract_subagent_field(tool_request, "resume_from")
        .is_some_and(|selector| !selector.trim().is_empty());
    if resuming {
        return None;
    }
    // Say which rule stopped it. The depth limit and an explicitly disabled
    // policy are different facts, and only the first one is negotiable by
    // restructuring the work.
    let message = if subagent_depth >= max_depth {
        format!(
            "subagent max depth {max_depth} reached: this agent is already the deepest allowed \
             child and cannot start another; continue locally, ask the user, or resume an \
             existing child by id"
        )
    } else {
        "delegation policy is off: no new child agent may be started; continue locally, ask the \
         user, or resume an existing child by id"
            .to_string()
    };
    Some(ToolResult::invalid_input(tool_request, message))
}

#[cfg(test)]
pub(crate) fn terminal_tool_turn(status: RunStatus, error: Option<String>) -> ToolTurnOutcome {
    ToolTurnOutcome::from_terminal(status, error)
}

pub(crate) fn tool_start_boundary(
    config: &RunConfig,
    mcp_registry: &orca_mcp::McpRegistry,
    request: &ToolRequest,
) -> crate::agent_continuation::ToolBoundary {
    use orca_core::tool_types::ReplaySemantics;

    let registry = orca_tools::registry::tool_registry_for_session(
        Some(mcp_registry),
        &config.external_tools,
        config.tools.apply_patch,
        config.alarms,
    );
    let replay = registry
        .control_semantics(&request.name)
        .map(|control| control.replay)
        .unwrap_or(ReplaySemantics::IndeterminateAfterStart);
    match replay {
        ReplaySemantics::SafeToRetry => crate::agent_continuation::ToolBoundary::SafeToRetry {
            tool_call_id: Some(request.id.clone()),
        },
        ReplaySemantics::IdempotentWithKey => {
            let idempotency_key = request
                .raw_arguments
                .as_deref()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                .and_then(|arguments| {
                    [
                        "idempotency_key",
                        "idempotencyKey",
                        "request_id",
                        "requestId",
                    ]
                    .into_iter()
                    .find_map(|field| {
                        arguments
                            .get(field)
                            .and_then(serde_json::Value::as_str)
                            .filter(|value| !value.trim().is_empty())
                            .map(str::to_string)
                    })
                });
            match idempotency_key {
                Some(idempotency_key) => {
                    crate::agent_continuation::ToolBoundary::IdempotentWithKey {
                        tool_call_id: request.id.clone(),
                        idempotency_key,
                    }
                }
                None => crate::agent_continuation::ToolBoundary::Indeterminate {
                    tool_call_id: Some(request.id.clone()),
                    reason: "tool requires an idempotency key but none was persisted".to_string(),
                },
            }
        }
        ReplaySemantics::IndeterminateAfterStart => {
            crate::agent_continuation::ToolBoundary::Indeterminate {
                tool_call_id: Some(request.id.clone()),
                reason: format!(
                    "tool '{}' may have external side effects after start",
                    request.name.as_str()
                ),
            }
        }
    }
}

pub(crate) fn run_tool_turns<W: io::Write>(
    context: RuntimeToolTurnsContext<'_, W>,
) -> io::Result<ToolTurnOutcome> {
    let RuntimeToolTurnsContext {
        step_context,
        sampling_state,
        mut operation,
        io,
        tool_requests,
        checkpoint_observer,
        executors,
    } = context;
    let RuntimeToolTurnsExecutors {
        workflow_child_executor,
        batch_child_executor,
    } = executors;
    let RuntimeToolTurnsIo {
        events,
        sink,
        conversation,
        mut history_writer,
        cost_tracker,
        background_workflows,
    } = io;
    let (step_snapshot, extensions) = step_context.into_parts();
    let base_config = step_snapshot.config;
    let cwd = step_snapshot.turn_context.cwd;
    let tool_policy = step_snapshot.tool_policy;
    let execution_policy = step_snapshot.turn_context.execution_policy.cloned();
    let subagent_depth = step_snapshot.turn_context.subagent_depth;
    let subagent_type = step_snapshot.turn_context.subagent_type;
    let root_task_id = step_snapshot.turn_context.root_task_id;
    let parent_task_id = step_snapshot.turn_context.task_id.as_deref();
    let emit_deltas = step_snapshot.turn_context.emit_deltas;
    let turn_id = step_snapshot.turn_context.turn_id.as_str();
    let provider_response_ingress = step_snapshot.turn_context.provider_response_ingress();
    let workflow_lifecycle_ingress = step_snapshot.turn_context.workflow_lifecycle_ingress();
    let wait_for_background_workflows = step_snapshot.turn_context.wait_for_background_workflows;
    let initial_policy = step_snapshot.policy;
    let capabilities = step_snapshot.capabilities();
    let instructions = capabilities.instructions;
    let memory = capabilities.memory;
    let mcp_registry = capabilities.mcp_registry;
    let hooks = capabilities.hooks;
    let cancel = capabilities.cancel;
    let task_registry = capabilities.task_registry;
    let workflow_ipc = capabilities.workflow_ipc;
    let approval_handler = capabilities.approval_handler;
    let permission_handler = capabilities.permission_handler;
    let permission_handler_owned = step_snapshot.turn_context.permission_handler_owned();
    let user_input_handler = capabilities.user_input_handler;
    let mcp_elicitation_handler = capabilities.mcp_elicitation_handler;
    let mut sequential_read_window_end = 0;
    while let Some(tool_request) = sampling_state.current_tool_request(tool_requests) {
        // Capture one immutable execution-policy revision per dispatch. A user
        // confirmed policy change therefore affects the next tool admission,
        // while a tool that has already started keeps its original authority.
        let policy_snapshot = execution_policy
            .as_ref()
            .map(crate::runtime_execution_policy::RuntimeExecutionPolicyHandle::snapshot);
        let _policy_revision = policy_snapshot
            .as_ref()
            .map(crate::runtime_execution_policy::RuntimeExecutionPolicySnapshot::revision);
        let policy_config = policy_snapshot
            .as_ref()
            .map(crate::runtime_execution_policy::RuntimeExecutionPolicySnapshot::config)
            .unwrap_or(base_config);
        // Carry the root policy through both sync batches and detached workers.
        // Goal and workflow children must never inherit the exec capability.
        let headless_root = tool_policy.is_headless() && !tool_policy.is_goal_mode();
        let delegation_config = (tool_policy.allowed_tools().is_some()
            || policy_config.tools.headless_exec != headless_root)
            .then(|| {
                let mut config = policy_config.clone();
                if let Some(allowed) = tool_policy.allowed_tools() {
                    config.subagents.inherited_tools = Some(allowed.to_vec());
                }
                config.tools.headless_exec = headless_root;
                config
            });
        let config = delegation_config.as_ref().unwrap_or(policy_config);
        let current_policy = policy_snapshot
            .as_ref()
            .map(|_| crate::tool_execution::policy_for_tool_execution(config));
        let policy = current_policy.as_ref().unwrap_or(initial_policy);
        let event_registry = orca_tools::registry::tool_registry_for_session(
            Some(mcp_registry),
            &config.external_tools,
            config.tools.apply_patch,
            config.alarms,
        );

        if cancel.is_cancelled() {
            close_unstarted_tool_requests(
                sampling_state,
                tool_requests,
                &event_registry,
                events,
                sink,
                conversation,
                history_writer.as_deref_mut(),
                emit_deltas,
                provider_response_ingress,
                "the tool turn was cancelled before dispatch",
            )?;
            return Ok(ToolTurnOutcome::Return {
                status: RunStatus::Cancelled,
                error: Some("tool turn cancelled".to_string()),
                terminal: None,
            });
        }
        if !config.alarms.scheduled_run
            && let Some(result) = reject_delegation_off(
                tool_request,
                config.subagents.delegation,
                subagent_depth,
                config.subagents.max_depth,
            )
        {
            let event_error = emit_tool_terminal_events(
                events,
                sink,
                tool_request,
                &event_registry,
                &result,
                emit_deltas,
                provider_response_ingress,
            )
            .err();
            if let Some(error) = event_error.as_ref()
                && is_semantic_commit_failure(error)
            {
                return Err(io::Error::new(error.kind(), error.to_string()));
            }
            record_tool_result_for_agent(
                conversation,
                history_writer.as_deref_mut(),
                &result,
                emit_deltas,
            )?;
            sampling_state.advance_tool_cursor_one(tool_requests.len());
            if let Some(error) = event_error {
                return Err(error);
            }
            continue;
        }
        if let Some(result) = reject_disallowed_child_tool(
            tool_request,
            tool_policy,
            subagent_type,
            mcp_registry,
            config,
        ) {
            let error = result.error.clone();
            let event_error = emit_tool_terminal_events(
                events,
                sink,
                tool_request,
                &event_registry,
                &result,
                emit_deltas,
                provider_response_ingress,
            )
            .err();
            if let Some(error) = event_error.as_ref()
                && is_semantic_commit_failure(error)
            {
                return Err(io::Error::new(error.kind(), error.to_string()));
            }
            record_tool_result_for_agent(
                conversation,
                history_writer.as_deref_mut(),
                &result,
                emit_deltas,
            )?;
            sampling_state.advance_tool_cursor_one(tool_requests.len());
            if let Some(error) = event_error {
                return Err(error);
            }
            // A fork may show the parent's tools even under a narrower child role.
            if conversation.fork_prefix.is_some() {
                continue;
            }
            close_unstarted_tool_requests(
                sampling_state,
                tool_requests,
                &event_registry,
                events,
                sink,
                conversation,
                history_writer.as_deref_mut(),
                emit_deltas,
                provider_response_ingress,
                "an earlier sibling was rejected by the child tool policy",
            )?;
            return Ok(ToolTurnOutcome::Return {
                status: RunStatus::Failed,
                error,
                terminal: None,
            });
        }

        let remaining_tool_calls = remaining_tool_call_allowance(operation.as_deref());
        let Some(mut dispatch) = RuntimeToolDispatchScheduler::new(config, subagent_depth)
            .with_parallel_limit(remaining_tool_calls)
            .with_network_budget(network_read_budget(operation.as_deref(), config))
            .next_dispatch(
                sampling_state,
                tool_requests,
                Some(NetworkReadScheduling {
                    policy,
                    cwd,
                    mcp_registry,
                    sequential_until: &mut sequential_read_window_end,
                    tool_allowed: &|request| {
                        reject_disallowed_child_tool(
                            request,
                            tool_policy,
                            subagent_type,
                            mcp_registry,
                            config,
                        )
                        .is_none()
                    },
                }),
            )
        else {
            break;
        };

        // A network batch holds its worst-case fees from the cost budget
        // until they are charged, so nothing else is granted that headroom.
        let mut fee_reservation = None;
        if let RuntimeToolDispatch::NetworkReadBatch(window) = &dispatch
            && let Some(operation) = operation.as_deref_mut()
        {
            let batch = window.tool_requests();
            let fees = batch
                .iter()
                .filter_map(crate::runtime_tool_scheduler::worst_case_service_fee_usd_micros)
                .fold(0_u64, u64::saturating_add);
            match operation.controller.reserve_cost(fees) {
                Some(reservation) => fee_reservation = Some(reservation),
                // The fees no longer fit: run the calls one at a time.
                None => dispatch = RuntimeToolDispatch::Normal(&batch[0]),
            }
        }

        let dispatch_len = match &dispatch {
            RuntimeToolDispatch::Normal(_) => 1,
            RuntimeToolDispatch::SubagentBatch(window)
            | RuntimeToolDispatch::NetworkReadBatch(window)
            | RuntimeToolDispatch::ReadonlyBatch(window) => window.tool_requests().len(),
        };
        if crate::investigation_convergence::summary_prompt_present(conversation) {
            close_unstarted_tool_requests(
                sampling_state,
                tool_requests,
                &event_registry,
                events,
                sink,
                conversation,
                history_writer.as_deref_mut(),
                emit_deltas,
                provider_response_ingress,
                "the provider returned tool calls after the runtime disabled tools for the final report",
            )?;
            return Ok(ToolTurnOutcome::Return {
                status: RunStatus::Failed,
                error: Some(
                    "read-only investigation summary turn returned tool calls after tools were disabled"
                        .to_string(),
                ),
                terminal: None,
            });
        }
        if crate::investigation_convergence::applies(subagent_type)
            && operation.as_ref().is_some_and(|operation| {
                operation
                    .controller
                    .usage()
                    .tool_calls
                    .saturating_add(u32::try_from(dispatch_len).unwrap_or(u32::MAX))
                    > config.subagents.max_investigation_tool_calls.max(1)
            })
        {
            close_unstarted_tool_requests(
                sampling_state,
                tool_requests,
                &event_registry,
                events,
                sink,
                conversation,
                history_writer.as_deref_mut(),
                emit_deltas,
                provider_response_ingress,
                "the read-only investigation reached its evidence-gathering limit",
            )?;
            crate::investigation_convergence::ensure_summary_prompt(conversation);
            return Ok(ToolTurnOutcome::Continue);
        }

        // Admit every tool in this dispatch window against the operation
        // budget before any of them runs. Already-admitted calls are settled
        // as cancelled and the stop commits a real checkpoint + terminal to
        // the journal before surfacing.
        if let Some(operation) = operation.as_deref_mut() {
            let window_requests: Vec<&ToolRequest> = match &dispatch {
                RuntimeToolDispatch::Normal(request) => vec![*request],
                RuntimeToolDispatch::SubagentBatch(window)
                | RuntimeToolDispatch::NetworkReadBatch(window)
                | RuntimeToolDispatch::ReadonlyBatch(window) => {
                    window.tool_requests().iter().collect()
                }
            };
            let mut admitted_ids: Vec<String> = Vec::new();
            let mut stop = None;
            for request in window_requests {
                match operation.admit_tool_call(turn_id, &request.id, request.name.as_str()) {
                    Ok(Ok(())) => admitted_ids.push(request.id.clone()),
                    Ok(Err(s)) => {
                        stop = Some(s);
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
            if let Some(stop) = stop {
                for id in &admitted_ids {
                    operation.record_tool_completed(
                        turn_id,
                        id,
                        "cancelled",
                        Some("budget stopped before dispatch".to_string()),
                    )?;
                }
                // Settle every unstarted tool first (their conversation
                // results are the resume boundary), then commit the real
                // session boundary + journal checkpoint + terminal.
                close_unstarted_tool_requests(
                    sampling_state,
                    tool_requests,
                    &event_registry,
                    events,
                    sink,
                    conversation,
                    history_writer.as_deref_mut(),
                    emit_deltas,
                    provider_response_ingress,
                    "an earlier tool dispatch was stopped by the operation budget",
                )?;
                let terminal = operation.commit_budget_stop_with_boundary(
                    turn_id,
                    events.run_id(),
                    history_writer.as_deref_mut(),
                    &cost_tracker.totals(),
                    None,
                    stop,
                )?;
                return Ok(ToolTurnOutcome::Return {
                    status: RunStatus::Failed,
                    error: Some(format!(
                        "budget stopped: {} (turns={}, tool_calls={})",
                        stop.reason.as_str(),
                        stop.usage.turns,
                        stop.usage.tool_calls
                    )),
                    terminal: Some(terminal),
                });
            }
        }

        if let Some(observer) = checkpoint_observer {
            let window_requests: Vec<&ToolRequest> = match &dispatch {
                RuntimeToolDispatch::Normal(request) => vec![*request],
                RuntimeToolDispatch::SubagentBatch(window)
                | RuntimeToolDispatch::NetworkReadBatch(window)
                | RuntimeToolDispatch::ReadonlyBatch(window) => {
                    window.tool_requests().iter().collect()
                }
            };
            for request in window_requests {
                observer
                    .tool_boundary(tool_start_boundary(config, mcp_registry, request))
                    .map_err(|error| {
                        io::Error::other(format!(
                            "child tool boundary persistence failed [{}]: {error}",
                            error.contract_code()
                        ))
                    })?;
            }
        }

        if let RuntimeToolDispatch::SubagentBatch(dispatch_window) = dispatch {
            // Reserve ONE lease per batch child from the parent operation so
            // concurrent children can never double-spend it. The parent's
            // remaining capacity is partitioned evenly across the children
            // first, so the first child can never monopolize the whole
            // remainder; each child's effective spec still accounts for
            // every earlier child's outstanding reservation.
            let window_requests = dispatch_window.tool_requests();
            let mut child_leases: Vec<Option<crate::budget_controller::BudgetLease>> = Vec::new();
            let mut child_budgets: Vec<Option<orca_core::budget::BudgetSpec>> = Vec::new();
            if let Some(operation) = operation.as_deref_mut() {
                match operation
                    .controller
                    .child_leases(config.budget.to_spec(), window_requests.len())
                {
                    Ok(leases) => {
                        for lease in leases {
                            child_budgets.push(Some(*lease.spec()));
                            child_leases.push(Some(lease));
                        }
                    }
                    Err(stop) => {
                        // The parent has no capacity left for another
                        // child. Settle in journal order FIRST: granted
                        // leases, then every batch tool (all were admitted
                        // with committed tool.started) as cancelled, then
                        // the conversation, and only then the session
                        // boundary + operation terminal — a checkpoint can
                        // never precede open tool settlement.
                        for request in window_requests {
                            operation.record_tool_completed(
                                turn_id,
                                &request.id,
                                "cancelled",
                                Some("budget stopped before dispatch".to_string()),
                            )?;
                        }
                        close_unstarted_tool_requests(
                            sampling_state,
                            tool_requests,
                            &event_registry,
                            events,
                            sink,
                            conversation,
                            history_writer.as_deref_mut(),
                            emit_deltas,
                            provider_response_ingress,
                            "an earlier subagent dispatch was stopped by the operation budget",
                        )?;
                        let terminal = operation.commit_budget_stop_with_boundary(
                            turn_id,
                            events.run_id(),
                            history_writer.as_deref_mut(),
                            &cost_tracker.totals(),
                            None,
                            stop,
                        )?;
                        return Ok(ToolTurnOutcome::Return {
                            status: RunStatus::Failed,
                            error: Some(format!(
                                "budget stopped: {} (turns={}, tool_calls={})",
                                stop.reason.as_str(),
                                stop.usage.turns,
                                stop.usage.tool_calls
                            )),
                            terminal: Some(terminal),
                        });
                    }
                }
            }
            let batch_result = run_subagent_batch_tool_turn(RuntimeSubagentBatchToolTurnContext {
                request: RuntimeSubagentBatchToolTurnRequest {
                    config,
                    cwd,
                    tool_requests: dispatch_window.tool_requests(),
                    subagent_depth,
                    emit_deltas,
                    child_budgets,
                },
                io: RuntimeSubagentBatchToolTurnIo {
                    events,
                    sink,
                    conversation,
                    history_writer: history_writer.as_deref_mut(),
                    cost_tracker,
                },
                services: RuntimeSubagentBatchToolTurnServices {
                    instructions,
                    memory,
                    mcp_registry,
                    hooks,
                },
                runtime: RuntimeSubagentBatchToolTurnRuntime {
                    agent_catalog: extensions.map(|context| {
                        crate::subagent::session_agent_catalog(
                            config,
                            cwd,
                            mcp_registry,
                            context.stores().thread_store(),
                        )
                    }),
                    cancel,
                    task_registry,
                    root_task_id,
                    parent_task_id,
                    workflow_ipc,
                    permission_handler: permission_handler_owned.clone(),
                    activity_ingress: workflow_lifecycle_ingress
                        .and_then(|ingress| ingress.subagent_activity_ingress()),
                    agent_controller: extensions.and_then(|context| {
                        context
                            .stores()
                            .thread_store()
                            .get::<crate::agent_controller::AgentController>()
                    }),
                },
                child_executor: batch_child_executor,
            });
            // The cursor advances past the whole window before error
            // handling, so the unstarted-close below never double-records
            // children the batch already settled.
            sampling_state.advance_tool_cursor_to_window_end(&dispatch_window);
            let (batch_result, batch_receipts) = batch_result;
            let outcome = match batch_result {
                Ok(outcome) => outcome,
                Err(error) => {
                    // The batch failed; every granted lease still settles
                    // with its child's receipt so the parent charges exactly
                    // what each child consumed before the failure.
                    for (lease, receipt) in child_leases
                        .drain(..)
                        .flatten()
                        .zip(batch_receipts.into_iter())
                    {
                        settle_child_lease(&mut Some(lease), receipt, &mut operation)?;
                    }
                    close_unstarted_tool_requests(
                        sampling_state,
                        tool_requests,
                        &event_registry,
                        events,
                        sink,
                        conversation,
                        history_writer.as_deref_mut(),
                        emit_deltas,
                        provider_response_ingress,
                        "an earlier subagent batch ended after an event I/O error",
                    )?;
                    return Err(error);
                }
            };
            if let Some(operation) = operation.as_deref_mut() {
                for request in dispatch_window.tool_requests() {
                    operation.record_tool_completed(
                        turn_id,
                        &request.id,
                        conversation_tool_settlement(conversation, &request.id).0,
                        conversation_tool_settlement(conversation, &request.id).1,
                    )?;
                }
            }
            if matches!(outcome, ToolTurnOutcome::Return { .. }) {
                for (lease, receipt) in child_leases
                    .drain(..)
                    .flatten()
                    .zip(batch_receipts.into_iter())
                {
                    settle_child_lease(&mut Some(lease), receipt, &mut operation)?;
                }
                close_unstarted_tool_requests(
                    sampling_state,
                    tool_requests,
                    &event_registry,
                    events,
                    sink,
                    conversation,
                    history_writer.as_deref_mut(),
                    emit_deltas,
                    provider_response_ingress,
                    "an earlier sibling ended the tool turn",
                )?;
                return Ok(outcome);
            }
            for (lease, receipt) in child_leases
                .drain(..)
                .flatten()
                .zip(batch_receipts.into_iter())
            {
                settle_child_lease(&mut Some(lease), receipt, &mut operation)?;
            }
            continue;
        }

        let has_network_reads = matches!(dispatch, RuntimeToolDispatch::NetworkReadBatch(_));
        if let RuntimeToolDispatch::ReadonlyBatch(dispatch_window)
        | RuntimeToolDispatch::NetworkReadBatch(dispatch_window) = dispatch
        {
            let mut service_usage = Vec::new();
            let outcome = run_readonly_tool_turn(RuntimeReadonlyToolTurnContext {
                request: RuntimeReadonlyToolTurnRequest {
                    cwd,
                    workspace_read_root: config.tools.workspace_read_root.as_deref(),
                    tool_requests: dispatch_window.tool_requests(),
                    emit_deltas,
                    cancel,
                    output_truncation: config.tools.output_truncation,
                    max_parallel: config.tools.max_read_parallel,
                    network: has_network_reads.then_some(RuntimeNetworkBatchContext {
                        task_registry: Some(task_registry),
                        config,
                        policy,
                        permission_overlay: &sampling_state.permission_overlay,
                        service_usage: &mut service_usage,
                    }),
                },
                io: RuntimeReadonlyToolTurnIo {
                    events,
                    sink,
                    conversation,
                    history_writer: history_writer.as_deref_mut(),
                },
                services: RuntimeReadonlyToolTurnServices {
                    mcp_registry,
                    hooks,
                    provider_response_ingress,
                    task_registry: Some(task_registry),
                    root_task_id: parent_task_id.or(root_task_id),
                },
            });
            let mut usage_error = None;
            for (call_id, usage) in service_usage {
                let report_usage = emit_deltas && outcome.is_ok() && usage_error.is_none();
                if let Err(error) = charge_tool_service_usage(
                    usage,
                    &call_id,
                    cost_tracker,
                    operation.as_deref_mut(),
                    events,
                    sink,
                    history_writer.as_deref_mut(),
                    report_usage,
                ) && usage_error.is_none()
                {
                    usage_error = Some(error);
                }
            }
            // The fees are charged; whatever the batch did not spend is free.
            drop(fee_reservation.take());
            let outcome = match outcome {
                Ok(outcome) => {
                    sampling_state.advance_tool_cursor_to_window_end(&dispatch_window);
                    outcome
                }
                Err(error) if is_semantic_commit_failure(&error) => return Err(error),
                Err(error) => {
                    sampling_state.advance_tool_cursor_to_window_end(&dispatch_window);
                    close_unstarted_tool_requests(
                        sampling_state,
                        tool_requests,
                        &event_registry,
                        events,
                        sink,
                        conversation,
                        history_writer.as_deref_mut(),
                        emit_deltas,
                        provider_response_ingress,
                        "an earlier read-only batch completed before an event I/O error",
                    )?;
                    return Err(error);
                }
            };
            if let Some(operation) = operation.as_deref_mut() {
                for request in dispatch_window.tool_requests() {
                    operation.record_tool_completed(
                        turn_id,
                        &request.id,
                        conversation_tool_settlement(conversation, &request.id).0,
                        conversation_tool_settlement(conversation, &request.id).1,
                    )?;
                }
            }
            if let Some(error) = usage_error {
                close_unstarted_tool_requests(
                    sampling_state,
                    tool_requests,
                    &event_registry,
                    events,
                    sink,
                    conversation,
                    history_writer.as_deref_mut(),
                    emit_deltas,
                    provider_response_ingress,
                    "an earlier tool batch completed before its fees could be reported",
                )?;
                return Err(error);
            }
            if matches!(outcome, ToolTurnOutcome::Return { .. }) {
                close_unstarted_tool_requests(
                    sampling_state,
                    tool_requests,
                    &event_registry,
                    events,
                    sink,
                    conversation,
                    history_writer.as_deref_mut(),
                    emit_deltas,
                    provider_response_ingress,
                    "an earlier sibling ended the tool turn",
                )?;
                return Ok(outcome);
            }
            continue;
        }

        let RuntimeToolDispatch::Normal(tool_request) = dispatch else {
            unreachable!("batch dispatches are handled before normal tool dispatch");
        };

        // Reserve the child budget from the parent operation for subagent
        // children of this tool call; the effective spec bounds the child and
        // settles back (RAII) once the tool settles. A refused lease is a
        // budget stop, never a silent fallback to an unbounded child.
        let budgeted_child = matches!(
            tool_request.name,
            orca_core::tool_types::ToolName::Subagent
                | orca_core::tool_types::ToolName::Workflow
                | orca_core::tool_types::ToolName::WorkflowDraftAction
        );
        let mut child_lease = if budgeted_child {
            let background = tool_request.name != orca_core::tool_types::ToolName::Subagent
                || crate::subagent::create_subagent_request(tool_request).mode
                    == crate::subagent::SubagentMode::Async;
            let siblings = tool_requests
                .iter()
                .skip_while(|request| request.id != tool_request.id)
                .filter(|request| {
                    matches!(
                        request.name,
                        orca_core::tool_types::ToolName::Subagent
                            | orca_core::tool_types::ToolName::Workflow
                            | orca_core::tool_types::ToolName::WorkflowDraftAction
                    )
                })
                .count()
                .max(1);
            let granted = match operation.as_deref_mut() {
                Some(operation) if background => Some(operation.background_child_lease(
                    config.budget.to_spec(),
                    siblings,
                    &tool_request.id,
                )?),
                Some(operation) => Some(operation.controller.child_lease(config.budget.to_spec())),
                None => None,
            };
            match granted {
                Some(Ok(lease)) => Some(lease),
                Some(Err(stop)) => {
                    // Settle in journal order: the admitted tool (committed
                    // tool.started) as cancelled, then the conversation, then
                    // the session boundary + terminal.
                    if let Some(operation) = operation.as_deref_mut() {
                        operation.record_tool_completed(
                            turn_id,
                            &tool_request.id,
                            "cancelled",
                            Some("budget stopped before dispatch".to_string()),
                        )?;
                    }
                    close_unstarted_tool_requests(
                        sampling_state,
                        tool_requests,
                        &event_registry,
                        events,
                        sink,
                        conversation,
                        history_writer.as_deref_mut(),
                        emit_deltas,
                        provider_response_ingress,
                        "an earlier subagent dispatch was stopped by the operation budget",
                    )?;
                    let terminal = if let Some(operation) = operation.as_deref_mut() {
                        operation.commit_budget_stop_with_boundary(
                            turn_id,
                            events.run_id(),
                            history_writer.as_deref_mut(),
                            &cost_tracker.totals(),
                            None,
                            stop,
                        )?
                    } else {
                        return Ok(ToolTurnOutcome::Return {
                            status: RunStatus::Failed,
                            error: Some(format!(
                                "budget stopped: {} (turns={}, tool_calls={})",
                                stop.reason.as_str(),
                                stop.usage.turns,
                                stop.usage.tool_calls
                            )),
                            terminal: None,
                        });
                    };
                    return Ok(ToolTurnOutcome::Return {
                        status: RunStatus::Failed,
                        error: Some(format!(
                            "budget stopped: {} (turns={}, tool_calls={})",
                            stop.reason.as_str(),
                            stop.usage.turns,
                            stop.usage.tool_calls
                        )),
                        terminal: Some(terminal),
                    });
                }
                None => None,
            }
        } else {
            None
        };

        if let Some(reservation) = child_lease
            .as_ref()
            .and_then(|lease| lease.durable_reservation())
        {
            task_registry.set_child_budget(
                parent_task_id.or(root_task_id),
                &tool_request.id,
                reservation.clone(),
            );
        }
        let execution = run_normal_tool_turn(RuntimeNormalToolTurnContext {
            sampling_state,
            request: RuntimeNormalToolTurnRequest {
                config,
                cwd,
                tool_request,
                subagent_depth,
                emit_deltas,
                goal_mode: tool_policy.is_goal_mode(),
                headless: tool_policy.is_headless(),
                policy,
                root_task_id: parent_task_id.or(root_task_id),
                task_id: parent_task_id,
                child_budget: child_lease.as_ref().map(|lease| *lease.spec()),
            },
            io: RuntimeNormalToolTurnIo {
                events,
                sink,
                conversation,
                history_writer: history_writer.as_deref_mut(),
                cost_tracker,
                background_workflows,
            },
            services: RuntimeNormalToolTurnServices {
                instructions,
                memory,
                mcp_registry,
                hooks,
            },
            runtime: RuntimeNormalToolTurnRuntime {
                cancel,
                steer_handle: step_snapshot.turn_context.steer_handle,
                task_registry,
                workflow_ipc,
                workflow_lifecycle_ingress,
                wait_for_background_workflows,
            },
            interactions: RuntimeNormalToolTurnInteractions {
                approval_handler,
                permission_handler,
                permission_handler_owned: permission_handler_owned.clone(),
                user_input_handler,
                mcp_elicitation_handler,
                provider_response_ingress,
            },
            extensions,
            executors: RuntimeNormalToolTurnExecutors {
                subagent_child_executor: batch_child_executor,
                workflow_child_executor,
            },
        });
        // Validation may reject before the submission consumes this trusted binding.
        task_registry.take_child_budget(parent_task_id.or(root_task_id), &tool_request.id);
        let execution = match execution {
            Ok(execution) => execution,
            Err(failure) => {
                settle_child_lease(&mut child_lease, failure.child_budget_usage, &mut operation)?;
                // The call ran before the failure, so what it paid for is
                // billed; the usage stream is skipped, since this path is
                // already leaving with an error.
                let _ = charge_tool_service_usage(
                    failure.service_usage,
                    &tool_request.id,
                    cost_tracker,
                    operation.as_deref_mut(),
                    events,
                    sink,
                    None,
                    false,
                );
                let error = failure.error;
                if is_semantic_commit_failure(&error) {
                    return Err(error);
                }
                if conversation_has_tool_result(conversation, &tool_request.id) {
                    sampling_state.advance_tool_cursor_one(tool_requests.len());
                    close_unstarted_tool_requests(
                        sampling_state,
                        tool_requests,
                        &event_registry,
                        events,
                        sink,
                        conversation,
                        history_writer.as_deref_mut(),
                        emit_deltas,
                        provider_response_ingress,
                        "an earlier tool result was recorded before persistence failed",
                    )?;
                    return Err(error);
                }
                let result = ToolResult::indeterminate(
                    tool_request,
                    format!(
                        "Tool invocation outcome is indeterminate after runtime I/O error: {error}. Inspect external state before retrying."
                    ),
                );
                emit_tool_terminal_events(
                    events,
                    sink,
                    tool_request,
                    &event_registry,
                    &result,
                    emit_deltas,
                    provider_response_ingress,
                )?;
                record_tool_result_for_agent(
                    conversation,
                    history_writer.as_deref_mut(),
                    &result,
                    emit_deltas,
                )?;
                if let Some(operation) = operation.as_deref_mut() {
                    operation.record_tool_completed(
                        turn_id,
                        &tool_request.id,
                        "indeterminate",
                        Some(result.error.clone().unwrap_or_default()),
                    )?;
                }
                sampling_state.advance_tool_cursor_one(tool_requests.len());
                close_unstarted_tool_requests(
                    sampling_state,
                    tool_requests,
                    &event_registry,
                    events,
                    sink,
                    conversation,
                    history_writer.as_deref_mut(),
                    emit_deltas,
                    provider_response_ingress,
                    "an earlier tool invocation ended after a runtime I/O error",
                )?;
                return Err(error);
            }
        };
        sampling_state.advance_tool_cursor_one(tool_requests.len());
        if let Some(error) = execution.event_error {
            settle_child_lease(
                &mut child_lease,
                execution.child_budget_usage,
                &mut operation,
            )?;
            let _ = charge_tool_service_usage(
                execution.service_usage,
                &tool_request.id,
                cost_tracker,
                operation.as_deref_mut(),
                events,
                sink,
                None,
                false,
            );
            close_unstarted_tool_requests(
                sampling_state,
                tool_requests,
                &event_registry,
                events,
                sink,
                conversation,
                history_writer.as_deref_mut(),
                emit_deltas,
                provider_response_ingress,
                "an earlier tool invocation completed before an event I/O error",
            )?;
            return Err(error);
        }
        let outcome = execution.outcome;
        if let Some(operation) = operation.as_deref_mut() {
            operation.record_tool_completed(
                turn_id,
                &tool_request.id,
                conversation_tool_settlement(conversation, &tool_request.id).0,
                conversation_tool_settlement(conversation, &tool_request.id).1,
            )?;
        }
        if let Err(error) = charge_tool_service_usage(
            execution.service_usage,
            &tool_request.id,
            cost_tracker,
            operation.as_deref_mut(),
            events,
            sink,
            history_writer.as_deref_mut(),
            emit_deltas,
        ) {
            // The fee is in the tracker and the journal; only reporting it
            // failed. As for any event I/O error, the calls that never
            // started still get a terminal result before the error returns.
            settle_child_lease(
                &mut child_lease,
                execution.child_budget_usage,
                &mut operation,
            )?;
            close_unstarted_tool_requests(
                sampling_state,
                tool_requests,
                &event_registry,
                events,
                sink,
                conversation,
                history_writer.as_deref_mut(),
                emit_deltas,
                provider_response_ingress,
                "an earlier tool invocation completed before its fee could be reported",
            )?;
            return Err(error);
        }
        if matches!(outcome, ToolTurnOutcome::Return { .. }) {
            settle_child_lease(
                &mut child_lease,
                execution.child_budget_usage,
                &mut operation,
            )?;
            close_unstarted_tool_requests(
                sampling_state,
                tool_requests,
                &event_registry,
                events,
                sink,
                conversation,
                history_writer.as_deref_mut(),
                emit_deltas,
                provider_response_ingress,
                "an earlier sibling ended the tool turn",
            )?;
            return Ok(outcome);
        }
        settle_child_lease(
            &mut child_lease,
            execution.child_budget_usage,
            &mut operation,
        )?;
    }

    Ok(ToolTurnOutcome::Continue)
}

pub(crate) fn remaining_tool_call_allowance(operation: Option<&OperationContext>) -> Option<usize> {
    operation.and_then(|operation| {
        operation.controller.spec().max_tool_calls.map(|limit| {
            usize::try_from(limit.saturating_sub(operation.controller.usage().tool_calls))
                .unwrap_or(usize::MAX)
        })
    })
}

/// What the operation budget leaves for a parallel batch of network reads.
/// A budget set without an operation to account for it keeps network reads
/// one at a time.
pub(crate) fn network_read_budget(
    operation: Option<&OperationContext>,
    config: &RunConfig,
) -> NetworkReadBudget {
    match operation {
        Some(operation) if !operation.controller.spec().is_unlimited() => {
            let headroom = operation.controller.batch_headroom();
            NetworkReadBudget::Remaining {
                tool_calls: headroom
                    .tool_calls
                    .map(|left| usize::try_from(left).unwrap_or(usize::MAX)),
                cost_usd_micros: headroom.cost_usd_micros,
            }
        }
        _ if !config.budget.to_spec().is_unlimited() => NetworkReadBudget::Sequential,
        _ => NetworkReadBudget::UNLIMITED,
    }
}

/// Settles a child budget lease exactly once: the child's consumed usage
/// receipt (when the child reported one) merges into the parent operation and
/// the reservation returns to its pool. Safe to call repeatedly on every
/// branch exit; only the first call settles.
fn settle_child_lease(
    child_lease: &mut Option<crate::budget_controller::BudgetLease>,
    child_usage: Option<orca_core::budget::BudgetUsage>,
    operation: &mut Option<&mut OperationContext>,
) -> io::Result<()> {
    let Some(lease) = child_lease.take() else {
        return Ok(());
    };
    if let Some(reservation) = lease.durable_reservation() {
        reservation.refund_unsubmitted()?;
        if let Some(operation) = operation.as_deref_mut() {
            operation.refresh_child_budgets()?;
        }
        return Ok(());
    }
    let consumed = child_usage.unwrap_or_else(|| lease.finish());
    if let Some(operation) = operation.as_deref_mut() {
        // Merging past the parent's ceiling latches the parent stop; the
        // next turn admission surfaces it as a typed terminal.
        let _ = operation.merge_child_usage(consumed)?;
    }
    Ok(())
}

/// The final settlement label for a tool from the committed conversation
/// (the same source the tool events and recovery read), so the journal never
/// disagrees with the conversation about a tool's outcome.
fn conversation_tool_settlement(
    conversation: &Conversation,
    tool_call_id: &str,
) -> (&'static str, Option<String>) {
    conversation
        .messages
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::Tool {
                tool_call_id: id,
                terminal: Some(terminal),
                ..
            } if id == tool_call_id => {
                Some((tool_status_label(&terminal.status), terminal.error.clone()))
            }
            _ => None,
        })
        .unwrap_or(("completed", None))
}

fn tool_status_label(status: &orca_core::tool_types::ToolStatus) -> &'static str {
    use orca_core::tool_types::ToolStatus;
    match status {
        ToolStatus::Completed => "completed",
        ToolStatus::Failed => "failed",
        ToolStatus::Indeterminate => "indeterminate",
        ToolStatus::Running => "running",
        ToolStatus::Denied => "denied",
        ToolStatus::Cancelled => "cancelled",
        ToolStatus::NotImplemented => "not_implemented",
    }
}

fn close_unstarted_tool_requests<W: io::Write>(
    sampling_state: &mut RuntimeSamplingRequestState,
    tool_requests: &[ToolRequest],
    event_registry: &orca_tools::registry::ToolRegistry,
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    conversation: &mut Conversation,
    mut history_writer: Option<&mut SessionWriter>,
    emit_deltas: bool,
    provider_response_ingress: Option<&dyn RuntimeProviderResponseIngress>,
    reason: &str,
) -> io::Result<()> {
    let pending_window =
        sampling_state.tool_dispatch_window(tool_requests, |requests, _| requests.len());
    let pending = pending_window.tool_requests();
    let results = pending
        .iter()
        .map(|tool_request| ToolResult::cancelled_before_start(tool_request, reason))
        .collect::<Vec<_>>();
    if results.is_empty() {
        return Ok(());
    }
    if let Some(ingress) = provider_response_ingress {
        ingress
            .commit_tool_results(&results)
            .map_err(semantic_commit_failure)?;
    }
    let mut first_error = None;
    for (tool_request, result) in pending.iter().zip(results.iter()) {
        if let Err(error) = emit_tool_terminal_events(
            events,
            sink,
            tool_request,
            event_registry,
            result,
            emit_deltas,
            None,
        ) && first_error.is_none()
        {
            first_error = Some(error);
        }
        if let Err(error) = record_tool_result_for_agent(
            conversation,
            history_writer.as_deref_mut(),
            result,
            emit_deltas,
        ) && first_error.is_none()
        {
            first_error = Some(error);
        }
        sampling_state.advance_tool_cursor_one(tool_requests.len());
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn conversation_has_tool_result(conversation: &Conversation, tool_call_id: &str) -> bool {
    conversation.messages.iter().rev().any(|message| {
        matches!(
            message,
            orca_core::conversation::Message::Tool {
                tool_call_id: recorded_id,
                ..
            } if recorded_id == tool_call_id
        )
    })
}

fn emit_tool_terminal_events<W: io::Write>(
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    request: &ToolRequest,
    event_registry: &orca_tools::registry::ToolRegistry,
    result: &ToolResult,
    emit_deltas: bool,
    provider_response_ingress: Option<&dyn RuntimeProviderResponseIngress>,
) -> io::Result<()> {
    if let Some(ingress) = provider_response_ingress {
        ingress
            .commit_tool_result(result)
            .map_err(semantic_commit_failure)?;
    }
    if !emit_deltas {
        return Ok(());
    }
    let requested = sink.emit(
        RuntimeTaskActor::tool_call_requested_event_with_registry_for(
            events,
            request,
            event_registry,
        ),
    );
    let completed = sink.emit(RuntimeTaskActor::tool_call_completed_event_for(
        events, request, result,
    ));
    requested.and(completed)
}

pub(crate) fn run_normal_tool_turn<W: io::Write>(
    context: RuntimeNormalToolTurnContext<'_, W>,
) -> Result<RuntimeNormalToolTurnExecution, RuntimeNormalToolTurnFailure> {
    let RuntimeNormalToolTurnContext {
        sampling_state,
        request,
        io,
        services,
        runtime,
        interactions,
        extensions,
        executors,
    } = context;
    let RuntimeNormalToolTurnRequest {
        config,
        cwd,
        tool_request,
        subagent_depth,
        emit_deltas,
        goal_mode,
        headless,
        policy,
        root_task_id,
        task_id,
        child_budget,
    } = request;
    let RuntimeNormalToolTurnExecutors {
        subagent_child_executor,
        workflow_child_executor,
    } = executors;
    let RuntimeNormalToolTurnIo {
        events,
        sink,
        conversation,
        mut history_writer,
        cost_tracker,
        background_workflows,
    } = io;
    let RuntimeNormalToolTurnServices {
        instructions,
        memory,
        mcp_registry,
        hooks,
    } = services;
    let RuntimeNormalToolTurnRuntime {
        cancel,
        steer_handle,
        task_registry,
        workflow_ipc,
        workflow_lifecycle_ingress,
        wait_for_background_workflows,
    } = runtime;
    let RuntimeNormalToolTurnInteractions {
        approval_handler,
        permission_handler,
        permission_handler_owned,
        user_input_handler,
        mcp_elicitation_handler,
        provider_response_ingress,
    } = interactions;
    if let Some(error) = subagent_budget_exhaustion_error(config, tool_request, cost_tracker) {
        let event_registry = orca_tools::registry::tool_registry_for_session(
            Some(mcp_registry),
            &config.external_tools,
            config.tools.apply_patch,
            config.alarms,
        );
        let result = ToolResult::failed_before_start(tool_request, error.clone(), None);
        let event_error = emit_tool_terminal_events(
            events,
            sink,
            tool_request,
            &event_registry,
            &result,
            emit_deltas,
            provider_response_ingress,
        )
        .err();
        sampling_state.record_normal_tool_result(
            conversation,
            history_writer.as_deref_mut(),
            tool_request,
            &result,
            RunStatus::Failed,
            emit_deltas,
        )?;
        return Ok(RuntimeNormalToolTurnExecution {
            outcome: ToolTurnOutcome::Return {
                status: RunStatus::Failed,
                error: Some(error),
                terminal: None,
            },
            event_error,
            child_budget_usage: None,
            service_usage: ToolServiceUsage::default(),
        });
    }
    let mut execution_context = ToolExecutionContext::new(cwd, subagent_depth, emit_deltas, policy)
        .with_parent_conversation(conversation)
        .with_goal_mode(goal_mode)
        .with_headless(headless)
        .with_root_task_id(root_task_id)
        .with_task_id(task_id)
        .with_steer_handle(steer_handle)
        .with_child_budget(child_budget)
        .with_services(instructions, memory, mcp_registry, hooks)
        .with_runtime(
            cost_tracker,
            cancel,
            task_registry,
            background_workflows,
            workflow_ipc,
        )
        .with_workflow_lifecycle(workflow_lifecycle_ingress, wait_for_background_workflows)
        .with_permission_overlay(sampling_state.permission_overlay_mut())
        .with_approval_handler(approval_handler)
        .with_permission_handler(permission_handler)
        .with_owned_permission_handler(permission_handler_owned)
        .with_user_input_handler(user_input_handler)
        .with_mcp_elicitation_handler(mcp_elicitation_handler)
        .with_provider_response_ingress(provider_response_ingress);
    if let Some(extensions) = extensions {
        execution_context =
            execution_context.with_extensions(extensions.registry(), extensions.stores());
        if let Some(binding) = extensions
            .stores()
            .thread_store()
            .get::<GoalRuntimeBinding>()
        {
            execution_context = execution_context.with_goal_runtime_binding((*binding).clone());
        }
    }
    let mut execution = execute_tool_with_approval(
        config,
        events,
        sink,
        tool_request,
        execution_context,
        subagent_child_executor,
        workflow_child_executor,
    )?;
    let child_budget_usage = execution.child_budget_usage;
    let service_usage = execution.result.service_usage;
    if execution
        .event_error
        .as_ref()
        .is_some_and(is_semantic_commit_failure)
    {
        return Err(RuntimeNormalToolTurnFailure {
            error: execution
                .event_error
                .take()
                .expect("semantic commit failure remains available"),
            child_budget_usage,
            service_usage,
        });
    }

    let budget_exhaustion = subagent_budget_exhaustion_error(config, tool_request, cost_tracker);
    let mut event_error = execution.event_error;
    let (record_outcome, committed) = sampling_state
        .record_normal_tool_result(
            conversation,
            history_writer.as_deref_mut(),
            tool_request,
            &execution.result,
            execution.status.clone(),
            emit_deltas,
        )
        .map_err(|error| RuntimeNormalToolTurnFailure {
            error,
            child_budget_usage,
            service_usage,
        })?;
    if committed
        && !execution.result.observed_shell_completions.is_empty()
        && let Some(service) = extensions.and_then(|extensions| {
            extensions
                .stores()
                .thread_store()
                .get::<crate::terminal_service::TerminalService>()
        })
    {
        service.observe_completions(execution.result.observed_shell_completions.clone());
    }
    if budget_exhaustion.is_some() {
        let totals = cost_tracker.totals();
        if emit_deltas {
            if let Err(error) = sink.emit(events.usage_updated(totals))
                && event_error.is_none()
            {
                event_error = Some(error);
            }
            if let Some(writer) = history_writer.as_deref_mut()
                && let Err(error) = writer.append_usage(totals)
                && event_error.is_none()
            {
                event_error = Some(error);
            }
        }
    }

    let outcome = if let Some(error) = budget_exhaustion {
        ToolTurnOutcome::Return {
            status: RunStatus::Failed,
            error: Some(error),
            terminal: None,
        }
    } else {
        if execution.disposition == RuntimeToolTurnDisposition::StopTurn {
            ToolTurnOutcome::Return {
                status: execution.status,
                error: execution.result.error.clone(),
                terminal: None,
            }
        } else {
            ToolTurnOutcome::from_record_outcome(record_outcome)
        }
    };
    record_root_task_output_truncation(
        task_registry,
        root_task_id,
        execution.result.truncated,
        events,
        sink,
    )
    .map_err(|error| RuntimeNormalToolTurnFailure {
        error,
        child_budget_usage,
        service_usage,
    })?;
    Ok(RuntimeNormalToolTurnExecution {
        outcome,
        event_error,
        child_budget_usage,
        service_usage,
    })
}

/// Prices what a tool call paid a service for, apart from tokens: the cost
/// goes into the tracker, the operation's cost budget and the usage stream.
/// The call has already run, so a budget the fee passes stops the run at the
/// next turn or tool admission, as a provider response's cost does.
#[allow(clippy::too_many_arguments)]
pub(crate) fn charge_tool_service_usage<W: io::Write>(
    usage: ToolServiceUsage,
    tool_call_id: &str,
    cost_tracker: &mut CostTracker,
    operation: Option<&mut OperationContext>,
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    history_writer: Option<&mut SessionWriter>,
    emit_deltas: bool,
) -> io::Result<()> {
    if usage.is_empty() {
        return Ok(());
    }
    let spent_before = crate::cost::usd_to_micros(cost_tracker.totals().estimated_cost_usd);
    let totals = cost_tracker.add_service_usage(usage);
    let delta = crate::cost::usd_to_micros(totals.estimated_cost_usd).saturating_sub(spent_before);
    if delta > 0
        && let Some(operation) = operation
    {
        // Every call is a bill of its own, as every image analysis is.
        let accounting_id = format!(
            "tool-service:{tool_call_id}:{}",
            orca_core::thread_identity::ConversationItemId::new()
        );
        // A stop latches in the controller; the next admission reports it.
        let _ = operation.record_cost_usd_micros(delta, &accounting_id)?;
    }
    if emit_deltas {
        sink.emit(events.usage_updated(totals))?;
        if let Some(writer) = history_writer {
            writer.append_usage(totals)?;
        }
    }
    Ok(())
}

pub(crate) fn record_root_task_output_truncation<W: io::Write>(
    task_registry: &TaskRegistry,
    root_task_id: Option<&str>,
    truncated: bool,
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
) -> io::Result<()> {
    if !truncated {
        return Ok(());
    }
    let Some(task_id) = root_task_id else {
        return Ok(());
    };
    task_registry
        .mark_output_truncated(task_id)
        .map_err(io::Error::other)?;
    let task = task_registry.summary(task_id).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("root task '{task_id}' disappeared after recording output truncation"),
        )
    })?;
    sink.emit(events.task_status_updated(&task))
}

#[cfg(test)]
#[path = "tool_turn_tests.rs"]
mod tests;
