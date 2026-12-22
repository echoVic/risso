use super::{RuntimeHostError, ScheduleControl, ThreadActor};
use crate::agent_controller::{
    AgentController, AgentLaunchRequest, AgentRunMode, ScheduledRunLaunch,
};
use crate::schedules::run::{
    LaunchEnd, Refusal, RunApprovalHandler, RunPermissionHandler, ScheduledRunContext, StopCause,
    run_config, run_end, run_prompt,
};
use crate::schedules::wake::{Readings, wake_reason};
use crate::schedules::{
    DueRun, LiveRun, RunEnd, RunNowOutcome, ScheduleError, ScheduleStore, SchedulesView,
};
use crate::tasks::TaskRegistry;
use chrono::{Local, Offset, TimeZone};
use orca_core::event_schema::RunStatus;
use orca_core::subagent_types::SubagentType;
use orca_core::task_types::TaskStatus;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

struct RunningSchedule {
    view: LiveRun,
    run_limit_secs: u64,
    context: Arc<ScheduledRunContext>,
    started: Instant,
    cause: Option<StopCause>,
    pending_end: Option<PendingScheduleEnd>,
    logged_settle_error: bool,
}

struct PendingScheduleEnd {
    end: RunEnd,
    stopping_background: Vec<String>,
    background_stopped: u32,
}

impl PendingScheduleEnd {
    fn reap_background(&mut self, registry: &TaskRegistry) {
        self.stopping_background.retain(|id| {
            let Some(task) = registry.get(id) else {
                return false;
            };
            if task.status == TaskStatus::Stopped {
                self.background_stopped = self.background_stopped.saturating_add(1);
            }
            task.status.is_active()
        });
    }
}

impl RunningSchedule {
    fn observe_refusal(&mut self) {
        if self.cause.is_none()
            && let Some(Refusal { tool, target }) = self.context.refusal()
        {
            self.cause = Some(StopCause::Refused { tool, target });
        }
    }
}

type WorkerEnd = (String, Result<LaunchEnd, String>);

pub(super) struct ScheduleRuns {
    live: HashMap<String, RunningSchedule>,
    ended_tx: mpsc::UnboundedSender<WorkerEnd>,
    ended_rx: mpsc::UnboundedReceiver<WorkerEnd>,
    pub(super) ended_threads: HashMap<String, String>,
    closing_threads: Vec<JoinHandle<()>>,
    local_offset: Option<i32>,
    last_readings: Option<Readings>,
    wake_gap: Option<RangeInclusive<i64>>,
    make_up: HashSet<String>,
    leaving: bool,
}

impl ScheduleRuns {
    pub(super) fn new() -> Self {
        let (ended_tx, ended_rx) = mpsc::unbounded_channel();
        Self {
            live: HashMap::new(),
            ended_tx,
            ended_rx,
            ended_threads: HashMap::new(),
            closing_threads: Vec::new(),
            local_offset: None,
            last_readings: None,
            wake_gap: None,
            make_up: HashSet::new(),
            leaving: false,
        }
    }

    fn leave(&mut self) {
        self.leaving = true;
        for run in self
            .live
            .values_mut()
            .filter(|run| run.pending_end.is_none())
        {
            if !matches!(run.cause, Some(StopCause::Wake { .. })) {
                run.cause = Some(StopCause::Leaving);
            }
            run.context.cancel();
        }
    }

