use std::collections::VecDeque;
use std::io;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, TrySendError};

use crate::channels::{TUI_EVENT_CAPACITY, USER_ACTION_CAPACITY};
use crate::operation_controller::TuiSurfaceTaskControl;
use crate::protocol::{TuiEvent, TuiInteractionKey, UserAction};

// One runtime-event batch, one already-full action mailbox, and one direct
// interaction response can be produced before the frame loop drains acks.
const INTERACTION_ACK_CAPACITY: usize = TUI_EVENT_CAPACITY + USER_ACTION_CAPACITY + 1;
const INTERACTION_ACK_OVERFLOW: &str =
    "TUI interaction acknowledgement queue is full; response result discarded";
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InteractionResponseAck {
    Committed {
        key: TuiInteractionKey,
    },
    NoLongerPending {
        key: TuiInteractionKey,
        message: String,
    },
    Failed {
        key: TuiInteractionKey,
        message: String,
    },
}

pub(crate) struct TuiActionDispatcher {
    shutdown_tx: Sender<()>,
    handle: Option<JoinHandle<()>>,
    interaction_ack_rx: Receiver<InteractionResponseAck>,
    pub(crate) finished_tx: Sender<crate::hosted_child::FinishedTask>,
}

struct DispatcherPending {
    commands: VecDeque<UserAction>,
    event: Option<DispatcherOutcome>,
}

struct DispatcherOutcome {
    event: TuiEvent,
    acknowledgement: Option<TuiEvent>,
}

impl From<TuiEvent> for DispatcherOutcome {
    fn from(event: TuiEvent) -> Self {
        Self {
            event,
            acknowledgement: None,
        }
    }
}

impl DispatcherPending {
    fn flush_event(&mut self, event_tx: &Sender<TuiEvent>) -> Result<(), TrySendError<()>> {
        while let Some(DispatcherOutcome {
            event,
            acknowledgement,
        }) = self.event.take()
        {
            match event_tx.try_send(event) {
                Ok(()) => self.event = acknowledgement.map(DispatcherOutcome::from),
                Err(TrySendError::Full(event)) => {
                    self.event = Some(DispatcherOutcome {
                        event,
                        acknowledgement,
                    });
                    return Err(TrySendError::Full(()));
                }
                Err(TrySendError::Disconnected(_)) => return Err(TrySendError::Disconnected(())),
            }
        }
        Ok(())
    }
}

impl TuiActionDispatcher {
    pub(crate) fn spawn(
        action_rx: Receiver<UserAction>,
        event_tx: Sender<TuiEvent>,
        controller: TuiSurfaceTaskControl,
        command_capacity: usize,
        backlog_capacity: usize,
    ) -> io::Result<(Self, Receiver<UserAction>)> {
        if command_capacity == 0 || backlog_capacity == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "TUI dispatcher capacities must be greater than zero",
            ));
        }
        let (command_tx, command_rx) = crossbeam_channel::bounded(command_capacity);
        let (shutdown_tx, shutdown_rx) = crossbeam_channel::bounded(1);
        let (finished_tx, finished_rx) = crossbeam_channel::unbounded();
        let (interaction_ack_tx, interaction_ack_rx) =
            crossbeam_channel::bounded(INTERACTION_ACK_CAPACITY);
        let handle = thread::Builder::new()
            .name("orca-tui-action-dispatcher".to_string())
            .spawn(move || {
                run_dispatcher(
                    action_rx,
                    event_tx,
                    command_tx,
                    interaction_ack_tx,
                    (shutdown_rx, finished_rx),
                    controller,
                    backlog_capacity,
                )
            })?;
        Ok((
            Self {
                shutdown_tx,
                handle: Some(handle),
                interaction_ack_rx,
                finished_tx,
            },
            command_rx,
        ))
    }

    pub(crate) fn shutdown(&mut self) -> io::Result<()> {
        let Some(handle) = self.handle.take() else {
            return Ok(());
        };
        let _ = self.shutdown_tx.try_send(());
        handle
            .join()
            .map_err(|_| io::Error::other("TUI action dispatcher panicked during shutdown"))
    }

    pub(crate) fn interaction_ack_receiver(&self) -> Receiver<InteractionResponseAck> {
        self.interaction_ack_rx.clone()
    }
}

impl Drop for TuiActionDispatcher {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn run_dispatcher(
    action_rx: Receiver<UserAction>,
    event_tx: Sender<TuiEvent>,
    command_tx: Sender<UserAction>,
    interaction_ack_tx: Sender<InteractionResponseAck>,
    notifications: (Receiver<()>, Receiver<crate::hosted_child::FinishedTask>),
    surface_control: TuiSurfaceTaskControl,
    backlog_capacity: usize,
) {
    // Keep the frozen mutation inventory's historical receiver name while the
    // concrete value is the runtime-surface-only control.
    let controller = surface_control;
    let (shutdown_rx, finished_rx) = notifications;
    let finish = |notice: crate::hosted_child::FinishedTask| {
        if let Some(view) = controller.view() {
            view.handle(
                crate::hosted_child::HostedChildAction::Finished(notice),
                &controller,
            );
        }
    };
    let mut pending = DispatcherPending {
        commands: VecDeque::with_capacity(backlog_capacity),
        event: None,
    };
    let terminal_reads = TerminalReads::start(&controller, &event_tx);
    'dispatch: loop {
        match pending.flush_event(&event_tx) {
            Ok(()) => {}
            Err(TrySendError::Full(())) => {
                crossbeam_channel::select! {
                    recv(shutdown_rx) -> _ => break,
                    default(Duration::from_millis(2)) => {}
                }
                continue;
            }
            Err(TrySendError::Disconnected(())) => break,
        }

        while let Some(action) = pending.commands.pop_front() {
            match command_tx.try_send(action) {
                Ok(()) => {}
                Err(TrySendError::Full(action)) => {
                    pending.commands.push_front(action);
                    break;
                }
                Err(TrySendError::Disconnected(_)) => break 'dispatch,
            }
        }

        if pending.commands.is_empty() {
            crossbeam_channel::select! {
                recv(finished_rx) -> notice => { if let Ok(notice) = notice { finish(notice); } },
                recv(shutdown_rx) -> _ => break,
                recv(action_rx) -> action => {
                    let Ok(action) = action else { break };
                    if !route_action(
                        action,
                        &command_tx,
                        &event_tx,
                        &interaction_ack_tx,
                        &controller,
                        &mut pending,
                        backlog_capacity,
                        &terminal_reads,
                    ) {
                        break;
                    }
                }
            }
        } else {
            crossbeam_channel::select! {
                recv(finished_rx) -> notice => { if let Ok(notice) = notice { finish(notice); } },
                recv(shutdown_rx) -> _ => break,
                recv(action_rx) -> action => {
                    let Ok(action) = action else { break };
                    if !route_action(
                        action,
                        &command_tx,
                        &event_tx,
                        &interaction_ack_tx,
                        &controller,
                        &mut pending,
                        backlog_capacity,
                        &terminal_reads,
                    ) {
                        break;
                    }
                }
                default(Duration::from_millis(2)) => {}
            }
        }
    }
    controller.shutdown();
}

