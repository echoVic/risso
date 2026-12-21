use std::io;
use std::path::Path;
use std::sync::Arc;

use orca_core::cancel::CancelToken;
use orca_core::config::RunConfig;
use orca_core::conversation::Conversation;
use orca_core::event_schema::{EventDraft, EventFactory, RunStatus};
use orca_core::event_sink::EventSink;
use orca_core::hook_types::HookEvent;
use orca_core::tool_types;
use orca_mcp::McpRegistry;

use crate::agent_child::ChildAgentExecutor;
use crate::agent_controller::AgentController;
use crate::cost::CostTracker;
use crate::hooks::{HookContext, HookRunError, HookRunner};
use crate::instructions::ProjectInstructions;
use crate::lifecycle::{
    RuntimePermissionRequestHandler, RuntimeSessionLifecycle, RuntimeTaskKind,
    RuntimeTaskLifecycle, RuntimeTaskStatus,
};
use crate::memory::MemoryBlock;
use crate::runtime_subagent_call::{
    RuntimeSubagentCallOutput, RuntimeSubagentInvocation, child_qualifies_for_thread,
};
use crate::runtime_tool_call::RuntimeToolCallRuntime;
use crate::session::record_tool_result_for_agent;
use crate::subagent::{self, SubagentIsolation, SubagentMode};
use crate::subagent_async_worker::{AsyncSubagentLaunchContext, launch_async_subagent};
use crate::tasks::TaskRegistry;
use crate::thread_store::SessionWriter;
use crate::tool_invocation::{
    apply_pre_tool_outcome_with_external, prepare_tool_invocation_with_external,
    validate_shell_readiness, validate_tool_invocation_with_external,
};
use crate::tool_turn::ToolTurnOutcome;
use crate::workflow::ipc::WorkflowIpcContext;

pub(crate) enum SubagentBatchRecordOutcome {
    Continue,
    Return {
        status: RunStatus,
        error: Option<String>,
    },
}

pub(crate) struct RuntimeSubagentBatchToolTurnContext<'a, W: io::Write> {
    pub(crate) request: RuntimeSubagentBatchToolTurnRequest<'a>,
    pub(crate) io: RuntimeSubagentBatchToolTurnIo<'a, W>,
    pub(crate) services: RuntimeSubagentBatchToolTurnServices<'a>,
    pub(crate) runtime: RuntimeSubagentBatchToolTurnRuntime<'a>,
    pub(crate) child_executor: ChildAgentExecutor<io::Sink>,
}

pub(crate) struct RuntimeSubagentBatchToolTurnRequest<'a> {
    pub(crate) config: &'a RunConfig,
    pub(crate) cwd: &'a Path,
    pub(crate) tool_requests: &'a [tool_types::ToolRequest],
    pub(crate) subagent_depth: u32,
    pub(crate) emit_deltas: bool,
    /// Per-child lease-derived budget bounds (parent remaining minus
    /// outstanding reservations), one per batch child in tool_requests order.
    pub(crate) child_budgets: Vec<Option<orca_core::budget::BudgetSpec>>,
}

pub(crate) struct RuntimeSubagentBatchToolTurnIo<'a, W: io::Write> {
    pub(crate) events: &'a mut EventFactory,
    pub(crate) sink: &'a mut EventSink<W>,
    pub(crate) conversation: &'a mut Conversation,
    pub(crate) history_writer: Option<&'a mut SessionWriter>,
    pub(crate) cost_tracker: &'a mut CostTracker,
}

pub(crate) struct RuntimeSubagentBatchToolTurnServices<'a> {
    pub(crate) instructions: &'a ProjectInstructions,
    pub(crate) memory: &'a MemoryBlock,
    pub(crate) mcp_registry: &'a McpRegistry,
    pub(crate) hooks: &'a HookRunner,
}