    fn receive_end(
        &mut self,
        store: &ScheduleStore,
        registry: &TaskRegistry,
        (id, launch): WorkerEnd,
    ) {
        if let Some(run) = self.live.get_mut(&id)
            && run.pending_end.is_none()
        {
            if let Ok(end) = &launch
                && let Some(thread_id) = &end.run_session
            {
                self.ended_threads
                    .insert(run.view.task_id.clone(), thread_id.clone());
            }
            run.observe_refusal();
            let ended_at_ms = match &run.cause {
                Some(StopCause::Wake { ended_at_ms, .. }) => *ended_at_ms,
                _ => store.now_ms(),
            };
            let end = run_end(
                launch.clone(),
                run.cause.as_ref(),
                run.context.nothing_to_report(),
                run.run_limit_secs,
                ended_at_ms,
            );
            let stopping_background = request_background_stops(&run.context, registry);
            if let Some(agent) = registry.get(&run.view.agent_task_id) {
                settle_registry(
                    registry,
                    &agent.id,
                    &launch,
                    run.cause.as_ref(),
                    end.reason.as_deref(),
                );
                agent.control.mark_end_reported();
            }
            run.pending_end = Some(PendingScheduleEnd {
                end,
                stopping_background,
                background_stopped: 0,
            });
        }
    }

    fn settle_ends(&mut self, store: &ScheduleStore, registry: &TaskRegistry) {
        while let Ok(end) = self.ended_rx.try_recv() {
            self.receive_end(store, registry, end);
        }
        let mut ended = self
            .live
            .iter()
            .filter_map(|(id, run)| Some((run.pending_end.as_ref()?.end.ended_at_ms, id.clone())))
            .collect::<Vec<_>>();
        ended.sort_unstable();
        for (_, id) in ended {
            let _ = self.settle_end(store, registry, &id);
        }
    }

    fn settle_end(
        &mut self,
        store: &ScheduleStore,
        registry: &TaskRegistry,
        id: &str,
    ) -> Result<(), ScheduleError> {
        let run = self.live.get_mut(id).expect("run still live");
        let pending = run.pending_end.as_mut().expect("run ended");
        // The terminal supervisor reaps the process before publishing Stopped.
        pending.reap_background(registry);
        if !pending.stopping_background.is_empty() {
            return Ok(());
        }
        let duration = match &run.cause {
            Some(StopCause::Wake { duration, .. }) => Some(*duration),
            _ => None,
        };
        // Its report is marked when the run, or an agent under it, read
        // content from outside the workspace.
        let external_read = Some(run.view.agent_task_id.as_str())
            .filter(|id| !id.is_empty())
            .and_then(|id| registry.external_read_in_tree(id));
        let outcome = store.settle_run_with_details(
            id,
            pending.end.clone(),
            &Local,
            duration,
            pending.background_stopped,
            external_read.as_deref(),
        );
        if let Err(error) = &outcome
            && !matches!(error, ScheduleError::NotFound(_))
        {
            if !run.logged_settle_error {
                eprintln!("risso: could not record the end of recurring run {id}: {error}");
                run.logged_settle_error = true;
            }
            return outcome.map(|_| ());
        }
        store.clear_live(id);
        self.live.remove(id);
        outcome.map(|_| ())
    }

    fn close_ended_threads(&mut self, store: &ScheduleStore, controller: &AgentController) {
        self.closing_threads.retain(|close| !close.is_finished());
        if self.ended_threads.is_empty() {
            return;
        }
        let view = store.view();
        self.ended_threads.retain(|task_id, thread_id| {
            if !self.leaving && view.tasks.iter().any(|task| task.id == *task_id) {
                return true;
            }
            let controller = controller.clone();
            let thread_id = thread_id.clone();
            // The host may already be shutting down its actors. Keep the
            // lookup and shutdown acknowledgements off the owner actor.
            self.closing_threads
                .push(tokio::task::spawn_blocking(move || {
                    close_ended_thread(&controller, thread_id);
                }));
            false
        });
    }
}

impl ThreadActor {
    fn schedule_surface_ready(&self) -> bool {
        self.handle.parent_thread_id.is_none()
            && !self.schedule_runs.leaving
            && self
                .handle
                .prompt_queue_surface_attached
                .load(Ordering::Acquire)
            && self
                .handle
                .prompt_queue_dispatch_ready
                .load(Ordering::Acquire)
    }