fn route_action(
    action: UserAction,
    command_tx: &Sender<UserAction>,
    event_tx: &Sender<TuiEvent>,
    interaction_ack_tx: &Sender<InteractionResponseAck>,
    surface_control: &TuiSurfaceTaskControl,
    pending: &mut DispatcherPending,
    backlog_capacity: usize,
    terminal_reads: &TerminalReads,
) -> bool {
    // See `run_dispatcher`: this alias is typed surface presentation state, not
    // the legacy operation controller.
    let controller = surface_control;
    if let Some(target) = action.submission_target().cloned() {
        if target.is_agent_view() {
            let result = if let Some(view) = controller.view() {
                view.send_to_agent(&target, action)
            } else {
                Err(crate::hosted_view::MessageRefused {
                    action: Box::new(action),
                    message: crate::hosted_view::FINISHED_AGENT.to_owned(),
                    invalid_input: false,
                })
            };
            return match result {
                Ok(()) => true,
                Err(refused) => deliver_dispatcher_outcome(
                    event_tx,
                    pending,
                    if refused.invalid_input {
                        reject_action(*refused.action, false, refused.message)
                    } else {
                        reject_stamped_action(*refused.action, refused.message)
                    },
                ),
            };
        }
        if controller
            .view()
            .is_some_and(|view| !view.accepts_dispatch(&target, controller))
        {
            return deliver_dispatcher_outcome(
                event_tx,
                pending,
                reject_stamped_action(action, "the conversation is unavailable".to_owned()),
            );
        }
    }
    if matches!(
        action,
        UserAction::SetModel(_)
            | UserAction::GoalPause
            | UserAction::AlarmControl(_)
            | UserAction::ScheduleCommand(_)
            | UserAction::StopTask {
                origin: orca_runtime::surface::StopOrigin::AgentsPanel,
                ..
            }
            | UserAction::ForegroundTask { .. }
    ) && let Some(reason) = controller
        .view()
        .and_then(|view| view.command_refusal(&action))
    {
        return deliver_dispatcher_outcome(
            event_tx,
            pending,
            if let UserAction::SetModel(encoded) = &action
                && let Some(id) = crate::hosted_settings::QueuedSettings::reply_id(encoded)
            {
                TuiEvent::SettingsReply {
                    id,
                    result: Err(reason.to_string()),
                }
            } else {
                action.command_refused(reason.to_string())
            },
        );
    }
    match action {
        UserAction::SetModel(encoded) => {
            let encoded = controller.stamp_settings_action(encoded);
            if !controller.try_apply_active_settings(&encoded) {
                match enqueue_action(
                    UserAction::SetModel(encoded),
                    command_tx,
                    &mut pending.commands,
                    backlog_capacity,
                ) {
                    EnqueueResult::Queued => {}
                    EnqueueResult::Disconnected => return false,
                    EnqueueResult::Overflow(action) => {
                        return reject_overflowed_action(event_tx, pending, action);
                    }
                }
            }
        }
        UserAction::RespondToInteraction { key, response } => {
            // The frozen mutation inventory retains the historical `broker`
            // family name. This alias is the typed surface control itself; it
            // owns no waiter or response state.
            let broker = surface_control;
            let result = broker.respond(&key, &response);
            let ack = interaction_response_ack(key, result);
            match interaction_ack_tx.try_send(ack) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    let _ =
                        event_tx.try_send(TuiEvent::Error(INTERACTION_ACK_OVERFLOW.to_string()));
                }
                Err(TrySendError::Disconnected(_)) => return false,
            }
        }
        UserAction::Interrupt => match controller.interrupt_current() {
            Ok(_) => {}
            Err(error) => {
                if !deliver_dispatcher_outcome(
                    event_tx,
                    pending,
                    TuiEvent::OperationRejected(error.to_string()),
                ) {
                    return false;
                }
            }
        },
        UserAction::BackgroundCurrentTurn => {
            controller.request_background_current();
        }
        UserAction::PasteImages {
            request_id,
            request,
        } => {
            dispatch_image_paste(request_id, request, event_tx);
        }
        UserAction::QueuePrompt {
            target,
            prompt,
            bindings,
            images,
        } => {
            match controller.queue_prompt(
                prompt.clone(),
                bindings.clone(),
                crate::composer_images::ComposerImageState::image_inputs(&images),
            ) {
                Ok(Some(snapshot)) => {
                    let _ = event_tx.try_send(at_submission_attachment(
                        &target,
                        TuiEvent::PromptQueueUpdated(snapshot),
                    ));
                }
                Ok(None) => match enqueue_action(
                    UserAction::QueuePrompt {
                        target,
                        prompt,
                        bindings,
                        images,
                    },
                    command_tx,
                    &mut pending.commands,
                    backlog_capacity,
                ) {
                    EnqueueResult::Queued => {}
                    EnqueueResult::Disconnected => return false,
                    EnqueueResult::Overflow(action) => {
                        return reject_overflowed_action(event_tx, pending, action);
                    }
                },
                Err(error) => {
                    return deliver_dispatcher_outcome(
                        event_tx,
                        pending,
                        TuiEvent::SubmissionRejected {
                            routing_refusal: queue_routing_refusal(&error),
                            token: None,
                            reset_turn: false,
                            queued_id: None,
                            prompt,
                            bindings,
                            images,
                            message: format!("runtime prompt queue failed: {error:?}"),
                        },
                    );
                }
            }
        }
        UserAction::SubmitNow {
            target,
            prompt,
            bindings,
            images,
        } => match controller.submit_now(
            prompt.clone(),
            bindings.clone(),
            crate::composer_images::ComposerImageState::image_inputs(&images),
        ) {
            Ok(crate::operation_controller::SubmitNowOutcome::Steered) => {
                if !deliver_dispatcher_outcome(
                    event_tx,
                    pending,
                    at_submission_attachment(&target, TuiEvent::PromptSteered { prompt }),
                ) {
                    return false;
                }
            }
            Ok(crate::operation_controller::SubmitNowOutcome::Queued(snapshot)) => {
                let _ = event_tx.try_send(at_submission_attachment(
                    &target,
                    TuiEvent::PromptQueueUpdated(snapshot),
                ));
            }
            Ok(crate::operation_controller::SubmitNowOutcome::NoActiveOperation) => {
                match enqueue_action(
                    UserAction::SubmitNow {
                        target,
                        prompt,
                        bindings,
                        images,
                    },
                    command_tx,
                    &mut pending.commands,
                    backlog_capacity,
                ) {
                    EnqueueResult::Queued => {}
                    EnqueueResult::Disconnected => return false,
                    EnqueueResult::Overflow(action) => {
                        return reject_overflowed_action(event_tx, pending, action);
                    }
                }
            }
            Err(error) => {
                return deliver_dispatcher_outcome(
                    event_tx,
                    pending,
                    TuiEvent::SubmissionRejected {
                        routing_refusal: queue_routing_refusal(&error),
                        token: None,
                        reset_turn: false,
                        queued_id: None,
                        prompt,
                        bindings,
                        images,
                        message: format!("runtime prompt queue failed: {error:?}"),
                    },
                );
            }
        },
        UserAction::PromptQueueControl(action, target) => {
            let deleted_id = match &action {
                orca_runtime::prompt_queue::PromptQueueAction::Delete { id, .. } => {
                    Some(id.clone())
                }
                _ => None,
            };
            match controller.prompt_queue_action(action.clone()) {
                Ok(Some(snapshot)) => {
                    let _ = event_tx.try_send(at_submission_attachment(
                        &target,
                        TuiEvent::PromptQueueControlUpdated {
                            deleted_id,
                            snapshot,
                        },
                    ));
                }
                Ok(None) => match enqueue_action(
                    UserAction::PromptQueueControl(action, target),
                    command_tx,
                    &mut pending.commands,
                    backlog_capacity,
                ) {
                    EnqueueResult::Queued => {}
                    EnqueueResult::Disconnected => {
                        let _ = event_tx.try_send(TuiEvent::OperationRejected(
                            "TUI command queue is disconnected; queue control rejected".to_string(),
                        ));
                        return false;
                    }
                    EnqueueResult::Overflow(action) => {
                        return reject_overflowed_action(event_tx, pending, action);
                    }
                },
                Err(error) => {
                    let _ = event_tx.try_send(TuiEvent::OperationRejected(error.to_string()));
                }
            }
        }
        UserAction::AlarmControl(action) => {
            if let Some(thread) = controller.runtime_thread() {
                if let Err(error) = thread.alarm_control(action) {
                    return deliver_dispatcher_outcome(
                        event_tx,
                        pending,
                        TuiEvent::AlarmControlRejected(error.to_string()),
                    );
                }
            } else {
                match enqueue_action(
                    UserAction::AlarmControl(action),
                    command_tx,
                    &mut pending.commands,
                    backlog_capacity,
                ) {
                    EnqueueResult::Queued => {}
                    EnqueueResult::Disconnected => {
                        let _ = event_tx.try_send(TuiEvent::AlarmControlRejected(
                            orca_runtime::AlarmError::RuntimeUnavailable.to_string(),
                        ));
                        return false;
                    }
                    EnqueueResult::Overflow(action) => {
                        return reject_overflowed_action(event_tx, pending, action);
                    }
                }
            }
        }
        UserAction::ReadSchedule(request) => {
            let thread = controller.main_runtime();
            return deliver_dispatcher_outcome(
                event_tx,
                pending,
                read_schedule(thread.as_ref(), request),
            );
        }
        UserAction::ScheduleCommand(command) => {
            if let Some(thread) = controller.runtime_thread() {
                return deliver_dispatcher_outcome(
                    event_tx,
                    pending,
                    apply_schedule_command(Some(&thread), command),
                );
            }
            match enqueue_action(
                UserAction::ScheduleCommand(command),
                command_tx,
                &mut pending.commands,
                backlog_capacity,
            ) {
                EnqueueResult::Queued => {}
                EnqueueResult::Disconnected => {
                    let _ = event_tx.try_send(TuiEvent::ScheduleCommandRejected(
                        orca_runtime::schedules::ScheduleError::NotAttached.to_string(),
                    ));
                    return false;
                }
                EnqueueResult::Overflow(action) => {
                    return reject_overflowed_action(event_tx, pending, action);
                }
            }
        }
        UserAction::GoalPause => match controller.pause_current_goal() {
            Ok(true) => {
                if !deliver_dispatcher_outcome(
                    event_tx,
                    pending,
                    TuiEvent::CommandAccepted(crate::protocol::OptimisticCommand::GoalPause),
                ) {
                    return false;
                }
            }
            Ok(false) => {
                match enqueue_action(
                    UserAction::GoalPause,
                    command_tx,
                    &mut pending.commands,
                    backlog_capacity,
                ) {
                    EnqueueResult::Queued => {}
                    EnqueueResult::Disconnected => return false,
                    EnqueueResult::Overflow(action) => {
                        return reject_overflowed_action(event_tx, pending, action);
                    }
                }
            }
            Err(error) => {
                let _ = event_tx.try_send(TuiEvent::OperationRejected(error.to_string()));
            }
        },
        UserAction::StopTask {
            task_id,
            origin,
            target,
        } => {
            if orca_runtime::tasks::TaskRecord::is_scheduled_run_id(&task_id) {
                let runtime = match origin {
                    orca_runtime::surface::StopOrigin::AgentsPanel => Ok(controller.main_runtime()),
                    orca_runtime::surface::StopOrigin::AgentConversation => controller
                        .view()
                        .zip(target.as_ref())
                        .ok_or_else(|| "the conversation is unavailable".to_owned())
                        .and_then(|(view, target)| view.conversation_stop_parent(target, &task_id))
                        .map(Some),
                };
                let result = match runtime {
                    Ok(Some(thread)) => {
                        stop_scheduled_run(&thread, &task_id, origin, target.as_ref())
                    }
                    Ok(None) => {
                        TuiEvent::OperationRejected("the conversation is unavailable".to_owned())
                    }
                    Err(text) => TuiEvent::CommandRefused { text, action: None },
                };
                return deliver_dispatcher_outcome(event_tx, pending, result);
            }
            let main_sender = controller.view().map(|view| view.main_sender());
            let projection_tx = main_sender.as_ref().unwrap_or(event_tx);
            match controller.stop_background_task(&task_id, origin, target.as_ref(), projection_tx)
            {
                Ok(Some((projection, disposition))) => {
                    let label = crate::background_tasks::task_notice_label(
                        &projection.workflow_tasks,
                        &task_id,
                    );
                    let _ = projection_tx
                        .try_send(TuiEvent::SurfaceProjectionSynced(Box::new(projection)));
                    if !deliver_dispatcher_outcome(
                        event_tx,
                        pending,
                        if origin == orca_runtime::surface::StopOrigin::AgentConversation
                            && disposition
                                == crate::surface_client::TaskStopDisposition::AlreadyEnded
                        {
                            TuiEvent::CommandRefused {
                                text: crate::hosted_view::FINISHED_AGENT.to_owned(),
                                action: None,
                            }
                        } else {
                            TuiEvent::Notice(disposition.notice(&label))
                        },
                    ) {
                        return false;
                    }
                }
                Ok(None) => match enqueue_action(
                    UserAction::StopTask {
                        task_id,
                        origin,
                        target,
                    },
                    command_tx,
                    &mut pending.commands,
                    backlog_capacity,
                ) {
                    EnqueueResult::Queued => {}
                    EnqueueResult::Disconnected => return false,
                    EnqueueResult::Overflow(action) => {
                        return reject_overflowed_action(event_tx, pending, action);
                    }
                },
                Err(error) => {
                    if !deliver_dispatcher_outcome(event_tx, pending, error.into_event()) {
                        return false;
                    }
                }
            }
        }
        // Background command reads and stops never wait for the controller,
        // which a running turn keeps busy, and never hold up the actions
        // behind them: reads go to their own worker, and each stop, which
        // waits for the process to end, to its own thread.
        UserAction::ReadTerminal(request) => {
            let request = match terminal_reads.send(request) {
                Ok(()) => return true,
                Err(request) => request,
            };
            let result = read_terminal(controller, &request);
            if !deliver_dispatcher_outcome(
                event_tx,
                pending,
                TuiEvent::TerminalRead { request, result },
            ) {
                return false;
            }
        }
        UserAction::StopTerminalTask { task_id } => {
            let stopper = controller.clone();
            let events = event_tx.clone();
            let id = task_id.clone();
            let spawned = thread::Builder::new()
                .name("orca-tui-terminal-stop".to_string())
                .spawn(move || {
                    let result = stop_terminal(&stopper, &id);
                    let _ = events.send(TuiEvent::TerminalStopped {
                        task_id: id,
                        result,
                    });
                });
            if spawned.is_err() {
                let result = stop_terminal(controller, &task_id);
                if !deliver_dispatcher_outcome(
                    event_tx,
                    pending,
                    TuiEvent::TerminalStopped { task_id, result },
                ) {
                    return false;
                }
            }
        }
        UserAction::ReadTaskTranscript(request) => {
            match controller.read_task_transcript(&request) {
                Some(result) => {
                    if !deliver_dispatcher_outcome(
                        event_tx,
                        pending,
                        TuiEvent::TaskTranscriptResult { request, result },
                    ) {
                        return false;
                    }
                }
                None => match enqueue_action(
                    UserAction::ReadTaskTranscript(request),
                    command_tx,
                    &mut pending.commands,
                    backlog_capacity,
                ) {
                    EnqueueResult::Queued => {}
                    EnqueueResult::Disconnected => return false,
                    EnqueueResult::Overflow(action) => {
                        return reject_overflowed_action(event_tx, pending, action);
                    }
                },
            }
        }
        // Showing a child's conversation, or the main one again, changes
        // only what is on screen, so it does not wait for the controller,
        // which a running turn keeps until the turn ends.
        UserAction::FocusChildThread {
            task_id,
            expected_revision,
        } => match controller.view() {
            Some(view) => view.handle(
                crate::hosted_child::HostedChildAction::Focus {
                    task_id,
                    expected_revision,
                },
                controller,
            ),
            None => match enqueue_action(
                UserAction::FocusChildThread {
                    task_id,
                    expected_revision,
                },
                command_tx,
                &mut pending.commands,
                backlog_capacity,
            ) {
                EnqueueResult::Queued => {}
                EnqueueResult::Disconnected => return false,
                EnqueueResult::Overflow(action) => {
                    return reject_overflowed_action(event_tx, pending, action);
                }
            },
        },
        UserAction::ReturnToParentThread => match controller.view() {
            Some(view) => view.handle(crate::hosted_child::HostedChildAction::Return, controller),
            None => match enqueue_action(
                UserAction::ReturnToParentThread,
                command_tx,
                &mut pending.commands,
                backlog_capacity,
            ) {
                EnqueueResult::Queued => {}
                EnqueueResult::Disconnected => return false,
                EnqueueResult::Overflow(action) => {
                    return reject_overflowed_action(event_tx, pending, action);
                }
            },
        },
        UserAction::FocusScheduleRun(request) => match controller.view() {
            Some(view) => view.handle(
                crate::hosted_child::HostedChildAction::ScheduleRun(request),
                controller,
            ),
            None => match enqueue_action(
                UserAction::FocusScheduleRun(request),
                command_tx,
                &mut pending.commands,
                backlog_capacity,
            ) {
                EnqueueResult::Queued => {}
                EnqueueResult::Disconnected => return false,
                EnqueueResult::Overflow(action) => {
                    return reject_overflowed_action(event_tx, pending, action);
                }
            },
        },
        action @ (UserAction::McpReconnect { .. }
        | UserAction::McpLogin { .. }
        | UserAction::McpLogout { .. }) => {
            // The worker asks for the servers when it gets to them: a login
            // started before the first message reconnects the server in the
            // conversation it finishes in.
            let servers = controller.clone();
            if let Err(not_started) = crate::mcp_server_actions::spawn_mcp_server_action(
                action,
                move || servers.mcp_servers(),
                controller.mcp_credentials_path(),
                event_tx.clone(),
            ) {
                // No worker will free the server: its finish must arrive,
                // ahead of the notice, which may be dropped.
                if !deliver_dispatcher_outcome(
                    event_tx,
                    pending,
                    TuiEvent::McpActionFinished {
                        server: not_started.server,
                    },
                ) {
                    return false;
                }
                let _ = event_tx.try_send(TuiEvent::Notice(not_started.notice));
            }
        }
        UserAction::McpAcceptToolDefinition { tool, digest } => {
            // Off the dispatcher: the definitions store is locked while it
            // is written, and another Risso may hold it for a moment.
            let servers = controller.mcp_servers();
            let notices = event_tx.clone();
            let _ = std::thread::Builder::new()
                .name("orca-tui-mcp-accept".to_string())
                .spawn(move || {
                    let acceptance =
                        crate::mcp_server_actions::accept_tool_definition(servers, &tool, &digest);
                    if acceptance.accepted {
                        let _ = notices.send(TuiEvent::McpToolDefinitionAccepted { tool, digest });
                    }
                    let _ = notices.send(TuiEvent::Notice(acceptance.notice));
                });
        }
        UserAction::RunMcpPrompt {
            target,
            server,
            prompt,
            arguments,
            attachment,
            token,
        } => {
            if let Err(not_started) = crate::mcp_prompt_actions::spawn_mcp_prompt_expansion(
                server,
                prompt,
                arguments,
                attachment,
                token,
                if target.is_agent_view() {
                    controller
                        .view()
                        .and_then(|view| view.agent_mcp_servers(&target))
                } else if controller
                    .view()
                    .is_none_or(|view| view.accepts_dispatch(&target, controller))
                {
                    controller.mcp_servers()
                } else {
                    None
                },
                event_tx.clone(),
            ) {
                // No worker will report on the prompt, so this must arrive.
                if !deliver_dispatcher_outcome(event_tx, pending, *not_started) {
                    return false;
                }
            }
        }
        UserAction::Cancel => return false,
        action => {
            let arms_surface_activation = matches!(
                &action,
                UserAction::Submit(..)
                    | UserAction::SubmitWithMentions { .. }
                    | UserAction::ImplementApprovedPlan { .. }
                    | UserAction::SubmitWorkflowNotification(_)
                    | UserAction::Compact
                    | UserAction::ResumeOperation { .. }
                    | UserAction::GoalSet(_)
                    | UserAction::GoalResume
                    | UserAction::ResolveBackgroundApproval { .. }
            );
            let armed_here = if arms_surface_activation {
                controller.begin_surface_activation().unwrap_or(false)
            } else {
                false
            };
            match enqueue_action(action, command_tx, &mut pending.commands, backlog_capacity) {
                EnqueueResult::Queued => {}
                EnqueueResult::Disconnected => return false,
                EnqueueResult::Overflow(action) => {
                    if armed_here {
                        controller.cancel_surface_activation();
                    }
                    return reject_overflowed_action(event_tx, pending, action);
                }
            }
        }
    }
    true
}