pub(crate) struct RuntimeSubagentBatchToolTurnRuntime<'a> {
    pub(crate) agent_catalog:
        Option<Arc<orca_core::subagent_types::agent_definition::AgentCatalog>>,
    pub(crate) cancel: &'a CancelToken,
    pub(crate) task_registry: &'a TaskRegistry,
    pub(crate) root_task_id: Option<&'a str>,
    /// The task that is dispatching these children. It is their parent in the
    /// task tree, which is what makes a nested parent's wait visible as
    /// `waiting_children` instead of looking like a busy grandchild of root.
    pub(crate) parent_task_id: Option<&'a str>,
    pub(crate) workflow_ipc: Option<&'a WorkflowIpcContext>,
    pub(crate) activity_ingress:
        Option<Arc<dyn crate::runtime_surface::RuntimeSubagentActivityIngress>>,
    pub(crate) permission_handler: Option<Arc<dyn RuntimePermissionRequestHandler + Send + Sync>>,
    pub(crate) agent_controller: Option<Arc<AgentController>>,
}

struct SubagentBatchExecution {
    results: Vec<(RunStatus, tool_types::ToolResult)>,
    event_error: Option<io::Error>,
    /// Each child's consumed budget receipt, in child order.
    child_budget_usage: Vec<Option<orca_core::budget::BudgetUsage>>,
}

fn emit_batch_event<W: io::Write>(
    sink: &mut EventSink<W>,
    event: EventDraft,
    event_error: &mut Option<io::Error>,
) -> bool {
    match sink.emit(event) {
        Ok(()) => true,
        Err(error) => {
            if event_error.is_none() {
                *event_error = Some(error);
            }
            false
        }
    }
}

pub(crate) fn should_run_subagent_batch(
    config: &RunConfig,
    tool_request: &tool_types::ToolRequest,
    subagent_depth: u32,
) -> bool {
    tool_request.name == tool_types::ToolName::Subagent
        && subagent_depth < config.subagents.max_depth
        && batch_window_width(config) > 1
        && config.budget.max_cost_usd_micros.is_none()
        && is_batchable_subagent_request(tool_request)
}

/// Synchronous internal callers share the scope ceiling; there is no second
/// fixed-width pool. Model submissions are nonblocking and use the dispatcher.
fn batch_window_width(config: &RunConfig) -> usize {
    config.subagents.max_running().max(1)
}

pub(crate) fn collect_subagent_batch(
    config: &RunConfig,
    tool_requests: &[tool_types::ToolRequest],
    start: usize,
) -> usize {
    let max_end = (start + batch_window_width(config)).min(tool_requests.len());
    let mut end = start;
    while end < max_end && is_batchable_subagent_request(&tool_requests[end]) {
        end += 1;
    }
    end
}

pub(crate) fn record_subagent_batch_results(
    conversation: &mut Conversation,
    mut history_writer: Option<&mut SessionWriter>,
    results: Vec<(RunStatus, tool_types::ToolResult)>,
    emit_deltas: bool,
) -> io::Result<SubagentBatchRecordOutcome> {
    let mut terminal = None;
    let mut record_error = None;
    for (status, result) in results {
        if let Err(error) = record_tool_result_for_agent(
            conversation,
            history_writer.as_deref_mut(),
            &result,
            emit_deltas,
        ) && record_error.is_none()
        {
            record_error = Some(error);
        }

        if terminal.is_none()
            && (matches!(status, RunStatus::ApprovalRequired | RunStatus::Cancelled)
                || result.status == tool_types::ToolStatus::Indeterminate
                || result
                    .error
                    .as_deref()
                    .is_some_and(crate::step_context::is_terminal_continuation_violation))
        {
            terminal = Some((status, result.error.clone()));
        }
    }

    if let Some(error) = record_error {
        return Err(error);
    }

    Ok(match terminal {
        Some((status, error)) => SubagentBatchRecordOutcome::Return { status, error },
        None => SubagentBatchRecordOutcome::Continue,
    })
}

