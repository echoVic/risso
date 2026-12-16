//! Real DeepSeek regressions for the runtime-owned Goal control plane.
//!
//! Makes billed API calls. The caller should provide an isolated RISSO_HOME
//! and credentials through the standard provider settings.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use orca_core::approval_types::ApprovalMode;
use orca_core::config::{
    HistoryMode, ModelRuntimeConfig, OutputFormat, ProviderKind, ReasoningEffort, RunConfig,
    ThemeName, ToolConfig, WorkflowConfig,
};
use orca_core::conversation::Message;
use orca_core::event_schema::{EventEnvelope, EventType, RunStatus};
use orca_core::event_sink::EventObserver;
use orca_core::goal_runtime::{GoalId, GoalPauseReason, GoalState, GoalTurnOrigin};
use orca_core::model::{FLASH_MODEL, ModelSelection};
use orca_core::subagent_config::SubagentConfig;
use orca_runtime::goal_store::{CreateGoalInput, GoalStore};
use orca_runtime::runtime_host::{
    HostedOperationKind, HostedTurnRequest, OperationOutcome, PauseGoalRunResult, RuntimeHost,
    RuntimeThreadHandle,
};

#[path = "support/goal_realapi.rs"]
mod goal_realapi;

const COMPLETION_OBJECTIVE: &str =
    "Inspect the current runtime task list once, then mark this goal complete.";
const COMPLETION_PROMPT: &str = "Complete the active goal now. Make exactly two sequential tool calls and no others: first call task_list with {}, wait for its result, then call update_goal with {\"status\":\"complete\",\"reason\":\"task list was inspected\",\"evidence\":[{\"kind\":\"observation\",\"summary\":\"task_list completed successfully\"}],\"blocker\":null}. Do not answer in prose before the tool calls.";
const PLAN_MODE_OBJECTIVE: &str = "Save a short summary of the runtime task list to goal-readiness.txt after the user approves the plan. Approval is still pending.";
const PLAN_MODE_PROMPT: &str = "Inspect the runtime task list once, then draft the plan. Call task_list exactly once with {} and make no other tool calls. Then answer with exactly one <proposed_plan> block and no other output. Do not attempt to write the file, run commands, or call update_goal; approval has not arrived.";
const BLOCKED_OBJECTIVE: &str = "Read the non-empty value of environment variable ORCA_GOAL_REALAPI_REQUIRED_EXTERNAL_STATE_DOES_NOT_EXIST. The harness intentionally does not provide it and no alternative source is authorized.";
const BLOCKED_PROMPT: &str = r#"On every Goal turn in this run, use bash to check the same required environment variable: if [ -n "$ORCA_GOAL_REALAPI_REQUIRED_EXTERNAL_STATE_DOES_NOT_EXIST" ]; then printf PRESENT; else printf MISSING; fi. Follow the Goal's Blocked audit. On the first and second turns, if it prints MISSING, report the observation and end the turn without calling update_goal. On the third consecutive MISSING result, call update_goal with status blocked, reason "required external state is absent", evidence describing the checks, and an external_state blocker. Do not invent an alternative source."#;
const RESUME_SETUP_PROMPT: &str = "Before starting the completion task, perform the requested cancellable readiness wait. Call bash exactly once with {\"command\":\"sleep 30\"} and make no other tool calls. I will pause this run and explicitly resume the completion task afterwards. Do not call update_goal or answer before the wait finishes.";
const CANCELLATION_OBJECTIVE: &str =
    "Start the requested long-running shell check and wait for it to finish.";
const CANCELLATION_PROMPT: &str = "Start the requested long-running shell check by calling bash exactly once with {\"command\":\"sleep 30\"} and make no other tool calls. The check is the Goal objective. Do not call update_goal or answer before the command finishes.";
const CANCELLATION_TOOL_WAIT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct RecordingObserver {
    events: Mutex<Vec<EventEnvelope>>,
    changed: Condvar,
}

impl RecordingObserver {
    fn events(&self) -> Vec<EventEnvelope> {
        self.events.lock().expect("goal event observer").clone()
    }

    fn wait_for_tool(&self, name: &str, timeout: Duration) -> bool {
        let events = self.events.lock().expect("goal event observer");
        let (events, _) = self
            .changed
            .wait_timeout_while(events, timeout, |events| {
                !events.iter().any(|event| {
                    event.event_type == EventType::ToolCallRequested
                        && event.payload["name"].as_str() == Some(name)
                })
            })
            .expect("wait for Goal real API tool event");
        events.iter().any(|event| {
            event.event_type == EventType::ToolCallRequested
                && event.payload["name"].as_str() == Some(name)
        })
    }
}

