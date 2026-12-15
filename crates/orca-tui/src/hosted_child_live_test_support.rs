use crate::hosted_view::HostedView;
use crate::operation_controller::TuiSurfaceTaskControl;
use crate::protocol::{SessionAttachmentId, TuiEvent};

pub(crate) struct ViewOnChild {
    pub(crate) view: HostedView,
    pub(crate) control: TuiSurfaceTaskControl,
    pub(crate) events: crossbeam_channel::Receiver<TuiEvent>,
    host: orca_runtime::runtime_host::RuntimeHost,
    parent: orca_runtime::runtime_host::RuntimeThreadHandle,
    child: orca_runtime::runtime_host::RuntimeThreadHandle,
    _home: crate::test_support::OrcaHomeGuard,
}

impl ViewOnChild {
    /// The view is bound to `control` and shows the child.
    pub(crate) fn start() -> Self {
        Self::configured(|_| {})
    }

    fn configured(configure: impl FnOnce(&mut orca_core::config::RunConfig)) -> Self {
        Self::with_host(
            || orca_runtime::runtime_host::RuntimeHost::start().unwrap(),
            configure,
        )
    }

    fn with_host(
        start_host: impl FnOnce() -> orca_runtime::runtime_host::RuntimeHost,
        configure: impl FnOnce(&mut orca_core::config::RunConfig),
    ) -> Self {
        let home = crate::test_support::isolate_orca_home();
        let host = start_host();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(home.path().to_path_buf());
        config.history_mode = orca_core::config::HistoryMode::Record;
        host.handle().keep_subagents_in_process();
        let child_config = config.clone();
        configure(&mut config);
        let parent = host
            .start_thread(config.clone(), "parent")
            .expect("parent thread");
        let child = host
            .handle()
            .start_side_thread(&parent, child_config, "child")
            .expect("child thread");
        assert_eq!(child.parent_thread_id(), Some(parent.thread_id()));
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (event_tx, events) = crossbeam_channel::unbounded();
        let main_attachment = SessionAttachmentId::new(1);
        let child_attachment = SessionAttachmentId::new(2);
        let view = HostedView::new(
            host.handle(),
            event_tx.clone(),
            std::sync::Arc::new(std::sync::Mutex::new(
                crate::attachment_routing::AttachmentRouting::new(main_attachment),
            )),
            event_tx.clone(),
            main_attachment,
        );
        let (event_bridge, _projection, _messages, _interactions) =
            super::HostedChildEventBridge::prepare(
                &child,
                super::FocusedAgent {
                    task_id: "child".to_string(),
                    started_at_ms: None,
                },
                child_attachment,
                event_tx.clone(),
                &control,
            )
            .expect("attach the child's view");
        view.show_child_for_test(super::HostedChildFocus {
            parent_thread: parent.clone(),
            parent_event_tx: event_tx.clone(),
            parent_attachment: main_attachment,
            task_id: "child".into(),
            bound_thread_id: child.thread_id().to_owned(),
            child_event_tx: event_tx,
            child_attachment,
            interactive: Some((child.clone(), event_bridge)),
            schedule_run: None,
        });
        control.bind_view(view.clone());
        Self {
            view,
            control,
            events,
            host,
            parent,
            child,
            _home: home,
        }
    }

    pub(crate) fn shutdown(self) {
        self.control.unbind_view();
        drop(self.view.close());
        self.child.shutdown().expect("child thread shutdown");
        self.parent.shutdown().expect("parent thread shutdown");
        self.host.shutdown().expect("host shutdown");
    }

    fn bind_main_controller(&self) {
        let sender = self.view.main_sender();
        self.view.record_controller_binding(
            Some(&self.parent),
            &sender,
            SessionAttachmentId::new(1),
            false,
        );
        if self.control.runtime_thread().is_none() {
            crate::hosted_session::announce_runtime_ready(&self.parent, &sender, &self.control);
        }
        assert_eq!(
            self.control.runtime_thread().unwrap().thread_id(),
            self.parent.thread_id()
        );
    }

    fn enqueue(&self, prompt: impl Into<String>) -> crossbeam_channel::Receiver<TuiEvent> {
        let (sender, events) = crossbeam_channel::unbounded();
        crate::hosted_session::announce_runtime_ready(&self.parent, &sender, &self.control);
        self.parent
            .prompt_queue(orca_runtime::prompt_queue::PromptQueueAction::Add {
                input: orca_runtime::prompt_queue::PromptQueueInput::text(prompt),
            })
            .unwrap();
        events
    }