pub(crate) fn run_subagent_batch_tool_turn<W: io::Write>(
    context: RuntimeSubagentBatchToolTurnContext<'_, W>,
) -> (
    io::Result<ToolTurnOutcome>,
    Vec<Option<orca_core::budget::BudgetUsage>>,
) {
    let RuntimeSubagentBatchToolTurnContext {
        request,
        io,
        services,
        runtime,
        child_executor,
    } = context;
    let RuntimeSubagentBatchToolTurnRequest {
        config,
        cwd,
        tool_requests,
        subagent_depth,
        emit_deltas,
        child_budgets,
    } = request;
    let RuntimeSubagentBatchToolTurnIo {
        events,
        sink,
        conversation,
        history_writer,
        cost_tracker,
    } = io;
    let RuntimeSubagentBatchToolTurnServices {
        instructions,
        memory,
        mcp_registry,
        hooks,
    } = services;
    let RuntimeSubagentBatchToolTurnRuntime {
        agent_catalog,
        cancel,
        task_registry,
        root_task_id,
        parent_task_id,
        workflow_ipc,
        activity_ingress,
        permission_handler,
        agent_controller,
    } = runtime;
    let execution = execute_subagent_batch(
        agent_catalog,
        config,
        cwd,
        events,
        sink,
        tool_requests,
        subagent_depth,
        emit_deltas,
        instructions,
        memory,
        mcp_registry,
        hooks,
        cost_tracker,
        cancel,
        task_registry,
        root_task_id,
        parent_task_id,
        workflow_ipc,
        child_executor,
        permission_handler,
        activity_ingress,
        agent_controller,
        &child_budgets,
        Some(conversation),
    );

    let receipts = execution.child_budget_usage;
    let record_outcome = match record_subagent_batch_results(
        conversation,
        history_writer,
        execution.results,
        emit_deltas,
    ) {
        Ok(record_outcome) => record_outcome,
        // Child receipts survive persistence failures: the parent still
        // charges exactly what each child consumed.
        Err(error) => return (Err(error), receipts),
    };
    if let Some(error) = execution.event_error {
        return (Err(error), receipts);
    }

    match record_outcome {
        SubagentBatchRecordOutcome::Continue => (Ok(ToolTurnOutcome::Continue), receipts),
        SubagentBatchRecordOutcome::Return { status, error } => (
            Ok(ToolTurnOutcome::Return {
                status,
                error,
                terminal: None,
            }),
            receipts,
        ),
    }
}

fn is_batchable_subagent_request(tool_request: &tool_types::ToolRequest) -> bool {
    if tool_request.name != tool_types::ToolName::Subagent {
        return false;
    }
    let request = subagent::create_subagent_request(tool_request);
    request.mode == SubagentMode::Sync && request.isolation == SubagentIsolation::None
}