    pub(super) fn deliver_idle_reports(&mut self) {
        if self.schedule_runs.leaving {
            return;
        }
        let surface_seq = self
            .resident_surface
            .0
            .as_ref()
            .and_then(|surface| surface.hub.latest_committed_sequence());
        if let (Some(store), Some(feed), Some(state)) = (
            self.handle.schedules.as_deref(),
            self.handle.delivery_feed.as_deref(),
            self.state.as_mut(),
        ) && let Err(error) =
            state
                .thread
                .session_mut()
                .deliver_idle_reports(store, feed, surface_seq)
        {
            tracing::warn!(%error, "recurring task delivery could not be saved");
        }
    }

    pub(super) fn poll_schedules(&mut self) {
        let Some(store) = self.handle.schedules() else {
            return;
        };
        let now = store.clock_readings();
        let last = self.schedule_runs.last_readings.replace(now);
        let wake = last.and_then(|last| wake_reason(last, now));
        if let (Some(last), Some(_)) = (last, &wake) {
            let start = self
                .schedule_runs
                .wake_gap
                .as_ref()
                .map_or(last.wall_ms, |gap| *gap.start());
            self.schedule_runs.wake_gap = Some(start..=now.wall_ms);
        }
        for run in self.schedule_runs.live.values_mut() {
            if run.view.thread_id.is_none()
                && let Some(thread_id) = self
                    .handle
                    .task_registry
                    .get(&run.view.agent_task_id)
                    .and_then(|record| record.subagent_child_thread_id)
            {
                run.view.thread_id = Some(thread_id);
                store.set_live(run.view.clone());
            }
            run.observe_refusal();
            if run.cause.is_some() || run.pending_end.is_some() {
                continue;
            }
            let elapsed = now.monotonic.saturating_duration_since(run.started);
            if let Some(reason) = &wake {
                run.cause = Some(StopCause::Wake {
                    reason: reason.clone(),
                    ended_at_ms: now.wall_ms,
                    duration: elapsed,
                });
                self.schedule_runs.make_up.insert(run.view.task_id.clone());
                run.context.cancel();
            } else if elapsed >= Duration::from_secs(run.run_limit_secs) {
                run.cause = Some(StopCause::TimeLimit);
                run.context.cancel();
            }
        }
        self.schedule_runs
            .settle_ends(&store, &self.handle.task_registry);
        if let Some(controller) = &self.agent_controller {
            self.schedule_runs.close_ended_threads(&store, controller);
        }
        if let Some(now) = Local.timestamp_millis_opt(now.wall_ms).single() {
            let offset = now.offset().fix().local_minus_utc();
            if self
                .schedule_runs
                .local_offset
                .replace(offset)
                .is_some_and(|prior| prior != offset)
                && let Err(error) = store.recompute_at_rules(&Local)
                && error != ScheduleError::ReadOnly
            {
                eprintln!("risso: could not recompute recurring tasks: {error}");
            }
        }
        if last.is_some() && self.schedule_surface_ready() {
            for run in store.take_due_after_wake(
                &Local,
                now.wall_ms,
                self.schedule_runs.wake_gap.as_ref(),
                &self.schedule_runs.make_up,
            ) {
                self.schedule_runs.make_up.remove(&run.task.id);
                let _ = self.start_scheduled_run(&store, run);
            }
            self.schedule_runs.wake_gap = None;
            if !self.schedule_runs.make_up.is_empty() {
                let view = store.view();
                self.schedule_runs.make_up.retain(|id| {
                    view.tasks.iter().any(|task| {
                        task.id == *id && task.state == crate::schedules::TaskState::Active
                    })
                });
            }
        }
    }