pub(crate) fn apply_schedule_command(
    thread: Option<&orca_runtime::runtime_host::RuntimeThreadHandle>,
    command: crate::protocol::ScheduleCommand,
) -> TuiEvent {
    use crate::protocol::ScheduleCommand;
    use orca_runtime::schedules::{
        PausedBy, RunNowOutcome, ScheduleError, ScheduleStore, display_schedule_time,
    };

    if let ScheduleCommand::ClearHistory(request) = command {
        let result = thread
            .filter(|thread| request.owner.as_deref() == Some(thread.thread_id()))
            .ok_or(ScheduleError::NotAttached)
            .and_then(|thread| thread.clear_schedule_history(&request.task_id))
            .map_err(|error| error.to_string());
        return TuiEvent::ScheduleHistoryCleared { request, result };
    }

    let apply = || -> Result<String, ScheduleError> {
        let thread = thread.ok_or(ScheduleError::NotAttached)?;
        let store = || thread.schedules().ok_or(ScheduleError::NotAttached);
        match command {
            ScheduleCommand::Pause { id } => {
                let store: std::sync::Arc<ScheduleStore> = store()?;
                store.pause(&id, PausedBy::Person)?;
                Ok(format!("{id} paused."))
            }
            ScheduleCommand::Resume { id } => {
                let store: std::sync::Arc<ScheduleStore> = store()?;
                let task = store.resume(&id, &chrono::Local)?;
                let due = task.next_due_at_ms.expect("resume returns a next due time");
                let next = display_schedule_time(due, &chrono::Local);
                Ok(format!("{id} resumed. Next run: {next}."))
            }
            ScheduleCommand::Delete { id } => {
                store()?.delete(&id)?;
                Ok(format!("{id} deleted. Its history is kept."))
            }
            ScheduleCommand::RunNow { id } => Ok(match thread.schedule_run_now(&id)? {
                RunNowOutcome::Started { .. } => format!("{id} started a run."),
                RunNowOutcome::Skipped { .. } => {
                    format!("{id} could not start a run: no agent slot is free.")
                }
                RunNowOutcome::Failed { reason, .. } => {
                    format!("{id} could not start a run: {reason}. The run is recorded as failed.")
                }
            }),
            ScheduleCommand::ClearHistory(_) => unreachable!("clear has a typed result"),
        }
    };
    match apply() {
        Ok(message) => TuiEvent::ScheduleCommandDone(message),
        Err(error) => TuiEvent::ScheduleCommandRejected(error.to_string()),
    }
}

pub(crate) fn read_schedule(
    thread: Option<&orca_runtime::runtime_host::RuntimeThreadHandle>,
    request: crate::protocol::ScheduleReadRequest,
) -> TuiEvent {
    use crate::protocol::{ScheduleReadKind, ScheduleReadResult, ScheduleRunRow};
    use orca_runtime::schedules::{ScheduleError, ScheduleStore};

    let result = (|| {
        let thread = thread
            .filter(|thread| request.owner.as_deref() == Some(thread.thread_id()))
            .ok_or(ScheduleError::NotAttached)?;
        let store = thread.schedules().ok_or(ScheduleError::NotAttached)?;
        match &request.kind {
            ScheduleReadKind::Size => store
                .records_size(&request.task_id)
                .map(ScheduleReadResult::Size),
            ScheduleReadKind::ClearPreview => store
                .clear_history_preview(&request.task_id)
                .map(ScheduleReadResult::ClearPreview),
            ScheduleReadKind::Page { before } => {
                let records = store.runs_page(
                    &request.task_id,
                    before.as_deref(),
                    crate::surfaces::schedule::RUN_PAGE_SIZE,
                )?;
                let rows = records
                    .into_iter()
                    .map(|record| {
                        let conversation_bytes = record
                            .run_session
                            .as_deref()
                            .map(ScheduleStore::run_conversation_bytes)
                            .transpose()?
                            .flatten();
                        Ok(ScheduleRunRow {
                            record,
                            conversation_bytes,
                        })
                    })
                    .collect::<Result<_, ScheduleError>>()?;
                let size = before
                    .is_none()
                    .then(|| store.records_size(&request.task_id))
                    .transpose()?;
                Ok(ScheduleReadResult::Page { rows, size })
            }
        }
    })()
    .map_err(|error| error.to_string());
    TuiEvent::ScheduleRead { request, result }
}

/// Answers background command reads off the dispatcher thread, one at a
/// time. Without a worker they are answered in place.
struct TerminalReads(Option<Sender<crate::protocol::TerminalReadRequest>>);