impl EventObserver for RecordingObserver {
    fn observe(&self, event: &EventEnvelope) -> io::Result<()> {
        self.events
            .lock()
            .expect("goal event observer")
            .push(event.clone());
        self.changed.notify_all();
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct ScenarioAudit {
    session_id: String,
    state: &'static str,
    reason: String,
    pause_reason: Option<&'static str>,
    rejection_code: Option<String>,
    outer_turns: i64,
    update_goal_requests: usize,
    update_goal_acks: usize,
    accepted_acks: usize,
    rejected_acks: usize,
    persisted_intents: i64,
    verifier_outcomes: usize,
    verifier_tokens: i64,
    usage_events: i64,
    charged_tokens: i64,
    cost_micros: i64,
    journal_goal_events: usize,
    continuations: usize,
    continuation_turns: usize,
    stale_continuations: usize,
    in_flight_runs: i64,
    resume_turns: usize,
    verification: Option<String>,
    verification_failed: bool,
    verified_requested_state: Option<String>,
    consistent_verifier_pause: bool,
}

impl ScenarioAudit {
    fn common_metrics(&self) -> String {
        format!(
            "outer_turns={} update_goal_requests={} update_goal_acks={} accepted_acks={} rejected_acks={} persisted_intents={} verifier_outcomes={} verifier_tokens={} usage_events={} charged_tokens={} cost_micros={} journal_goal_events={} continuations={} stale_continuations={} in_flight_runs={}",
            self.outer_turns,
            self.update_goal_requests,
            self.update_goal_acks,
            self.accepted_acks,
            self.rejected_acks,
            self.persisted_intents,
            self.verifier_outcomes,
            self.verifier_tokens,
            self.usage_events,
            self.charged_tokens,
            self.cost_micros,
            self.journal_goal_events,
            self.continuations,
            self.stale_continuations,
            self.in_flight_runs,
        )
    }
}

fn is_goal_event(event: &EventEnvelope) -> bool {
    matches!(
        event.event_type,
        EventType::GoalCreated
            | EventType::GoalRunStarted
            | EventType::GoalTurnStarted
            | EventType::GoalIntentRequested
            | EventType::GoalIntentAcknowledged
            | EventType::GoalTurnFinished
            | EventType::GoalVerificationCompleted
            | EventType::GoalTransitioned
            | EventType::GoalContinuationAdmitted
            | EventType::GoalContinuationRejected
            | EventType::GoalPaused
            | EventType::GoalRecovered
            | EventType::GoalCompleted
    )
}

fn state_name(state: &GoalState) -> &'static str {
    match state {
        GoalState::Active => "active",
        GoalState::Paused { .. } => "paused",
        GoalState::Blocked { .. } => "blocked",
        GoalState::BudgetLimited => "budget_limited",
        GoalState::Complete { .. } => "complete",
    }
}

fn pause_reason_name(reason: GoalPauseReason) -> &'static str {
    match reason {
        GoalPauseReason::User => "user",
        GoalPauseReason::NoProgress => "no_progress",
        GoalPauseReason::Backoff => "backoff",
        GoalPauseReason::Infrastructure => "infrastructure",
        GoalPauseReason::WaitingForWorkflow => "waiting_for_workflow",
        GoalPauseReason::Recovery => "recovery",
        GoalPauseReason::UsageLimit => "usage_limit",
    }
}

fn parse_max_budget() -> Result<u64, String> {
    let mut args = std::env::args().skip(1);
    let mut max_budget = 0.02;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--max-budget" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--max-budget requires a value".to_string())?;
                max_budget = value
                    .parse::<f64>()
                    .map_err(|error| format!("invalid --max-budget value '{value}': {error}"))?;
            }
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }
    if !max_budget.is_finite() || max_budget <= 0.0 {
        return Err("--max-budget must be a positive finite number".to_string());
    }
    Ok((max_budget * 1_000_000.0).round() as u64)
}

fn real_api_config(api_key: String, max_cost_usd_micros: u64) -> Result<RunConfig, String> {
    Ok(RunConfig {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        prompt: String::new(),
        cwd: Some(std::env::current_dir().map_err(|error| error.to_string())?),
        output_format: OutputFormat::Jsonl,
        approval_mode: ApprovalMode::FullAuto,
        startup_approval_mode: None,
        execution_profile: orca_core::capability::ExecutionProfile::Workspace,
        provider: ProviderKind::DeepSeek,
        verifier: None,
        model: ModelSelection::parse(Some(FLASH_MODEL.to_string()))?,
        model_runtime: ModelRuntimeConfig::default(),
        reasoning_effort: ReasoningEffort::Max,
        api_key: Some(api_key),
        base_url: None,
        mcp_servers: Vec::new(),
        mcp_credentials_path: None,
        hooks: Vec::new(),
        external_tools: Vec::new(),
        history_mode: HistoryMode::Record,
        show_session_picker: false,
        active_permission_profile: None,
        permission_profiles: HashMap::new(),
        runtime_workspace_roots: None,
        permission_rules: Default::default(),
        additional_working_directories: Vec::new(),
        budget: orca_core::config::BudgetConfig {
            max_cost_usd_micros: Some(max_cost_usd_micros),
            ..orca_core::config::BudgetConfig::default()
        },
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
    })
}

fn fail(message: impl Into<String>) -> Box<dyn Error> {
    Box::new(io::Error::other(message.into()))
}

fn create_goal(
    thread: &RuntimeThreadHandle,
    objective: &str,
) -> Result<(String, GoalId), Box<dyn Error>> {
    let session_id = thread
        .session_id()
        .ok_or_else(|| fail("recorded RuntimeHost thread did not expose a session id"))?
        .to_string();
    let runtime = thread
        .goal_runtime()
        .map_err(|error| fail(error.to_string()))?;
    let goal = runtime
        .create(CreateGoalInput {
            session_id: session_id.clone(),
            objective: objective.to_string(),
            token_budget: None,
            now: chrono::Utc::now().timestamp(),
        })
        .map_err(|error| fail(error.to_string()))?;
    Ok((session_id, goal.goal_id))
}

fn start_goal_run(
    thread: &RuntimeThreadHandle,
    prompt: &str,
    observer: Arc<RecordingObserver>,
    origin: GoalTurnOrigin,
) -> Result<orca_runtime::runtime_host::OperationHandle, Box<dyn Error>> {
    thread
        .start_turn(
            HostedTurnRequest::new(prompt)
                .with_operation_kind(HostedOperationKind::GoalRun)
                .with_goal_tools(true)
                .with_goal_usage_tracking(true)
                .with_goal_turn_origin(origin)
                .with_event_observer(observer),
            io::sink(),
        )
        .map_err(|error| fail(error.to_string()))
}