    fn start_scheduled_run(
        &mut self,
        store: &ScheduleStore,
        run: DueRun,
    ) -> Result<RunNowOutcome, ScheduleError> {
        let prepare = || {
            let owner_session = self
                .handle
                .session_id()
                .ok_or_else(|| "the recurring task has no recorded owner session".to_string())?;
            let notes = store
                .notes(&run.task.id)
                .map_err(|error| error.to_string())?;
            let notes_read = store
                .notes_read(&run.task.id)
                .map_err(|error| error.to_string())?;
            let controller = self
                .agent_controller
                .clone()
                .ok_or_else(|| "the agent runtime is unavailable".to_string())?;
            Ok::<_, String>((owner_session.to_owned(), (notes, notes_read), controller))
        };
        let registry = &self.handle.task_registry;
        let description = format!("{} · scheduled", run.task.name);
        let scope = registry.execution_scope(&self.config.subagents.limits);
        let admitted = scope.admit_scheduled_run(description.clone());
        let (agent, prepared) = match admitted {
            Ok(None) => {
                if let Err(error) = store.skip(&run, "no agent slot was free", &Local) {
                    eprintln!(
                        "risso: could not skip recurring run {}: {error}",
                        run.run_id
                    );
                }
                return Ok(RunNowOutcome::Skipped { run_id: run.run_id });
            }
            Ok(Some(agent)) => {
                let prepared = prepare();
                (Some(agent), prepared)
            }
            Err(error) => (None, Err(error)),
        };
        let view = LiveRun {
            task_id: run.task.id.clone(),
            task_name: run.task.name.clone(),
            run_id: run.run_id.clone(),
            agent_task_id: agent
                .as_ref()
                .map_or_else(String::new, |agent| agent.id.clone()),
            thread_id: None,
            started_at_ms: run
                .task
                .in_flight
                .as_ref()
                .expect("starting an in-flight run")
                .started_at_ms,
        };
        let cancel = agent
            .as_ref()
            .map_or_else(orca_core::cancel::CancelToken::new, |agent| {
                agent.control.cancel.clone()
            });
        let context = Arc::new(ScheduledRunContext::new(
            self.handle.schedules().expect("scheduled run store"),
            run.task.id.clone(),
            run.run_id.clone(),
            cancel.clone(),
        ));
        // On admission errors there is no visible agent, but the end still
        // follows the same persistence and delivery path.
        if agent.is_some() {
            store.set_live(view.clone());
        }
        self.schedule_runs.live.insert(
            run.run_id.clone(),
            RunningSchedule {
                view,
                run_limit_secs: run.task.run_limit_secs,
                context: Arc::clone(&context),
                started: store.monotonic_now(),
                cause: None,
                pending_end: None,
                logged_settle_error: false,
            },
        );
        let previous_thread = self.schedule_runs.ended_threads.get(&run.task.id).cloned();
        let started = prepared.and_then(|(owner_session, (notes, notes_read), controller)| {
            let agent = agent.as_ref().expect("prepared admitted run");
            // Notes a run wrote after reading outside the workspace: this run
            // reads them too, and its report counts that.
            if let Some(read) = notes_read.as_deref() {
                registry.record_external_read(&agent.id, read)?;
            }
            let (prompt, typed) = run_prompt(&run, &notes, notes_read.as_deref(), &Local);
            let launch = AgentLaunchRequest {
                agent_id: agent.id.clone(),
                task_registry: registry.clone(),
                description,
                prompt,
                typed: Some(typed),
                model: None,
                reasoning_effort: None,
                subagent_type: SubagentType::General,
                mode: AgentRunMode::Sync,
                config: run_config(&self.config, &run.task),
                cancel,
                approval_handler: Some(Arc::new(RunApprovalHandler(Arc::clone(&context)))),
                permission_handler: Some(Arc::new(RunPermissionHandler(Arc::clone(&context)))),
                surface_activity: None,
                scheduled_run: Some(ScheduledRunLaunch {
                    marker: crate::thread_store::SessionRecord::ScheduledRunMarker {
                        ignorable: true,
                        version: 1,
                        owner_session,
                        task_id: run.task.id.clone(),
                        run_id: context.run_id.clone(),
                        due_at_ms: run.due_at_ms,
                    },
                    context: Arc::clone(&context),
                }),
                batch_id: run.run_id.clone(),
                batch_size: 1,
            };
            let ended = self.schedule_runs.ended_tx.clone();
            let run_id = run.run_id.clone();
            let control = agent.control.clone();
            std::thread::Builder::new()
                .name(format!("orca-scheduled-{}", run.task.id))
                .spawn(move || {
                    if let Some(thread_id) = previous_thread {
                        close_ended_thread(&controller, thread_id);
                    }
                    let registry = launch.task_registry.clone();
                    let task_id = launch.agent_id.clone();
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        controller.launch(launch)
                    }))
                    .map_err(|_| "scheduled agent worker panicked".to_string())
                    .and_then(|result| result.map_err(|error| error.to_string()))
                    .map(|end| LaunchEnd {
                        status: end.status,
                        final_message: end.final_message,
                        error: end.error,
                        usage: end.usage,
                        run_session: Some(end.thread_id),
                    });
                    if let Err(error) = ended.send((run_id, result)) {
                        // Owner shutdown allows a bounded wait for the history.
                        // A late worker owns registry settlement and child cleanup.
                        let (_, result) = error.0;
                        request_background_stops(&context, &registry);
                        settle_registry(&registry, &task_id, &result, None, None);
                        control.mark_end_reported();
                        if let Ok(end) = result
                            && let Some(thread_id) = end.run_session
                        {
                            close_ended_thread(&controller, thread_id);
                        }
                    }
                })
                .map_err(|error| error.to_string())?;
            Ok(())
        });
        let run_id = run.run_id;
        if let Err(reason) = started {
            self.schedule_runs
                .receive_end(store, registry, (run_id.clone(), Err(reason.clone())));
            self.schedule_runs.settle_end(store, registry, &run_id)?;
            Ok(RunNowOutcome::Failed { run_id, reason })
        } else {
            self.schedule_runs.ended_threads.remove(&run.task.id);
            Ok(RunNowOutcome::Started { run_id })
        }
    }

    pub(super) fn apply_schedule_run_now(
        &mut self,
        id: &str,
    ) -> Result<RunNowOutcome, ScheduleError> {
        let store = self.handle.schedules().ok_or(ScheduleError::NotAttached)?;
        let run = self.take_manual_schedule_run(&store, id)?;
        self.start_scheduled_run(&store, run)
    }

    fn take_manual_schedule_run(
        &self,
        store: &ScheduleStore,
        id: &str,
    ) -> Result<DueRun, ScheduleError> {
        if !self.schedule_surface_ready() {
            return Err(ScheduleError::NotAttached);
        }
        store.run_now(id, &Local)
    }

    pub(super) fn apply_schedule_control(
        &mut self,
        action: ScheduleControl,
    ) -> Result<SchedulesView, ScheduleError> {
        let store = self.handle.schedules().ok_or(ScheduleError::NotAttached)?;
        match action {
            ScheduleControl::RunNow { id } => {
                let run = self.take_manual_schedule_run(&store, &id)?;
                let _ = self.start_scheduled_run(&store, run);
            }
            ScheduleControl::StopRun { run_id } => {
                if let Some(run) = self.schedule_runs.live.get_mut(&run_id)
                    && run.pending_end.is_none()
                {
                    run.observe_refusal();
                    if run.cause.is_none() {
                        run.cause = Some(StopCause::Person);
                        run.context.cancel();
                    }
                }
            }
            ScheduleControl::Leave => {
                if let Some(feed) = &self.handle.delivery_feed {
                    feed.leave();
                }
                self.schedule_runs.leave();
                if let Some(controller) = &self.agent_controller {
                    self.schedule_runs.close_ended_threads(&store, controller);
                }
            }
        }
        Ok(store.view())
    }

    pub(super) async fn shutdown_scheduled_runs(&mut self) {
        let Some(store) = self.handle.schedules() else {
            return;
        };
        if let Some(feed) = &self.handle.delivery_feed {
            feed.leave();
        }
        self.schedule_runs.leave();
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            self.schedule_runs
                .settle_ends(&store, &self.handle.task_registry);
            if let Some(controller) = &self.agent_controller {
                self.schedule_runs.close_ended_threads(&store, controller);
            }
            loop {
                let has_worker = self
                    .schedule_runs
                    .live
                    .values()
                    .any(|run| run.pending_end.is_none());
                let has_background = self.schedule_runs.live.values().any(|run| {
                    run.pending_end
                        .as_ref()
                        .is_some_and(|end| !end.stopping_background.is_empty())
                });
                if !has_worker && !has_background {
                    break;
                }
                tokio::select! {
                    end = self.schedule_runs.ended_rx.recv(), if has_worker => {
                        let Some(end) = end else { break };
                        self.schedule_runs.receive_end(&store, &self.handle.task_registry, end);
                    }
                    _ = tokio::time::sleep(Duration::from_millis(50)), if has_background => {}
                }
                self.schedule_runs
                    .settle_ends(&store, &self.handle.task_registry);
                if let Some(controller) = &self.agent_controller {
                    self.schedule_runs.close_ended_threads(&store, controller);
                }
            }
            for close in self.schedule_runs.closing_threads.drain(..) {
                let _ = close.await;
            }
        })
        .await;
        self.schedule_runs.ended_rx.close();
        self.schedule_runs
            .settle_ends(&store, &self.handle.task_registry);
        if let Some(controller) = &self.agent_controller {
            self.schedule_runs.close_ended_threads(&store, controller);
        }
    }
}