impl TerminalReads {
    fn start(controller: &TuiSurfaceTaskControl, event_tx: &Sender<TuiEvent>) -> Self {
        let (requests_tx, requests) = crossbeam_channel::unbounded();
        let reader = controller.clone();
        let events = event_tx.clone();
        let started = thread::Builder::new()
            .name("orca-tui-terminal-reads".to_string())
            .spawn(move || {
                for request in requests {
                    let result = read_terminal(&reader, &request);
                    if events
                        .send(TuiEvent::TerminalRead { request, result })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .is_ok();
        Self(started.then_some(requests_tx))
    }

    #[cfg(test)]
    fn inline() -> Self {
        Self(None)
    }

    /// Hands a read to the worker, or gives it back to be answered in place.
    fn send(
        &self,
        request: crate::protocol::TerminalReadRequest,
    ) -> Result<(), crate::protocol::TerminalReadRequest> {
        match &self.0 {
            Some(requests) => requests.send(request).map_err(|error| error.into_inner()),
            None => Err(request),
        }
    }
}

fn read_terminal(
    controller: &TuiSurfaceTaskControl,
    request: &crate::protocol::TerminalReadRequest,
) -> Result<crate::protocol::TerminalReadResult, String> {
    controller
        .read_terminal(request)
        .unwrap_or_else(|| Err(crate::protocol::TERMINAL_UNAVAILABLE.to_owned()))
}

fn stop_terminal(controller: &TuiSurfaceTaskControl, task_id: &str) -> Result<bool, String> {
    controller
        .stop_terminal_task(task_id)
        .unwrap_or_else(|| Err(crate::protocol::TERMINAL_UNAVAILABLE.to_owned()))
}

fn deliver_dispatcher_outcome(
    event_tx: &Sender<TuiEvent>,
    pending: &mut DispatcherPending,
    outcome: impl Into<DispatcherOutcome>,
) -> bool {
    debug_assert!(pending.event.is_none());
    pending.event = Some(outcome.into());
    !matches!(
        pending.flush_event(event_tx),
        Err(TrySendError::Disconnected(()))
    )
}

pub(crate) fn stop_scheduled_run(
    thread: &orca_runtime::runtime_host::RuntimeThreadHandle,
    task_id: &str,
    origin: orca_runtime::surface::StopOrigin,
    target: Option<&crate::protocol::SubmissionTarget>,
) -> TuiEvent {
    use crate::protocol::MessageTarget;
    use crate::surface_client::TaskStopDisposition;
    use orca_runtime::runtime_host::ScheduleControl;
    use orca_runtime::surface::StopOrigin;

    let ended = |label: &str| match origin {
        StopOrigin::AgentsPanel => {
            TuiEvent::Notice(TaskStopDisposition::AlreadyEnded.notice(label))
        }
        StopOrigin::AgentConversation => TuiEvent::CommandRefused {
            text: crate::hosted_view::FINISHED_AGENT.to_owned(),
            action: None,
        },
    };
    let Some(run) = crate::hosted_child::scheduled_run(thread, task_id) else {
        return ended("the task");
    };
    if origin == StopOrigin::AgentConversation
        && !matches!(target.map(|target| &target.destination), Some(MessageTarget::Agent { thread, .. })
            if run.thread_id.as_ref() == Some(thread))
    {
        return TuiEvent::CommandRefused {
            text: "the conversation is unavailable".to_owned(),
            action: None,
        };
    }
    let label = crate::background_tasks::task_notice_label(
        &[crate::surface_projection::scheduled_run_summary(&run)],
        task_id,
    );
    match thread.schedule_control(ScheduleControl::StopRun {
        run_id: run.run_id.clone(),
    }) {
        Ok(view) if view.live.iter().any(|entry| entry.run_id == run.run_id) => {
            TuiEvent::Notice(TaskStopDisposition::Stopping.notice(&label))
        }
        Ok(_) => ended(&label),
        Err(error) => TuiEvent::Error(error.to_string()),
    }
}

fn interaction_response_ack(
    key: TuiInteractionKey,
    result: io::Result<bool>,
) -> InteractionResponseAck {
    match result {
        Ok(true) => InteractionResponseAck::Committed { key },
        Ok(false) => InteractionResponseAck::NoLongerPending {
            key,
            message: "runtime-owned interaction is no longer pending".to_string(),
        },
        Err(error) => InteractionResponseAck::Failed {
            key,
            message: error.to_string(),
        },
    }
}

enum EnqueueResult {
    Queued,
    Disconnected,
    Overflow(UserAction),
}

fn enqueue_action(
    action: UserAction,
    command_tx: &Sender<UserAction>,
    backlog: &mut VecDeque<UserAction>,
    backlog_capacity: usize,
) -> EnqueueResult {
    if backlog.is_empty() {
        match command_tx.try_send(action) {
            Ok(()) => return EnqueueResult::Queued,
            Err(TrySendError::Full(action)) => backlog.push_back(action),
            Err(TrySendError::Disconnected(_)) => return EnqueueResult::Disconnected,
        }
    } else if backlog.len() < backlog_capacity {
        backlog.push_back(action);
    } else {
        return EnqueueResult::Overflow(action);
    }
    EnqueueResult::Queued
}

fn reject_overflowed_action(
    event_tx: &Sender<TuiEvent>,
    pending: &mut DispatcherPending,
    action: UserAction,
) -> bool {
    deliver_dispatcher_outcome(
        event_tx,
        pending,
        reject_action(
            action,
            false,
            "TUI command queue is full; command rejected".to_string(),
        ),
    )
}

fn at_submission_attachment(
    target: &crate::protocol::SubmissionTarget,
    event: TuiEvent,
) -> TuiEvent {
    match target.attachment {
        Some(attachment) => TuiEvent::Attached(Box::new(crate::protocol::AttachedTuiEvent {
            attachment: Some(attachment),
            event,
        })),
        None => event,
    }
}

pub(crate) fn refuse_controller_submission(event_tx: &Sender<TuiEvent>, action: UserAction) {
    let outcome = reject_stamped_action(action, "the conversation is unavailable".to_owned());
    let _ = event_tx.send(outcome.event);
    if let Some(ack) = outcome.acknowledgement {
        let _ = event_tx.send(ack);
    }
}

pub(crate) fn queue_routing_refusal(
    error: &orca_runtime::prompt_queue::PromptQueueMutationError,
) -> bool {
    use orca_runtime::prompt_queue::PromptQueueMutationError;
    matches!(
        error,
        PromptQueueMutationError::AgentFinished { .. }
            | PromptQueueMutationError::RuntimeUnavailable
    )
}

fn reject_stamped_action(action: UserAction, message: String) -> DispatcherOutcome {
    match action {
        UserAction::QueuePrompt {
            prompt,
            bindings,
            images,
            ..
        }
        | UserAction::SubmitNow {
            prompt,
            bindings,
            images,
            ..
        } => TuiEvent::RefusedElsewhere {
            prompt: Some(prompt),
            bindings,
            images,
            message,
        }
        .into(),
        UserAction::PromptQueueControl(_, target) => at_submission_attachment(
            &target,
            TuiEvent::RefusedElsewhere {
                prompt: None,
                bindings: Default::default(),
                images: Vec::new(),
                message,
            },
        )
        .into(),
        action => reject_action(action, true, message),
    }
}

fn reject_action(action: UserAction, routing_refusal: bool, message: String) -> DispatcherOutcome {
    // A plain submit, with the token it carried: the controller never gets it.
    let plain_submit = match &action {
        UserAction::Submit(..) => Some(None),
        UserAction::SubmitWithMentions { token, .. } => Some(*token),
        _ => None,
    };
    let token = plain_submit.flatten();
    let reset_turn = !matches!(
        action,
        UserAction::QueuePrompt { .. } | UserAction::SubmitNow { .. }
    ) && !action
        .submission_target()
        .is_some_and(|target| target.is_agent_view());
    let event = match action {
        UserAction::Submit(prompt, ..) => TuiEvent::SubmissionRejected {
            routing_refusal,
            token,
            reset_turn,
            queued_id: None,
            prompt,
            bindings: orca_runtime::mentions::MentionBindings::default(),
            images: Vec::new(),
            message,
        },
        UserAction::SubmitWithMentions {
            prompt,
            bindings,
            images,
            ..
        }
        | UserAction::QueuePrompt {
            prompt,
            bindings,
            images,
            ..
        }
        | UserAction::SubmitNow {
            prompt,
            bindings,
            images,
            ..
        } => TuiEvent::SubmissionRejected {
            routing_refusal,
            token,
            reset_turn,
            queued_id: None,
            prompt,
            bindings,
            images,
            message,
        },
        UserAction::SubmitQueued {
            id,
            prompt,
            bindings,
            images,
            ..
        } => TuiEvent::SubmissionRejected {
            routing_refusal,
            token,
            reset_turn,
            queued_id: Some(id),
            prompt,
            bindings,
            images,
            message,
        },
        UserAction::AlarmControl(_) => TuiEvent::AlarmControlRejected(message),
        UserAction::ScheduleCommand(crate::protocol::ScheduleCommand::ClearHistory(request)) => {
            TuiEvent::ScheduleHistoryCleared {
                request,
                result: Err(message),
            }
        }
        UserAction::ScheduleCommand(_) => TuiEvent::ScheduleCommandRejected(message),
        UserAction::ToggleSideConversation => TuiEvent::SideConversationToggleRejected {
            message,
            ends_operation: false,
        },
        UserAction::PromptQueueControl(..)
        | UserAction::PasteImages { .. }
        | UserAction::ImplementApprovedPlan { .. }
        | UserAction::NewSession
        | UserAction::NewSessionIn { .. }
        | UserAction::ForkCurrentSession { .. }
        | UserAction::RenameCurrentSession { .. }
        | UserAction::ResumeSavedSession { .. }
        | UserAction::ForkSavedSession { .. }
        | UserAction::RenameSavedSession { .. }
        | UserAction::ArchiveSavedSession { .. }
        | UserAction::UnarchiveSavedSession { .. }
        | UserAction::DeleteSavedSession { .. }
        | UserAction::SubmitWorkflowNotification(_)
        | UserAction::RunWorkflow { .. }
        | UserAction::Compact
        | UserAction::GoalShow
        | UserAction::GoalSet(_)
        | UserAction::GoalEdit(_)
        | UserAction::GoalClear
        | UserAction::GoalPause
        | UserAction::GoalResume => TuiEvent::OperationRejected(message),
        UserAction::SetModel(encoded) => {
            match crate::hosted_settings::QueuedSettings::reply_id(&encoded) {
                Some(id) => TuiEvent::SettingsReply {
                    id,
                    result: Err(message),
                },
                None => TuiEvent::Error(message),
            }
        }
        _ => TuiEvent::Error(message),
    };
    // A message the controller never gets is one it did not start a turn for;
    // said after the rejection, as the controller says it. The renderer holds
    // what the user sends for the turn of a message with a token, and goes on
    // only when it hears one way or the other.
    DispatcherOutcome {
        event,
        acknowledgement: plain_submit.map(|token| TuiEvent::TurnNotStarted { token }),
    }
}

fn dispatch_image_paste(
    request_id: u64,
    request: crate::clipboard_image::ImagePasteRequest,
    event_tx: &Sender<TuiEvent>,
) {
    let worker_event_tx = event_tx.clone();
    let spawn = thread::Builder::new()
        .name("orca-clipboard-image".to_string())
        .spawn(move || {
            let result = crate::clipboard_image::read_image_request(request)
                .map_err(|error| error.to_string());
            let _ =
                worker_event_tx.send(TuiEvent::ClipboardImagePasteCompleted { request_id, result });
        });
    if let Err(error) = spawn {
        let _ = event_tx.try_send(TuiEvent::ClipboardImagePasteCompleted {
            request_id,
            result: Err(format!("failed to start clipboard image reader: {error}")),
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;
    use std::io;
    use std::io::Cursor;
    use std::time::Duration;

    use crossbeam_channel as mpsc;
    use image::ImageEncoder as _;
    use orca_core::cancel::OperationIdAllocator;
    use orca_core::config::HistoryMode;
    use orca_runtime::runtime_host::RuntimeHost;
    use orca_runtime::surface::{
        AttachResult, DetachRequest, FreshAttachRequest, SurfaceAttachmentRole, SurfaceCapability,
        SurfaceOperationId, SurfaceRequestId,
    };

    use super::{InteractionResponseAck, TuiActionDispatcher, interaction_response_ack};
    use crate::operation_controller::TuiSurfaceTaskControl;
    use crate::protocol::{
        TuiEvent, TuiInteractionKey, TuiInteractionKind, TuiInteractionResponse, UserAction,
    };
    use crate::transcript_state::ChatMessage;
    use crate::types::{AppState, AppStatus};

    #[test]
    fn a_refused_message_comes_back_with_its_text() {
        let plain = drain_child_refusal(UserAction::Submit("one".into(), finished_target()));
        assert!(matches!(
            plain.as_slice(),
            [TuiEvent::SubmissionRejected { prompt, message, .. }, TuiEvent::TurnNotStarted { token: None }]
                if prompt == "one" && message == crate::hosted_view::FINISHED_AGENT
        ));
        let follow_up = drain_child_refusal(UserAction::QueuePrompt {
            target: finished_target(),
            prompt: "two".to_string(),
            bindings: Default::default(),
            images: Vec::new(),
        });
        assert!(matches!(
            follow_up.as_slice(),
            [TuiEvent::RefusedElsewhere { prompt: Some(prompt), message, .. }]
                if prompt == "two" && message == crate::hosted_view::FINISHED_AGENT
        ));
    }

    #[test]
    fn a_message_typed_in_an_agents_view_reaches_that_agent() {
        crate::hosted_child::tests::with_bound_agent(|control, target, child| {
            let (raw_tx, raw_rx) = mpsc::unbounded();
            let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
            let (mut dispatcher, command_rx) =
                TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1)
                    .expect("spawn dispatcher");

            let mut stale = target.clone();
            let crate::protocol::MessageTarget::Agent { thread, .. } = &mut stale.destination
            else {
                panic!("expected a bound agent");
            };
            *thread = uuid::Uuid::now_v7().to_string();
            raw_tx
                .send(UserAction::Submit("stale draft".into(), stale))
                .unwrap();
            raw_tx
                .send(UserAction::Submit("hello".to_string(), target))
                .expect("submit");

            raw_tx
                .send(UserAction::OpenToolImages {
                    call_id: "barrier".into(),
                })
                .unwrap();
            assert!(matches!(
                command_rx.recv_timeout(Duration::from_secs(5)),
                Ok(UserAction::OpenToolImages { .. })
            ));
            let queue = child
                .prompt_queue(orca_runtime::prompt_queue::PromptQueueAction::List)
                .unwrap();
            assert_eq!(queue.items.len(), 1);
            assert_eq!(queue.items[0].input.text, "hello");
            let events: Vec<_> = event_rx.try_iter().collect();
            assert!(
                matches!(
                    events.as_slice(),
                    [TuiEvent::SubmissionRejected { prompt, message, .. }, TuiEvent::TurnNotStarted { token: None }]
                        if prompt == "stale draft" && message == "the conversation is unavailable"
                ),
                "{events:?}"
            );
            dispatcher.shutdown().expect("shutdown dispatcher");
        });
    }

    fn finished_target() -> crate::protocol::SubmissionTarget {
        crate::protocol::SubmissionTarget {
            destination: crate::protocol::MessageTarget::ReadOnly,
            ..Default::default()
        }
    }

    fn drain_child_refusal(action: UserAction) -> Vec<TuiEvent> {
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (event_tx, event_rx) = mpsc::bounded(1);
        let (command_tx, command_rx) = mpsc::bounded(1);
        let (ack_tx, _ack_rx) = mpsc::bounded(1);
        let mut pending = super::DispatcherPending {
            commands: Default::default(),
            event: None,
        };
        event_tx
            .send(TuiEvent::Notice("occupy mailbox".into()))
            .unwrap();
        let routed = super::route_action(
            action,
            &command_tx,
            &event_tx,
            &ack_tx,
            &control,
            &mut pending,
            1,
            &super::TerminalReads::inline(),
        );
        let initial = event_rx.try_recv();
        let mut events = Vec::new();
        for _ in 0..3 {
            assert!(!matches!(
                pending.flush_event(&event_tx),
                Err(mpsc::TrySendError::Disconnected(()))
            ));
            events.extend(event_rx.try_iter());
        }

        assert!(routed);
        assert!(matches!(initial, Ok(TuiEvent::Notice(text)) if text == "occupy mailbox"));
        assert!(command_rx.is_empty() && pending.commands.is_empty());
        assert!(pending.event.is_none());
        events
    }

    pub(crate) fn paste_test_image(
        composer: &mut crate::composer_images::ComposerImageState,
        text: &str,
    ) -> (String, Vec<crate::composer_images::ComposerImageAttachment>) {
        use crate::clipboard_image::ClipboardImagePayload;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[0, 0xff, 0, 0xff], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        let paste = composer.begin_paste().unwrap();
        let (insertion, _, _) = composer
            .complete_paste(
                paste,
                text,
                text.len(),
                vec![ClipboardImagePayload {
                    media_type: "image/png".into(),
                    data: png,
                    width: 1,
                    height: 1,
                    source_name: Some("draft.png".into()),
                }],
            )
            .unwrap();
        let images = composer.attachments_for_text(&format!("{text}{insertion}"));
        assert_eq!(images.len(), 1);
        (insertion, images)
    }

    #[test]
    fn full_event_mailbox_retains_complete_child_drafts_in_order() {
        use crate::composer_images::ComposerImageState;
        use orca_runtime::mentions::{MentionBinding, MentionBindings, MentionTarget};

        let text = "read @notes";
        let bindings = MentionBindings::from_bindings(
            text,
            vec![MentionBinding {
                start: "read ".len(),
                end: text.len(),
                visible: "@notes".into(),
                target: MentionTarget::Resource {
                    server: "docs".into(),
                    uri: "notes://draft".into(),
                },
            }],
        );
        assert!(!bindings.is_empty());
        let (_, images) = paste_test_image(&mut ComposerImageState::default(), text);
        let token = crate::protocol::SubmitToken::new(5);
        let queued = drain_child_refusal(UserAction::QueuePrompt {
            target: finished_target(),
            prompt: text.into(),
            bindings: bindings.clone(),
            images: images.clone(),
        });
        let steered = drain_child_refusal(UserAction::SubmitNow {
            target: finished_target(),
            prompt: text.into(),
            bindings: bindings.clone(),
            images: images.clone(),
        });
        let plain = drain_child_refusal(UserAction::SubmitWithMentions {
            target: finished_target(),
            prompt: text.into(),
            bindings: bindings.clone(),
            images: images.clone(),
            token: Some(token),
        });
        let follow_ups_restored = [&queued, &steered].into_iter().all(|events| {
            matches!(events.as_slice(), [TuiEvent::RefusedElsewhere { prompt: Some(prompt), bindings: got_bindings, images: got_images, message }]
                if prompt == text && got_bindings == &bindings && got_images == &images && message == crate::hosted_view::FINISHED_AGENT)
        });
        let plain_restored = matches!(plain.as_slice(), [TuiEvent::SubmissionRejected { reset_turn: false, queued_id: None, prompt, bindings: got_bindings, images: got_images, message, .. }, TuiEvent::TurnNotStarted { token: Some(got_token) }]
            if prompt == text && got_bindings == &bindings && got_images == &images && message == crate::hosted_view::FINISHED_AGENT && *got_token == token);
        assert!(
            follow_ups_restored && plain_restored,
            "expected each draft once and the token after the plain rejection; QueuePrompt={queued:?}, SubmitNow={steered:?}, SubmitWithMentions={plain:?}"
        );
    }

    #[test]
    fn a_return_with_a_view_bound_does_not_wait_behind_the_controller() {
        let on_child = crate::hosted_child::live_child_for_test::ViewOnChild::start();
        assert!(on_child.view.has_focus());
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, _event_rx) = mpsc::unbounded::<TuiEvent>();
        let (command_tx, command_rx) = mpsc::bounded(1);
        let (_shutdown_tx, shutdown_rx) = mpsc::bounded(1);
        let (_finished_tx, finished_rx) = mpsc::unbounded();
        let (ack_tx, _ack_rx) = mpsc::unbounded();
        let prompt = "a turn pending in the controller mailbox";
        command_tx
            .send(UserAction::Submit(prompt.into(), Default::default()))
            .unwrap();
        let control = on_child.control.clone();
        let dispatcher = std::thread::spawn(move || {
            super::run_dispatcher(
                raw_rx,
                event_tx,
                command_tx,
                ack_tx,
                (shutdown_rx, finished_rx),
                control,
                1,
            );
        });
        raw_tx
            .send(UserAction::ReturnToParentThread)
            .expect("return action");

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut returned = false;
        while let Ok(event) = on_child.events.recv_deadline(deadline) {
            if matches!(
                event.into_test_payload(),
                TuiEvent::ReturnedMainProjection(..)
            ) {
                returned = true;
                break;
            }
        }
        drop(raw_tx);
        dispatcher.join().expect("shutdown dispatcher");
        let still_focused = on_child.view.has_focus();
        let commands: Vec<_> = command_rx.try_iter().collect();
        on_child.shutdown();

        assert!(
            returned,
            "Return did not project main while submit was pending"
        );
        assert!(!still_focused, "Return did not clear child focus");
        assert!(
            matches!(commands.as_slice(), [UserAction::Submit(queued, ..)] if queued == prompt),
            "expected only the original submit, got {commands:?}"
        );
    }

    #[test]
    fn a_focus_before_any_controller_waits_in_the_command_mailbox() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, _event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");

        raw_tx
            .send(UserAction::FocusChildThread {
                task_id: "child".to_string(),
                expected_revision: 7,
            })
            .expect("focus action");

        assert!(matches!(
            command_rx.recv_timeout(Duration::from_secs(1)),
            Ok(UserAction::FocusChildThread { task_id, expected_revision: 7 }) if task_id == "child"
        ));
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn a_focus_with_a_view_bound_does_not_wait_behind_the_controller() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let host = orca_runtime::runtime_host::RuntimeHost::start_with_background_capacity(1)
            .expect("runtime host");
        let attachment = crate::protocol::SessionAttachmentId::new(1);
        control.bind_view(crate::hosted_view::HostedView::new(
            host.handle(),
            event_tx.clone(),
            std::sync::Arc::new(std::sync::Mutex::new(
                crate::attachment_routing::AttachmentRouting::new(attachment),
            )),
            event_tx.clone(),
            attachment,
        ));
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");

        // The controller is busy: nobody takes this from the mailbox.
        raw_tx
            .send(UserAction::Submit(
                "a turn the controller runs".to_string(),
                Default::default(),
            ))
            .expect("submit");
        raw_tx
            .send(UserAction::FocusChildThread {
                task_id: "child".to_string(),
                expected_revision: 7,
            })
            .expect("focus action");

        // The view answered, here by saying there is no conversation yet,
        // while the submit still sits in the mailbox.
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::OperationRejected(message))
                if message == "focus a main conversation before selecting a child"
        ));
        assert!(matches!(
            command_rx.recv_timeout(Duration::from_secs(1)),
            Ok(UserAction::Submit(prompt, ..)) if prompt == "a turn the controller runs"
        ));
        assert!(
            command_rx.try_recv().is_err(),
            "the focus never entered the mailbox"
        );
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn image_paste_io_runs_off_the_command_mailbox_and_returns_typed_payload() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("clipboard.png");
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut Cursor::new(&mut png))
            .write_image(&[0, 0xff, 0, 0xff], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        std::fs::write(&path, png).unwrap();

        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).unwrap();
        raw_tx
            .send(UserAction::PasteImages {
                request_id: 7,
                request: crate::clipboard_image::ImagePasteRequest::Paths(vec![path]),
            })
            .unwrap();
        raw_tx
            .send(UserAction::Submit(
                "still responsive".to_string(),
                Default::default(),
            ))
            .unwrap();