#[allow(clippy::too_many_arguments)]
fn execute_subagent_batch(
    agent_catalog: Option<Arc<orca_core::subagent_types::agent_definition::AgentCatalog>>,
    config: &RunConfig,
    cwd: &Path,
    events: &mut EventFactory,
    sink: &mut EventSink<impl io::Write>,
    tool_requests: &[tool_types::ToolRequest],
    subagent_depth: u32,
    emit_deltas: bool,
    instructions: &ProjectInstructions,
    memory: &MemoryBlock,
    mcp_registry: &McpRegistry,
    hooks: &HookRunner,
    cost_tracker: &mut CostTracker,
    cancel: &CancelToken,
    task_registry: &TaskRegistry,
    root_task_id: Option<&str>,
    parent_task_id: Option<&str>,
    workflow_ipc: Option<&WorkflowIpcContext>,
    child_executor: ChildAgentExecutor<io::Sink>,
    permission_handler: Option<Arc<dyn RuntimePermissionRequestHandler + Send + Sync>>,
    activity_ingress: Option<Arc<dyn crate::runtime_surface::RuntimeSubagentActivityIngress>>,
    agent_controller: Option<Arc<AgentController>>,
    child_budgets: &[Option<orca_core::budget::BudgetSpec>],
    parent_conversation: Option<&Conversation>,
) -> SubagentBatchExecution {
    #[cfg(test)]
    let activity_ingress =
        activity_ingress.or_else(|| Some(crate::runtime_subagent_call::test_activity_ingress()));
    // Each child's own lease bounds it (parent remaining minus outstanding
    // reservations); without a lease the child falls back to the parent
    // config's budget. The child_config is resolved per child below.
    let mut results: Vec<Option<(RunStatus, tool_types::ToolResult)>> =
        vec![None; tool_requests.len()];
    let mut child_budget_usage: Vec<Option<orca_core::budget::BudgetUsage>> =
        vec![None; tool_requests.len()];
    let mut fork_notes = vec![None; tool_requests.len()];
    let mut runtime_outputs: Vec<Option<RuntimeSubagentCallOutput>> =
        (0..tool_requests.len()).map(|_| None).collect();
    let mut event_error = None;
    let tool_calls = RuntimeToolCallRuntime::for_normal_execution();
    let mut runtime = tool_calls.start_subagent_batch(
        cancel,
        task_registry,
        config.subagents.limits,
        parent_task_id,
        root_task_id,
    );
    let batch_id = uuid::Uuid::now_v7().to_string();

    let event_registry = orca_tools::registry::tool_registry_for_session(
        Some(mcp_registry),
        &config.external_tools,
        config.tools.apply_patch,
        config.alarms,
    );
    for (idx, tool_request) in tool_requests.iter().enumerate() {
        if event_error.is_some() {
            let result = tool_types::ToolResult::failed_before_start(
                tool_request,
                "subagent dispatch stopped after event delivery failed",
                None,
            );
            if emit_deltas {
                emit_batch_event(
                    sink,
                    crate::lifecycle::RuntimeTaskActor::tool_call_requested_event_with_registry_for(
                        events,
                        tool_request,
                        &event_registry,
                    ),
                    &mut event_error,
                );
                emit_batch_event(sink, events.tool_call_completed(&result), &mut event_error);
            }
            results[idx] = Some((RunStatus::Failed, result));
            continue;
        }
        if emit_deltas {
            let requested =
                crate::lifecycle::RuntimeTaskActor::tool_call_requested_event_with_registry_for(
                    events,
                    tool_request,
                    &event_registry,
                );
            if !emit_batch_event(sink, requested, &mut event_error) {
                let result = tool_types::ToolResult::failed_before_start(
                    tool_request,
                    "subagent dispatch stopped because the requested event could not be delivered",
                    None,
                );
                emit_batch_event(sink, events.tool_call_completed(&result), &mut event_error);
                results[idx] = Some((RunStatus::Failed, result));
                continue;
            }
        }

        let invocation = prepare_tool_invocation_with_external(
            tool_request,
            subagent_depth,
            config.subagents.max_depth,
            mcp_registry,
            &[],
        );
        if let Err(error) = validate_shell_readiness(&invocation, config) {
            let result = error.into_result();
            if emit_deltas {
                emit_batch_event(sink, events.tool_call_completed(&result), &mut event_error);
            }
            results[idx] = Some((RunStatus::Failed, result));
            continue;
        }
        if let Err(error) = validate_tool_invocation_with_external(&invocation, mcp_registry, &[]) {
            let result = error.into_result();
            if emit_deltas {
                emit_batch_event(sink, events.tool_call_completed(&result), &mut event_error);
            }
            results[idx] = Some((RunStatus::Failed, result));
            continue;
        }

        let pre_tool_outcome = match hooks.run_with_cancel_result(
            HookEvent::PreToolUse,
            HookContext {
                cwd: &cwd.display().to_string(),
                session_status: None,
                tool_request: Some(tool_request),
                tool_result: None,
                before_messages: None,
                after_messages: None,
                usage: None,
            },
            cancel,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                let (status, result) = match error {
                    HookRunError::Cancelled(_) => (
                        RunStatus::Cancelled,
                        tool_types::ToolResult::cancelled_before_start(
                            tool_request,
                            "the pre-tool hook was cancelled",
                        ),
                    ),
                    HookRunError::Failed(error) => (
                        RunStatus::Failed,
                        tool_types::ToolResult::failed_before_start(
                            tool_request,
                            format!("pre_tool_use hook blocked tool: {error}"),
                            None,
                        ),
                    ),
                };
                if emit_deltas {
                    emit_batch_event(sink, events.tool_call_completed(&result), &mut event_error);
                }
                results[idx] = Some((status, result));
                continue;
            }
        };
        let invocation = match apply_pre_tool_outcome_with_external(
            invocation,
            &pre_tool_outcome,
            mcp_registry,
            &[],
        ) {
            Ok(invocation) => invocation,
            Err(error) => {
                let result = error.into_result();
                if emit_deltas {
                    emit_batch_event(sink, events.tool_call_completed(&result), &mut event_error);
                }
                results[idx] = Some((RunStatus::Failed, result));
                continue;
            }
        };
        if let Err(error) = validate_shell_readiness(&invocation, config) {
            let result = error.into_result();
            if emit_deltas {
                emit_batch_event(sink, events.tool_call_completed(&result), &mut event_error);
            }
            results[idx] = Some((RunStatus::Failed, result));
            continue;
        }

        let effective = invocation.effective;
        let mut request = subagent::with_delegation_snapshot(
            subagent::create_subagent_request(&effective),
            orca_core::config::DelegationSnapshot::from_config(config),
        );
        match subagent::prepare_fork_request(
            &mut request,
            config,
            parent_conversation,
            task_registry,
        ) {
            Ok(note) => fork_notes[idx] = note,
            Err(error) => {
                let result = tool_types::ToolResult::failed_before_start(&effective, error, None);
                if emit_deltas {
                    emit_batch_event(sink, events.tool_call_completed(&result), &mut event_error);
                }
                results[idx] = Some((RunStatus::Failed, result));
                continue;
            }
        }
        let description = request.description.clone();
        let tool_id = effective.id.clone();
        let child_config = match child_budgets.get(idx) {
            Some(Some(spec)) => apply_child_budget_spec(config, spec),
            _ => config.clone(),
        };
        let mut invocation = RuntimeSubagentInvocation::snapshot(
            effective,
            request,
            &child_config,
            cwd,
            instructions,
            memory,
            mcp_registry,
            hooks,
            workflow_ipc,
            subagent_depth + 1,
            child_executor,
            activity_ingress.clone(),
            permission_handler.clone(),
            task_registry,
            root_task_id,
            agent_controller.clone(),
            batch_id.clone(),
            u32::try_from(tool_requests.len()).unwrap_or(u32::MAX),
        );
        invocation.agent_catalog = agent_catalog.clone();
        let admission = runtime.admit(idx, invocation, |task| {
            if !emit_deltas || agent_controller.is_some() {
                return Ok(());
            }
            sink.emit(task.attach_to_event(events.subagent_started(&tool_id, &description)))
        });
        if event_error.is_none() {
            event_error = admission.event_error;
        }
        if let Some((idx, output)) = admission.immediate {
            runtime_outputs[idx] = Some(output);
        }
    }

    // A queued child is announced when it actually starts, which may be after
    // the dispatch loop has finished looking at it.
    let mut publish_late =
        |_index: usize, task: &RuntimeTaskLifecycle, tool_id: &str, description: &str| {
            if !emit_deltas || agent_controller.is_some() {
                return Ok(());
            }
            sink.emit(task.attach_to_event(events.subagent_started(tool_id, description)))
        };
    let (finished, finish_error) = runtime.finish(&mut publish_late);
    if event_error.is_none() {
        event_error = finish_error;
    }
    for (idx, output) in finished {
        runtime_outputs[idx] = Some(output);
    }
    for (idx, output) in runtime_outputs.into_iter().enumerate() {
        let Some(mut output) = output else {
            continue;
        };
        add_fork_note(&mut output.result, fork_notes[idx]);
        cost_tracker.merge(&output.cost_tracker);
        if emit_deltas && agent_controller.is_none() {
            emit_runtime_subagent_terminal(events, sink, &output, &mut event_error);
        }
        if emit_deltas {
            emit_batch_event(
                sink,
                events.tool_call_completed(&output.result),
                &mut event_error,
            );
            if let Err(error) = hooks.run(
                HookEvent::PostToolUse,
                HookContext {
                    cwd: &cwd.display().to_string(),
                    session_status: None,
                    tool_request: Some(&output.tool_request),
                    tool_result: Some(&output.result),
                    before_messages: None,
                    after_messages: None,
                    usage: None,
                },
            ) {
                emit_batch_event(
                    sink,
                    events.error(&format!("post_tool_use hook failed: {error}")),
                    &mut event_error,
                );
            }
        }
        let child_receipt = output.child_budget_usage;
        results[idx] = Some((output.status, output.result));
        child_budget_usage[idx] = child_receipt;
    }

    SubagentBatchExecution {
        results: results
            .into_iter()
            .map(|result| result.expect("each subagent batch item has a result"))
            .collect(),
        event_error,
        child_budget_usage,
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
pub(crate) fn execute_subagent_tool<W: io::Write>(
    config: &RunConfig,
    cwd: &Path,
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    tool_request: &tool_types::ToolRequest,
    subagent_depth: u32,
    instructions: &ProjectInstructions,
    memory: &MemoryBlock,
    mcp_registry: &McpRegistry,
    hooks: &HookRunner,
    emit_deltas: bool,
    cost_tracker: &mut CostTracker,
    cancel: &CancelToken,
    task_registry: &TaskRegistry,
    root_task_id: Option<&str>,
    workflow_ipc: Option<&WorkflowIpcContext>,
    child_executor: ChildAgentExecutor<io::Sink>,
    event_error: &mut Option<io::Error>,
    child_budget: Option<&orca_core::budget::BudgetSpec>,
) -> io::Result<(
    tool_types::ToolResult,
    Option<orca_core::budget::BudgetUsage>,
)> {
    #[cfg(test)]
    let test_ingress = Some(crate::runtime_subagent_call::test_activity_ingress());
    #[cfg(not(test))]
    let test_ingress = None;
    execute_subagent_tool_with_activity_ingress(
        None,
        config,
        cwd,
        events,
        sink,
        tool_request,
        subagent_depth,
        instructions,
        memory,
        mcp_registry,
        hooks,
        emit_deltas,
        cost_tracker,
        cancel,
        task_registry,
        root_task_id,
        workflow_ipc,
        child_executor,
        None,
        test_ingress,
        None,
        event_error,
        child_budget,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_subagent_tool_with_activity_ingress<W: io::Write>(
    agent_catalog: Option<Arc<orca_core::subagent_types::agent_definition::AgentCatalog>>,
    config: &RunConfig,
    cwd: &Path,
    events: &mut EventFactory,
    sink: &mut EventSink<W>,
    tool_request: &tool_types::ToolRequest,
    subagent_depth: u32,
    instructions: &ProjectInstructions,
    memory: &MemoryBlock,
    mcp_registry: &McpRegistry,
    hooks: &HookRunner,
    emit_deltas: bool,
    cost_tracker: &mut CostTracker,
    cancel: &CancelToken,
    task_registry: &TaskRegistry,
    root_task_id: Option<&str>,
    workflow_ipc: Option<&WorkflowIpcContext>,
    child_executor: ChildAgentExecutor<io::Sink>,
    permission_handler: Option<Arc<dyn RuntimePermissionRequestHandler + Send + Sync>>,
    activity_ingress: Option<Arc<dyn crate::runtime_surface::RuntimeSubagentActivityIngress>>,
    agent_controller: Option<Arc<AgentController>>,
    event_error: &mut Option<io::Error>,
    child_budget: Option<&orca_core::budget::BudgetSpec>,
    parent_conversation: Option<&Conversation>,
) -> io::Result<(
    tool_types::ToolResult,
    Option<orca_core::budget::BudgetUsage>,
)> {
    let mut request = subagent::with_delegation_snapshot(
        subagent::create_subagent_request(tool_request),
        orca_core::config::DelegationSnapshot::from_config(config),
    );
    if cancel.is_cancelled() {
        return Ok((
            tool_types::ToolResult::cancelled_before_start(tool_request, "parent cancelled"),
            None,
        ));
    }
    let fork_note = match subagent::prepare_fork_request(
        &mut request,
        config,
        parent_conversation,
        task_registry,
    ) {
        Ok(note) => note,
        Err(error) => {
            return Ok((
                tool_types::ToolResult::failed_before_start(tool_request, error, None),
                None,
            ));
        }
    };
    request.budget_reservation = task_registry.take_child_budget(root_task_id, &tool_request.id);
    if let Some(binding) = &request.budget_reservation
        && binding.settled_without_submission()?
    {
        return Ok((
            tool_types::ToolResult::failed_before_start(
                tool_request,
                "this submission was already settled before starting; submit a new tool call to retry",
                None,
            ),
            None,
        ));
    }
    if let Some(binding) = &request.budget_reservation
        && let Some(id) = binding.bound_task()?
    {
        let record = task_registry.get(&id).ok_or_else(|| {
            io::Error::other("accepted child task is unavailable; refusing duplicate execution")
        })?;
        if record.parent_task_id.as_deref() != root_task_id {
            return Err(io::Error::other(
                "child budget belongs to a different parent",
            ));
        }
        let mut payload = crate::task_view::TaskView::of_task(task_registry, &record).to_json();
        payload["accepted"] = serde_json::json!(true);
        payload["replayed"] = serde_json::json!(true);
        let mut result = if record.status.is_active() {
            tool_types::ToolResult::running(tool_request, payload.to_string(), false)
        } else {
            tool_types::ToolResult::completed(tool_request, payload.to_string(), false)
        };
        crate::runtime_subagent_call::mark_what_the_child_read(
            task_registry,
            &record.id,
            &mut result,
        );
        return Ok((result, None));
    }
    if let Some(selector) = request.resume_from.as_deref() {
        let parent_fence = activity_ingress
            .as_ref()
            .and_then(|ingress| ingress.parent_fence());
        let source = crate::agent_continuation::ChildAgentCoordinator::new(task_registry.clone())
            .and_then(|coordinator| {
                coordinator.validate_resume_admission(
                    selector,
                    root_task_id.map(str::to_owned),
                    parent_fence.as_ref(),
                )
            });
        match source {
            Ok(source) => {
                if let Err(error) = crate::runtime_subagent_call::validate_resume_overrides(
                    tool_request,
                    &request.subagent_type,
                    request.model.as_deref(),
                    request.isolation,
                    &source,
                ) {
                    return Ok((
                        tool_types::ToolResult::failed_before_start(tool_request, error, None),
                        None,
                    ));
                }
            }
            Err(error) => {
                return Ok((
                    tool_types::ToolResult::failed_before_start(
                        tool_request,
                        crate::runtime_subagent_call::continuation_error(
                            "failed to validate child continuation before admission",
                            &error,
                        ),
                        None,
                    ),
                    None,
                ));
            }
        }
    }
    if let Err(error) =
        subagent::freeze_agent_request(agent_catalog, config, cwd, mcp_registry, &mut request)
    {
        return Ok((
            tool_types::ToolResult::failed_before_start(tool_request, error, None),
            None,
        ));
    }
    let description = request.description.clone();

    if subagent_depth >= config.subagents.max_depth {
        let error = format!("subagent max depth {} reached", config.subagents.max_depth);
        emit_rejected_subagent_lifecycle(
            events,
            sink,
            tool_request,
            &description,
            &error,
            emit_deltas,
            event_error,
        );
        return Ok((
            tool_types::ToolResult::failed(tool_request, error, None),
            None,
        ));
    }

    let child_config = config_for_remaining_subagent_budget(config, cost_tracker, child_budget);
    if request.mode == SubagentMode::Async
        && !child_config.budget.to_spec().is_unlimited()
        && request.budget_reservation.is_none()
    {
        return Ok((
            tool_types::ToolResult::failed_before_start(
                tool_request,
                "a finite child budget requires a durable parent reservation",
                None,
            ),
            None,
        ));
    }
    if let Some(wall_ms) = child_config.budget.max_wall_time_ms {
        request.deadline_ms = Some(
            request
                .deadline_ms
                .map_or(wall_ms, |current| current.min(wall_ms)),
        );
    }

    let has_parent_fence = activity_ingress
        .as_ref()
        .and_then(|ingress| ingress.parent_fence())
        .is_some();
    let placement = crate::subagent_placement::ChildPlacement {
        mode_async: request.mode == SubagentMode::Async,
        registry_shared: !task_registry.is_process_local(),
        parent_fence: has_parent_fence,
        activity_ingress: activity_ingress.is_some(),
        host_keeps_children: agent_controller
            .as_ref()
            .is_some_and(|controller| controller.keeps_subagents_in_process()),
        qualifies_for_thread: child_qualifies_for_thread(
            &request,
            agent_controller.is_some(),
            child_config.budget.to_spec().is_unlimited(),
        ),
    };
    if crate::subagent_placement::detaches(placement) {
        let mut launch = launch_async_subagent(AsyncSubagentLaunchContext {
            config: &child_config,
            cwd,
            tool_request,
            request,
            subagent_depth,
            task_registry,
            root_task_id,
            parent_fence: activity_ingress
                .as_ref()
                .and_then(|ingress| ingress.parent_fence()),
            activity_ingress: activity_ingress.clone(),
            enforce_admission: true,
        });
        add_fork_note(&mut launch.result, fork_note);
        if emit_deltas && let Some(task) = launch.task.as_ref() {
            emit_batch_event(sink, events.task_status_updated(task), event_error);
        }
        return Ok((launch.result, None));
    }
    let invocation = RuntimeSubagentInvocation::snapshot(
        tool_request.clone(),
        request,
        &child_config,
        cwd,
        instructions,
        memory,
        mcp_registry,
        hooks,
        workflow_ipc,
        subagent_depth + 1,
        child_executor,
        activity_ingress,
        permission_handler,
        task_registry,
        root_task_id,
        if child_config.budget.to_spec().is_unlimited() {
            agent_controller.clone()
        } else {
            None
        },
        tool_request.id.clone(),
        1,
    );
    let tool_calls = RuntimeToolCallRuntime::for_normal_execution();
    let mut execution = tool_calls.execute_subagent(invocation, cancel, |task| {
        if !emit_deltas || agent_controller.is_some() {
            return Ok(());
        }
        sink.emit(task.attach_to_event(events.subagent_started(&tool_request.id, &description)))
    });
    add_fork_note(&mut execution.output.result, fork_note);
    cost_tracker.merge(&execution.output.cost_tracker);
    if event_error.is_none() {
        *event_error = execution.event_error;
    }
    if emit_deltas && agent_controller.is_none() {
        emit_runtime_subagent_terminal(events, sink, &execution.output, event_error);
    }
    Ok((execution.output.result, execution.output.child_budget_usage))
}

fn add_fork_note(result: &mut tool_types::ToolResult, note: Option<&str>) {
    let (Some(note), Some(output)) = (note, &mut result.output) else {
        return;
    };
    let note = format!("Fork context unavailable: {note}. Started fresh.");
    if let Ok(serde_json::Value::Object(mut payload)) = serde_json::from_str(output) {
        payload.insert("context_note".into(), note.into());
        *output = serde_json::Value::Object(payload).to_string();
    } else {
        output.push_str("\n\n");
        output.push_str(&note);
    }
}

fn config_for_remaining_subagent_budget(
    config: &RunConfig,
    cost_tracker: &CostTracker,
    child_budget: Option<&orca_core::budget::BudgetSpec>,
) -> RunConfig {
    let mut child_config = config.clone();
    if let Some(child_budget) = child_budget {
        // The parent operation's lease bounds this child precisely (parent
        // remaining minus outstanding reservations); every dimension comes
        // from the lease spec.
        child_config.budget = orca_core::config::BudgetConfig::from_spec(*child_budget);
        return child_config;
    }
    if let Some(max_cost_usd_micros) = config.budget.max_cost_usd_micros {
        let spent_micros = crate::cost::usd_to_micros(cost_tracker.totals().estimated_cost_usd);
        child_config.budget.max_cost_usd_micros =
            Some(max_cost_usd_micros.saturating_sub(spent_micros));
    }
    child_config
}

/// Applies a lease-derived budget spec to a child config copy.
fn apply_child_budget_spec(config: &RunConfig, spec: &orca_core::budget::BudgetSpec) -> RunConfig {
    let mut child_config = config.clone();
    child_config.budget = orca_core::config::BudgetConfig::from_spec(*spec);
    child_config
}

fn emit_runtime_subagent_terminal(
    events: &mut EventFactory,
    sink: &mut EventSink<impl io::Write>,
    output: &RuntimeSubagentCallOutput,
    event_error: &mut Option<io::Error>,
) {
    let Some(task) = output.task.as_ref() else {
        return;
    };
    emit_batch_event(
        sink,
        task.attach_to_event(events.subagent_completed(
            &output.tool_request.id,
            &output.description,
            output.status.clone(),
            output.event_output.as_deref(),
            output.event_error.as_deref(),
        )),
        event_error,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_rejected_subagent_lifecycle(
    events: &mut EventFactory,
    sink: &mut EventSink<impl io::Write>,
    tool_request: &tool_types::ToolRequest,
    description: &str,
    error: &str,
    emit_deltas: bool,
    event_error: &mut Option<io::Error>,
) {
    if !emit_deltas {
        return;
    }
    let mut lifecycle = RuntimeSessionLifecycle::new(format!("subagent-{}", tool_request.id));
    let task = lifecycle.start_task(RuntimeTaskKind::Subagent).clone();
    emit_batch_event(
        sink,
        task.attach_to_event(events.subagent_started(&tool_request.id, description)),
        event_error,
    );
    let failed = lifecycle
        .finish_task(RunStatus::Failed)
        .cloned()
        .unwrap_or_else(|| task.with_status(RuntimeTaskStatus::Failed));
    emit_batch_event(
        sink,
        failed.attach_to_event(events.subagent_completed(
            &tool_request.id,
            description,
            RunStatus::Failed,
            None,
            Some(error),
        )),
        event_error,
    );
}

#[cfg(test)]
#[path = "subagent_execution_tests.rs"]
mod tests;