    fn wait_for<T>(&self, mut find: impl FnMut(super::SurfaceSnapshot) -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(result) = find(super::read_parent_snapshot(&self.parent).unwrap()) {
                return result;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "expected change on main's surface; registry: {:?}",
                self.parent
                    .task_registry()
                    .list()
                    .iter()
                    .map(|task| (&task.description, &task.status, &task.error))
                    .collect::<Vec<_>>()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[test]
fn a_reply_interrupted_during_a_child_visit_is_kept_once_on_return() {
    use orca_core::conversation::CutShort;

    let fixture = ViewOnChild::start();
    let marker = fixture._home.path().join("keep-interrupted-reply");
    let events = fixture.enqueue(format!("mock_stream_release_marker {}", marker.display()));
    let prefix = "Mock release-marker stream started.";
    let deadline = std::time::Instant::now() + super::Duration::from_secs(10);
    let mut live = MainDisplay::new();
    let mut kept = 0;
    let mut completed = 0;
    let completion = loop {
        let event = events.recv_deadline(deadline).unwrap();
        let started = matches!(&event, TuiEvent::SurfaceDelivery(delivery)
            if matches!(&delivery.1, TuiEvent::MessageDelta(text) if text.contains(prefix)));
        live.send(event);
        if started {
            break fixture
                .parent
                .interrupt_active_with_completion()
                .unwrap()
                .unwrap();
        }
    };
    loop {
        let event = events.recv_deadline(deadline).unwrap();
        let (is_kept, is_completion) = match &event {
            TuiEvent::SurfaceDelivery(delivery) => (
                matches!(
                    delivery.1,
                    TuiEvent::AssistantReplyKept(CutShort::Interrupted)
                ),
                delivery.2.is_some()
                    && matches!(&delivery.1, TuiEvent::SessionCompleted { .. }),
            ),
            _ => (false, false),
        };
        let accepted = live.send(event);
        kept += usize::from(is_kept && accepted);
        completed += usize::from(is_completion && accepted);
        if is_completion {
            break;
        }
    }
    completion
        .wait_timeout(super::Duration::from_secs(10))
        .expect("interrupted main settles");
    assert_eq!((kept, completed), (1, 1));
    let mut returned = fresh_state();
    returned.active_session_attachment = Some(SessionAttachmentId::new(2));
    fixture
        .view
        .handle(super::HostedChildAction::Return, &fixture.control);
    for event in fixture.events.try_iter() {
        if let Some(event) =
            crate::attachment_routing::accept_attached_tui_event(&mut returned, event).unwrap()
        {
            returned.update(event);
        }
    }
    for mut state in [live.state, returned, returned_state(&fixture)] {
        let frame = crate::test_support::frame_string(&mut state, 120, 40);
        assert_eq!(state.status, crate::types::AppStatus::Idle, "{frame}");
        assert_eq!(frame.matches(prefix).count(), 1, "{frame}");
        assert_eq!(frame.matches("(interrupted)").count(), 1, "{frame}");
        assert!(
            !frame.contains("Mock release-marker stream completed."),
            "{frame}"
        );
    }
    assert!(
        events.try_iter().all(|event| !matches!(
            event.into_test_payload(),
            TuiEvent::SessionCompleted { .. }
        ))
    );
    fixture.shutdown();
}

pub(super) struct StagedRetry {
    prompt: &'static str,
    started: crossbeam_channel::Sender<()>,
    publish: crossbeam_channel::Receiver<()>,
    finish: crossbeam_channel::Receiver<()>,
}

pub(super) struct RetryControls {
    pub(super) started: crossbeam_channel::Receiver<()>,
    pub(super) publish: crossbeam_channel::Sender<()>,
    pub(super) finish: crossbeam_channel::Sender<()>,
}

impl StagedRetry {
    pub(super) fn new(prompt: &'static str) -> (Self, RetryControls) {
        let (started, observed) = crossbeam_channel::bounded(1);
        let (publish, publishing) = crossbeam_channel::bounded(1);
        let (finish, finishing) = crossbeam_channel::bounded(1);
        (
            Self {
                prompt,
                started,
                publish: publishing,
                finish: finishing,
            },
            RetryControls {
                started: observed,
                publish,
                finish,
            },
        )
    }
}

impl orca_runtime::runtime_host::ThreadOperationExecutor for StagedRetry {
    fn run_turn(
        &self,
        thread: &mut orca_runtime::thread::RuntimeThread,
        request: &orca_runtime::runtime_host::HostedTurnRequest,
        generation: &orca_runtime::runtime_host::GenerationContext,
        events: &mut orca_core::event_schema::EventFactory,
        writer: &mut (dyn std::io::Write + Send),
        cancel: &orca_core::cancel::CancelToken,
    ) -> std::io::Result<orca_runtime::runtime_host::ThreadOperationOutcome> {
        use orca_core::provider_types::{ProviderErrorKind, ProviderRetry, ProviderStep};
        use orca_core::thread_item_projection::ModelResponseIdentity;
        use orca_runtime::runtime_host::RuntimeHost;

        if request.prompt() == self.prompt {
            let timeout = super::Duration::from_secs(10);
            self.started.send(()).unwrap();
            self.publish.recv_timeout(timeout).unwrap();
            request
                .thread_turn_request(generation)
                .provider_response_ingress()
                .unwrap()
                .commit_provider_step(
                    &ModelResponseIdentity::new(request.turn_id().clone()),
                    &ProviderStep::Retry(Some(ProviderRetry {
                        attempt: 1,
                        max_attempts: 3,
                        delay_ms: 30_000,
                        kind: ProviderErrorKind::Transport,
                        reason: "controlled test retry".into(),
                    })),
                )?;
            self.finish.recv_timeout(timeout).unwrap();
        }
        RuntimeHost::default_executor_for_test()
            .run_turn(thread, request, generation, events, writer, cancel)
    }
}

#[test]
fn a_self_started_retry_changes_neither_cursor_nor_lifecycle() {
    let prompt = "retry on a queued main turn";
    let (executor, retry) = StagedRetry::new(prompt);
    let fixture = ViewOnChild::with_host(
        || {
            orca_runtime::runtime_host::RuntimeHost::start_with_executor(std::sync::Arc::new(
                executor,
            ))
            .unwrap()
        },
        |_| {},
    );
    let events = fixture.enqueue(prompt);
    let timeout = super::Duration::from_secs(10);
    retry.started.recv_timeout(timeout).unwrap();
    let mut live = MainDisplay::new();
    let deadline = std::time::Instant::now() + timeout;
    while live.state.status != crate::types::AppStatus::Running {
        live.send(events.recv_deadline(deadline).unwrap());
    }
    let before = super::read_parent_snapshot(&fixture.parent).unwrap();
    let lifecycle = live.state.lifecycle_cursor.as_ref().unwrap().clone();
    retry.publish.send(()).unwrap();
    loop {
        let event = events.recv_deadline(deadline).unwrap();
        let is_retry = matches!(&event, TuiEvent::ProviderRetry(Some(report)) if report.reason == "controlled test retry");
        assert!(
            !matches!(&event, TuiEvent::SurfaceDelivery(delivery) if matches!(delivery.1, TuiEvent::ProviderRetry(_)))
        );
        live.send(event);
        if is_retry {
            break;
        }
    }
    let after = super::read_parent_snapshot(&fixture.parent).unwrap();
    assert_eq!(before.cursor, after.cursor);
    assert!(before.tasks == after.tasks);
    let current = live.state.lifecycle_cursor.as_ref().unwrap();
    assert_eq!(
        (
            &current.owner,
            &current.cursor,
            current.delivered,
            current.live
        ),
        (
            &lifecycle.owner,
            &lifecycle.cursor,
            lifecycle.delivered,
            lifecycle.live
        )
    );
    assert_eq!(live.state.status, crate::types::AppStatus::Running);
    assert!(live.state.provider_retry.is_some());
    retry.finish.send(()).unwrap();
    fixture.wait_for(|snapshot| {
        crate::surface_client::snapshot_operation_is_terminal(&snapshot, &lifecycle.owner)
            .then_some(())
    });
    fixture.shutdown();
}

#[test]
fn queued_text_tool_text_and_terminal_follow_one_cursor() {
    let fixture = ViewOnChild::start();
    let marker = fixture._home.path().join("release-tool");
    let events = fixture.enqueue(format!(
        "mock_stream_tool_release_marker {}",
        serde_json::json!({"marker":marker,"toolPrompt":"task_list"})
    ));
    let mut observed = Vec::new();
    let mut last = 0;
    loop {
        let delivery = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        let (cursor, event) = match delivery {
            TuiEvent::SurfaceDelivery(pair) => (Some(pair.0.next_seq.get()), pair.1),
            other => (None, other),
        };
        let kind = match event {
            TuiEvent::MessageDelta(ref text)
                if text.contains("Mock slow tool stream started.") =>
            {
                std::fs::write(&marker, "").unwrap();
                "prefix"
            }
            TuiEvent::ToolRequested { .. } => "tool",
            TuiEvent::MessageDelta(ref text)
                if text.contains("Mock completed after tool execution.") =>
            {
                "tail"
            }
            TuiEvent::SessionCompleted { .. } => "terminal",
            _ => continue,
        };
        let cursor =
            cursor.unwrap_or_else(|| panic!("{kind} did not come from a committed batch"));
        assert!(cursor >= last);
        last = cursor;
        observed.push(kind);
        if kind == "terminal" {
            break;
        }
    }
    assert_eq!(observed, ["prefix", "tool", "tail", "terminal"]);
    fixture.shutdown();
}

#[test]
fn settings_after_return_target_main_while_the_child_keeps_running() {
    let fixture = ViewOnChild::start();
    fixture.bind_main_controller();
    fixture
        .control
        .bind_hosted_settings_config(std::sync::Arc::new(std::sync::Mutex::new(
            crate::test_support::test_run_config(),
        )));
    let marker = fixture._home.path().join("hold-settings-child");
    let operation = fixture
        .child
        .start_turn(
            orca_runtime::runtime_host::HostedTurnRequest::new(format!(
                "mock_stream_release_marker {}",
                marker.display()
            )),
            std::io::sink(),
        )
        .unwrap();
    fixture
        .view
        .handle(super::HostedChildAction::Return, &fixture.control);
    let encoded = crate::slash_command_actions::encode_confirmed_full_access_intent(None, None);
    let stamped = fixture.control.stamp_settings_action(encoded);
    assert!(fixture.child.is_busy());
    assert!(!fixture.control.try_apply_active_settings(&stamped));
    let queued = crate::hosted_settings::QueuedSettings::decode(&stamped).unwrap();
    assert_eq!(
        queued.thread_id.as_deref(),
        Some(fixture.parent.thread_id())
    );
    assert_eq!(
        fixture.control.runtime_thread().unwrap().thread_id(),
        fixture.parent.thread_id()
    );
    std::fs::write(marker, "").unwrap();
    operation
        .wait_timeout(std::time::Duration::from_secs(5))
        .expect("child finished");
    fixture.shutdown();
}

#[derive(Clone, Copy)]
enum RequestTiming {
    BeforeVisit,
    BeforeControllerBindingCheck,
    AfterControllerBindingCheck,
    Cancelled,
    LegacyTerminal,
}

fn queued_approval(timing: RequestTiming) {
    use crate::attachment_routing::AttachmentRouting;
    let fixture = ViewOnChild::start();
    let parent = SessionAttachmentId::new(1);
    let routing = std::sync::Arc::new(std::sync::Mutex::new(AttachmentRouting::new(parent)));
    let (root, displayed) = crossbeam_channel::unbounded();
    let visit = || {
        AttachmentRouting::switch_attachment(
            &routing,
            &root,
            parent.next(),
            Some(parent),
            false,
        )
    };
    let marker = fixture._home.path().join("ask");
    let witness = fixture._home.path().join("witness.txt");
    std::fs::write(&witness, "before").unwrap();
    let events = fixture.enqueue(format!(
        "mock_stream_tool_release_marker {}",
        serde_json::json!({"marker":marker,"toolPrompt":"edit witness.txt :: before => after"})
    ));
    if !matches!(timing, RequestTiming::BeforeVisit) {
        visit();
    }
    if matches!(timing, RequestTiming::AfterControllerBindingCheck) {
        fixture.bind_main_controller();
    }
    std::fs::write(marker, "").unwrap();
    let request = loop {
        let event = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("request on main's relay");
        if matches!(&event, TuiEvent::SurfaceDelivery(delivery) if matches!(delivery.1, TuiEvent::ApprovalNeeded { .. }))
        {
            break event;
        }
    };
    routing
        .lock()
        .unwrap()
        .route(&root, parent, request.clone());
    let before = displayed.try_iter().collect::<Vec<_>>();
    if matches!(timing, RequestTiming::BeforeVisit) {
        assert!(before.iter().any(|event| matches!(event, TuiEvent::Attached(item) if item.attachment == Some(parent) && matches!(&item.event, TuiEvent::SurfaceDelivery(delivery) if matches!(delivery.1, TuiEvent::ApprovalNeeded { .. })))));
        visit();
        let (projection, conversation) = crate::hosted_session::read_hosted_projection_batch(
            &fixture.child,
            super::HistoryTarget::Conversation,
        )
        .unwrap();
        super::project_hosted_child_attached(
            "child".into(),
            &super::read_parent_snapshot(&fixture.parent).unwrap(),
            projection,
            conversation,
            parent.next(),
            &root,
            None,
        )
        .unwrap();
        let mut entering = fresh_state();
        for event in displayed.try_iter() {
            if let Some(event) =
                crate::attachment_routing::accept_attached_tui_event(&mut entering, event)
                    .unwrap()
            {
                entering.update(event);
            }
        }
        assert_eq!(
            entering.main_behind_child,
            Some(super::SideParentStatus::NeedsApproval)
        );
    } else {
        assert!(before.iter().any(|event| matches!(
            event,
            TuiEvent::SideParentStatusChanged(super::SideParentStatus::NeedsApproval)
        )));
        assert!(!before.iter().any(|event| matches!(event,TuiEvent::Attached(item) if matches!(item.event,TuiEvent::ApprovalNeeded{..}))));
    }
    if matches!(timing, RequestTiming::Cancelled) {
        assert!(fixture.control.interrupt_current().unwrap());
        fixture.wait_for(|snapshot| snapshot.operation_history.iter().any(|operation| matches!(&operation.terminal, Some(record) if matches!(record.terminal, orca_runtime::surface::OperationTerminal::Cancelled { .. }))).then_some(()));
    }
    let mut snapshot = super::snapshot_for_return(&routing, &root, parent, || {
        super::read_parent_snapshot(&fixture.parent)
    })
    .unwrap();
    if matches!(timing, RequestTiming::LegacyTerminal) {
        use orca_runtime::surface::{
            CancelReason, OperationPhase, OperationTerminal, OperationTerminalRecord,
            SurfaceFinalizeIntentId, UnixMillis,
        };
        let mut ended = snapshot.foreground_operation.take().unwrap();
        assert!(
            snapshot
                .interactions
                .iter()
                .any(|request| request.fence.operation_id == ended.operation_id
                    && request.lifecycle
                        == orca_runtime::surface::SurfaceInteractionLifecycle::Requested)
        );
        ended.phase = OperationPhase::Terminal;
        ended.terminal = Some(OperationTerminalRecord {
            operation_id: ended.operation_id.clone(),
            finalize_intent_id: SurfaceFinalizeIntentId::try_from_bytes(
                *ended.operation_id.as_bytes(),
            )
            .unwrap(),
            terminal: OperationTerminal::Cancelled {
                reason: CancelReason::User,
            },
            usage: Default::default(),
            source_diagnostic_digest: None,
            settlement_receipts: vec![],
            completion_proof: Default::default(),
            committed_at: UnixMillis::new(1),
        });
        snapshot.operation_history.push(ended);
    }
    super::project_returned_main(
        &fixture.parent,
        &snapshot,
        parent,
        &root,
        &fixture.control,
        &routing,
    )
    .unwrap();
    AttachmentRouting::release_deferred_parent_events(&routing, &root);
    let displayed_keys = || {
        displayed
            .try_iter()
            .filter_map(|event| match event {
                TuiEvent::Attached(item) => match item.event {
                    TuiEvent::ApprovalNeeded { key, .. } => Some(key),
                    TuiEvent::SurfaceDelivery(delivery) => match delivery.1 {
                        TuiEvent::ApprovalNeeded { key, .. } => Some(key),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let keys = displayed_keys();
    routing
        .lock()
        .unwrap()
        .route(&root, parent, request.clone());
    let repeats = displayed_keys();
    let TuiEvent::SurfaceDelivery(delivery) = &request else {
        unreachable!()
    };
    let key = match &delivery.1 {
        TuiEvent::ApprovalNeeded { key, .. } => key,
        _ => unreachable!(),
    };
    if matches!(timing, RequestTiming::Cancelled) {
        assert!(
            keys.is_empty() && repeats.is_empty(),
            "cancelled request reopened"
        );
        assert_eq!(std::fs::read_to_string(witness).unwrap(), "before");
        fixture.shutdown();
        return;
    }
    assert!(
        fixture
            .control
            .respond_surface_interaction(
                key,
                &crate::protocol::TuiInteractionResponse::Approval(false)
            )
            .unwrap()
    );
    fixture.wait_for(|snapshot| {
        snapshot
            .operation_history
            .iter()
            .any(|operation| operation.terminal.is_some())
            .then_some(())
    });
    assert_eq!(std::fs::read_to_string(witness).unwrap(), "before");
    fixture.shutdown();
    if matches!(timing, RequestTiming::LegacyTerminal) {
        assert!(
            keys.is_empty() && repeats.is_empty(),
            "returned view offered an approval for a terminal operation: {keys:?}"
        );
        return;
    }
    assert_eq!(keys, [key.clone()], "restore, before any redelivery");
    assert!(repeats.is_empty(), "original request delivered again");
}

#[test]
fn queued_approval_before_visit_is_restored() {
    queued_approval(RequestTiming::BeforeVisit);
}
#[test]
fn queued_approval_before_adoption_stays_on_main() {
    queued_approval(RequestTiming::BeforeControllerBindingCheck);
}
#[test]
fn queued_approval_after_adoption_stays_on_main() {
    queued_approval(RequestTiming::AfterControllerBindingCheck);
}

#[test]
fn cancelled_queued_approval_is_not_restored() {
    queued_approval(RequestTiming::Cancelled);
}

#[test]
fn return_ignores_requested_interaction_of_a_terminal_operation() {
    queued_approval(RequestTiming::LegacyTerminal);
}

fn fresh_state() -> crate::types::AppState {
    crate::types::AppState::new(
        crossbeam_channel::unbounded().0,
        "test".into(),
        "mock".into(),
        "/tmp".into(),
    )
}

fn returned_state(fixture: &ViewOnChild) -> crate::types::AppState {
    use crate::attachment_routing::{AttachmentRouting, accept_attached_tui_event};
    let parent = SessionAttachmentId::new(1);
    let routing = std::sync::Arc::new(std::sync::Mutex::new(AttachmentRouting::new(parent)));
    let (root, displayed) = crossbeam_channel::unbounded();
    AttachmentRouting::switch_attachment(&routing, &root, parent.next(), Some(parent), false);
    let snapshot = super::snapshot_for_return(&routing, &root, parent, || {
        super::read_parent_snapshot(&fixture.parent)
    })
    .unwrap();
    super::project_returned_main(
        &fixture.parent,
        &snapshot,
        parent,
        &root,
        &fixture.control,
        &routing,
    )
    .unwrap();
    AttachmentRouting::release_deferred_parent_events(&routing, &root);
    let mut state = fresh_state();
    for event in displayed.try_iter() {
        if let Some(event) = accept_attached_tui_event(&mut state, event).unwrap() {
            state.update(event);
        }
    }
    state
}

#[test]
fn returning_to_main_restores_a_delivery_in_typed_order_and_deduplicates_its_event() {
    use crate::attachment_routing::{AttachmentRouting, accept_attached_tui_event};
    use crate::test_support::{DELIVERY_REPORT_NOTICE, append_saved_delivery, delivery};
    use crate::transcript_state::ChatMessage;
    use orca_runtime::surface::{
        DisplayText, SequenceNumber, SurfaceItem, SurfaceItemId, SurfaceTurnId,
    };

    let fixture = ViewOnChild::start();
    let store = orca_runtime::history::SessionStore::new();
    let path = store
        .load_session(fixture.parent.session_id().unwrap())
        .unwrap()
        .path;
    let mut report = delivery("r1", "Report while visiting a child", Some("Findings"));
    report.surface_seq = Some(10);
    append_saved_delivery(&path, &report, DELIVERY_REPORT_NOTICE);

    let parent = SessionAttachmentId::new(1);
    let routing = std::sync::Arc::new(std::sync::Mutex::new(AttachmentRouting::new(parent)));
    let (root, displayed) = crossbeam_channel::unbounded();
    AttachmentRouting::switch_attachment(&routing, &root, parent.next(), Some(parent), false);
    let mut state = fresh_state();
    for event in displayed.try_iter() {
        if let Some(event) = accept_attached_tui_event(&mut state, event).unwrap() {
            state.update(event);
        }
    }
    routing
        .lock()
        .unwrap()
        .route(&root, parent, TuiEvent::Delivery(report.clone()));
    assert!(displayed.is_empty());
    assert!(!state.delivery_already_visible(&report.id));

    let snapshot = super::snapshot_for_return(&routing, &root, parent, || {
        routing
            .lock()
            .unwrap()
            .route(&root, parent, TuiEvent::Delivery(report.clone()));
        let mut snapshot = super::read_parent_snapshot(&fixture.parent)?;
        let turn_id = SurfaceTurnId::new();
        let earlier = SurfaceItemId::new();
        let later = SurfaceItemId::new();
        snapshot.items = [(&earlier, "earlier reply"), (&later, "later reply")]
            .into_iter()
            .map(|(id, text)| SurfaceItem::AssistantMessage {
                id: id.clone(),
                turn_id: turn_id.clone(),
                text: DisplayText::new(text),
                cut_short: None,
                pinned: false,
            })
            .collect();
        snapshot.transcript_positions = [(&earlier, 9), (&later, 11)]
            .into_iter()
            .map(|(id, seq)| (format!("item:{}", id.as_str()), SequenceNumber::new(seq)))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into();
        Ok(snapshot)
    })
    .unwrap();
    super::project_returned_main(
        &fixture.parent,
        &snapshot,
        parent,
        &root,
        &fixture.control,
        &routing,
    )
    .unwrap();
    AttachmentRouting::release_deferred_parent_events(&routing, &root);
    let later = delivery("r2", "Report after returning", None);
    routing
        .lock()
        .unwrap()
        .route(&root, parent, TuiEvent::Delivery(later));
    for event in displayed.try_iter() {
        if let Some(event) = accept_attached_tui_event(&mut state, event).unwrap() {
            state.update(event);
        }
    }
    let rows = state.transcript.messages.as_slice();
    assert!(
        matches!(rows, [ChatMessage::Assistant(earlier), ChatMessage::Delivery(report), ChatMessage::Assistant(later), ChatMessage::Delivery(after)]
        if earlier == "earlier reply" && report.id == "r1" && later == "later reply" && after.id == "r2"),
        "{rows:?}"
    );
    fixture.shutdown();
}

#[test]
fn queued_tool_committed_during_a_visit_is_rebuilt_in_order() {
    let fixture = ViewOnChild::start();
    let marker = fixture._home.path().join("release-read");
    std::fs::write(fixture._home.path().join("witness.txt"), "before").unwrap();
    let events = fixture.enqueue(format!(
        "mock_stream_tool_release_marker {}",
        serde_json::json!({"marker":marker,"toolPrompt":"read witness.txt","retainText":true})
    ));
    std::fs::write(marker, "").unwrap();
    while !matches!(events.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), TuiEvent::SurfaceDelivery(item) if matches!(item.1, TuiEvent::SessionCompleted { .. }))
    {
    }
    let frame = crate::test_support::frame_string(&mut returned_state(&fixture), 120, 40);
    let (_, after) = frame
        .split_once("Mock slow tool stream started.")
        .expect(&frame);
    let (between, _) = after
        .split_once("Mock completed after tool execution.")
        .expect(&frame);
    assert!(
        between
            .lines()
            .any(|row| row.contains("✓ read") && row.contains("witness.txt")),
        "{frame}"
    );
    assert_eq!(frame.matches("✓ read").count(), 1, "{frame}");
    fixture.shutdown();
}

#[test]
fn a_gap_on_a_running_follow_cancels_its_request_and_ends_the_row() {
    use orca_runtime::{
        history::SessionStore,
        prompt_queue::{PromptQueueAction, PromptQueueInput},
        runtime_host::RuntimeHost,
        surface::{self, InteractionPatch, OperationPatch, SurfaceEvent},
    };
    use std::{
        sync::{Arc, mpsc},
        time::{Duration, Instant},
    };
    let timeout = Duration::from_secs(10);
    let home = crate::test_support::isolate_orca_home();
    let witness = home.path().join("witness.txt");
    std::fs::write(&witness, "before").unwrap();
    let host = RuntimeHost::start_with_subscriber_limit_for_test(32).unwrap();
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(home.path().to_owned());
    config.history_mode = orca_core::config::HistoryMode::Record;
    config.approval_mode = orca_core::approval_types::ApprovalMode::Suggest;
    let thread = host.start_thread(config, "gap during approval").unwrap();
    let (send, follows) = mpsc::channel();
    thread.set_prompt_queue_surface_observer(
        Arc::new(|_: &orca_core::event_schema::EventEnvelope| Ok(())),
        send,
    );
    thread
        .prompt_queue(PromptQueueAction::Add {
            input: PromptQueueInput::text("edit witness.txt :: before => after"),
        })
        .unwrap();
    let follow = follows.recv_timeout(timeout).unwrap();
    let operation = follow.operation.clone();
    let deadline = Instant::now() + timeout;
    let request = loop {
        let snapshot = super::read_parent_snapshot(&thread).unwrap();
        if let Some(request) = snapshot
            .interactions
            .iter()
            .find(|request| request.fence.operation_id == operation)
        {
            break request.interaction_id.clone();
        }
        assert!(Instant::now() < deadline, "no committed approval");
        std::thread::sleep(Duration::from_millis(10));
    };
    let path = SessionStore::new()
        .load_session(thread.thread_id())
        .unwrap()
        .path;
    let baseline = follow.baseline.cursor.clone();
    overflow_delayed_reader(&thread, 32);
    let owner = thread.clone();
    let control = TuiSurfaceTaskControl::isolated_for_test();
    let (sender, events) = crossbeam_channel::unbounded();
    let reader = std::thread::spawn(move || {
        crate::surface_client::follow_queue_operation(follow, &owner, &control, &sender)
    });
    let mut state = fresh_state();
    let mut saw_running = false;
    let mut terminals = Vec::new();
    let limit = Instant::now() + timeout;
    loop {
        let event = match events.recv_deadline(limit) {
            Ok(event) => event,
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                panic!("gapped reader did not end")
            }
        };
        if let TuiEvent::SessionCompleted { status } = &event {
            terminals.push(status.clone());
        }
        state.update(event);
        saw_running |= state.status == crate::types::AppStatus::Running;
    }
    reader.join().unwrap().unwrap();
    let frame = crate::test_support::frame_string(&mut state, 120, 40);
    assert!(saw_running);
    assert_eq!(state.status, crate::types::AppStatus::Idle, "{frame}");
    assert_eq!(
        frame
            .matches("typed TUI subscription gap requires SlowSubscriber")
            .count(),
        1,
        "{frame}"
    );
    assert_eq!(terminals, ["cancelled"]);
    let mut requests = Vec::new();
    let mut cancelled = None;
    let mut terminal = None;
    let ledger = surface::JsonlSurfaceCommitLedger::new(path, baseline);
    for batch in ledger.recover_batches().unwrap().committed {
        for envelope in batch.events.as_slice() {
            match &envelope.event {
                SurfaceEvent::Interaction(InteractionPatch::Requested { interaction })
                    if interaction.fence.operation_id == operation =>
                {
                    requests.push(interaction.interaction_id.clone())
                }
                SurfaceEvent::Interaction(InteractionPatch::Cancelled {
                    interaction_id,
                    reason:
                        surface::InteractionCancelReason::OperationCancelled {
                            reason: surface::CancelReason::User,
                        },
                    ..
                }) if *interaction_id == request => {
                    cancelled = Some(batch.cursor_after.next_seq)
                }
                SurfaceEvent::Interaction(InteractionPatch::RouteChanged {
                    interaction_id,
                    ..
                }) if *interaction_id == request => {
                    panic!("a gapped follow cannot transfer its request")
                }
                SurfaceEvent::Operation(OperationPatch::Terminal { record })
                    if record.operation_id == operation =>
                {
                    assert!(matches!(
                        record.terminal,
                        surface::OperationTerminal::Cancelled {
                            reason: surface::CancelReason::User
                        }
                    ));
                    terminal = Some(batch.cursor_after.next_seq);
                }
                _ => {}
            }
        }
    }
    assert_eq!(requests, [request]);
    assert!(
        cancelled.expect("committed User cancellation") < terminal.expect("committed terminal")
    );
    assert_eq!(std::fs::read_to_string(witness).unwrap(), "before");
    host.shutdown().unwrap();
}

#[test]
fn fix4_shutdown_releases_a_gapped_reader_before_its_worker_finishes() {
    use orca_runtime::{
        prompt_queue::{PromptQueueAction, PromptQueueInput},
        runtime_host::RuntimeHost,
    };
    let timeout = std::time::Duration::from_secs(10);
    let home = crate::test_support::isolate_orca_home();
    let marker = home.path().join("held-after-interrupt");
    let host = RuntimeHost::start_with_subscriber_limit_for_test(32).unwrap();
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(home.path().to_owned());
    config.history_mode = orca_core::config::HistoryMode::Record;
    let thread = host.start_thread(config, "shutdown gap waiter").unwrap();
    let (send, follows) = std::sync::mpsc::channel();
    thread.set_prompt_queue_surface_observer(
        std::sync::Arc::new(|_: &orca_core::event_schema::EventEnvelope| Ok(())),
        send,
    );
    thread
        .prompt_queue(PromptQueueAction::Add {
            input: PromptQueueInput::text(format!(
                "mock_stream_usage_after_cancel_marker {}",
                marker.display()
            )),
        })
        .unwrap();
    let follow = follows.recv_timeout(timeout).unwrap();
    let deadline = std::time::Instant::now() + timeout;
    while !super::read_parent_snapshot(&thread)
        .unwrap()
        .assistant_streams
        .iter()
        .any(|stream| {
            stream
                .text
                .as_str()
                .contains("Mock usage-after-cancel stream started.")
        })
    {
        assert!(std::time::Instant::now() < deadline, "worker not streaming");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    overflow_delayed_reader(&thread, 32);
    let control = TuiSurfaceTaskControl::isolated_for_test();
    let observer = control.clone();
    let (sender, events) = crossbeam_channel::unbounded();
    let (finished, done) = crossbeam_channel::bounded(1);
    let worker = std::thread::spawn(move || {
        finished
            .send(crate::surface_client::follow_queue_operation(
                follow, &thread, &observer, &sender,
            ))
            .unwrap()
    });
    while !matches!(events.recv_timeout(timeout).unwrap(), TuiEvent::Error(_)) {}
    control.shutdown();
    let before_release = done.recv_timeout(std::time::Duration::from_secs(1));
    std::fs::write(marker, "").unwrap();
    worker.join().unwrap();
    host.shutdown().unwrap();
    before_release
        .expect("gap waiter ignored shutdown")
        .unwrap();
}

#[test]
fn fix4_refused_gap_interrupt_reports_one_error_and_ends_the_row() {
    refused_gap_interrupt(false);
}

#[test]
fn fix5_refused_gap_delivers_one_owned_diagnostic_and_failed_close() {
    refused_gap_interrupt(true);
}

fn refused_gap_interrupt(routed: bool) {
    use orca_runtime::{
        history::SessionStore,
        prompt_queue::{PromptQueueAction, PromptQueueInput},
        runtime_host::RuntimeHost,
    };
    let timeout = std::time::Duration::from_secs(10);
    let home = crate::test_support::isolate_orca_home();
    let marker = home.path().join("release-refused-turn");
    let host = RuntimeHost::start_with_subscriber_limit_for_test(32).unwrap();
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(home.path().to_owned());
    config.history_mode = orca_core::config::HistoryMode::Record;
    let thread = host.start_thread(config, "refused gap interrupt").unwrap();
    let (send, follows) = std::sync::mpsc::channel();
    thread.set_prompt_queue_surface_observer(
        std::sync::Arc::new(|_: &orca_core::event_schema::EventEnvelope| Ok(())),
        send,
    );
    thread
        .prompt_queue(PromptQueueAction::Add {
            input: PromptQueueInput::text(format!(
                "mock_stream_release_marker {}",
                marker.display()
            )),
        })
        .unwrap();
    let follow = follows.recv_timeout(timeout).unwrap();
    let operation = follow.operation.clone();
    let path = SessionStore::new()
        .load_session(thread.thread_id())
        .unwrap()
        .path;
    let baseline = follow.baseline.cursor.clone();
    overflow_delayed_reader(&thread, 32);
    let deadline = std::time::Instant::now() + timeout;
    while !super::read_parent_snapshot(&thread)
        .unwrap()
        .assistant_streams
        .iter()
        .any(|stream| {
            stream.fence.operation_id == operation
                && stream.text.as_str() == "Mock release-marker stream started."
        })
    {
        assert!(
            std::time::Instant::now() < deadline,
            "mock stream start never committed"
        );
        std::thread::yield_now();
    }
    let held = path.with_extension("held");
    std::fs::rename(&path, &held).unwrap();
    std::fs::create_dir(&path).unwrap();
    let control = TuiSurfaceTaskControl::isolated_for_test();
    let (display, events) = crossbeam_channel::unbounded();
    let main = SessionAttachmentId::new(1);
    if routed {
        control.bind_view(HostedView::new(
            host.handle(),
            display.clone(),
            std::sync::Arc::new(std::sync::Mutex::new(
                crate::attachment_routing::AttachmentRouting::new(main),
            )),
            display.clone(),
            main,
        ));
    }
    let result =
        crate::surface_client::follow_queue_operation(follow, &thread, &control, &display);
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(held, &path).unwrap();
    std::fs::write(marker, "").unwrap();
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(terminal) = super::read_parent_snapshot(&thread)
            .unwrap()
            .operation_history
            .into_iter()
            .find(|entry| entry.operation_id == operation)
            .and_then(|entry| entry.terminal)
        {
            assert!(
                matches!(
                    terminal.terminal,
                    orca_runtime::surface::OperationTerminal::Succeeded { .. }
                ),
                "refused interrupt must not stop worker: {:?}",
                terminal.terminal
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "worker never completed"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    host.shutdown().unwrap();
    result.expect("the reader must not report a second error to its dispatcher");
    let shown: Vec<_> = events.try_iter().collect();
    if routed {
        let mut gate = MainDisplay::new();
        let limit = baseline.next_seq.get() + 32;
        let overflow_head =
            orca_runtime::surface::JsonlSurfaceCommitLedger::new(path, baseline)
                .recover_batches()
                .unwrap()
                .committed
                .into_iter()
                .find(|batch| batch.cursor_after.next_seq.get() > limit)
                .unwrap()
                .cursor_after
                .clone();
        let mut diagnostic_cursor = None;
        let mut ended = false;
        for event in shown {
            let mut must_pass = false;
            if let TuiEvent::SurfaceDelivery(delivery) = &event {
                match &delivery.1 {
                    TuiEvent::Diagnostic(diagnostic) => {
                        must_pass = true;
                        assert!(
                            diagnostic
                                .detail()
                                .contains("typed TUI subscription gap requires SlowSubscriber")
                        );
                        assert_eq!(delivery.2.as_ref(), Some(&operation));
                        assert_eq!(delivery.0, overflow_head);
                        assert!(diagnostic_cursor.replace(delivery.0.clone()).is_none());
                    }
                    TuiEvent::SessionCompleted { status } => {
                        must_pass = true;
                        assert_eq!(delivery.2.as_ref(), Some(&operation));
                        assert_eq!(Some(&delivery.0), diagnostic_cursor.as_ref());
                        assert_eq!(status, "failed");
                        assert!(!ended);
                        ended = true;
                    }
                    _ => {}
                }
            }
            let accepted = gate.send(event);
            assert!(!must_pass || accepted);
        }
        assert!(ended);
        assert_eq!(gate.state.status, crate::types::AppStatus::Idle);
        assert_eq!(
            gate.state
                .transcript
                .messages
                .iter()
                .filter(|row| matches!(
                    row,
                    crate::transcript_state::ChatMessage::Diagnostic(_)
                ))
                .count(),
            1
        );
        return;
    }
    assert_eq!(
        shown
            .iter()
            .filter(|event| matches!(event, TuiEvent::Error(_)))
            .count(),
        1
    );
    assert!(
        matches!(shown.last(),Some(TuiEvent::SessionCompleted{status}) if status=="failed")
    );
    let mut state = fresh_state();
    for event in shown {
        state.update(event);
    }
    assert_eq!(state.status, crate::types::AppStatus::Idle);
    assert_eq!(
        state
            .transcript
            .messages
            .iter()
            .filter(|message| matches!(
                message,
                crate::transcript_state::ChatMessage::Diagnostic(_)
            ))
            .count(),
        1
    );
}

fn overflow_delayed_reader(
    thread: &orca_runtime::runtime_host::RuntimeThreadHandle,
    capacity: u64,
) {
    use orca_runtime::surface::{DisplayText, SessionMetadataPatch};
    let mut revision = super::read_parent_snapshot(thread)
        .unwrap()
        .thread
        .metadata_revision;
    for index in 0..=capacity {
        revision = crate::surface_client::update_session_metadata(
            &thread.typed_surface(),
            revision,
            SessionMetadataPatch::SetTitle {
                title: DisplayText::new(format!("gap {index}")),
            },
        )
        .unwrap()
        .metadata_revision;
    }
}

#[test]
fn fix5_foregrounded_p_finalizes_once_after_backgrounding_p_then_q() {
    let fixture = ViewOnChild::start();
    let mut shown = MainDisplay::new();
    let (first, release_p) = background_turn(&fixture, &mut shown, "p");
    let (_, release_q) = background_turn(&fixture, &mut shown, "q");
    assert_eq!(shown.state.status, crate::types::AppStatus::Idle);
    let owner = fixture.parent.typed_surface();
    let control = fixture.control.clone();
    let (sender, events) = crossbeam_channel::unbounded();
    let task = first.task_id.unwrap();
    let worker = std::thread::spawn(move || {
        crate::surface_client::foreground_task(&owner, task.as_str(), &control, &sender)
    });
    assert!(
        fixture
            .control
            .wait_for_surface_active(std::time::Duration::from_secs(10))
    );
    std::fs::write(release_p, "").unwrap();
    worker.join().unwrap().unwrap();
    let mut finalized = 0;
    for event in events.try_iter() {
        let payload = event.clone().into_test_payload();
        assert!(!matches!(
            payload,
            TuiEvent::TurnStarted { .. } | TuiEvent::RuntimeTurnStarted { .. }
        ));
        let terminal = matches!(&event,TuiEvent::SurfaceDelivery(item) if item.2.as_ref()==Some(&first.operation_id) && matches!(&item.1,TuiEvent::SessionCompleted {status} if status=="success"));
        let previous = shown.state.last_completed_at;
        let accepted = shown.send(event);
        if terminal && accepted {
            assert_ne!(shown.state.last_completed_at, previous);
            assert!(shown.state.transcript.assistant_stream_tail.is_none());
            finalized += 1;
        }
    }
    std::fs::write(release_q, "").unwrap();
    fixture.shutdown();
    assert_eq!(finalized, 1, "P must pass both lifecycle gates");
    assert_eq!(shown.state.status, crate::types::AppStatus::Idle);
}

struct MainDisplay {
    route: std::sync::Arc<std::sync::Mutex<crate::attachment_routing::AttachmentRouting>>,
    state: crate::types::AppState,
}

impl MainDisplay {
    fn new() -> Self {
        let main = SessionAttachmentId::new(1);
        let mut state = fresh_state();
        state.active_session_attachment = Some(main);
        Self {
            route: std::sync::Arc::new(std::sync::Mutex::new(
                crate::attachment_routing::AttachmentRouting::new(main),
            )),
            state,
        }
    }

    fn send(&mut self, event: TuiEvent) -> bool {
        let (sender, events) = crossbeam_channel::unbounded();
        self.route
            .lock()
            .unwrap()
            .route(&sender, SessionAttachmentId::new(1), event);
        self.apply(events)
    }

    fn apply(&mut self, events: crossbeam_channel::Receiver<TuiEvent>) -> bool {
        let mut accepted = false;
        for event in events.try_iter() {
            if let Some(event) =
                crate::attachment_routing::accept_attached_tui_event(&mut self.state, event)
                    .unwrap()
            {
                self.state.update(event);
                accepted = true;
            }
        }
        accepted
    }

    fn reproject(&mut self, fixture: &ViewOnChild, snapshot: &super::SurfaceSnapshot) {
        let (sender, events) = crossbeam_channel::unbounded();
        let main = SessionAttachmentId::new(1);
        crate::attachment_routing::AttachmentRouting::switch_attachment_deferred(
            &self.route,
            &sender,
            main,
            Some(main),
        );
        super::project_returned_main(
            &fixture.parent,
            snapshot,
            main,
            &sender,
            &fixture.control,
            &self.route,
        )
        .unwrap();
        crate::attachment_routing::AttachmentRouting::release_deferred_parent_events(
            &self.route,
            &sender,
        );
        self.apply(events);
    }
}

fn background_turn(
    fixture: &ViewOnChild,
    shown: &mut MainDisplay,
    label: &str,
) -> (
    orca_runtime::surface::SurfaceBackgroundOperation,
    std::path::PathBuf,
) {
    background_turn_after(fixture, shown, label, false)
}

fn background_turn_after(
    fixture: &ViewOnChild,
    shown: &mut MainDisplay,
    label: &str,
    reproject: bool,
) -> (
    orca_runtime::surface::SurfaceBackgroundOperation,
    std::path::PathBuf,
) {
    let release = fixture._home.path().join(label);
    let prompt = format!("mock_stream_release_marker {}", release.display());
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(fixture._home.path().to_owned());
    let owner = fixture.parent.typed_surface();
    let control = fixture.control.clone();
    let (sender, events) = crossbeam_channel::unbounded();
    let worker = std::thread::spawn(move || {
        crate::surface_client::run(
            &owner,
            orca_runtime::runtime_host::HostedTurnRequest::new(prompt),
            config,
            &control,
            &sender,
        )
    });
    let mut started_owner = None;
    let id = loop {
        let event = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        if let TuiEvent::SurfaceDelivery(delivery) = &event
            && matches!(delivery.1, TuiEvent::TurnStarted { .. })
        {
            started_owner = delivery.2.clone();
        }
        let streamed = matches!(event.clone().into_test_payload(), TuiEvent::MessageDelta(_));
        shown.send(event);
        if streamed && let Some(owner) = started_owner.take() {
            break owner;
        }
    };
    let baseline = reproject.then(|| {
        use orca_runtime::surface::{NonEmptyVec, RuntimeSettingsPatch};
        let effort = super::read_parent_snapshot(&fixture.parent)
            .unwrap()
            .settings
            .effective
            .reasoning_effort;
        crate::surface_client::update_settings(
            &fixture.parent.typed_surface(),
            NonEmptyVec::try_new(vec![RuntimeSettingsPatch::SetReasoning { effort }]).unwrap(),
        )
        .unwrap();
        let snapshot = super::read_parent_snapshot(&fixture.parent).unwrap();
        shown.reproject(fixture, &snapshot);
        assert!(shown.state.lifecycle_cursor.as_ref().unwrap().live);
        snapshot.cursor.next_seq
    });
    let (actions, received) = crossbeam_channel::unbounded();
    crate::running_actions::handle_running_shortcut(
        crate::shortcuts::RunningShortcut::BackgroundCurrentTurn,
        &mut shown.state,
        &actions,
    );
    assert!(matches!(
        received.recv().unwrap(),
        crate::protocol::UserAction::BackgroundCurrentTurn
    ));
    assert!(fixture.control.request_background_current());
    assert!(
        matches!(worker.join().unwrap().unwrap(),crate::hosted_runtime::TuiHostedOperationOutcome::Turn{status} if status=="backgrounded")
    );
    let mut released = None;
    for event in events.try_iter() {
        if let TuiEvent::SurfaceDelivery(delivery) = &event
            && matches!(delivery.1, TuiEvent::OperationReleased)
        {
            released = Some(delivery.0.next_seq);
        }
        shown.send(event);
    }
    if let Some(head) = baseline {
        assert!(released.unwrap() < head);
    }
    let background = super::read_parent_snapshot(&fixture.parent)
        .unwrap()
        .background_operations
        .into_iter()
        .find(|op| op.operation_id == id)
        .unwrap();
    (background, release)
}

#[test]
fn fix5_typed_transferred_settles_the_foreground_request() {
    use orca_runtime::surface::*;
    let fixture = ViewOnChild::start();
    let (background, marker) =
        background_turn(&fixture, &mut MainDisplay::new(), "transfer-fence");
    let interaction_id =
        SurfaceInteractionId::try_from_bytes(*uuid::Uuid::now_v7().as_bytes()).unwrap();
    let key = format!("{interaction_id:?}");
    let patch = InteractionPatch::Transferred {
        interaction_id,
        expected_revision: InteractionRevision::try_new(1).unwrap(),
        next_revision: InteractionRevision::try_new(2).unwrap(),
        background_fence: background.fence.clone(),
        route: SurfaceInteractionRoute::Unassigned {
            epoch: ResponseRouteEpoch::try_new(2).unwrap(),
        },
    };
    let settlement = crate::surface_client::forwarded_transfer_for_test(
        &background,
        patch,
        &fixture.control,
    );
    std::fs::write(marker, "").unwrap();
    fixture.shutdown();
    crate::attachment_routing::tests::assert_settlement_releases(&key, settlement);
}

#[test]
fn fix5_cancelled_compact_after_background_p_takes_typing() {
    compact_after_background(true, false);
}

#[test]
fn fix6_cancelled_compact_after_reprojected_handoff_takes_typing() {
    compact_after_background(true, true);
}

#[test]
fn fix6_successful_compact_after_reprojected_handoff_ends_idle() {
    compact_after_background(false, true);
}

fn compact_after_background(cancelled: bool, reproject: bool) {
    use orca_runtime::runtime_host::{RuntimeHost, ThreadOperationExecutor};
    struct HoldCompact;
    impl ThreadOperationExecutor for HoldCompact {
        fn run_turn(
            &self,
            thread: &mut orca_runtime::thread::RuntimeThread,
            request: &orca_runtime::runtime_host::HostedTurnRequest,
            generation: &orca_runtime::runtime_host::GenerationContext,
            events: &mut orca_core::event_schema::EventFactory,
            writer: &mut (dyn std::io::Write + Send),
            cancel: &orca_core::cancel::CancelToken,
        ) -> std::io::Result<orca_runtime::runtime_host::ThreadOperationOutcome> {
            if request.operation_kind()
                == &orca_runtime::runtime_host::HostedOperationKind::ManualCompaction
            {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while !cancel.is_cancelled() {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            RuntimeHost::default_executor_for_test()
                .run_turn(thread, request, generation, events, writer, cancel)
        }
    }
    let fixture = if cancelled {
        ViewOnChild::with_host(
            || RuntimeHost::start_with_executor(std::sync::Arc::new(HoldCompact)).unwrap(),
            |_| {},
        )
    } else {
        ViewOnChild::start()
    };
    let mut shown = MainDisplay::new();
    let (first, release) = background_turn_after(&fixture, &mut shown, "finish-p", reproject);
    std::fs::write(release, "").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !crate::surface_client::snapshot_operation_is_terminal(
        &super::read_parent_snapshot(&fixture.parent).unwrap(),
        &first.operation_id,
    ) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let thread = fixture.parent.typed_surface();
    let control = fixture.control.clone();
    let (sender, events) = crossbeam_channel::unbounded();
    let worker = std::thread::spawn(move || {
        crate::surface_client::manual_compact(&thread, &control, &sender)
    });
    loop {
        let event = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        shown.send(event);
        if shown.state.status == crate::types::AppStatus::Compacting {
            break;
        }
    }
    if cancelled {
        assert!(fixture.control.interrupt_current().unwrap());
    }
    worker.join().unwrap().unwrap();
    let mut accepted = false;
    let mut compacted = false;
    for event in events.try_iter() {
        let terminal = matches!(&event,TuiEvent::SurfaceDelivery(item) if item.2.is_some() && matches!(&item.1,TuiEvent::SessionCompleted{status} if status== if cancelled {"cancelled"} else {"success"}));
        let completion = matches!(&event,TuiEvent::SurfaceDelivery(item) if item.2.is_some() && matches!(item.1,TuiEvent::Compacted{..}));
        let delivered = shown.send(event);
        compacted |= completion && delivered;
        accepted |= terminal && delivered;
    }
    fixture.shutdown();
    assert!(accepted, "the /compact terminal must pass both gates");
    if !cancelled {
        assert!(compacted, "owned Compacted was not accepted");
    }
    crate::status_key_actions::tests::assert_idle_takes_typing(&mut shown.state);
}

#[test]
fn fix6_return_after_follow_projection_error_accepts_a_startless_terminal() {
    use orca_runtime::prompt_queue::{PromptQueueAction, PromptQueueInput};
    let fixture = ViewOnChild::start();
    let marker = fixture._home.path().join("orphan");
    let (sender, follows) = std::sync::mpsc::channel();
    fixture.parent.set_prompt_queue_surface_observer(
        std::sync::Arc::new(|_: &orca_core::event_schema::EventEnvelope| Ok(())),
        sender,
    );
    fixture
        .parent
        .prompt_queue(PromptQueueAction::Add {
            input: PromptQueueInput::text(format!(
                "mock_stream_release_marker {}",
                marker.display()
            )),
        })
        .unwrap();
    let mut follow = follows
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    std::sync::Arc::make_mut(&mut follow.baseline.snapshot)
        .cursor
        .next_seq = orca_runtime::surface::SequenceNumber::new(1000);
    let (output, _events) = crossbeam_channel::unbounded();
    let err = crate::surface_client::follow_queue_operation(
        follow,
        &fixture.parent,
        &fixture.control,
        &output,
    )
    .unwrap_err();
    assert!(err.to_string().contains("CursorGap"), "{err}");
    let snapshot = fixture.wait_for(|snapshot| {
        (!snapshot.assistant_streams.is_empty() && snapshot.foreground_operation.is_some())
            .then_some(snapshot)
    });
    let mut shown = MainDisplay::new();
    shown.reproject(&fixture, &snapshot);
    std::fs::write(marker, "").unwrap();
    fixture.shutdown();
    let mut cursor = snapshot.cursor;
    cursor.next_seq = orca_runtime::surface::SequenceNumber::new(cursor.next_seq.get() + 1);
    let other = orca_runtime::surface::SurfaceOperationId::try_from_bytes(
        *uuid::Uuid::now_v7().as_bytes(),
    )
    .unwrap();
    assert!(
        !shown.state.lifecycle_cursor.as_ref().unwrap().live,
        "reprojection revived the absent reader"
    );
    assert!(
        shown.send(
            TuiEvent::SessionCompleted {
                status: "success".into()
            }
            .at_operation_cursor(true, &cursor, &other)
        )
    );
}

#[test]
fn fix6_closing_side_restores_mains_approval_turn_and_reply_once() {
    use crate::hosted_side::{HostedSideAction, handle_hosted_side_action};
    let fixture = ViewOnChild::start();
    let mut shown = MainDisplay::new();
    let main = SessionAttachmentId::new(1);
    let (root, displayed) = crossbeam_channel::unbounded();
    let mut attachment = main;
    let mut thread = Some(fixture.parent.clone());
    let mut sender = root.clone();
    let mut side = None;
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(fixture._home.path().to_owned());
    let config = std::sync::Arc::new(std::sync::Mutex::new(config));
    let routing = shown.route.clone();
    let mut action = |action| {
        handle_hosted_side_action(
            action,
            &mut thread,
            &mut side,
            &fixture.host.handle(),
            &config,
            &Default::default(),
            &root,
            &mut sender,
            &mut attachment,
            &routing,
            &fixture.control,
            &Default::default(),
        )
    };
    action(HostedSideAction::Start { prompt: None });
    shown.apply(displayed.clone());
    let witness = fixture._home.path().join("witness.txt");
    std::fs::write(&witness, "before").unwrap();
    let marker = fixture._home.path().join("side-approval");
    let events = fixture.enqueue(format!("mock_stream_tool_release_marker {}",serde_json::json!({"marker":marker,"toolPrompt":"edit witness.txt :: before => after","retainText":true})));
    std::fs::write(marker, "").unwrap();
    let request = loop {
        let event = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        routing.lock().unwrap().route(&root, main, event.clone());
        if matches!(&event,TuiEvent::SurfaceDelivery(item) if matches!(item.1,TuiEvent::ApprovalNeeded{..}))
        {
            break event;
        }
    };
    shown.apply(displayed.clone());
    let snapshot = super::read_parent_snapshot(&fixture.parent).unwrap();
    let turn = snapshot
        .foreground_operation
        .unwrap()
        .generations
        .last()
        .unwrap()
        .logical_turn_id
        .to_string();
    action(HostedSideAction::Close);
    routing.lock().unwrap().route(&root, main, request);
    let mut approvals = 0;
    for event in displayed.try_iter() {
        if let Some(event) =
            crate::attachment_routing::accept_attached_tui_event(&mut shown.state, event)
                .unwrap()
        {
            approvals += usize::from(matches!(event, TuiEvent::ApprovalNeeded { .. }));
            shown.state.update(event);
        }
    }
    assert_eq!(approvals, 1);
    assert_eq!(shown.state.status, crate::types::AppStatus::WaitingApproval);
    assert_eq!(shown.state.runtime_turn_id.as_deref(), Some(turn.as_str()));
    let key = shown
        .state
        .approval_dialog
        .as_ref()
        .unwrap()
        .interaction
        .clone()
        .unwrap();
    let prefix = "Mock slow tool stream started.";
    assert_eq!(
        format!("{:?}", shown.state.transcript.messages)
            .matches(prefix)
            .count(),
        1
    );
    assert!(
        fixture
            .control
            .respond_surface_interaction(
                &key,
                &crate::protocol::TuiInteractionResponse::Approval(false)
            )
            .unwrap()
    );
    fixture.wait_for(|snapshot| {
        snapshot
            .operation_history
            .iter()
            .any(|op| op.terminal.is_some())
            .then_some(())
    });
    assert_eq!(std::fs::read_to_string(witness).unwrap(), "before");
    fixture.shutdown();
}

#[test]
fn fix5_drain_error_releases_its_owner_for_a_startless_terminal() {
    let fixture = ViewOnChild::start();
    let marker = fixture._home.path().join("fail-drain");
    let path = orca_runtime::history::SessionStore::new()
        .load_session(fixture.parent.thread_id())
        .unwrap()
        .path;
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(fixture._home.path().to_owned());
    let owner = fixture.parent.typed_surface();
    let control = fixture.control.clone();
    let (sender, events) = crossbeam_channel::unbounded();
    let prompt = format!("mock_stream_release_marker {}", marker.display());
    let worker = std::thread::spawn(move || {
        crate::surface_client::run(
            &owner,
            orca_runtime::runtime_host::HostedTurnRequest::new(prompt),
            config,
            &control,
            &sender,
        )
    });
    let mut shown = MainDisplay::new();
    loop {
        let event = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        let prefix = matches!(event.clone().into_test_payload(), TuiEvent::MessageDelta(_));
        shown.send(event);
        if prefix {
            break;
        }
    }
    assert_eq!(shown.state.status, crate::types::AppStatus::Running);
    orca_runtime::surface::JsonlSurfaceCommitLedger::inject_terminal_append_failure_once(path);
    std::fs::write(marker, "").unwrap();
    assert!(
        worker
            .join()
            .unwrap()
            .err()
            .expect("failed drain")
            .to_string()
            .contains("requires recovery")
    );
    for event in events.try_iter() {
        shown.send(event);
    }
    assert!(shown.state.last_completed_at.is_none());
    let cursor = super::read_parent_snapshot(&fixture.parent).unwrap().cursor;
    let other = orca_runtime::surface::SurfaceOperationId::try_from_bytes(
        *uuid::Uuid::now_v7().as_bytes(),
    )
    .unwrap();
    fixture.control.unbind_view();
    drop(fixture.view.close());
    fixture.child.shutdown().unwrap();
    assert!(fixture.parent.shutdown().is_err());
    assert!(fixture.host.shutdown().is_err());
    assert!(
        shown.send(
            TuiEvent::SessionCompleted {
                status: "success".into()
            }
            .at_operation_cursor(true, &cursor, &other)
        )
    );
    assert!(shown.state.last_completed_at.is_some());
}

#[test]
fn fix4_foregrounded_live_turn_ends_without_another_start() {
    use crate::surface_client::{foreground_task, run};
    use orca_runtime::runtime_host::HostedTurnRequest;
    use orca_runtime::surface::SurfaceOperationId;
    use std::time::Duration;
    let fixture = ViewOnChild::start();
    let marker = fixture._home.path().join("foreground-release");
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(fixture._home.path().to_owned());
    let owner = fixture.parent.typed_surface();
    let control = fixture.control.clone();
    let (sender, visible) = crossbeam_channel::unbounded();
    let prompt = format!("mock_stream_release_marker {}", marker.display());
    let worker = std::thread::spawn(move || {
        run(
            &owner,
            HostedTurnRequest::new(prompt),
            config,
            &control,
            &sender,
        )
    });
    let timeout = Duration::from_secs(10);
    while !matches!(
        visible.recv_timeout(timeout).unwrap().into_test_payload(),
        TuiEvent::MessageDelta(_)
    ) {}
    assert!(fixture.control.request_background_current());
    assert!(
        matches!(worker.join().unwrap().unwrap(), crate::hosted_runtime::TuiHostedOperationOutcome::Turn {status} if status=="backgrounded")
    );
    let snapshot = super::read_parent_snapshot(&fixture.parent).unwrap();
    let task = snapshot.background_operations[0]
        .task_id
        .as_ref()
        .unwrap()
        .as_str()
        .to_owned();
    let previous =
        SurfaceOperationId::try_from_bytes(*uuid::Uuid::now_v7().as_bytes()).unwrap();
    let mut state = fresh_state();
    state.update(
        TuiEvent::TurnStarted {
            turn: 1,
            task: None,
            started_at_ms: None,
        }
        .at_operation_cursor(true, &snapshot.cursor, &previous),
    );
    state.update(
        TuiEvent::SessionCompleted {
            status: "success".into(),
        }
        .at_operation_cursor(true, &snapshot.cursor, &previous),
    );
    state.set_status(crate::types::AppStatus::Running);
    let owner = fixture.parent.typed_surface();
    let control = fixture.control.clone();
    let (sender, events) = crossbeam_channel::unbounded();
    let foreground =
        std::thread::spawn(move || foreground_task(&owner, &task, &control, &sender));
    assert!(fixture.control.wait_for_surface_active(timeout));
    std::fs::write(marker, "").unwrap();
    foreground.join().unwrap().unwrap();
    let mut ended = false;
    for event in events.try_iter() {
        if let TuiEvent::SurfaceDelivery(item) = &event {
            assert!(!matches!(
                item.1,
                TuiEvent::TurnStarted { .. } | TuiEvent::RuntimeTurnStarted { .. }
            ));
            ended |= item.2.is_some()
                && matches!(&item.1,TuiEvent::SessionCompleted{status} if status=="success");
        }
        state.update(event);
    }
    fixture.shutdown();
    assert!(ended);
    assert_eq!(state.status, crate::types::AppStatus::Idle);
}

#[test]
fn a_delayed_gapped_queue_reader_does_not_block_the_next_follow() {
    delayed_reader_does_not_block_the_next_follow(true, false);
}

#[test]
fn fix4_delayed_healthy_reader_delivers_everything_after_the_second_finishes() {
    delayed_reader_does_not_block_the_next_follow(false, false);
}

#[test]
fn fix5_gap_read_failure_keeps_the_successful_receipt() {
    delayed_reader_does_not_block_the_next_follow(true, true);
}

fn delayed_reader_does_not_block_the_next_follow(gap: bool, fail_read: bool) {
    use orca_runtime::{
        prompt_queue::{PromptQueueAction, PromptQueueInput},
        runtime_host::RuntimeHost,
    };
    use std::{
        sync::{Arc, mpsc},
        time::Duration,
    };
    let timeout = Duration::from_secs(10);
    let home = crate::test_support::isolate_orca_home();
    let host = RuntimeHost::start_with_subscriber_limit_for_test(64).unwrap();
    let mut config = crate::test_support::test_run_config();
    config.history_mode = orca_core::config::HistoryMode::Record;
    config.cwd = Some(home.path().to_owned());
    let thread = host.start_thread(config, "two follows").unwrap();
    let (send, follows) = mpsc::channel();
    thread.set_prompt_queue_surface_observer(
        Arc::new(|_: &orca_core::event_schema::EventEnvelope| Ok(())),
        send,
    );
    let (start, started) = mpsc::channel();
    let (release, gate) = crossbeam_channel::bounded(1);
    let (finish, finished) = mpsc::channel();
    let (display, events) = crossbeam_channel::unbounded();
    let ordinal = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let owner = thread.clone();
    let control = TuiSurfaceTaskControl::isolated_for_test();
    let dispatcher = std::thread::spawn(move || {
        crate::hosted_session::dispatch_queue_follows(
            follows,
            move |follow| {
                let index = ordinal.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if index == 0 {
                    start.send(follow.operation.clone()).unwrap();
                    gate.recv_timeout(timeout).expect("release first reader");
                }
                crate::surface_client::follow_queue_operation_with_read(
                    follow,
                    &owner,
                    &control,
                    &display,
                    |thread| {
                        if fail_read && index == 0 {
                            Err(std::io::Error::other("final snapshot unavailable"))
                        } else {
                            crate::surface_client::read_snapshot(thread)
                        }
                    },
                )
                .unwrap();
                finish.send(index).unwrap();
            },
            &crossbeam_channel::unbounded().0,
        );
    });
    let add = |prompt: &str| {
        thread
            .prompt_queue(PromptQueueAction::Add {
                input: PromptQueueInput::text(prompt),
            })
            .unwrap()
    };
    let marker = home.path().join("finish-first");
    add(&format!("mock_stream_release_marker {}", marker.display()));
    let first = started.recv_timeout(timeout).unwrap();
    if gap {
        overflow_delayed_reader(&thread, 64);
    }
    std::fs::write(marker, "").unwrap();
    let deadline = std::time::Instant::now() + timeout;
    while !crate::surface_client::snapshot_operation_is_terminal(
        &super::read_parent_snapshot(&thread).unwrap(),
        &first,
    ) {
        assert!(
            std::time::Instant::now() < deadline,
            "first operation did not end"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    add("mock_stream_delay_ms 1");
    let shown = || {
        let batch = events.try_iter().collect::<Vec<_>>();
        let terminals = batch
            .iter()
            .filter(
                |event| matches!(event,TuiEvent::SessionCompleted{status} if status=="success"),
            )
            .count();
        let text: String = batch
            .iter()
            .filter_map(|event| match event {
                TuiEvent::MessageDelta(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let gaps = batch.iter().filter(|event| matches!(event, TuiEvent::Error(message) if message == "typed TUI subscription gap requires SlowSubscriber")).count();
        if fail_read && gaps == 1 {
            assert_eq!(batch.iter().filter(|event|matches!(event,TuiEvent::Error(message) if message.contains("final snapshot unavailable"))).count(),1);
            assert!(!batch.iter().any(
                |event| matches!(event,TuiEvent::SessionCompleted {status} if status=="failed")
            ));
        }
        (terminals, text, gaps)
    };
    let index = finished
        .recv_timeout(timeout)
        .expect("second terminal while first reader held");
    let (terminals, second_text, gaps) = shown();
    assert_eq!((index, terminals, gaps), (1, 1, 0));
    assert_eq!(
        second_text,
        "Mock slow stream started.Mock slow stream completed."
    );
    release.send(()).unwrap();
    let index = finished
        .recv_timeout(timeout)
        .expect("first reader finishes after release");
    let (terminals, text, gaps) = shown();
    assert_eq!((index, terminals, gaps), (0, 1, usize::from(gap)));
    if !gap {
        assert_eq!(
            text,
            "Mock release-marker stream started.Mock release-marker stream completed."
        );
    }
    assert_eq!(
        text.matches("Mock release-marker stream completed.")
            .count(),
        usize::from(!fail_read),
        "{text}"
    );
    host.shutdown().unwrap();
    dispatcher.join().unwrap();
}

#[test]
fn queued_terminal_append_failure_ends_the_live_and_returned_row_until_cold_resume() {
    use orca_runtime::{
        history::SessionStore,
        prompt_queue::{PromptQueueAction, PromptQueueInput},
        runtime_host::RuntimeHost,
        surface::{JsonlSurfaceCommitLedger, OperationPhase},
    };
    let fixture = ViewOnChild::start();
    let id = fixture.parent.thread_id().to_owned();
    let path = SessionStore::new().load_session(&id).unwrap().path;
    let marker = fixture._home.path().join("fail-terminal");
    let events = fixture.enqueue(format!("mock_stream_release_marker {}", marker.display()));
    let mut state = fresh_state();
    loop {
        let event = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        let opened = matches!(&event, TuiEvent::SurfaceDelivery(item) if matches!(item.1,TuiEvent::MessageDelta(_)));
        state.update(event);
        if opened {
            break;
        }
    }
    assert_eq!(state.status, crate::types::AppStatus::Running);
    JsonlSurfaceCommitLedger::inject_terminal_append_failure_once(path);
    let second = "held behind recovery";
    fixture
        .parent
        .prompt_queue(PromptQueueAction::Add {
            input: PromptQueueInput::text(second),
        })
        .unwrap();
    std::fs::write(marker, "").unwrap();
    loop {
        let event = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert!(
            !matches!(&event,TuiEvent::SurfaceDelivery(item) if matches!(item.1, TuiEvent::SessionCompleted{ .. }))
        );
        let failed = matches!(&event, TuiEvent::SurfaceDelivery(item) if matches!(&item.1,TuiEvent::TerminalRecoveryNeeded(message) if message=="typed TUI terminal commit requires recovery"));
        state.update(event);
        if failed {
            break;
        }
    }
    for mut shown in [state, returned_state(&fixture)] {
        let frame = crate::test_support::frame_string(&mut shown, 120, 40);
        assert_eq!(shown.status, crate::types::AppStatus::Idle, "{frame}");
        assert_eq!(frame.matches("requires recovery").count(), 1, "{frame}");
    }
    let snapshot = super::read_parent_snapshot(&fixture.parent).unwrap();
    let failed = snapshot.foreground_operation.unwrap();
    assert!(
        matches!(failed.phase, OperationPhase::Finalizing { .. }) && failed.terminal.is_none()
    );
    let queue = fixture
        .parent
        .prompt_queue(PromptQueueAction::List)
        .unwrap();
    assert!(queue.items.iter().any(|item| item.input.text == second));
    assert!(
        !queue
            .running_item()
            .is_some_and(|item| item.input.text == second)
    );
    fixture.control.unbind_view();
    drop(fixture.view.close());
    fixture.child.shutdown().unwrap();
    assert!(fixture.parent.shutdown().is_err());
    assert!(fixture.host.shutdown().is_err());
    drop((fixture.parent, fixture.child, fixture.view, fixture.control));
    let host = RuntimeHost::start().unwrap();
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(fixture._home.path().to_owned());
    config.history_mode = orca_core::config::HistoryMode::Resume(id);
    let resumed = host.start_thread(config, "cold resume").unwrap();
    assert!(
        super::read_parent_snapshot(&resumed)
            .unwrap()
            .operation_history
            .iter()
            .any(|op| op.operation_id == failed.operation_id && op.terminal.is_some())
    );
    let control = TuiSurfaceTaskControl::isolated_for_test();
    let (sender, visible) = crossbeam_channel::unbounded();
    crate::hosted_session::announce_runtime_ready(&resumed, &sender, &control);
    let fresh = "fresh queued message after recovery";
    let queue = resumed
        .prompt_queue(PromptQueueAction::Add {
            input: PromptQueueInput::text(fresh),
        })
        .unwrap();
    let fresh_turn = queue
        .items
        .iter()
        .find(|item| item.input.text == fresh)
        .unwrap()
        .client_user_message_id
        .turn_id();
    if queue.paused {
        resumed
            .prompt_queue(PromptQueueAction::Start {
                expected_revision: queue.revision,
            })
            .unwrap();
    }
    while !matches!(visible.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), TuiEvent::RuntimeTurnStarted {turn_id, ..} if turn_id == fresh_turn.as_str())
    {
    }
    while !matches!(visible.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), TuiEvent::SessionCompleted {status} if status=="success")
    {
    }
    host.shutdown().unwrap();
}

#[test]
fn another_attachment_cannot_background_a_live_followed_turn() {
    use orca_runtime::surface::{
        AttachResult, BackgroundTarget, FreshAttachRequest, SurfaceAttachmentRole,
        SurfaceCapability, SurfaceClientCommandError, SurfaceRequestId,
    };
    let fixture = ViewOnChild::start();
    let marker = fixture._home.path().join("finish-provider");
    let events = fixture.enqueue(format!("mock_stream_release_marker {}", marker.display()));
    let next = || {
        events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    };
    while !matches!(next(),TuiEvent::SurfaceDelivery(item) if matches!(&item.1,TuiEvent::MessageDelta(text) if text.contains("started")))
    {
    }
    let surface = fixture.parent.surface();
    let AttachResult::FreshAttached { attachment } = surface.attach_fresh(FreshAttachRequest {
        request_id: SurfaceRequestId::new(),
        role: SurfaceAttachmentRole::Tui,
        requested_capabilities: [
            SurfaceCapability::ReadSnapshot,
            SurfaceCapability::ControlBoundOperation,
        ]
        .into(),
        interaction_capabilities: Default::default(),
    }) else {
        panic!("control attachment")
    };
    let fence = attachment
        .baseline
        .snapshot
        .foreground_operation
        .as_ref()
        .unwrap()
        .generations
        .last()
        .unwrap()
        .fence
        .clone();
    assert!(matches!(
        attachment.client.transfer_background(
            SurfaceRequestId::new(),
            BackgroundTarget::ActiveGeneration {
                fence: fence.clone()
            }
        ),
        Err(SurfaceClientCommandError::RuntimeUnavailable)
    ));
    let snapshot = super::read_parent_snapshot(&fixture.parent).unwrap();
    assert_eq!(
        snapshot.foreground_operation.unwrap().operation_id,
        fence.operation_id
    );
    assert!(snapshot.background_operations.is_empty());
    super::detach_child_surface(&surface, &attachment.client);
    std::fs::write(marker, "").unwrap();
    while !matches!(next(), TuiEvent::SurfaceDelivery(item) if matches!(&item.1,TuiEvent::SessionCompleted{status} if status=="success"))
    {
    }
    fixture.shutdown();
}

#[test]
fn failed_queued_turn_is_shown_once_after_return() {
    use crate::attachment_routing::{AttachmentRouting, accept_attached_tui_event};
    let fixture = ViewOnChild::start();
    let parent = SessionAttachmentId::new(1);
    let routing = std::sync::Arc::new(std::sync::Mutex::new(AttachmentRouting::new(parent)));
    let (root, displayed) = crossbeam_channel::unbounded();
    AttachmentRouting::switch_attachment(&routing, &root, parent.next(), Some(parent), false);
    let events = fixture.enqueue("mock_stream_closed_always queued-failure");
    let mut diagnostic = None;
    let mut start = None;
    loop {
        let event = events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        let terminal = matches!(&event,TuiEvent::SurfaceDelivery(item) if matches!(&item.1,TuiEvent::SessionCompleted{..}));
        if matches!(&event,TuiEvent::SurfaceDelivery(item) if matches!(item.1,TuiEvent::RuntimeTurnStarted{..}))
        {
            start = Some(event.clone());
        }
        if matches!(&event,TuiEvent::SurfaceDelivery(item) if matches!(item.1,TuiEvent::Diagnostic(_)))
        {
            diagnostic = Some(event.clone());
        }
        routing.lock().unwrap().route(&root, parent, event);
        if terminal {
            break;
        }
    }
    let diagnostic = diagnostic.expect("committed terminal diagnostic");
    let title = match &diagnostic {
        TuiEvent::SurfaceDelivery(item) => match &item.1 {
            TuiEvent::Diagnostic(diagnostic) => diagnostic.title(),
            _ => unreachable!(),
        },
        _ => unreachable!(),
    };
    let snapshot = super::snapshot_for_return(&routing, &root, parent, || {
        super::read_parent_snapshot(&fixture.parent)
    })
    .unwrap();
    super::project_returned_main(
        &fixture.parent,
        &snapshot,
        parent,
        &root,
        &fixture.control,
        &routing,
    )
    .unwrap();
    AttachmentRouting::release_deferred_parent_events(&routing, &root);
    routing.lock().unwrap().route(&root, parent, diagnostic);
    routing
        .lock()
        .unwrap()
        .route(&root, parent, start.expect("committed logical start"));
    let (actions, _) = crossbeam_channel::unbounded();
    let mut state =
        crate::types::AppState::new(actions, "test".into(), "mock".into(), "/tmp".into());
    for event in displayed.try_iter() {
        if let Ok(Some(event)) = accept_attached_tui_event(&mut state, event) {
            state.update(event);
        }
    }
    let frame = crate::test_support::frame_string(&mut state, 120, 40);
    assert_eq!(frame.matches(title).count(), 1, "{frame}");
    assert_eq!(state.status, crate::types::AppStatus::Idle);
    fixture.shutdown();
}

fn self_started_main(shutdown: bool) {
    use orca_runtime::surface::{CancelReason, OperationTerminal};
    let fixture = ViewOnChild::start();
    let events = fixture.enqueue("mock_stream_delay_ms 30000");
    let running = fixture.wait_for(|snapshot| {
        (!snapshot.assistant_streams.is_empty())
            .then_some(snapshot.foreground_operation)?
            .filter(|op| op.terminal.is_none())
    });
    fixture.bind_main_controller();
    assert!(!fixture.child.is_busy());
    if shutdown {
        fixture.control.shutdown();
    } else {
        let (send, actions) = crossbeam_channel::unbounded();
        let mut state = crate::types::AppState::new(
            send.clone(),
            "test".into(),
            "mock".into(),
            "/tmp".into(),
        );
        state.update(TuiEvent::ChildFocusChanged {
            task_id: Some("child".into()),
        });
        let main = SessionAttachmentId::new(1);
        let routing = std::sync::Arc::new(std::sync::Mutex::new(
            crate::attachment_routing::AttachmentRouting::new(main),
        ));
        let (root, display) = crossbeam_channel::unbounded();
        crate::attachment_routing::AttachmentRouting::switch_attachment(
            &routing,
            &root,
            SessionAttachmentId::new(2),
            Some(main),
            false,
        );
        while state.main_behind_child != Some(crate::types::SideParentStatus::Running) {
            let event = events
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            routing.lock().unwrap().route(&root, main, event);
            for event in display.try_iter() {
                if let TuiEvent::SideParentStatusChanged(_) = event {
                    state.update(event);
                }
            }
        }
        assert!(
            crate::test_support::frame_string(&mut state, 120, 40).contains("Main is running")
        );
        crate::global_actions::handle_global_shortcut(
            crate::shortcuts::GlobalShortcut::Cancel,
            &mut state,
            &send,
            || Ok(()),
        )
        .unwrap();
        assert!(matches!(
            actions.try_recv(),
            Ok(crate::protocol::UserAction::Interrupt)
        ));
        assert!(state.last_ctrl_c.is_none());
        assert!(fixture.control.interrupt_current().unwrap());
    }
    let terminal_for_turn = |snapshot: super::SurfaceSnapshot| {
        snapshot
            .operation_history
            .into_iter()
            .chain(snapshot.foreground_operation)
            .find(|op| op.operation_id == running.operation_id)?
            .terminal
    };
    let terminal = if shutdown {
        terminal_for_turn(super::read_parent_snapshot(&fixture.parent).unwrap())
            .expect("shutdown returns after the queued turn ends")
    } else {
        fixture.wait_for(terminal_for_turn)
    };
    assert_eq!(
        terminal.terminal,
        OperationTerminal::Cancelled {
            reason: CancelReason::User
        }
    );
    assert!(fixture.parent.is_available());
    fixture.shutdown();
}

#[test]
fn ctrl_c_in_an_agents_view_interrupts_a_running_main() {
    self_started_main(false);
}

#[test]
fn shutdown_ends_a_turn_main_started_by_itself() {
    self_started_main(true);
}

#[test]
fn a_transcript_read_from_an_agents_view_asks_mains_thread() {
    use crate::protocol::{TaskTranscriptRequest, TaskTranscriptResult};
    let fixture = ViewOnChild::configured(|config| {
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto
    });
    let _events = fixture.enqueue("subagent async say hello");
    let request = fixture.wait_for(|snapshot| {
        let task = snapshot.tasks.iter().find(|task| {
            task.task_type == orca_runtime::surface::SurfaceTaskType::Subagent
                && task.status == orca_runtime::surface::SurfaceTaskStatus::Completed
        })?;
        Some(TaskTranscriptRequest {
            task_id: task.task_id.as_str().to_string(),
            expected_revision: task.revision.get(),
        })
    });
    assert!(
        matches!(crate::surface_client::read_task_transcript(&fixture.parent.typed_surface(), &request), TaskTranscriptResult::Found(record) if !record.items.is_empty())
    );
    fixture.bind_main_controller();
    let result = fixture.control.read_task_transcript(&request);
    fixture.shutdown();
    assert!(
        matches!(&result, Some(TaskTranscriptResult::Found(record)) if record.task_id.as_str() == request.task_id && !record.items.is_empty()),
        "{result:?}"
    );
}

#[test]
fn main_lookup_stays_on_main_during_a_visit_and_after_return() {
    let fixture = ViewOnChild::start();
    fixture.bind_main_controller();
    assert_eq!(
        fixture.control.main_runtime().unwrap().thread_id(),
        fixture.parent.thread_id()
    );
    fixture
        .view
        .handle(super::HostedChildAction::Return, &fixture.control);
    assert_eq!(
        fixture.control.runtime_thread().unwrap().thread_id(),
        fixture.parent.thread_id()
    );
    let owner = fixture.control.main_runtime().unwrap();
    assert_eq!(owner.thread_id(), fixture.parent.thread_id());
    fixture.shutdown();
}

#[test]
fn a_stop_from_an_agents_view_reaches_mains_task() {
    use orca_runtime::surface::{SurfaceTaskStatus, SurfaceTaskType};
    let fixture = ViewOnChild::configured(|config| {
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto
    });
    let _events = fixture.enqueue("subagent async mock_stream_delay_ms 30000");
    let task = fixture.wait_for(|snapshot| {
        snapshot.tasks.into_iter().find(|task| {
            task.task_type == SurfaceTaskType::Subagent
                && task.status == SurfaceTaskStatus::Running
        })
    });
    fixture.bind_main_controller();
    let (sender, screen) = crossbeam_channel::unbounded();
    let (actions, source) = crossbeam_channel::unbounded();
    let (_dispatcher, _backlog) = crate::action_dispatcher::TuiActionDispatcher::spawn(
        source,
        sender,
        fixture.control.clone(),
        4,
        4,
    )
    .unwrap();
    actions
        .send(crate::protocol::UserAction::stop_task(
            task.task_id.as_str().into(),
        ))
        .unwrap();
    let projection = loop {
        match fixture
            .events
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
        {
            TuiEvent::SurfaceProjectionSynced(projection)
                if projection
                    .workflow_tasks
                    .iter()
                    .any(|row| row.id == task.task_id.as_str()) =>
            {
                break projection;
            }
            TuiEvent::Notice(text) => panic!("stop notice went to main: {text}"),
            _ => (),
        }
    };
    let label = crate::background_tasks::task_notice_label(
        &projection.workflow_tasks,
        task.task_id.as_str(),
    );
    assert!(
        matches!(screen.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), TuiEvent::Notice(text) if text==format!("Stopping {label}."))
    );
    assert!(
        !screen
            .try_iter()
            .any(|event| matches!(event, TuiEvent::SurfaceProjectionSynced(_)))
    );
    fixture.wait_for(|snapshot| {
        snapshot.tasks.into_iter().find(|row| {
            row.task_id == task.task_id
                && matches!(
                    row.status,
                    SurfaceTaskStatus::Stopped | SurfaceTaskStatus::Cancelled
                )
        })
    });
    actions
        .send(crate::protocol::UserAction::stop_task(
            task.task_id.as_str().into(),
        ))
        .unwrap();
    let notice = screen
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        matches!(notice,TuiEvent::Notice(ref text) if text==&format!("{label} had already finished.")),
        "{notice:?}"
    );
    fixture.shutdown();
}

#[test]
fn mcp_from_an_agents_view_lists_mains_servers() {
    let fixture = ViewOnChild::configured(|config| {
        config
            .mcp_servers
            .push(orca_core::mcp_types::McpServerConfig {
                name: "archive".into(),
                command: Some("never-launched".into()),
                disabled: true,
                ..Default::default()
            })
    });
    fixture.bind_main_controller();
    let Some(crate::prestart_mcp::McpServers::Thread(thread)) = fixture.control.mcp_servers()
    else {
        panic!("no thread")
    };
    let names: Vec<_> = super::read_parent_snapshot(&thread)
        .unwrap()
        .mcp_catalog
        .servers
        .iter()
        .map(|server| server.name.as_str().to_owned())
        .collect();
    fixture.shutdown();
    assert_eq!(names, ["archive"]);
}

#[test]
fn failed_return_keeps_the_child_panel_and_scroll() {
    let fixture = ViewOnChild::start();
    let mut state = fresh_state();
    state.update(TuiEvent::ChildFocusChanged {
        task_id: Some("child".into()),
    });
    state.update(TuiEvent::ConversationReprojected {
        agent_lines: Default::default(),
        messages: (0..40)
            .map(|row| {
                crate::transcript_state::ChatMessage::Assistant(format!("Child row {row}"))
            })
            .collect(),
        plan: None,
    });
    crate::test_support::frame_string(&mut state, 100, 30);
    assert!(state.viewport.scroll_offset > 3);
    state.scroll_up(3);
    let offset = state.viewport.scroll_offset;
    state.show_agents();

    fixture.parent.shutdown().unwrap();
    fixture
        .view
        .handle(super::HostedChildAction::Return, &fixture.control);

    let events: Vec<_> = fixture
        .events
        .try_iter()
        .map(TuiEvent::into_test_payload)
        .collect();
    assert!(events.iter().any(|event| matches!(event, TuiEvent::OperationRejected(message) if message.starts_with("failed to return to parent conversation:"))));
    assert!(!events.iter().any(|event| matches!(
        event,
        TuiEvent::ReturnedMainProjection(..) | TuiEvent::ChildFocusChanged { .. }
    )));
    for event in events {
        state.update(event);
    }
    let (child, _, attachment) = fixture.view.visible_binding(
        Some(fixture.parent.clone()),
        &fixture.view.main_sender(),
        SessionAttachmentId::new(1),
    );
    assert_eq!(attachment, SessionAttachmentId::new(2));
    assert_eq!(child.unwrap().thread_id(), fixture.child.thread_id());
    assert_eq!(state.conversation_target().task_id(), Some("child"));
    assert_eq!(state.panel_mode, crate::types::PanelMode::Agents);
    assert_eq!(state.viewport.scroll_offset, offset);
    assert!(!state.viewport.auto_scroll);

    fixture.control.unbind_view();
    drop(fixture.view.close());
    fixture.host.shutdown().unwrap();
}