        assert!(matches!(
            command_rx.recv_timeout(Duration::from_secs(1)),
            Ok(UserAction::Submit(prompt, ..)) if prompt == "still responsive"
        ));

        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(2)),
            Ok(TuiEvent::ClipboardImagePasteCompleted {
                request_id: 7,
                result: Ok(images),
            }) if images.len() == 1
                && images[0].media_type == "image/png"
                && (images[0].width, images[0].height) == (1, 1)
        ));
        dispatcher.shutdown().unwrap();
    }

    #[test]
    fn mcp_actions_run_beside_the_dispatcher_and_free_their_server() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).unwrap();

        raw_tx
            .send(UserAction::McpReconnect {
                server: "My-Server".to_string(),
            })
            .unwrap();

        // With neither a thread nor servers that started with the TUI, there
        // is nothing to reconnect.
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(5)),
            Ok(TuiEvent::Notice(notice))
                if notice == "failed to reconnect MCP server My-Server: the conversation is unavailable"
        ));
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(5)),
            Ok(TuiEvent::McpActionFinished { server }) if server == "my_server"
        ));
        assert!(command_rx.try_recv().is_err());
        dispatcher.shutdown().unwrap();
    }

    #[test]
    fn mcp_prompts_expand_beside_the_dispatcher() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).unwrap();

        let attachment = Some(crate::protocol::SessionAttachmentId::new(3));
        raw_tx
            .send(UserAction::RunMcpPrompt {
                target: Default::default(),
                server: "github".to_string(),
                prompt: "review_pr".to_string(),
                arguments: vec![("pr".to_string(), "12".to_string())],
                attachment,
                token: 7,
            })
            .unwrap();

        // With neither a thread nor servers that started with the TUI, the
        // worker says so, for the conversation the prompt ran in; the hosted
        // controller, which a running turn keeps busy, never sees the
        // prompt.
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(5)),
            Ok(TuiEvent::McpPromptExpanded {
                server,
                prompt,
                attachment: reported,
                token: 7,
                message: Err(crate::transcript_state::ChatMessage::Error(reason)),
            }) if server == "github"
                && prompt == "review_pr"
                && reported == attachment
                && reason == "MCP prompt /mcp__github__review_pr failed: the conversation is unavailable"
        ));
        assert!(command_rx.try_recv().is_err());
        dispatcher.shutdown().unwrap();
    }

    #[test]
    fn unknown_interaction_response_does_not_enter_full_command_mailbox() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let key = TuiInteractionKey::new(
            OperationIdAllocator::default().allocate(),
            "ask",
            TuiInteractionKind::UserInput,
        );
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");
        let interaction_ack_rx = dispatcher.interaction_ack_receiver();

        raw_tx
            .send(UserAction::Submit("first".to_string(), Default::default()))
            .expect("queue first command");
        raw_tx
            .send(UserAction::Submit("second".to_string(), Default::default()))
            .expect("queue second command");
        raw_tx
            .send(UserAction::RespondToInteraction {
                key,
                response: TuiInteractionResponse::UserInput("answer".to_string()),
            })
            .expect("queue interaction response");

        assert!(matches!(
            interaction_ack_rx.recv_timeout(Duration::from_secs(1)),
            Ok(InteractionResponseAck::NoLongerPending { message, .. })
                if message.contains("runtime-owned interaction")
        ));
        assert!(event_rx.try_recv().is_err());
        assert!(matches!(
            command_rx.recv_timeout(Duration::from_secs(1)),
            Ok(UserAction::Submit(prompt, ..)) if prompt == "first"
        ));
        assert!(matches!(
            command_rx.recv_timeout(Duration::from_secs(1)),
            Ok(UserAction::Submit(prompt, ..)) if prompt == "second"
        ));
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn interaction_response_failure_preserves_key_and_exact_error() {
        let key = TuiInteractionKey::new(
            OperationIdAllocator::default().allocate(),
            "retry",
            TuiInteractionKind::McpElicitation,
        );

        assert_eq!(
            interaction_response_ack(key.clone(), Err(io::Error::other("runtime unavailable")),),
            InteractionResponseAck::Failed {
                key,
                message: "runtime unavailable".to_string(),
            }
        );
    }

    #[test]
    fn undrained_ack_lane_retains_each_interaction_response() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, _event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let first_key = TuiInteractionKey::new(
            OperationIdAllocator::default().allocate(),
            "first",
            TuiInteractionKind::UserInput,
        );
        let second_key = TuiInteractionKey::new(
            OperationIdAllocator::default().allocate(),
            "second",
            TuiInteractionKind::UserInput,
        );
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");
        let interaction_ack_rx = dispatcher.interaction_ack_receiver();

        for key in [first_key.clone(), second_key.clone()] {
            raw_tx
                .send(UserAction::RespondToInteraction {
                    key,
                    response: TuiInteractionResponse::UserInput("answer".to_string()),
                })
                .expect("queue interaction response");
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !raw_tx.is_empty() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(
            raw_tx.is_empty(),
            "dispatcher did not consume both responses"
        );

        assert!(matches!(
            interaction_ack_rx.recv_timeout(Duration::from_secs(1)),
            Ok(InteractionResponseAck::NoLongerPending { key, .. }) if key == first_key
        ));
        assert!(matches!(
            interaction_ack_rx.recv_timeout(Duration::from_secs(1)),
            Ok(InteractionResponseAck::NoLongerPending { key, .. }) if key == second_key
        ));
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn undrained_acknowledgements_do_not_block_interrupt() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, _event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        control
            .begin_surface_activation()
            .expect("arm typed surface activation");
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control.clone(), 1, 1)
                .expect("spawn dispatcher");
        let _interaction_ack_rx = dispatcher.interaction_ack_receiver();

        for id in ["first", "second"] {
            raw_tx
                .send(UserAction::RespondToInteraction {
                    key: TuiInteractionKey::new(
                        OperationIdAllocator::default().allocate(),
                        id,
                        TuiInteractionKind::UserInput,
                    ),
                    response: TuiInteractionResponse::UserInput("answer".to_string()),
                })
                .expect("queue interaction response");
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !raw_tx.is_empty() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(
            raw_tx.is_empty(),
            "dispatcher did not consume both responses"
        );

        raw_tx.send(UserAction::Interrupt).expect("queue interrupt");
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !control.has_pending_interrupt() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(control.has_pending_interrupt());
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn acknowledgement_lane_caps_illegal_bursts_without_blocking_interrupt() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        control
            .begin_surface_activation()
            .expect("arm typed surface activation");
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control.clone(), 1, 1)
                .expect("spawn dispatcher");
        let interaction_ack_rx = dispatcher.interaction_ack_receiver();
        let ack_capacity =
            crate::channels::TUI_EVENT_CAPACITY + crate::channels::USER_ACTION_CAPACITY + 1;

        for index in 0..=ack_capacity {
            raw_tx
                .send(UserAction::RespondToInteraction {
                    key: TuiInteractionKey::new(
                        OperationIdAllocator::default().allocate(),
                        format!("burst-{index}"),
                        TuiInteractionKind::UserInput,
                    ),
                    response: TuiInteractionResponse::UserInput("answer".to_string()),
                })
                .expect("queue interaction response");
        }
        raw_tx.send(UserAction::Interrupt).expect("queue interrupt");
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while (!raw_tx.is_empty() || !control.has_pending_interrupt())
            && std::time::Instant::now() < deadline
        {
            std::thread::yield_now();
        }

        assert_eq!(interaction_ack_rx.len(), ack_capacity);
        assert!(control.has_pending_interrupt());
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::Error(message))
                if message == "TUI interaction acknowledgement queue is full; response result discarded"
        ));
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn shutdown_does_not_wait_for_undrained_acknowledgements() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, _event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");
        let _interaction_ack_rx = dispatcher.interaction_ack_receiver();

        for id in ["first", "second"] {
            raw_tx
                .send(UserAction::RespondToInteraction {
                    key: TuiInteractionKey::new(
                        OperationIdAllocator::default().allocate(),
                        id,
                        TuiInteractionKind::UserInput,
                    ),
                    response: TuiInteractionResponse::UserInput("answer".to_string()),
                })
                .expect("queue interaction response");
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !raw_tx.is_empty() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(
            raw_tx.is_empty(),
            "dispatcher did not consume both responses"
        );

        let (done_tx, done_rx) = mpsc::bounded(1);
        std::thread::spawn(move || {
            let mut dispatcher = dispatcher;
            let _ = done_tx.send(dispatcher.shutdown());
        });
        assert!(matches!(
            done_rx.recv_timeout(Duration::from_secs(1)),
            Ok(Ok(()))
        ));
    }

    #[test]
    fn full_command_mailbox_does_not_block_interrupt() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, _event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        control
            .begin_surface_activation()
            .expect("arm typed surface activation");
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control.clone(), 1, 1)
                .expect("spawn dispatcher");

        raw_tx
            .send(UserAction::Submit("first".to_string(), Default::default()))
            .expect("queue first command");
        raw_tx
            .send(UserAction::Submit("second".to_string(), Default::default()))
            .expect("queue second command");
        raw_tx.send(UserAction::Interrupt).expect("queue interrupt");

        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !control.has_pending_interrupt() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(control.has_pending_interrupt());
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn interrupt_reports_surface_cancel_rejection_instead_of_silently_succeeding() {
        const CHILD_ENV: &str = "ORCA_TUI_CANCEL_REJECTION_TEST_CHILD";
        if std::env::var_os(CHILD_ENV).is_none() {
            let home = tempfile::tempdir().expect("temporary ORCA_HOME");
            let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "--exact",
                    "action_dispatcher::tests::interrupt_reports_surface_cancel_rejection_instead_of_silently_succeeding",
                ])
                .env(CHILD_ENV, "1")
                .env("ORCA_HOME", home.path())
                .env_remove("RISSO_HOME")
                .env_remove("RISSO_INVOKED_AS")
                .env_remove("RISSO_NPM_BRIDGE")
                .output()
                .expect("run isolated surface cancel test");
            assert!(
                output.status.success(),
                "isolated surface cancel test failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let home = std::path::PathBuf::from(
            std::env::var_os("ORCA_HOME").expect("isolated child ORCA_HOME"),
        );
        let host = RuntimeHost::start().expect("runtime host");
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(home);
        config.history_mode = HistoryMode::Record;
        let thread = host
            .start_thread(config, "detached surface cancel")
            .expect("runtime thread");
        let typed_thread = thread.typed_surface();
        let surface = typed_thread.surface();
        let attachment = match surface.attach_fresh(FreshAttachRequest {
            request_id: SurfaceRequestId::new(),
            role: SurfaceAttachmentRole::Tui,
            requested_capabilities: BTreeSet::from([
                SurfaceCapability::ReadSnapshot,
                SurfaceCapability::SubmitOperation,
                SurfaceCapability::ControlBoundOperation,
            ]),
            interaction_capabilities: BTreeSet::new(),
        }) {
            AttachResult::FreshAttached { attachment } => attachment,
            AttachResult::Denied { reason } => {
                panic!("attach typed TUI surface denied: {reason:?}")
            }
            AttachResult::Unavailable { reason } => {
                panic!("attach typed TUI surface unavailable: {reason:?}")
            }
            _ => panic!("attach typed TUI surface returned a non-fresh result"),
        };
        let operation_id = SurfaceOperationId::try_from_bytes([
            0x01, 0x8f, 0, 0, 0, 0, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 7,
        ])
        .expect("surface operation id");
        let control = TuiSurfaceTaskControl::isolated_for_test();
        control
            .begin_surface_activation()
            .expect("arm typed surface activation");
        control
            .install_surface(attachment.client.clone(), operation_id)
            .expect("install typed surface operation");
        let _ = surface.detach(
            &attachment.client,
            DetachRequest {
                request_id: SurfaceRequestId::new(),
            },
        );

        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");
        raw_tx.send(UserAction::Interrupt).expect("queue interrupt");

        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::OperationRejected(message))
                if message.contains("typed surface cancel")
        ));

        dispatcher.shutdown().expect("shutdown dispatcher");
        thread.shutdown().expect("thread shutdown");
        host.shutdown().expect("host shutdown");
    }

    #[test]
    fn full_event_mailbox_retains_dispatcher_outcome_until_drain() {
        let _env = crate::test_support::lock_process_env();
        let home = tempfile::tempdir().expect("temporary ORCA_HOME");
        let previous = std::env::var_os("ORCA_HOME");
        unsafe { std::env::set_var("ORCA_HOME", home.path()) };
        let host = RuntimeHost::start().expect("runtime host");
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(home.path().to_path_buf());
        config.history_mode = HistoryMode::Record;
        let thread = host
            .start_thread(config, "retained dispatcher outcome")
            .expect("runtime thread");
        let typed_thread = thread.typed_surface();
        let surface = typed_thread.surface();
        let attachment = match surface.attach_fresh(FreshAttachRequest {
            request_id: SurfaceRequestId::new(),
            role: SurfaceAttachmentRole::Tui,
            requested_capabilities: BTreeSet::from([
                SurfaceCapability::ReadSnapshot,
                SurfaceCapability::SubmitOperation,
                SurfaceCapability::ControlBoundOperation,
            ]),
            interaction_capabilities: BTreeSet::new(),
        }) {
            AttachResult::FreshAttached { attachment } => attachment,
            AttachResult::Denied { reason } => {
                panic!("attach typed TUI surface denied: {reason:?}")
            }
            AttachResult::Unavailable { reason } => {
                panic!("attach typed TUI surface unavailable: {reason:?}")
            }
            _ => panic!("attach typed TUI surface returned a non-fresh result"),
        };
        let operation_id = SurfaceOperationId::try_from_bytes([
            0x01, 0x8f, 0, 0, 0, 0, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 9,
        ])
        .expect("surface operation id");
        let control = TuiSurfaceTaskControl::isolated_for_test();
        control
            .begin_surface_activation()
            .expect("arm typed surface activation");
        control
            .install_surface(attachment.client.clone(), operation_id)
            .expect("install typed surface operation");
        let _ = surface.detach(
            &attachment.client,
            DetachRequest {
                request_id: SurfaceRequestId::new(),
            },
        );

        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::bounded::<TuiEvent>(1);
        event_tx
            .send(TuiEvent::Notice("occupy event mailbox".to_string()))
            .expect("fill event mailbox");
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");
        raw_tx.send(UserAction::Interrupt).expect("queue interrupt");
        raw_tx
            .send(UserAction::Submit(
                "delivery barrier".to_string(),
                Default::default(),
            ))
            .expect("queue delivery barrier");
        assert!(
            command_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "later command overtook the retained dispatcher outcome"
        );

        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::Notice(message)) if message == "occupy event mailbox"
        ));
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::OperationRejected(message))
                if message.contains("typed surface cancel")
        ));
        assert!(matches!(
            command_rx.recv_timeout(Duration::from_secs(1)),
            Ok(UserAction::Submit(prompt, ..)) if prompt == "delivery barrier"
        ));

        dispatcher.shutdown().expect("shutdown dispatcher");
        thread.shutdown().expect("thread shutdown");
        host.shutdown().expect("host shutdown");
        match previous {
            Some(value) => unsafe { std::env::set_var("ORCA_HOME", value) },
            None => unsafe { std::env::remove_var("ORCA_HOME") },
        }
    }

    #[test]
    fn preinstall_interrupt_requires_a_committed_cancel_before_consuming_intent() {
        let _env = crate::test_support::lock_process_env();
        let home = tempfile::tempdir().expect("temporary ORCA_HOME");
        let previous = std::env::var_os("ORCA_HOME");
        unsafe { std::env::set_var("ORCA_HOME", home.path()) };
        let host = RuntimeHost::start().expect("runtime host");
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(home.path().to_path_buf());
        config.history_mode = HistoryMode::Record;
        let thread = host
            .start_thread(config, "preinstall surface cancel")
            .expect("runtime thread");
        let surface = thread.typed_surface().surface();
        let attachment = match surface.attach_fresh(FreshAttachRequest {
            request_id: SurfaceRequestId::new(),
            role: SurfaceAttachmentRole::Tui,
            requested_capabilities: BTreeSet::from([
                SurfaceCapability::ReadSnapshot,
                SurfaceCapability::SubmitOperation,
                SurfaceCapability::ControlBoundOperation,
            ]),
            interaction_capabilities: BTreeSet::new(),
        }) {
            AttachResult::FreshAttached { attachment } => attachment,
            AttachResult::Denied { reason } => {
                panic!("attach typed TUI surface denied: {reason:?}")
            }
            AttachResult::Unavailable { reason } => {
                panic!("attach typed TUI surface unavailable: {reason:?}")
            }
            _ => panic!("attach typed TUI surface returned a non-fresh result"),
        };
        let _ = surface.detach(
            &attachment.client,
            DetachRequest {
                request_id: SurfaceRequestId::new(),
            },
        );
        let control = TuiSurfaceTaskControl::isolated_for_test();
        control
            .begin_surface_activation()
            .expect("arm typed surface activation");
        assert!(
            control
                .interrupt_current()
                .expect("record preinstall interrupt")
        );
        let operation_id = SurfaceOperationId::try_from_bytes([
            0x01, 0x8f, 0, 0, 0, 0, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 8,
        ])
        .expect("surface operation id");

        let error = control
            .install_surface(attachment.client, operation_id)
            .expect_err("detached cancel cannot commit");
        assert!(error.to_string().contains("typed surface cancel"));
        assert!(control.has_pending_interrupt());
        control.cancel_surface_activation();

        thread.shutdown().expect("thread shutdown");
        host.shutdown().expect("host shutdown");
        match previous {
            Some(value) => unsafe { std::env::set_var("ORCA_HOME", value) },
            None => unsafe { std::env::remove_var("ORCA_HOME") },
        }
    }

    #[test]
    fn cancel_shuts_down_surface_control_and_dispatcher_without_command_capacity() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, _event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control.clone(), 1, 1)
                .expect("spawn dispatcher");
        raw_tx
            .send(UserAction::Submit("fill".to_string(), Default::default()))
            .expect("fill command mailbox");
        raw_tx.send(UserAction::Cancel).expect("queue cancel");

        dispatcher.shutdown().expect("join dispatcher");
        assert!(control.is_shutdown());
        assert!(matches!(
            control.begin_surface_activation(),
            Err(error) if error.kind() == io::ErrorKind::Interrupted
        ));
    }

    #[test]
    fn overflowed_submit_is_rejected_with_its_prompt() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");

        raw_tx
            .send(UserAction::Submit("first".to_string(), Default::default()))
            .unwrap();
        raw_tx
            .send(UserAction::Submit("second".to_string(), Default::default()))
            .unwrap();
        raw_tx
            .send(UserAction::Submit("third".to_string(), Default::default()))
            .unwrap();

        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::SubmissionRejected {
                prompt, message, ..
            })
                if prompt == "third" && message.contains("queue is full")
        ));
        // A message the controller never gets is one it did not start a turn
        // for, and that is said after the rejection, not before it.
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::TurnNotStarted { token: None })
        ));
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn an_overflowed_side_toggle_reports_the_refusal() {
        let refusal = overflowed_side_toggle_refusal();
        assert!(
            matches!(&refusal, TuiEvent::SideConversationToggleRejected { message, ends_operation: false }
                if message == "TUI command queue is full; command rejected"),
            "{refusal:?}"
        );
    }

    #[test]
    fn an_overflowed_side_toggle_preserves_the_running_turn() {
        let (action_tx, _action_rx) = mpsc::unbounded();
        let mut state = AppState::new(action_tx, "test".into(), "mock".into(), "/tmp".into());
        state.enter_running();
        state.update(TuiEvent::UserInputRequested {
            key: TuiInteractionKey::new(
                OperationIdAllocator::new().allocate(),
                "questionnaire",
                TuiInteractionKind::UserInput,
            ),
            questionnaire: crate::protocol::TuiUserInputQuestionnaire::single(
                "Choose one",
                vec!["Yes".into()],
            ),
        });
        let dialog = state.user_input_dialog.clone().expect("open input dialog");
        let started_at = state.running_started_at.expect("running turn");
        state.update(TuiEvent::MessageDelta("Working on the reply".into()));

        state.update(overflowed_side_toggle_refusal());

        assert_eq!(state.status, AppStatus::WaitingUserInput);
        assert_eq!(state.running_started_at, Some(started_at));
        assert_eq!(state.user_input_dialog, Some(dialog));
        assert!(
            matches!(
                &state.transcript.messages[1..],
                [ChatMessage::Assistant(text), ChatMessage::Diagnostic(diagnostic)]
                    if text == "Working on the reply"
                        && diagnostic.code() == "runtime.failed"
                        && diagnostic.detail() == "TUI command queue is full; command rejected"
            ),
            "{:?}",
            state.transcript.messages
        );
    }

    const CMD_TERMINAL_FIXTURE: &str = "echo ready& ping 127.0.0.1 -n 31 > nul";

    fn host_shell_command(
        cwd: &std::path::Path,
        posix: &'static str,
        powershell: &'static str,
        cmd: &'static str,
    ) -> &'static str {
        use orca_platform::shell::{ShellKind, ShellResolver};

        match ShellResolver::for_current_host_in(cwd)
            .resolve_from_environment()
            .expect("resolve fixture shell")
            .kind()
        {
            ShellKind::Posix | ShellKind::GitBash => posix,
            ShellKind::PowerShell(_) => powershell,
            ShellKind::Cmd => cmd,
        }
    }

    #[cfg(windows)]
    #[test]
    #[allow(deprecated)]
    fn terminal_dispatcher_fixture_runs_in_cmd_exe() {
        use std::process::Stdio;
        use std::time::Instant;

        use orca_platform::process::{ProcessJob, read_child_pipe_line};

        let cwd = tempfile::tempdir().unwrap();
        let shell = orca_platform::shell::ShellResolver::for_current_host_in(cwd.path())
            .resolve(Some("cmd.exe"))
            .expect("resolve native cmd.exe");
        let mut command = shell.command(CMD_TERMINAL_FIXTURE).to_command();
        command
            .current_dir(cwd.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, job) =
            ProcessJob::spawn_without_terminal(&mut command).expect("start cmd.exe");
        let mut stdout = child.stdout.take().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let first_line = read_child_pipe_line(&mut stdout, || {
            Ok(Instant::now() >= deadline || child.try_wait()?.is_some())
        });
        let running = child.try_wait().unwrap().is_none();
        job.terminate(1)
            .expect("stop the cmd fixture and its ping process");
        let output = child.wait_with_output().expect("reap cmd.exe");
        assert_eq!(first_line.unwrap().trim(), "ready", "{output:?}");
        assert!(
            running,
            "the cmd fixture must still be running at readiness"
        );
        assert!(output.stderr.is_empty(), "{output:?}");
    }

    /// Main's thread with one command still running after its `bash` call,
    /// bound to a control the dispatcher reads from.
    fn terminal_fixture() -> (
        crate::test_support::OrcaHomeGuard,
        RuntimeHost,
        orca_runtime::runtime_host::RuntimeThreadHandle,
        TuiSurfaceTaskControl,
        String,
    ) {
        let home = crate::test_support::isolate_orca_home();
        let host = RuntimeHost::start().expect("runtime host");
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(home.path().to_path_buf());
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
        let thread = host
            .start_thread(config, "background commands")
            .expect("runtime thread");
        let command = host_shell_command(
            home.path(),
            "sleep 30",
            "Start-Sleep -Seconds 30",
            CMD_TERMINAL_FIXTURE,
        );
        thread
            .start_turn(
                orca_runtime::runtime_host::HostedTurnRequest::new(format!(
                    "bash_wait 100 :: {command}"
                )),
                io::sink(),
            )
            .expect("start the turn")
            .wait();
        let task_id = thread.terminal_tasks().expect("list")[0].task_id.clone();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (queue_tx, _queue_rx) = mpsc::unbounded();
        control.bind_prompt_queue_runtime(thread.clone(), &queue_tx);
        (home, host, thread, control, task_id)
    }

    fn next_terminal_event(events: &mpsc::Receiver<TuiEvent>) -> TuiEvent {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let event = events.recv_timeout(left).expect("a terminal event");
            if matches!(
                event,
                TuiEvent::TerminalRead { .. } | TuiEvent::TerminalStopped { .. }
            ) {
                return event;
            }
        }
    }

    #[test]
    fn read_terminal_is_answered_off_the_ui_thread() {
        let (_home, host, thread, control, task_id) = terminal_fixture();
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded();
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 8, 8).expect("spawn dispatcher");

        raw_tx
            .send(UserAction::ReadTerminal(
                crate::protocol::TerminalReadRequest {
                    token: 1,
                    task_id: None,
                    offset: 0,
                    list: true,
                },
            ))
            .unwrap();
        let TuiEvent::TerminalRead { request, result } = next_terminal_event(&event_rx) else {
            unreachable!()
        };
        assert_eq!(request.token, 1);
        let listed = result.expect("the list");
        let tasks = listed.tasks.as_deref().expect("a list read lists");
        assert_eq!(tasks.len(), 1, "{listed:?}");
        assert_eq!(tasks[0].task_id, task_id);
        assert!(tasks[0].state.is_running());
        assert!(listed.page.is_none(), "no task asked for");

        raw_tx
            .send(UserAction::ReadTerminal(
                crate::protocol::TerminalReadRequest {
                    token: 2,
                    task_id: Some(task_id.clone()),
                    offset: 0,
                    list: false,
                },
            ))
            .unwrap();
        let TuiEvent::TerminalRead { request, result } = next_terminal_event(&event_rx) else {
            unreachable!()
        };
        assert_eq!(request.token, 2);
        let page = result.expect("the read").page.expect("a page");
        assert_eq!(page.task_id, task_id);
        assert!(!page.eof);
        assert!(
            command_rx.try_recv().is_err(),
            "the dispatcher answers without the controller"
        );

        dispatcher.shutdown().expect("shutdown dispatcher");
        let _ = thread.stop_terminal_task(&task_id);
        thread.shutdown().expect("shutdown thread");
        host.shutdown().expect("shutdown host");
    }

    #[test]
    fn stop_terminal_task_reports_whether_it_stopped() {
        let (_home, host, thread, control, task_id) = terminal_fixture();
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded();
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 8, 8).expect("spawn dispatcher");

        for expected in [true, false] {
            raw_tx
                .send(UserAction::StopTerminalTask {
                    task_id: task_id.clone(),
                })
                .unwrap();
            let TuiEvent::TerminalStopped {
                task_id: stopped,
                result,
            } = next_terminal_event(&event_rx)
            else {
                unreachable!()
            };
            assert_eq!(stopped, task_id);
            assert_eq!(result, Ok(expected), "a second stop finds it ended");
        }
        assert!(command_rx.try_recv().is_err());

        dispatcher.shutdown().expect("shutdown dispatcher");
        thread.shutdown().expect("shutdown thread");
        host.shutdown().expect("shutdown host");
    }

    #[test]
    fn a_slow_stop_does_not_hold_up_other_actions() {
        let (release_tx, release_rx) = mpsc::bounded(1);
        *crate::operation_controller::TERMINAL_STOP_GATE
            .lock()
            .unwrap() = Some(release_rx);
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 8, 8).expect("spawn dispatcher");
        // Lets the stop go even if an assertion fails, so the dispatcher can end.
        struct Release(Option<mpsc::Sender<()>>);
        impl Drop for Release {
            fn drop(&mut self) {
                if let Some(release) = self.0.take() {
                    let _ = release.send(());
                }
            }
        }
        let release = Release(Some(release_tx));
        raw_tx
            .send(UserAction::StopTerminalTask {
                task_id: "slow".into(),
            })
            .unwrap();
        raw_tx
            .send(UserAction::ReadTerminal(
                crate::protocol::TerminalReadRequest {
                    token: 3,
                    task_id: None,
                    offset: 0,
                    list: true,
                },
            ))
            .unwrap();
        // The read is answered while the stop still waits.
        let event = next_terminal_event(&event_rx);
        assert!(
            matches!(&event, TuiEvent::TerminalRead { request, .. } if request.token == 3),
            "{event:?}"
        );
        // Let the stop go.
        drop(release);
        let event = next_terminal_event(&event_rx);
        assert!(
            matches!(&event, TuiEvent::TerminalStopped { task_id, .. } if task_id == "slow"),
            "{event:?}"
        );
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn terminal_actions_before_a_session_exist_report_unavailable() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 8, 8).expect("spawn dispatcher");

        raw_tx
            .send(UserAction::ReadTerminal(
                crate::protocol::TerminalReadRequest {
                    token: 9,
                    task_id: Some("any".into()),
                    offset: 0,
                    list: false,
                },
            ))
            .unwrap();
        let TuiEvent::TerminalRead { request, result } = next_terminal_event(&event_rx) else {
            unreachable!()
        };
        assert_eq!(request.token, 9);
        assert_eq!(
            result,
            Err(crate::protocol::TERMINAL_UNAVAILABLE.to_owned())
        );

        raw_tx
            .send(UserAction::StopTerminalTask {
                task_id: "any".into(),
            })
            .unwrap();
        let TuiEvent::TerminalStopped { result, .. } = next_terminal_event(&event_rx) else {
            unreachable!()
        };
        assert_eq!(
            result,
            Err(crate::protocol::TERMINAL_UNAVAILABLE.to_owned())
        );
        assert!(
            command_rx.try_recv().is_err(),
            "nothing waits for the controller"
        );
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    fn overflowed_side_toggle_refusal() -> TuiEvent {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");

        for prompt in ["first", "second"] {
            raw_tx
                .send(UserAction::Submit(prompt.into(), Default::default()))
                .unwrap();
        }
        raw_tx.send(UserAction::ToggleSideConversation).unwrap();

        let refusal = event_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        dispatcher.shutdown().expect("shutdown dispatcher");
        refusal
    }

    #[test]
    fn an_overflowed_submit_with_a_token_says_no_turn_started_with_that_token() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, _command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");
        let token = crate::protocol::SubmitToken::new(5);

        raw_tx
            .send(UserAction::Submit("first".to_string(), Default::default()))
            .unwrap();
        raw_tx
            .send(UserAction::Submit("second".to_string(), Default::default()))
            .unwrap();
        raw_tx
            .send(UserAction::SubmitWithMentions {
                target: Default::default(),
                prompt: "third".to_string(),
                bindings: orca_runtime::mentions::MentionBindings::new("third"),
                images: Vec::new(),
                token: Some(token),
            })
            .unwrap();

        // The controller will never get it: the renderer, which holds what the
        // user sends for the turn of that submit, is told so, with its token.
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::SubmissionRejected { prompt, .. }) if prompt == "third"
        ));
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::TurnNotStarted { token: Some(got) }) if got == token
        ));
        dispatcher.shutdown().expect("shutdown dispatcher");
    }

    #[test]
    fn schedule_dispatcher_applies_alarm_control_and_reports_runtime_errors() {
        use orca_runtime::AlarmError;
        use orca_runtime::runtime_host::AlarmControl;

        let _home = crate::test_support::isolate_orca_home();
        let cwd = tempfile::tempdir().unwrap();
        let host = RuntimeHost::start().unwrap();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(cwd.path().to_path_buf());
        config.alarms.interactive = true;
        let thread = host.start_thread(config, "schedule dispatch test").unwrap();
        let store = thread.alarms().unwrap();
        store.set_clock(std::sync::Arc::new(|| 1_000_000));
        let alarm = store.set(1_600_000, "Review the build").unwrap();
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let _stop = control.bind_prompt_queue_runtime(thread, &event_tx);
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).unwrap();

        for _ in 0..2 {
            raw_tx
                .send(UserAction::AlarmControl(AlarmControl::Cancel {
                    id: alarm.id.clone(),
                }))
                .unwrap();
        }
        let expected = AlarmError::UnknownId(alarm.id).to_string();
        assert!(matches!(event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::AlarmControlRejected(message)) if message == expected
        ));
        assert!(store.view().alarms.is_empty());
        assert!(command_rx.is_empty());
        dispatcher.shutdown().unwrap();
        host.shutdown().unwrap();
    }

    #[test]
    fn recurring_dispatcher_applies_store_controls_and_displays_notices() {
        use crate::protocol::ScheduleCommand;
        use orca_runtime::schedules::{
            Outcome, PausedBy, ScheduleError, TaskState, display_schedule_time,
        };

        let _home = crate::test_support::isolate_orca_home();
        let cwd = tempfile::tempdir().unwrap();
        let host = RuntimeHost::start().unwrap();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(cwd.path().to_path_buf());
        config.alarms.interactive = true;
        config.history_mode = HistoryMode::Record;
        config.subagents.limits.max_running = 1;
        let limits = config.subagents.limits;
        host.handle().keep_subagents_in_process();
        let thread = host.start_thread(config, "schedule dispatch test").unwrap();
        let store = thread.schedules().unwrap();
        let now = 1_000_000;
        store.set_clock(std::sync::Arc::new(move || now));
        let id = crate::surfaces::schedule::tests::create_task(&store, "Review CI", 10).id;
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, events) = mpsc::unbounded();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let _stop = control.bind_prompt_queue_runtime(thread.clone(), &event_tx);
        let (mut dispatcher, commands) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).unwrap();
        let mut state = crate::test_support::test_state();
        crate::surfaces::schedule::open(&mut state);
        let mut apply = |command, expected: &str, rejects: bool| {
            raw_tx.send(UserAction::ScheduleCommand(command)).unwrap();
            let event = events.recv_timeout(Duration::from_secs(1)).unwrap();
            match &event {
                TuiEvent::ScheduleCommandDone(text) => {
                    assert!(!rejects && text == expected, "{text}")
                }
                TuiEvent::ScheduleCommandRejected(text) => {
                    assert!(rejects && text == expected, "{text}")
                }
                _ => panic!("unexpected event: {event:?}"),
            }
            state.update(event);
            assert_eq!(
                state.command_surface.as_ref().unwrap().notice.as_deref(),
                Some(expected)
            );
        };
        apply(
            ScheduleCommand::Pause { id: id.clone() },
            "s1 paused.",
            false,
        );
        assert_eq!(
            store.view().tasks[0].state,
            TaskState::Paused {
                by: PausedBy::Person
            }
        );
        let next = display_schedule_time(now + 600_000, &chrono::Local);
        apply(
            ScheduleCommand::Resume { id: id.clone() },
            &format!("s1 resumed. Next run: {next}."),
            false,
        );
        assert_eq!(store.view().tasks[0].next_due_at_ms, Some(now + 600_000));
        apply(
            ScheduleCommand::RunNow { id: id.clone() },
            &ScheduleError::NotAttached.to_string(),
            true,
        );
        thread
            .prompt_queue(orca_runtime::prompt_queue::PromptQueueAction::List)
            .unwrap();
        thread.set_prompt_queue_event_observer(std::sync::Arc::new(
            |_: &orca_core::event_schema::EventEnvelope| Ok(()),
        ));
        let registry = thread.task_registry();
        let slot = registry.create_subagent("Occupied slot".into(), None);
        registry.mark_running(&slot.id).unwrap();
        assert_eq!(registry.execution_scope(&limits).running(), 1);
        apply(
            ScheduleCommand::RunNow { id: id.clone() },
            "s1 could not start a run: no agent slot is free.",
            false,
        );
        assert_eq!(store.runs(&id, 1).unwrap()[0].outcome, Outcome::Skipped);
        registry.complete(&slot.id, "Done".into()).unwrap();

        let task_dir =
            orca_runtime::tasks::scheduled_task_dir(thread.session_id().unwrap(), &id).unwrap();
        let notes = task_dir.join("notes.md");
        std::fs::create_dir(&notes).unwrap();
        let reason = store.notes(&id).unwrap_err();
        apply(
            ScheduleCommand::RunNow { id: id.clone() },
            &format!("s1 could not start a run: {reason}. The run is recorded as failed."),
            false,
        );
        assert_eq!(store.runs(&id, 1).unwrap()[0].outcome, Outcome::Failed);
        std::fs::remove_dir(notes).unwrap();
        apply(
            ScheduleCommand::RunNow { id: id.clone() },
            "s1 started a run.",
            false,
        );
        apply(
            ScheduleCommand::Delete { id: id.clone() },
            "s1 deleted. Its history is kept.",
            false,
        );
        assert!(store.view().tasks.is_empty());
        let deleted = ScheduleError::Deleted(id.clone()).to_string();
        apply(ScheduleCommand::Pause { id }, &deleted, true);
        assert!(matches!(
            state.transcript.messages.last(),
            Some(crate::transcript_state::ChatMessage::Diagnostic(diagnostic))
                if diagnostic.detail() == deleted
        ));
        assert!(
            crate::test_support::frame_string(&mut state, 120, 30).contains("has been deleted")
        );
        assert!(commands.is_empty());
        dispatcher.shutdown().unwrap();
        host.shutdown().unwrap();
    }

    #[test]
    fn disconnected_queue_control_reports_operation_rejected() {
        let (raw_tx, raw_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded::<TuiEvent>();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (mut dispatcher, command_rx) =
            TuiActionDispatcher::spawn(raw_rx, event_tx, control, 1, 1).expect("spawn dispatcher");
        drop(command_rx);

        raw_tx
            .send(UserAction::PromptQueueControl(
                orca_runtime::prompt_queue::PromptQueueAction::Delete {
                    expected_revision: orca_runtime::prompt_queue::QueueRevision::ZERO,
                    id: orca_runtime::prompt_queue::QueuedSubmissionId::new(),
                },
                Default::default(),
            ))
            .expect("queue control action");

        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(1)),
            Ok(TuiEvent::OperationRejected(message))
                if message.contains("queue control rejected")
        ));
        dispatcher.shutdown().expect("shutdown dispatcher");
    }
}