fn require_outcome(
    outcome: &OperationOutcome,
    expected: RunStatus,
    scenario: &str,
) -> Result<(), Box<dyn Error>> {
    if outcome != &OperationOutcome::Completed(expected) {
        return Err(fail(format!(
            "Goal Mode {scenario} operation had unexpected outcome: {outcome:?}"
        )));
    }
    Ok(())
}

fn tool_names(thread: &RuntimeThreadHandle) -> Result<Vec<String>, Box<dyn Error>> {
    let snapshot = thread.snapshot().map_err(|error| fail(error.to_string()))?;
    Ok(snapshot
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::Assistant { tool_calls, .. } => Some(tool_calls),
            _ => None,
        })
        .flatten()
        .map(|call| call.function_name.clone())
        .collect())
}

fn require_tools(
    thread: &RuntimeThreadHandle,
    scenario: &str,
    required: &[&str],
) -> Result<(), Box<dyn Error>> {
    let names = tool_names(thread)?;
    for required_name in required {
        if !names.iter().any(|name| name == required_name) {
            return Err(fail(format!(
                "Goal Mode {scenario} did not call {required_name}: {names:?}"
            )));
        }
    }
    Ok(())
}

fn collect_audit(
    session_id: &str,
    goal_id: &GoalId,
    observer: &RecordingObserver,
) -> Result<ScenarioAudit, Box<dyn Error>> {
    let store = GoalStore::load_default()?;
    let record = store
        .get_by_session(session_id)?
        .ok_or_else(|| fail("persisted goal disappeared after the hosted turn"))?;
    if &record.goal_id != goal_id {
        return Err(fail("Goal audit loaded the wrong session identity"));
    }
    let sqlite = store.audit_snapshot(goal_id)?;
    let events = observer.events();
    let outer_turn_events = events
        .iter()
        .filter(|event| event.event_type == EventType::GoalTurnStarted)
        .count();
    let update_goal_requests = events
        .iter()
        .filter(|event| event.event_type == EventType::GoalIntentRequested)
        .count();
    let update_goal_acks = events
        .iter()
        .filter(|event| event.event_type == EventType::GoalIntentAcknowledged)
        .count();
    let rejected_acks = events
        .iter()
        .filter(|event| {
            event.event_type == EventType::GoalIntentAcknowledged
                && event.payload["ack"]["ack"].as_str() == Some("rejected")
        })
        .count();
    let accepted_acks = events
        .iter()
        .filter(|event| {
            event.event_type == EventType::GoalIntentAcknowledged
                && event.payload["ack"]["ack"].as_str() == Some("deferred_to_turn_end")
        })
        .count();
    let verifier_outcomes = events
        .iter()
        .filter(|event| event.event_type == EventType::GoalVerificationCompleted)
        .count();
    let continuations = events
        .iter()
        .filter(|event| event.event_type == EventType::GoalContinuationAdmitted)
        .count();
    let resume_turns = events
        .iter()
        .filter(|event| {
            event.event_type == EventType::GoalTurnStarted
                && event.payload["origin"].as_str() == Some("resume")
        })
        .count();
    let is_continuation_turn = |event: &EventEnvelope| {
        event.event_type == EventType::GoalTurnStarted
            && event.payload["origin"].as_str() == Some("continuation")
    };
    let continuation_turns = events
        .iter()
        .filter(|event| is_continuation_turn(event))
        .count();
    let stale_continuations = events
        .iter()
        .skip_while(|event| {
            event.event_type != EventType::GoalTransitioned
                || !matches!(
                    event.payload["next_state"]["status"].as_str(),
                    Some("complete" | "blocked" | "paused" | "budget_limited")
                )
        })
        .filter(|event| {
            is_continuation_turn(event) || event.event_type == EventType::GoalContinuationAdmitted
        })
        .count();
    let verification_event = events
        .iter()
        .find(|event| event.event_type == EventType::GoalVerificationCompleted);
    let verification = verification_event
        .and_then(|event| event.payload["result"]["outcome"].as_str())
        .map(str::to_owned);
    let last_outer_turn = events
        .iter()
        .rfind(|event| event.event_type == EventType::GoalTurnStarted)
        .and_then(|event| event.payload["outer_turn_id"].as_str());
    let verified_requested_state = verification_event
        .filter(|event| last_outer_turn.is_some_and(|id| event.payload["outer_turn_id"] == id))
        .and_then(|verification| {
            events.iter().find(|event| {
                event.event_type == EventType::GoalIntentRequested
                    && event.payload["outer_turn_id"] == verification.payload["outer_turn_id"]
            })
        })
        .and_then(|event| event.payload["requested_state"].as_str())
        .map(str::to_owned);
    let last_transition = events
        .iter()
        .rfind(|event| event.event_type == EventType::GoalTransitioned);
    let consistent_verifier_pause = verification_event.is_some_and(|event| {
        let result = &event.payload["result"];
        let transition_matches = last_transition.is_some_and(|transition| {
            transition.payload["reason_code"] == "verification_paused"
                && transition.payload["next_state"]["status"] == "paused"
                && transition.payload["next_state"]["reason"] == "infrastructure"
                && transition.payload["next_state"]["message"] == result["message"]
        });
        transition_matches
            && matches!(&record.state, GoalState::Paused { message, .. }
            if event.payload["result"]["message"].as_str() == Some(message))
            && events.iter().any(|finish| {
                finish.event_type == EventType::GoalTurnFinished
                    && finish.payload["outer_turn_id"] == event.payload["outer_turn_id"]
                    && finish.payload["next_action"]["action"] == "pause"
                    && finish.payload["next_action"]["reason"] == "infrastructure"
                    && finish.payload["next_action"]["message"]
                        == event.payload["result"]["message"]
            })
    });
    let mut pending_intents = HashSet::new();
    for event in &events {
        let payload = &event.payload;
        let valid = match event.event_type {
            EventType::GoalIntentRequested => payload["outer_turn_id"]
                .as_str()
                .zip(payload["intent_id"].as_str())
                .is_some_and(|identity| pending_intents.insert(identity)),
            EventType::GoalIntentAcknowledged => payload["outer_turn_id"]
                .as_str()
                .zip(payload["intent"]["intent_id"].as_str())
                .is_some_and(|identity| pending_intents.remove(&identity)),
            _ => true,
        };
        if !valid {
            return Err(fail(format!(
                "Goal intent request/acknowledgement mismatch at event {}",
                event.seq
            )));
        }
    }
    let rejection_code = events.iter().rev().find_map(|event| {
        (event.event_type == EventType::GoalContinuationRejected)
            .then(|| event.payload["reason"].as_str().map(str::to_string))
            .flatten()
    });

    if sqlite.outer_turns != i64::try_from(outer_turn_events).unwrap_or(i64::MAX)
        || sqlite.intents != i64::try_from(accepted_acks).unwrap_or(i64::MAX)
        || !pending_intents.is_empty()
        || update_goal_requests != update_goal_acks
        || sqlite.in_flight_runs != 0
    {
        return Err(fail(format!(
            "Goal SQLite/event audit mismatch: events_outer_turns={outer_turn_events} events_requests={update_goal_requests} events_acks={update_goal_acks} accepted_acks={accepted_acks} sqlite={sqlite:?}"
        )));
    }

    let transcript = orca_runtime::history::load_session(session_id)?;
    let journal_goal_events = transcript
        .semantic_events
        .iter()
        .filter(|event| is_goal_event(event))
        .count();
    let observed_goal_events = events.iter().filter(|event| is_goal_event(event)).count();
    if journal_goal_events != observed_goal_events {
        return Err(fail(format!(
            "Goal journal/observer mismatch: journal={journal_goal_events} observer={observed_goal_events}"
        )));
    }

    let pause_reason = match &record.state {
        GoalState::Paused { reason, .. } => Some(pause_reason_name(*reason)),
        _ => None,
    };
    Ok(ScenarioAudit {
        session_id: session_id.to_owned(),
        state: state_name(&record.state),
        reason: record
            .last_transition
            .as_ref()
            .map(|transition| transition.reason_code.clone())
            .unwrap_or_else(|| "none".to_string()),
        pause_reason,
        rejection_code,
        outer_turns: sqlite.outer_turns,
        update_goal_requests,
        update_goal_acks,
        accepted_acks,
        rejected_acks,
        persisted_intents: sqlite.intents,
        verifier_outcomes,
        verifier_tokens: sqlite.verifier_tokens,
        usage_events: sqlite.usage_events,
        charged_tokens: record.usage.charged_tokens(),
        cost_micros: record.usage.cost_micros,
        journal_goal_events,
        continuations,
        continuation_turns,
        stale_continuations,
        in_flight_runs: sqlite.in_flight_runs,
        resume_turns,
        verification,
        verification_failed: verification_event
            .is_some_and(|event| event.payload.get("failure").is_some()),
        verified_requested_state,
        consistent_verifier_pause,
    })
}