pub(super) fn close_ended_thread(controller: &AgentController, thread_id: String) {
    let result = controller
        .resolve_live_thread_from_worker(thread_id.clone())
        .and_then(|thread| thread.shutdown());
    match result {
        Ok(())
        | Err(RuntimeHostError::ThreadUnavailable | RuntimeHostError::HostUnavailable)
        | Err(RuntimeHostError::ResponseChannelClosed { .. }) => {}
        Err(error) => eprintln!("risso: could not close ended recurring run {thread_id}: {error}"),
    }
}

fn request_background_stops(context: &ScheduledRunContext, registry: &TaskRegistry) -> Vec<String> {
    let mut stopping = context.take_background_tasks();
    stopping.retain(|id| {
        if !registry.get(id).is_some_and(|task| task.status.is_active()) {
            return false;
        }
        match registry.request_stop(id) {
            Ok(()) => true,
            Err(error) => {
                if registry.get(id).is_some_and(|task| task.status.is_active()) {
                    tracing::warn!(task_id = %id, %error, "could not stop recurring run background task");
                }
                false
            }
        }
    });
    stopping
}

fn settle_registry(
    registry: &TaskRegistry,
    id: &str,
    result: &Result<LaunchEnd, String>,
    cause: Option<&StopCause>,
    reason: Option<&str>,
) {
    let usage = Some(
        result
            .as_ref()
            .map_or_else(|_| Default::default(), |end| end.usage),
    );
    let settled = match (cause, result) {
        (Some(StopCause::TimeLimit | StopCause::Refused { .. }), _) => {
            registry.fail_with_usage(id, reason.expect("failed run reason").to_owned(), usage)
        }
        (Some(StopCause::Person | StopCause::Leaving | StopCause::Wake { .. }), _) => registry
            .stop_with_usage(
                id,
                reason.expect("interrupted run reason").to_owned(),
                usage,
            ),
        (_, Ok(end)) if end.status == RunStatus::Success => registry.complete_with_usage(
            id,
            end.final_message.clone().unwrap_or_default(),
            Some(end.usage),
        ),
        (_, Ok(end)) if end.status == RunStatus::Cancelled => {
            registry.stop_with_usage(id, "the run was stopped".into(), Some(end.usage))
        }
        (_, Ok(end)) => registry.fail_with_usage(
            id,
            end.error
                .clone()
                .unwrap_or_else(|| "The run failed.".into()),
            Some(end.usage),
        ),
        (_, Err(error)) => registry.fail_with_usage(id, error.clone(), Some(Default::default())),
    };
    if let Err(error) = settled {
        eprintln!("risso: could not settle recurring agent {id}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedules::{Outcome, Rule, TaskDraft, TaskMode, Unit};
    use chrono::Utc;
    use orca_core::task_types::TaskStatus;

    #[test]
    fn scheduled_settlement_queues_text_and_preserves_a_prior_person_stop() {
        let store = ScheduleStore::restore(None, None);
        let registry = TaskRegistry::new("owner".into());
        let draft = TaskDraft {
            name: "Check changes".into(),
            rule: Rule::Every {
                n: 5,
                unit: Unit::Minutes,
            },
            prompt: "Review the changes".into(),
            mode: TaskMode::AutoEdit,
            model: None,
            run_limit_secs: Some(15 * 60),
            failure_limit: None,
        };
        let task = store
            .commit(store.normalize(None, draft, &Utc).unwrap())
            .unwrap();
        let mut runs = ScheduleRuns::new();
        for (silent, cause, expected, status, reason, text) in [
            (
                true,
                None,
                Outcome::Nothing,
                TaskStatus::Completed,
                None,
                None,
            ),
            (
                false,
                None,
                Outcome::Report,
                TaskStatus::Completed,
                None,
                Some("The run ended without a final message."),
            ),
            (
                true,
                Some(StopCause::Person),
                Outcome::Interrupted,
                TaskStatus::Stopped,
                Some("Stopped by you"),
                None,
            ),
            (
                true,
                Some(StopCause::TimeLimit),
                Outcome::Failed,
                TaskStatus::Failed,
                Some("The run passed its limit of 15 minutes and was stopped."),
                Some("The run passed its limit of 15 minutes and was stopped."),
            ),
            (
                true,
                Some(StopCause::Leaving),
                Outcome::Interrupted,
                TaskStatus::Stopped,
                Some("The conversation was closed during the run"),
                None,
            ),
        ] {
            let due = store.run_now(&task.id, &Utc).unwrap();
            let agent = registry
                .insert_scheduled_run("scheduled run".into())
                .unwrap();
            let context = Arc::new(ScheduledRunContext::new(
                Arc::clone(&store),
                task.id.clone(),
                due.run_id.clone(),
                agent.control.cancel.clone(),
            ));
            if silent {
                context.mark_nothing_to_report();
            }
            let stopped = cause.is_some();
            let person_stopped = cause == Some(StopCause::Person);
            let run = RunningSchedule {
                view: LiveRun {
                    task_id: task.id.clone(),
                    task_name: task.name.clone(),
                    run_id: due.run_id.clone(),
                    agent_task_id: agent.id.clone(),
                    thread_id: None,
                    started_at_ms: due.due_at_ms,
                },
                run_limit_secs: due.task.run_limit_secs,
                context,
                started: Instant::now(),
                cause,
                pending_end: None,
                logged_settle_error: false,
            };
            if stopped {
                run.context.cancel();
            }
            if person_stopped {
                run.context.refuse(Refusal {
                    tool: "bash".into(),
                    target: None,
                });
            }
            runs.live.insert(due.run_id.clone(), run);
            runs.ended_tx
                .send((
                    due.run_id,
                    Ok(LaunchEnd {
                        status: if stopped {
                            RunStatus::Cancelled
                        } else {
                            RunStatus::Success
                        },
                        final_message: Some(" \n".into()),
                        error: None,
                        usage: Default::default(),
                        run_session: None,
                    }),
                ))
                .unwrap();
            runs.settle_ends(&store, &registry);
            let saved = store.runs("s1", 1).unwrap().remove(0);
            assert_eq!(saved.outcome, expected);
            assert_eq!(saved.reason.as_deref(), reason);
            let owed = store.deliverable();
            if let Some(text) = text {
                assert_eq!(owed.last().unwrap().text, text);
            }

            let record = registry.get(&agent.id).unwrap();
            assert_eq!(record.status, status);
            match status {
                TaskStatus::Failed => assert_eq!(record.error.as_deref(), reason),
                TaskStatus::Stopped => assert_eq!(record.result.as_deref(), reason),
                _ => {}
            }
        }
    }
}