fn require_common_audit(
    audit: &ScenarioAudit,
    scenario: &str,
    continuations: usize,
) -> Result<(), Box<dyn Error>> {
    if audit.outer_turns <= 0
        || audit.usage_events <= 0
        || audit.charged_tokens <= 0
        || audit.journal_goal_events == 0
        || audit.update_goal_requests != audit.update_goal_acks
        || audit.accepted_acks + audit.rejected_acks != audit.update_goal_acks
        || audit.continuations != continuations
        || audit.continuation_turns != continuations
        || audit.persisted_intents != i64::try_from(audit.accepted_acks).unwrap_or(i64::MAX)
        || audit.stale_continuations != 0
        || audit.in_flight_runs != 0
    {
        return Err(fail(format!(
            "Goal Mode {scenario} common audit failed: {audit:?}"
        )));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum TerminalScenario {
    Completion,
    Blocked,
    Resume,
}

impl TerminalScenario {
    fn name(self) -> &'static str {
        match self {
            Self::Completion => "completion",
            Self::Blocked => "blocked",
            Self::Resume => "resume",
        }
    }

    fn turn_counts(self) -> (i64, usize, usize) {
        match self {
            Self::Completion => (1, 0, 0),
            Self::Blocked => (3, 2, 0),
            Self::Resume => (2, 0, 1),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AttemptVerdict {
    Pass,
    Retry,
}

fn terminal_audit(
    audit: &ScenarioAudit,
    scenario: TerminalScenario,
) -> Result<AttemptVerdict, Box<dyn Error>> {
    let (outer_turns, continuations, resume_turns) = scenario.turn_counts();
    let (state, reason, verdict) = match scenario {
        TerminalScenario::Blocked => ("blocked", "verified_blocked", "blocked"),
        TerminalScenario::Completion | TerminalScenario::Resume => {
            ("complete", "verified_complete", "achieved")
        }
    };
    require_common_audit(audit, scenario.name(), continuations)?;
    if audit.outer_turns != outer_turns
        || audit.resume_turns != resume_turns
        || audit.update_goal_requests != 1
        || audit.accepted_acks != 1
        || audit.verifier_outcomes != 1
        || audit.verifier_tokens <= 0
        || audit.verification_failed
        || audit.verified_requested_state.as_deref() != Some(state)
    {
        return Err(fail(format!(
            "Goal Mode {} verification audit failed: {audit:?}",
            scenario.name()
        )));
    }
    if audit.state == state
        && audit.reason == reason
        && audit.verification.as_deref() == Some(verdict)
    {
        return Ok(AttemptVerdict::Pass);
    }
    if audit.state == "paused"
        && audit.reason == "verification_paused"
        && audit.pause_reason == Some("infrastructure")
        && audit.verification.as_deref() == Some("indeterminate")
        && audit.consistent_verifier_pause
    {
        return Ok(AttemptVerdict::Retry);
    }
    Err(fail(format!(
        "Goal Mode {} terminal audit failed: {audit:?}",
        scenario.name()
    )))
}

fn retry_terminal_scenario(
    scenario: TerminalScenario,
    retried_scenario: &mut Option<TerminalScenario>,
    mut run: impl FnMut() -> Result<ScenarioAudit, Box<dyn Error>>,
) -> Result<ScenarioAudit, Box<dyn Error>> {
    let first = run()?;
    if terminal_audit(&first, scenario)? == AttemptVerdict::Pass {
        return Ok(first);
    }
    if let Some(previous) = retried_scenario {
        return Err(fail(format!(
            "Goal Mode {} verifier returned indeterminate after the run-wide retry was already used by {}: {first:?}",
            scenario.name(),
            previous.name()
        )));
    }
    *retried_scenario = Some(scenario);
    println!(
        "Goal Mode verifier retry: scenario={} session_id={} verdict=indeterminate {first:?}",
        scenario.name(),
        first.session_id
    );
    let second = run()?;
    if terminal_audit(&second, scenario)? == AttemptVerdict::Retry {
        return Err(fail(format!(
            "Goal Mode {} verifier returned indeterminate twice: {first:?}; {second:?}",
            scenario.name()
        )));
    }
    Ok(second)
}

fn terminal_scenario_timeout(outer_turns: u32) -> Duration {
    // Each outer turn has time for provider and tool work. Allow one additional
    // provider wait for terminal verification. Plan Mode and cancellation
    // settlement are one-turn scenarios, so they use the same one-turn bound.
    Duration::from_secs(45 * (u64::from(outer_turns) + 1))
}

fn wait_for_goal_run(
    operation: orca_runtime::runtime_host::OperationHandle,
    observer: &RecordingObserver,
    max_outer_turns: usize,
    timeout: Duration,
) -> Result<orca_runtime::runtime_host::OperationTerminal, Box<dyn Error>> {
    let deadline = Instant::now() + timeout;
    loop {
        let terminal = operation.wait_timeout(Duration::from_millis(25));
        let outer_turns = observer
            .events
            .lock()
            .expect("goal event observer")
            .iter()
            .filter(|event| event.event_type == EventType::GoalTurnStarted)
            .count();
        if outer_turns > max_outer_turns || Instant::now() >= deadline {
            if terminal.is_none() {
                let _ = operation.pause_goal();
                let _ = operation.wait_timeout(Duration::from_secs(5));
            }
            return Err(fail(format!(
                "Goal run exceeded its execution bound (outer_turns={outer_turns}, max_outer_turns={max_outer_turns}, timeout={timeout:?}, terminal={terminal:?})"
            )));
        }
        if let Some(terminal) = terminal {
            return Ok(terminal);
        }
    }
}

fn scenario_failure(
    session_id: &str,
    observer: &RecordingObserver,
    result: Result<ScenarioAudit, Box<dyn Error>>,
) -> Result<ScenarioAudit, Box<dyn Error>> {
    result.map_err(|error| {
        let events = observer.events();
        let goal_events = events
            .iter()
            .filter(|event| is_goal_event(event))
            .map(|event| event.event_type)
            .collect::<Vec<_>>();
        fail(format!(
            "Goal Mode session_id={session_id}, goal events={goal_events:?}: {error}"
        ))
    })
}

fn run_attempt(
    host: &RuntimeHost,
    config: RunConfig,
    scenario: &str,
    objective: &str,
    execute: impl FnOnce(
        &RuntimeThreadHandle,
        &str,
        Arc<RecordingObserver>,
    ) -> Result<(), Box<dyn Error>>,
) -> Result<ScenarioAudit, Box<dyn Error>> {
    let thread = host
        .start_thread(config, format!("Goal real API: {scenario}"))
        .map_err(|error| fail(error.to_string()))?;
    let (session_id, goal_id) = create_goal(&thread, objective)?;
    let observer = Arc::new(RecordingObserver::default());
    let started = Instant::now();
    let execution = execute(&thread, &session_id, observer.clone());
    println!(
        "Goal Mode attempt: scenario={scenario} session_id={session_id} elapsed_ms={}",
        started.elapsed().as_millis()
    );
    let shutdown = thread.shutdown_with_timeout(Duration::from_secs(10));
    let audit = collect_audit(&session_id, &goal_id, &observer);
    let result = match (execution, shutdown) {
        (Ok(()), Ok(())) => audit,
        (execution, shutdown) => Err(fail(format!(
            "execution={execution:?} shutdown={shutdown:?} audit={audit:?}"
        ))),
    };
    scenario_failure(&session_id, &observer, result)
}

fn run_terminal_scenario(
    host: &RuntimeHost,
    config: RunConfig,
    scenario: TerminalScenario,
) -> Result<ScenarioAudit, Box<dyn Error>> {
    let (objective, prompt, tools): (_, _, &[_]) = match scenario {
        TerminalScenario::Blocked => (BLOCKED_OBJECTIVE, BLOCKED_PROMPT, &["bash", "update_goal"]),
        TerminalScenario::Completion | TerminalScenario::Resume => (
            COMPLETION_OBJECTIVE,
            COMPLETION_PROMPT,
            &["task_list", "update_goal"],
        ),
    };
    run_attempt(
        host,
        config,
        scenario.name(),
        objective,
        |thread, session_id, observer| {
            let origin = if matches!(scenario, TerminalScenario::Resume) {
                run_cancelled_phase(
                    thread,
                    observer.clone(),
                    "resume setup",
                    RESUME_SETUP_PROMPT,
                )?;
                thread
                    .goal_runtime()
                    .map_err(|error| fail(error.to_string()))?
                    .resume(
                        session_id,
                        GoalTurnOrigin::Resume,
                        chrono::Utc::now().timestamp(),
                    )
                    .map_err(|error| fail(error.to_string()))?;
                GoalTurnOrigin::Resume
            } else {
                GoalTurnOrigin::User
            };
            let operation = start_goal_run(thread, prompt, observer.clone(), origin)?;
            let max_outer_turns = scenario.turn_counts().0 as usize;
            let remaining_turns = if matches!(scenario, TerminalScenario::Resume) {
                1
            } else {
                max_outer_turns as u32
            };
            let terminal = wait_for_goal_run(
                operation,
                &observer,
                max_outer_turns,
                terminal_scenario_timeout(remaining_turns),
            )?;
            require_outcome(terminal.outcome(), RunStatus::Success, scenario.name())?;
            require_tools(thread, scenario.name(), tools)
        },
    )
}

fn run_plan_mode_read_only(
    host: &RuntimeHost,
    mut config: RunConfig,
) -> Result<ScenarioAudit, Box<dyn Error>> {
    config.approval_mode = ApprovalMode::Plan;
    let audit = run_attempt(
        host,
        config,
        "plan_mode_read_only",
        PLAN_MODE_OBJECTIVE,
        |thread, _, observer| {
            let operation = start_goal_run(
                thread,
                PLAN_MODE_PROMPT,
                observer.clone(),
                GoalTurnOrigin::User,
            )?;
            let terminal =
                wait_for_goal_run(operation, &observer, 1, terminal_scenario_timeout(1))?;
            require_outcome(
                terminal.outcome(),
                RunStatus::Success,
                "plan_mode_read_only",
            )?;
            require_tools(thread, "plan_mode_read_only", &["task_list"])
        },
    )?;
    require_plan_mode_audit(&audit)?;
    Ok(audit)
}

fn require_plan_mode_audit(audit: &ScenarioAudit) -> Result<(), Box<dyn Error>> {
    require_common_audit(audit, "plan_mode_read_only", 0)?;
    if audit.state != "paused"
        || audit.reason != "paused"
        || audit.rejection_code.as_deref() != Some("plan_mode")
        || audit.pause_reason != Some("user")
        || audit.outer_turns != 1
        || audit.update_goal_requests != 0
        || audit.update_goal_acks != 0
        || audit.persisted_intents != 0
        || audit.verifier_outcomes != 0
        || audit.verifier_tokens != 0
    {
        return Err(fail(format!(
            "Goal Mode Plan-mode read-only audit failed: {audit:?}"
        )));
    }
    Ok(())
}

fn run_cancelled_phase(
    thread: &RuntimeThreadHandle,
    observer: Arc<RecordingObserver>,
    scenario: &str,
    prompt: &str,
) -> Result<(), Box<dyn Error>> {
    let operation = start_goal_run(thread, prompt, observer.clone(), GoalTurnOrigin::User)?;
    if !observer.wait_for_tool("bash", CANCELLATION_TOOL_WAIT) {
        return Err(fail(format!(
            "Goal Mode {scenario} did not reach the bash cancellation point"
        )));
    }
    if !matches!(
        operation
            .pause_goal()
            .map_err(|error| fail(error.to_string()))?,
        PauseGoalRunResult::Requested { .. } | PauseGoalRunResult::AlreadyRequested { .. }
    ) {
        return Err(fail(format!("Goal Mode {scenario} pause was not accepted")));
    }
    let terminal = wait_for_goal_run(operation, &observer, 1, terminal_scenario_timeout(1))?;
    require_outcome(terminal.outcome(), RunStatus::Cancelled, scenario)?;
    let events = observer.events();
    let mut calls = events
        .iter()
        .filter(|event| event.event_type == EventType::ToolCallRequested);
    let shell_check = calls.next().is_some_and(|event| {
        event.payload["name"] == "bash"
            && event.payload["raw_arguments"]
                .as_str()
                .and_then(|arguments| serde_json::from_str::<serde_json::Value>(arguments).ok())
                .is_some_and(|arguments| arguments["command"] == "sleep 30")
    });
    if !shell_check || calls.next().is_some() {
        return Err(fail(format!(
            "Goal Mode {scenario} expected one sleep 30 request"
        )));
    }
    Ok(())
}

fn run_cancellation(
    host: &RuntimeHost,
    config: RunConfig,
) -> Result<ScenarioAudit, Box<dyn Error>> {
    let audit = run_attempt(
        host,
        config,
        "cancellation",
        CANCELLATION_OBJECTIVE,
        |thread, _, observer| {
            run_cancelled_phase(thread, observer, "cancellation", CANCELLATION_PROMPT)
        },
    )?;
    require_common_audit(&audit, "cancellation", 0)?;
    if audit.state != "paused"
        || audit.reason != "paused"
        || audit.outer_turns != 1
        || audit.pause_reason != Some("user")
        || audit.update_goal_requests != 0
        || audit.verifier_outcomes != 0
    {
        return Err(fail(format!(
            "Goal Mode cancellation audit failed: {audit:?}"
        )));
    }
    Ok(audit)
}

fn print_audit(scenario: &str, audit: &ScenarioAudit) {
    let specific = match scenario {
        "plan_mode_read_only" => format!(
            " rejection_code={} pause_reason={}",
            audit.rejection_code.as_deref().unwrap_or("none"),
            audit.pause_reason.unwrap_or("none")
        ),
        "cancellation" => format!(" pause_reason={}", audit.pause_reason.unwrap_or("none")),
        "resume" => format!(" resume_turns={}", audit.resume_turns),
        _ => String::new(),
    };
    println!(
        "Goal Mode real API scenario verified: scenario={scenario} state={} reason={}{} {} session_id={}",
        audit.state,
        audit.reason,
        specific,
        audit.common_metrics(),
        audit.session_id,
    );
}

fn main() -> Result<(), Box<dyn Error>> {
    let max_budget = parse_max_budget().map_err(fail)?;
    if std::env::var_os("ORCA_GOAL_REALAPI_REQUIRED_EXTERNAL_STATE_DOES_NOT_EXIST").is_some() {
        return Err(fail(
            "Unset ORCA_GOAL_REALAPI_REQUIRED_EXTERNAL_STATE_DOES_NOT_EXIST before running the Goal Mode fixture",
        ));
    }
    let api_key = goal_realapi::load_api_key().ok_or_else(|| {
        fail("API key not found in the environment or the Risso home's auth.json")
    })?;
    let config = real_api_config(api_key, max_budget).map_err(fail)?;
    let host = RuntimeHost::start().map_err(|error| fail(error.to_string()))?;

    let mut retried_scenario = None;
    let completion =
        retry_terminal_scenario(TerminalScenario::Completion, &mut retried_scenario, || {
            run_terminal_scenario(&host, config.clone(), TerminalScenario::Completion)
        })?;
    print_audit("completion", &completion);
    let plan_mode = run_plan_mode_read_only(&host, config.clone())?;
    print_audit("plan_mode_read_only", &plan_mode);
    let blocked =
        retry_terminal_scenario(TerminalScenario::Blocked, &mut retried_scenario, || {
            run_terminal_scenario(&host, config.clone(), TerminalScenario::Blocked)
        })?;
    print_audit("blocked", &blocked);
    let cancellation = run_cancellation(&host, config.clone())?;
    print_audit("cancellation", &cancellation);
    let resume = retry_terminal_scenario(TerminalScenario::Resume, &mut retried_scenario, || {
        run_terminal_scenario(&host, config.clone(), TerminalScenario::Resume)
    })?;
    print_audit("resume", &resume);

    host.shutdown().map_err(|error| fail(error.to_string()))?;
    let stale_continuations = completion.stale_continuations
        + plan_mode.stale_continuations
        + blocked.stale_continuations
        + cancellation.stale_continuations
        + resume.stale_continuations;
    let in_flight_runs = completion.in_flight_runs
        + plan_mode.in_flight_runs
        + blocked.in_flight_runs
        + cancellation.in_flight_runs
        + resume.in_flight_runs;
    println!(
        "Goal Mode real API e2e verified: scenarios=5 stale_continuations={stale_continuations} in_flight_runs={in_flight_runs}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked_audit(continuations: usize) -> ScenarioAudit {
        ScenarioAudit {
            session_id: "fixture-session".into(),
            state: "blocked",
            reason: "verified_blocked".into(),
            pause_reason: None,
            rejection_code: Some("goal_inactive".into()),
            outer_turns: i64::try_from(continuations + 1).unwrap(),
            update_goal_requests: 1,
            update_goal_acks: 1,
            accepted_acks: 1,
            rejected_acks: 0,
            persisted_intents: 1,
            verifier_outcomes: 1,
            verifier_tokens: 320,
            usage_events: i64::try_from(continuations + 2).unwrap(),
            charged_tokens: 1000,
            cost_micros: 3,
            journal_goal_events: 14,
            continuations,
            continuation_turns: continuations,
            stale_continuations: 0,
            in_flight_runs: 0,
            resume_turns: 0,
            verification: Some("blocked".into()),
            verification_failed: false,
            verified_requested_state: Some("blocked".into()),
            consistent_verifier_pause: false,
        }
    }

    #[test]
    fn run_timeout_scales_with_the_scenario_outer_turn_limit() {
        assert_eq!(terminal_scenario_timeout(1), Duration::from_secs(90));
        assert_eq!(terminal_scenario_timeout(3), Duration::from_secs(180));
    }

    #[test]
    fn cancellation_prompts_forbid_other_tool_calls() {
        for prompt in [RESUME_SETUP_PROMPT, CANCELLATION_PROMPT] {
            assert!(
                prompt.contains("make no other tool calls"),
                "the cancellation audit allows only the bash request: {prompt}"
            );
        }
    }

    #[test]
    fn plan_mode_prompt_allows_only_the_task_list_call_and_a_plan() {
        for clause in [
            "Call task_list exactly once with {}",
            "make no other tool calls",
            "exactly one <proposed_plan> block and no other output",
            "Do not attempt to write the file, run commands, or call update_goal",
            "approval has not arrived",
        ] {
            assert!(
                PLAN_MODE_PROMPT.contains(clause),
                "missing {clause:?} in the Plan Mode prompt: {PLAN_MODE_PROMPT}"
            );
        }
    }

    #[test]
    fn plan_mode_passes_when_the_model_leaves_the_goal_incomplete() {
        let read_only = ScenarioAudit {
            state: "paused",
            reason: "paused".into(),
            pause_reason: Some("user"),
            rejection_code: Some("plan_mode".into()),
            update_goal_requests: 0,
            update_goal_acks: 0,
            accepted_acks: 0,
            persisted_intents: 0,
            verifier_outcomes: 0,
            verifier_tokens: 0,
            verification: None,
            verified_requested_state: None,
            ..blocked_audit(0)
        };
        require_plan_mode_audit(&read_only).expect("a read-only Plan-mode turn must pass");
        for audit in [
            ScenarioAudit {
                rejection_code: None,
                ..read_only.clone()
            },
            ScenarioAudit {
                persisted_intents: 1,
                ..read_only.clone()
            },
            ScenarioAudit {
                verifier_outcomes: 1,
                ..read_only.clone()
            },
            ScenarioAudit {
                continuations: 1,
                ..read_only
            },
        ] {
            assert!(require_plan_mode_audit(&audit).is_err());
        }
    }

    #[test]
    fn blocked_audit_accepts_three_turns_with_two_continuations() {
        assert_eq!(
            terminal_audit(&blocked_audit(2), TerminalScenario::Blocked).unwrap(),
            AttemptVerdict::Pass
        );
    }

    #[test]
    fn blocked_audit_rejects_early_stale_and_runaway_runs() {
        let mut stale_admission = blocked_audit(2);
        stale_admission.stale_continuations = 1;
        let mut extra_continuation_turn = blocked_audit(2);
        extra_continuation_turn.continuation_turns = 3;
        for audit in [
            blocked_audit(0),
            stale_admission,
            extra_continuation_turn,
            blocked_audit(3),
        ] {
            assert!(
                terminal_audit(&audit, TerminalScenario::Blocked).is_err(),
                "bad blocked audit passed: {audit:?}"
            );
        }
    }

    #[test]
    fn terminal_audit_rejects_wrong_state_requests_or_unsettled_runs() {
        for audit in [
            ScenarioAudit {
                reason: "paused".into(),
                ..blocked_audit(2)
            },
            ScenarioAudit {
                state: "complete",
                ..blocked_audit(2)
            },
            ScenarioAudit {
                update_goal_acks: 0,
                ..blocked_audit(2)
            },
            ScenarioAudit {
                persisted_intents: 0,
                ..blocked_audit(2)
            },
            ScenarioAudit {
                in_flight_runs: 1,
                ..blocked_audit(2)
            },
            ScenarioAudit {
                verified_requested_state: Some("complete".into()),
                ..blocked_audit(2)
            },
        ] {
            assert!(
                terminal_audit(&audit, TerminalScenario::Blocked).is_err(),
                "bad host audit passed: {audit:?}"
            );
        }
    }

    fn indeterminate_audit() -> ScenarioAudit {
        ScenarioAudit {
            state: "paused",
            reason: "verification_paused".into(),
            pause_reason: Some("infrastructure"),
            verification: Some("indeterminate".into()),
            consistent_verifier_pause: true,
            ..blocked_audit(2)
        }
    }

    #[test]
    fn terminal_scenario_retries_one_clean_indeterminate_and_then_passes() {
        let mut attempts = 0;
        retry_terminal_scenario(TerminalScenario::Blocked, &mut None, || {
            attempts += 1;
            Ok(if attempts == 1 {
                indeterminate_audit()
            } else {
                blocked_audit(2)
            })
        })
        .unwrap();
        assert_eq!(attempts, 2);
    }

    #[test]
    fn terminal_scenarios_share_one_retry_for_the_whole_run() {
        let mut retried_scenario = None;
        let mut first_attempts = 0;
        retry_terminal_scenario(TerminalScenario::Blocked, &mut retried_scenario, || {
            first_attempts += 1;
            Ok(if first_attempts == 1 {
                indeterminate_audit()
            } else {
                blocked_audit(2)
            })
        })
        .unwrap();
        let mut second_attempts = 0;
        let error =
            retry_terminal_scenario(TerminalScenario::Completion, &mut retried_scenario, || {
                second_attempts += 1;
                Ok(ScenarioAudit {
                    outer_turns: 1,
                    continuations: 0,
                    continuation_turns: 0,
                    verified_requested_state: Some("complete".into()),
                    ..indeterminate_audit()
                })
            })
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("run-wide retry was already used")
        );
        assert_eq!(first_attempts, 2);
        assert_eq!(second_attempts, 1);
    }

    #[test]
    fn terminal_scenario_fails_when_indeterminate_repeats() {
        let mut attempts = 0;
        let result = retry_terminal_scenario(TerminalScenario::Blocked, &mut None, || {
            attempts += 1;
            Ok(indeterminate_audit())
        });
        assert!(result.unwrap_err().to_string().contains("twice"));
        assert_eq!(attempts, 2);
    }

    #[test]
    fn terminal_scenario_never_retries_invalid_replies_or_host_failures() {
        for audit in [
            ScenarioAudit {
                verification_failed: true,
                ..indeterminate_audit()
            },
            ScenarioAudit {
                consistent_verifier_pause: false,
                ..indeterminate_audit()
            },
            ScenarioAudit {
                stale_continuations: 1,
                ..indeterminate_audit()
            },
        ] {
            let mut attempts = 0;
            let error = retry_terminal_scenario(TerminalScenario::Blocked, &mut None, || {
                attempts += 1;
                Ok(audit.clone())
            })
            .unwrap_err();
            assert!(error.to_string().contains("fixture-session"));
            assert_eq!(attempts, 1, "an invalid run must fail immediately");
        }
    }
}
