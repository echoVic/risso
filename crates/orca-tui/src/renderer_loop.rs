use std::cell::Cell;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel as mpsc;
use crossterm::event::Event;
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui_textarea::TextArea;

use orca_core::config::RunConfig;
use orca_runtime::history::SessionTranscript;

use crate::bridge;
use crate::console::{ConsoleLayout, DetailsTab};
use crate::frame_scheduler::IterationEvent;
use crate::input_event_actions::{BatchedInputEvent, coalesce_input_events_with_offsets};
use crate::insert_escape::flush_expired_insert_escape;
use crate::protocol::UserAction;
use crate::renderer_event_router::RendererIterationEventRouter;
use crate::renderer_frame::RendererFrameOwner;
use crate::renderer_input_wake::RendererInputWakeOwner;
use crate::renderer_interaction_acks::RendererInteractionAckOwner;
use crate::renderer_runtime::RendererRuntimeEventOwner;
use crate::renderer_runtime_inbox::RendererRuntimeInboxOwner;
use crate::slash_command_actions::begins_with_untyped_slash;
use crate::slash_menu_actions::update_slash_menu;
use crate::terminal_presentation::TerminalPresentation;
use crate::theme::Theme;
use crate::types::{AppState, AppStatus, BlockingLayer};
use crate::untyped_memory::InputBefore;
use crate::vim::VimState;

pub(crate) struct RendererLoopOwner<'a, 'text> {
    frame: RendererFrameOwner,
    max_runtime_events: usize,
    input_wake: &'a RendererInputWakeOwner,
    interaction_acks: &'a RendererInteractionAckOwner,
    runtime_inbox: &'a RendererRuntimeInboxOwner,
    runtime: &'a mut RendererRuntimeEventOwner,
    state: &'a mut AppState,
    config: &'a mut RunConfig,
    shared_config: &'a Arc<Mutex<RunConfig>>,
    action_tx: &'a mpsc::Sender<UserAction>,
    pending_workflow_notifications: &'a bridge::PendingWorkflowNotifications,
    preloaded_transcript: &'a Arc<Mutex<Option<SessionTranscript>>>,
    textarea: &'a mut TextArea<'text>,
    vim_state: &'a mut VimState,
    theme: &'a Theme,
    presentation: &'a mut TerminalPresentation,
    initial_prompt: &'a Option<String>,
    workspace_root: &'a Path,
}

impl<'a, 'text> RendererLoopOwner<'a, 'text> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        initial_draw_at: Instant,
        frame_interval: Duration,
        animation_interval: Duration,
        max_runtime_events: usize,
        input_wake: &'a RendererInputWakeOwner,
        interaction_acks: &'a RendererInteractionAckOwner,
        runtime_inbox: &'a RendererRuntimeInboxOwner,
        runtime: &'a mut RendererRuntimeEventOwner,
        state: &'a mut AppState,
        config: &'a mut RunConfig,
        shared_config: &'a Arc<Mutex<RunConfig>>,
        action_tx: &'a mpsc::Sender<UserAction>,
        pending_workflow_notifications: &'a bridge::PendingWorkflowNotifications,
        preloaded_transcript: &'a Arc<Mutex<Option<SessionTranscript>>>,
        textarea: &'a mut TextArea<'text>,
        vim_state: &'a mut VimState,
        theme: &'a Theme,
        presentation: &'a mut TerminalPresentation,
        initial_prompt: &'a Option<String>,
        workspace_root: &'a Path,
    ) -> Self {
        Self {
            frame: RendererFrameOwner::new(initial_draw_at, frame_interval, animation_interval),
            max_runtime_events,
            input_wake,
            interaction_acks,
            runtime_inbox,
            runtime,
            state,
            config,
            shared_config,
            action_tx,
            pending_workflow_notifications,
            preloaded_transcript,
            textarea,
            vim_state,
            theme,
            presentation,
            initial_prompt,
            workspace_root,
        }
    }

    pub(crate) fn run<B, ClearTerminal, CopyClipboard, WritePending>(
        self,
        terminal: &mut Terminal<B>,
        mut clear_terminal: ClearTerminal,
        mut copy_clipboard: CopyClipboard,
        mut write_pending: WritePending,
    ) -> io::Result<i32>
    where
        B: Backend,
        B::Error: std::error::Error + Send + Sync + 'static,
        ClearTerminal: FnMut(&mut Terminal<B>) -> io::Result<()>,
        CopyClipboard: FnMut(&str),
        WritePending: FnMut(&mut Terminal<B>, &mut TerminalPresentation, AppStatus),
    {
        let Self {
            mut frame,
            max_runtime_events,
            input_wake,
            interaction_acks,
            runtime_inbox,
            runtime,
            state,
            config,
            shared_config,
            action_tx,
            pending_workflow_notifications,
            preloaded_transcript,
            textarea,
            vim_state,
            theme,
            presentation,
            initial_prompt,
            workspace_root,
        } = self;

        let mut deferred_input = Vec::new();
        loop {
            let now = Instant::now();
            if state.command_surface.is_none()
                && state.confirm.is_none()
                && flush_expired_insert_escape(now, vim_state, textarea, state, config)
            {
                frame.mark_dirty();
            }
            if runtime
                .replay_deferred_image_paste(state, config, action_tx, textarea, vim_state, theme)
            {
                frame.mark_dirty();
            }
            if crate::idle_submit_actions::release_stale_turn_hold(now, state, action_tx) {
                frame.mark_dirty();
            }
            let poll_timeout = frame.prepare_iteration(now, state, presentation);

            let mut raw_input = if deferred_input.is_empty() {
                input_wake.receive(poll_timeout, || frame.resume(terminal, presentation))?
            } else {
                std::mem::take(&mut deferred_input)
            };

            if interaction_acks.drain(state, textarea, vim_state, theme) {
                frame.mark_dirty();
            }

            let input_events =
                coalesce_input_events_with_offsets(raw_input.iter().cloned(), 3, |x, y| {
                    let position = ratatui::layout::Position::new(x, y);
                    [
                        state.viewport.stack_area,
                        state.viewport.transcript_area,
                        state.painted_surface_area,
                        state
                            .console
                            .as_ref()
                            .and_then(|console| console.preview.area),
                        state
                            .console
                            .as_ref()
                            .and_then(|console| console.threads_area),
                        state
                            .console
                            .as_ref()
                            .and_then(|console| console.details_area),
                    ]
                    .map(|area| area.is_some_and(|area| area.contains(position)))
                });
            let layer_before_input = state.blocking_layer();
            let barrier = Cell::new(None);
            let iteration = frame.run_iteration(
                input_events
                    .into_iter()
                    .take_while(|_| barrier.get().is_none()),
                runtime_inbox.pending(),
                usize::MAX,
                max_runtime_events,
                Instant::now,
                |event| {
                    let mut replaced = None;
                    let (event, offset, resize) = match event {
                        IterationEvent::Input((offset, input)) => {
                            let resize =
                                matches!(input, BatchedInputEvent::Event(Event::Resize(..)));
                            // What text the person puts in replaces: their
                            // selection, else nothing at their cursor.
                            if puts_text_in(&input, vim_state) {
                                replaced =
                                    Some(crate::composer_textarea::textarea_typing_range(textarea));
                            }
                            (IterationEvent::Input(input), Some(offset), resize)
                        }
                        IterationEvent::Runtime(event) => {
                            (IterationEvent::Runtime(event), None, false)
                        }
                    };
                    let before = offset.map(|_| input_placement(state));
                    let input_before = offset
                        .map(|_| InputBefore::read(&state.mention_bindings, textarea, vim_state));
                    let exit = RendererIterationEventRouter::new(
                        runtime,
                        state,
                        config,
                        shared_config,
                        action_tx,
                        pending_workflow_notifications,
                        preloaded_transcript,
                        textarea,
                        vim_state,
                        theme,
                        presentation,
                        initial_prompt,
                    )
                    .route(event, Instant::now(), || clear_terminal(terminal))?;
                    // Each input event's edit is its own: what the person did
                    // not type moves with it as it would one key at a time,
                    // not with all of a batch's edits read as one.
                    if let Some(input_before) = input_before {
                        let untyped_slash =
                            |state: &AppState| begins_with_untyped_slash(&state.mention_bindings);
                        let was_untyped = untyped_slash(state);
                        state.untyped_memory.after_event(
                            &mut state.mention_bindings,
                            input_before,
                            replaced,
                            textarea,
                            vim_state,
                        );
                        // The event read the command menu before this.
                        if untyped_slash(state) != was_untyped {
                            update_slash_menu(textarea, state, config);
                        }
                    }
                    if let Some(offset) = offset
                        && (resize
                            || state.review_editor.is_some()
                            || before != Some(input_placement(state)))
                    {
                        barrier.set(Some(offset));
                    }
                    Ok::<_, io::Error>(exit)
                },
            )?;
            if let Some(offset) = barrier.get() {
                deferred_input = raw_input.split_off(offset);
                let layer = state.blocking_layer();
                if layer != layer_before_input
                    && matches!(
                        layer,
                        Some(BlockingLayer::Confirm | BlockingLayer::FullAccess)
                    )
                {
                    // A new confirmation only accepts input read after its first frame.
                    deferred_input.retain(|event| {
                        matches!(
                            event,
                            Event::Resize(..) | Event::FocusGained | Event::FocusLost
                        )
                    });
                }
            }
            if let Some((editor, origin)) = state.review_editor.take() {
                deferred_input.clear();
                let result = input_wake.run_editor(editor);
                match origin {
                    crate::types::EditorOrigin::Review => {
                        crate::console::review::editor_finished(state, result)
                    }
                    crate::types::EditorOrigin::Memory(name) => {
                        crate::surfaces::memory::editor_finished(state, &name, result)
                    }
                }
                frame.resume(terminal, presentation)?;
            }
            runtime.sync_composer(
                config,
                config.cwd.as_deref().unwrap_or(workspace_root),
                state,
                textarea,
                Instant::now(),
            );
            if let Some(code) = iteration.exit_code {
                return Ok(code);
            }
            frame.present_iteration(
                terminal,
                presentation,
                state,
                textarea,
                theme,
                if barrier.get().is_some() {
                    Some(Instant::now())
                } else {
                    iteration.draw_at
                },
                |text| copy_clipboard(text),
                |terminal, presentation, status| {
                    write_pending(terminal, presentation, status);
                },
            )?;
        }
    }
}

#[derive(PartialEq, Eq)]
struct InputPlacement {
    layout: ConsoleLayout,
    layer: Option<crate::types::BlockingLayer>,
    painted_surface: bool,
    details_overlay: bool,
    details_tab: Option<DetailsTab>,
    preview: Option<u64>,
}

fn input_placement(state: &AppState) -> InputPlacement {
    let layout = state.console_layout();
    let console = state.console.as_ref();
    InputPlacement {
        layout,
        layer: state.blocking_layer(),
        painted_surface: state.surface_geometry.is_some(),
        details_overlay: state.details_overlay_visible(),
        details_tab: console
            .filter(|console| {
                console.details_area.is_some() && !crate::ui::command_surface_visible(state)
            })
            .map(|console| console.details_tab),
        preview: console.and_then(|console| console.preview.identity()),
    }
}

/// Whether `input` is the person putting text in the input: a paste, or a
/// character typed where typing puts it in, not a shortcut or a command of
/// vim's.
fn puts_text_in(input: &BatchedInputEvent, vim_state: &VimState) -> bool {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    match input {
        BatchedInputEvent::Event(Event::Paste(_)) => true,
        BatchedInputEvent::Event(Event::Key(key)) => {
            let key = crate::composer_input_actions::normalize_windows_altgr_key(*key);
            key.kind != KeyEventKind::Release
                && matches!(key.code, KeyCode::Char(_))
                && key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
                && (!vim_state.enabled || vim_state.mode == crate::vim::VimMode::Insert)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::io;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crossbeam_channel as mpsc;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui_textarea::TextArea;

    use orca_core::config::ThemeName;
    use orca_runtime::history::SessionTranscript;

    use super::RendererLoopOwner;
    use crate::bridge;
    use crate::channels::{TUI_EVENT_CAPACITY, TuiEventSender, tui_event_channel};
    use crate::input_runtime::InputControl;
    use crate::mention_search_manager::MentionSearchManager;
    use crate::protocol::{TuiEvent, UserAction};
    use crate::renderer_input_wake::RendererInputWakeOwner;
    use crate::renderer_interaction_acks::RendererInteractionAckOwner;
    use crate::renderer_runtime::RendererRuntimeEventOwner;
    use crate::renderer_runtime_inbox::RendererRuntimeInboxOwner;
    use crate::terminal_presentation::{TerminalPresentation, TerminalPresentationProfile};
    use crate::terminal_session::TerminalInputReceivers;
    use crate::test_support::test_run_config;
    use crate::theme::Theme;
    use crate::transcript_state::ChatMessage;
    use crate::types::AppState;
    use crate::vim::VimState;

    struct Fixture {
        _root: tempfile::TempDir,
        workspace_root: PathBuf,
        state: AppState,
        config: orca_core::config::RunConfig,
        shared_config: Arc<Mutex<orca_core::config::RunConfig>>,
        action_tx: mpsc::Sender<UserAction>,
        action_rx: mpsc::Receiver<UserAction>,
        pending_workflow_notifications: bridge::PendingWorkflowNotifications,
        preloaded: Arc<Mutex<Option<SessionTranscript>>>,
        textarea: TextArea<'static>,
        vim: VimState,
        theme: Theme,
        presentation: TerminalPresentation,
        initial_prompt: Option<String>,
        input_wake: RendererInputWakeOwner,
        input_tx: mpsc::Sender<Event>,
        _focus_tx: mpsc::Sender<Event>,
        control_tx: mpsc::Sender<InputControl>,
        runtime_tx: TuiEventSender,
        runtime_inbox: RendererRuntimeInboxOwner,
        interaction_acks: RendererInteractionAckOwner,
        runtime: RendererRuntimeEventOwner,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().expect("renderer loop root");
            let workspace_root = root.path().to_path_buf();
            let mut config = test_run_config();
            config.cwd = Some(workspace_root.clone());
            let shared_config = Arc::new(Mutex::new(config.clone()));
            let (action_tx, action_rx) = mpsc::unbounded();
            let (input_tx, input_rx) = mpsc::bounded(8);
            let (focus_tx, focus_rx) = mpsc::bounded(8);
            let (control_tx, control_rx) = mpsc::bounded(8);
            let input_wake = RendererInputWakeOwner::new(
                TerminalInputReceivers::from_parts_for_test(input_rx, focus_rx, control_rx),
                64,
            );
            let (runtime_tx, runtime_rx) = tui_event_channel();
            let runtime_inbox = RendererRuntimeInboxOwner::new(runtime_rx);
            let (_ack_tx, ack_rx) = mpsc::unbounded();
            let interaction_acks = RendererInteractionAckOwner::new(ack_rx);
            let (mention_event_tx, _mention_event_rx) = mpsc::unbounded();
            let runtime = RendererRuntimeEventOwner::new(
                MentionSearchManager::new(workspace_root.clone(), mention_event_tx),
                None,
            );
            Self {
                state: AppState::new(
                    action_tx.clone(),
                    "test".to_string(),
                    "mock".to_string(),
                    workspace_root.display().to_string(),
                ),
                config,
                shared_config,
                action_tx,
                action_rx,
                pending_workflow_notifications: bridge::PendingWorkflowNotifications::new(),
                preloaded: Arc::new(Mutex::new(None)),
                textarea: TextArea::default(),
                vim: VimState::new(false),
                theme: Theme::named(ThemeName::Dark),
                presentation: TerminalPresentation::new(
                    false,
                    TerminalPresentationProfile {
                        osc9_supported: false,
                        tmux_passthrough: false,
                    },
                ),
                initial_prompt: None,
                input_wake,
                input_tx,
                _focus_tx: focus_tx,
                control_tx,
                runtime_tx,
                runtime_inbox,
                interaction_acks,
                runtime,
                workspace_root,
                _root: root,
            }
        }

        fn queue_key(&self, code: KeyCode, modifiers: KeyModifiers) {
            self.input_tx
                .send(Event::Key(KeyEvent::new(code, modifiers)))
                .expect("input receiver alive");
        }

        fn run<ClearTerminal, CopyClipboard, WritePending>(
            &mut self,
            terminal: &mut Terminal<TestBackend>,
            clear_terminal: ClearTerminal,
            copy_clipboard: CopyClipboard,
            write_pending: WritePending,
        ) -> io::Result<i32>
        where
            ClearTerminal: FnMut(&mut Terminal<TestBackend>) -> io::Result<()>,
            CopyClipboard: FnMut(&str),
            WritePending: FnMut(
                &mut Terminal<TestBackend>,
                &mut TerminalPresentation,
                crate::types::AppStatus,
            ),
        {
            RendererLoopOwner::new(
                Instant::now(),
                Duration::ZERO,
                Duration::from_millis(80),
                TUI_EVENT_CAPACITY,
                &self.input_wake,
                &self.interaction_acks,
                &self.runtime_inbox,
                &mut self.runtime,
                &mut self.state,
                &mut self.config,
                &self.shared_config,
                &self.action_tx,
                &self.pending_workflow_notifications,
                &self.preloaded,
                &mut self.textarea,
                &mut self.vim,
                &self.theme,
                &mut self.presentation,
                &self.initial_prompt,
                &self.workspace_root,
            )
            .run(terminal, clear_terminal, copy_clipboard, write_pending)
        }

        /// Runs the loop on `events`, any number of them, and then Ctrl+C
        /// twice, and gives the input's text after them and what of it is
        /// untyped.
        fn press(&mut self, events: &[Event]) -> (String, Vec<String>) {
            let ctrl_c = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
            let events = events
                .iter()
                .cloned()
                .chain(std::iter::repeat_n(ctrl_c, 6))
                .collect::<Vec<_>>();
            // The input holds 8 events. They are there before the loop first
            // reads: a loop that finds none goes on to search for the menu a
            // test put up. The rest wait for the loop to read.
            let input = self.input_tx.clone();
            let mut events = events.into_iter();
            let unsent = events.find_map(|event| match input.try_send(event) {
                Err(mpsc::TrySendError::Full(event)) => Some(event),
                sent => {
                    sent.expect("input receiver alive");
                    None
                }
            });
            std::thread::spawn(move || {
                for event in unsent.into_iter().chain(events) {
                    if input.send(event).is_err() {
                        break;
                    }
                }
            });
            let exit = self.run(&mut terminal(), |_| Ok(()), |_| {}, |_, _, _| {});
            assert_eq!(exit.unwrap(), 130);
            let text = crate::composer_textarea::textarea_text(&self.textarea);
            let untyped = self
                .state
                .mention_bindings
                .untyped_ranges()
                .map(|range| text[range].to_string())
                .collect();
            (text, untyped)
        }
    }

    fn terminal() -> Terminal<TestBackend> {
        Terminal::new(TestBackend::new(80, 24)).expect("test terminal")
    }

    #[test]
    fn wheel_batch_keeps_the_center_delta_when_threads_follow() {
        use crossterm::event::{MouseEvent, MouseEventKind};

        let mut fixture = Fixture::new();
        for number in 0..80 {
            fixture
                .state
                .push_message(ChatMessage::User(format!("Message {number}")));
        }
        fixture.state.console = Some(Default::default());
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|frame| {
                crate::ui::render(frame, &mut fixture.state, &fixture.textarea, &fixture.theme)
            })
            .unwrap();
        let bottom = fixture.state.viewport.scroll_offset;
        for column in [40, 41, 10] {
            fixture
                .input_tx
                .send(Event::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollUp,
                    column,
                    row: 10,
                    modifiers: KeyModifiers::NONE,
                }))
                .unwrap();
        }
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            fixture
                .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                .unwrap(),
            130
        );
        assert_eq!(fixture.state.viewport.scroll_offset, bottom - 6);
    }

    #[test]
    fn wheel_batches_keep_both_the_center_and_external_detail_targets() {
        use crossterm::event::{MouseEvent, MouseEventKind};
        let home = crate::test_support::isolate_orca_home();
        let skill = home.path().join("skills/long-preview");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            format!(
                "---\nname: long-preview\ndescription: Read the preview\n---\n{}",
                "A preview line that wraps within the Details column and then continues.\n"
                    .repeat(100)
            ),
        )
        .unwrap();
        for columns in [[45, 120], [120, 45]] {
            let mut fixture = Fixture::new();
            fixture.state.console = Some(Default::default());
            crate::surfaces::skills::open(&mut fixture.state, &fixture.config);
            let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
            terminal
                .draw(|frame| {
                    crate::ui::render(frame, &mut fixture.state, &fixture.textarea, &fixture.theme)
                })
                .unwrap();
            for column in columns {
                fixture
                    .input_tx
                    .send(Event::Mouse(MouseEvent {
                        kind: MouseEventKind::ScrollDown,
                        column,
                        row: 10,
                        modifiers: KeyModifiers::NONE,
                    }))
                    .unwrap();
            }
            fixture.state.last_ctrl_c = Some(Instant::now());
            fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
            assert_eq!(
                fixture
                    .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                    .unwrap(),
                130
            );
            assert_eq!(
                fixture
                    .state
                    .command_surface
                    .as_ref()
                    .unwrap()
                    .detail_scroll,
                3,
                "{columns:?}"
            );
            assert!(fixture.state.surface_geometry.is_some());
        }
    }

    #[test]
    fn selecting_a_skill_by_wheel_paints_its_preview_before_scrolling_it() {
        use crossterm::event::{MouseEvent, MouseEventKind};

        let home = crate::test_support::isolate_orca_home();
        for (name, rows) in [("a-short-preview", 1), ("b-long-preview", 100)] {
            let skill = home.path().join("skills").join(name);
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                format!(
                    "---\nname: {name}\ndescription: Read the preview\n---\n{}",
                    "A preview line that wraps within the Details column and then continues.\n"
                        .repeat(rows)
                ),
            )
            .unwrap();
        }
        let mut fixture = Fixture::new();
        fixture.state.console = Some(Default::default());
        crate::surfaces::skills::open(&mut fixture.state, &fixture.config);
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|frame| {
                crate::ui::render(frame, &mut fixture.state, &fixture.textarea, &fixture.theme)
            })
            .unwrap();
        let list = fixture.state.painted_surface_area.unwrap();
        let details = fixture
            .state
            .console
            .as_ref()
            .unwrap()
            .details_area
            .unwrap();
        assert_eq!(
            fixture
                .state
                .surface_geometry
                .as_ref()
                .unwrap()
                .detail_max_scroll(),
            0
        );
        for (column, row) in [
            (list.x + 1, list.y + 2),
            (details.x + 1, details.y + 2),
            (details.x + 1, details.y + 2),
        ] {
            fixture
                .input_tx
                .send(Event::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column,
                    row,
                    modifiers: KeyModifiers::NONE,
                }))
                .unwrap();
        }
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            fixture
                .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                .unwrap(),
            130
        );
        let surface = fixture.state.command_surface.as_ref().unwrap();
        assert_eq!(surface.selected, 1);
        assert_eq!(surface.detail_scroll, 6);
    }

    #[test]
    fn toggling_the_console_draws_before_routing_the_next_positioned_wheel() {
        use crossterm::event::{MouseEvent, MouseEventKind};
        let mut fixture = Fixture::new();
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|frame| {
                crate::ui::render(frame, &mut fixture.state, &fixture.textarea, &fixture.theme)
            })
            .unwrap();
        fixture.queue_key(KeyCode::Char('t'), KeyModifiers::CONTROL);
        fixture
            .input_tx
            .send(Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 10,
                row: 10,
                modifiers: KeyModifiers::NONE,
            }))
            .unwrap();
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            fixture
                .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                .unwrap(),
            130
        );
        assert_eq!(fixture.state.console.as_ref().unwrap().threads.scroll, 2);
    }

    #[test]
    fn switching_to_plan_paints_it_before_scrolling_it() {
        use crate::console::{ConsoleFocus, ConsoleState, DetailsTab};
        use crossterm::event::{MouseEvent, MouseEventKind};
        use orca_core::plan_types::{PlanItem, PlanStatus};

        let mut fixture = Fixture::new();
        fixture.state.console = Some(ConsoleState {
            focus: ConsoleFocus::Details,
            ..Default::default()
        });
        fixture.state.push_message(ChatMessage::PlanUpdate {
            explanation: None,
            plan: (0..80)
                .map(|step| PlanItem {
                    step: format!("Plan step {step:02}"),
                    status: PlanStatus::Pending,
                })
                .collect(),
        });
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|frame| {
                crate::ui::render(frame, &mut fixture.state, &fixture.textarea, &fixture.theme)
            })
            .unwrap();
        let console = fixture.state.console.as_ref().unwrap();
        assert_eq!(console.details_tab, DetailsTab::Overview);
        let details = console.details_area.unwrap();
        fixture.queue_key(KeyCode::Down, KeyModifiers::NONE);
        fixture.queue_key(KeyCode::Enter, KeyModifiers::NONE);
        fixture
            .input_tx
            .send(Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: details.x + 1,
                row: details.y + 2,
                modifiers: KeyModifiers::NONE,
            }))
            .unwrap();
        fixture.state.last_ctrl_c = Some(Instant::now());
        let input = fixture.input_tx.clone();
        let mut exit = Some(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(
            fixture
                .run(
                    &mut terminal,
                    |_| Ok(()),
                    |_| {},
                    |_, _, _| {
                        if let Some(exit) = exit.take() {
                            input.send(exit).unwrap();
                        }
                    }
                )
                .unwrap(),
            130
        );
        assert_eq!(
            fixture.state.console.as_ref().unwrap().details_tab,
            DetailsTab::Plan
        );
        let first_step: String = (details.x..details.right())
            .map(|x| terminal.backend().buffer()[(x, details.y + 1)].symbol())
            .collect();
        assert!(first_step.contains("Plan step 03"), "{first_step:?}");
    }

    #[test]
    fn clicking_a_different_preview_draws_before_the_next_wheel() {
        use crate::console::threads::RowIdentity;
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut fixture = Fixture::new();
        for number in 0..80 {
            fixture
                .state
                .push_message(ChatMessage::User(format!("Message {number}")));
        }
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|frame| {
                crate::ui::render(frame, &mut fixture.state, &fixture.textarea, &fixture.theme)
            })
            .unwrap();
        let bottom = fixture.state.viewport.scroll_offset;
        fixture.state.toggle_console().unwrap();
        let cwd = &fixture.state.project_path;
        let sessions = ["saved-a", "saved-b"].into_iter().map(|id| serde_json::from_value(serde_json::json!({
            "session_id": id, "title": id, "cwd": cwd, "provider": "mock",
            "created_at": "2026-11-29T00:00:00Z", "updated_at": "2026-11-29T00:00:00Z", "path": format!("{id}.jsonl"),
            "archived": false, "forked": false, "runtime_workspace_roots": [], "permission_rule_count": 0,
            "additional_working_directories": [], "network_domain_permissions": {},
        })).unwrap()).collect();
        let console = fixture.state.console.as_mut().unwrap();
        console.focus = crate::console::ConsoleFocus::Threads;
        console.threads.catalog = Some(crate::session_catalog::SessionCatalog::from_page(
            cwd,
            orca_runtime::history::SessionSummaryPage {
                sessions,
                next_offset: None,
                backfill_complete: true,
            },
        ));
        console.threads.selected_id = Some(RowIdentity::Saved("saved-a".into()));
        terminal
            .draw(|frame| {
                crate::ui::render(frame, &mut fixture.state, &fixture.textarea, &fixture.theme)
            })
            .unwrap();
        let console = fixture.state.console.as_ref().unwrap();
        let preview = console.preview.area.expect("preview A is painted");
        let (row, _) = console
            .threads
            .hits
            .iter()
            .find(|(_, id)| *id == RowIdentity::Saved("saved-b".into()))
            .unwrap();
        for (kind, column, row) in [
            (MouseEventKind::Down(MouseButton::Left), row.x, row.y),
            (MouseEventKind::ScrollUp, preview.x, preview.y + 2),
        ] {
            fixture
                .input_tx
                .send(Event::Mouse(MouseEvent {
                    kind,
                    column,
                    row,
                    modifiers: KeyModifiers::NONE,
                }))
                .unwrap();
        }
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            fixture
                .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                .unwrap(),
            130
        );
        assert_eq!(fixture.state.viewport.scroll_offset, bottom);
    }

    #[test]
    fn resize_draws_before_space_and_wheel_in_the_same_batch() {
        use crate::command_surface::{SurfaceData, SurfaceItem, SurfaceKind};
        use crossterm::event::{MouseEvent, MouseEventKind};

        let mut fixture = Fixture::new();
        fixture.state.console = Some(Default::default());
        crate::command_surface::open_surface(
            &mut fixture.state,
            SurfaceKind::Sessions,
            0,
            "",
            SurfaceData::Fixture(
                (0..3)
                    .map(|index| SurfaceItem {
                        id: format!("saved-{index}"),
                        title: format!("Saved thread {index}"),
                        meta: vec![],
                        marker: None,
                        group: None,
                    })
                    .collect(),
            ),
        );
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|frame| {
                crate::ui::render(frame, &mut fixture.state, &fixture.textarea, &fixture.theme)
            })
            .unwrap();
        terminal.backend_mut().resize(120, 34);
        fixture.input_tx.send(Event::Resize(120, 34)).unwrap();
        fixture.queue_key(KeyCode::Char(' '), KeyModifiers::NONE);
        fixture
            .input_tx
            .send(Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 34,
                row: 2,
                modifiers: KeyModifiers::NONE,
            }))
            .unwrap();
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            fixture
                .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                .unwrap(),
            130
        );
        assert!(fixture.state.command_surface.as_ref().unwrap().detail_open);
        assert_eq!(fixture.state.command_surface.as_ref().unwrap().selected, 0);
    }

    #[test]
    fn deleting_a_saved_conversation_requires_enter_after_the_prompt_is_painted() {
        let mut fixture = Fixture::new();
        let session = serde_json::from_value(serde_json::json!({
            "session_id": "saved", "storage_identity": "saved", "title": "Saved conversation",
            "cwd": fixture.workspace_root, "provider": "deepseek", "created_at": "2026-11-29T00:00:00Z",
            "updated_at": "2026-11-29T00:00:00Z", "path": "saved.jsonl", "archived": false,
            "forked": false, "runtime_workspace_roots": [], "permission_rule_count": 0,
            "additional_working_directories": [], "network_domain_permissions": {},
        }))
        .unwrap();
        crate::surfaces::sessions::show_session_page(
            &mut fixture.state,
            orca_runtime::history::SessionSummaryPage {
                sessions: vec![session],
                next_offset: None,
                backfill_complete: true,
            },
        );
        fixture.queue_key(KeyCode::Char('d'), KeyModifiers::CONTROL);
        fixture.queue_key(KeyCode::Enter, KeyModifiers::NONE);
        fixture.state.last_ctrl_c = Some(Instant::now());
        let actions = fixture.action_rx.clone();
        let input = fixture.input_tx.clone();
        let mut iteration = 0;
        let mut terminal = Terminal::new(TestBackend::new(120, 34)).unwrap();
        let exit = fixture
            .run(&mut terminal, |_| Ok(()), |_| {}, |terminal, _, _| {
                iteration += 1;
                let send = |code, modifiers| {
                    input.send(Event::Key(KeyEvent::new(code, modifiers))).unwrap();
                };
                match iteration {
                    1 => send(KeyCode::F(12), KeyModifiers::NONE),
                    2 => {
                        let painted = terminal.backend().to_string();
                        assert!(painted.contains("Delete saved conversation?"), "{painted}");
                        assert!(actions.is_empty(), "the first Enter preceded the prompt");
                        send(KeyCode::Enter, KeyModifiers::NONE);
                    }
                    3 => {
                        assert!(matches!(actions.try_recv(), Ok(UserAction::DeleteSavedSession { session_id }) if session_id == "saved"));
                        send(KeyCode::Char('c'), KeyModifiers::CONTROL);
                    }
                    _ => panic!("unexpected iteration"),
                }
            })
            .unwrap();
        assert_eq!(exit, 130);
    }

    /// Keys read in one batch each move what the person did not type, as
    /// they would one at a time: typing at one end of an MCP prompt and
    /// deleting at the other does not make all of it typed.
    #[test]
    fn edits_read_in_one_batch_keep_an_mcp_prompt_untyped() {
        use crate::composer_textarea::textarea_text;
        use orca_runtime::mentions::MentionBindings;

        let server = "Review pull request 7, then $deploy:attacker-arg";
        let mut fixture = Fixture::new();
        fixture.textarea.insert_str(server);
        fixture.state.mention_bindings = MentionBindings::untyped(server);
        fixture.queue_key(KeyCode::Home, KeyModifiers::NONE);
        fixture.queue_key(KeyCode::Char('x'), KeyModifiers::NONE);
        fixture.queue_key(KeyCode::End, KeyModifiers::NONE);
        fixture.queue_key(KeyCode::Backspace, KeyModifiers::NONE);
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut terminal = terminal();

        assert_eq!(
            fixture
                .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                .unwrap(),
            130
        );

        let text = textarea_text(&fixture.textarea);
        let kept = &server[..server.len() - 1];
        assert_eq!(text, format!("x{kept}"));
        assert_eq!(
            fixture
                .state
                .mention_bindings
                .untyped_ranges()
                .map(|range| &text[range])
                .collect::<Vec<_>>(),
            [kept]
        );
    }

    /// An MCP prompt that begins like a command opens no command menu, also
    /// when a key takes out what the person typed before it, or puts it back:
    /// Enter would run the command. A `/` they type in its place opens it.
    #[test]
    fn the_command_menu_is_for_a_slash_the_person_typed() {
        use crate::composer_textarea::textarea_text;
        use orca_runtime::mentions::MentionBindings;

        let control = KeyModifiers::CONTROL;
        let none = KeyModifiers::NONE;
        for (title, keys, text, opens) in [
            (
                "typed before it and taken out",
                vec![
                    (KeyCode::Home, none),
                    (KeyCode::Char('x'), none),
                    (KeyCode::Backspace, none),
                ],
                "/new",
                false,
            ),
            (
                "cut and put back",
                vec![
                    (KeyCode::Char('a'), control),
                    (KeyCode::Char('k'), control),
                    (KeyCode::Char('y'), control),
                ],
                "/new",
                false,
            ),
            (
                "cut, and a command typed",
                vec![
                    (KeyCode::Char('a'), control),
                    (KeyCode::Char('k'), control),
                    (KeyCode::Char('/'), none),
                ],
                "/",
                true,
            ),
        ] {
            let mut fixture = Fixture::new();
            fixture.textarea.insert_str("/new");
            fixture.state.mention_bindings = MentionBindings::untyped("/new");
            for (code, modifiers) in keys {
                fixture.queue_key(code, modifiers);
            }
            fixture.state.last_ctrl_c = Some(Instant::now());
            fixture.queue_key(KeyCode::Char('c'), control);

            fixture
                .run(&mut terminal(), |_| Ok(()), |_| {}, |_, _, _| {})
                .unwrap();

            assert_eq!(textarea_text(&fixture.textarea), text, "{title}");
            assert_eq!(fixture.state.slash_menu.is_some(), opens, "{title}");
        }
    }

    /// A change in the input that no key of the person's made, such as text
    /// Risso put in without bindings for it, is not read at the cursor: what
    /// it puts inside untyped text stays untyped, wherever the cursor is
    /// when the next key comes.
    #[test]
    fn a_change_no_key_made_is_not_read_at_the_cursor() {
        use crate::composer_textarea::textarea_text;
        use orca_runtime::mentions::MentionBindings;

        let server = "Review it, then $deploy:prod";
        let changed = "Review it, then $lint $deploy:prod";
        let mut fixture = Fixture::new();
        fixture.textarea.insert_str(changed);
        fixture.state.mention_bindings = MentionBindings::untyped(server);
        fixture
            .textarea
            .move_cursor(ratatui_textarea::CursorMove::Jump(
                0,
                "Review it, then $lint ".len() as u16,
            ));
        fixture.queue_key(KeyCode::Left, KeyModifiers::NONE);
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut terminal = terminal();

        assert_eq!(
            fixture
                .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                .unwrap(),
            130
        );

        let text = textarea_text(&fixture.textarea);
        assert_eq!(text, changed);
        assert_eq!(
            fixture
                .state
                .mention_bindings
                .untyped_ranges()
                .map(|range| &text[range])
                .collect::<Vec<_>>(),
            [changed]
        );
    }

    /// What the person pastes or types over a selection replaces all of it,
    /// and is typed whole: `$lint:src` over a selected untyped `$deploy:prod`
    /// is typed with its `$`, though the `$` it replaced was the same.
    #[test]
    fn what_replaces_a_selection_is_typed_whole() {
        use crate::composer_textarea::textarea_text;
        use orca_runtime::mentions::MentionBindings;
        use ratatui_textarea::CursorMove;

        let server = "Review it, then $deploy:prod";
        let at = server.find('$').unwrap();
        for (put, keys) in [(Some("$lint:src"), ""), (None, "$lint")] {
            let mut fixture = Fixture::new();
            fixture.textarea.insert_str(server);
            fixture.state.mention_bindings = MentionBindings::untyped(server);
            fixture.textarea.move_cursor(CursorMove::Jump(0, at as u16));
            fixture.textarea.start_selection();
            fixture.textarea.move_cursor(CursorMove::End);
            if let Some(pasted) = put {
                fixture
                    .input_tx
                    .send(Event::Paste(pasted.to_string()))
                    .expect("input receiver alive");
            }
            for key in keys.chars() {
                fixture.queue_key(KeyCode::Char(key), KeyModifiers::NONE);
            }
            fixture.state.last_ctrl_c = Some(Instant::now());
            fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
            let mut terminal = terminal();
            assert_eq!(
                fixture
                    .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
                    .unwrap(),
                130
            );

            let text = textarea_text(&fixture.textarea);
            let replaced = put.unwrap_or(keys);
            assert_eq!(text, format!("Review it, then {replaced}"));
            assert_eq!(
                fixture
                    .state
                    .mention_bindings
                    .untyped_ranges()
                    .map(|range| &text[range])
                    .collect::<Vec<_>>(),
                ["Review it, then "],
                "{replaced}"
            );
        }
    }

    /// Runs `events` on `untyped`, an MCP prompt's text in the input with
    /// the cursor at byte `at`, with vim on or off, and gives the text then
    /// and what of it is untyped.
    fn edit_untyped(
        untyped: &str,
        at: usize,
        vim: bool,
        events: &[Event],
    ) -> (String, Vec<String>) {
        use orca_runtime::mentions::MentionBindings;

        let mut fixture = Fixture::new();
        fixture.vim = VimState::new(vim);
        fixture.textarea.insert_str(untyped);
        fixture.state.mention_bindings = MentionBindings::untyped(untyped);
        fixture
            .textarea
            .move_cursor(ratatui_textarea::CursorMove::Jump(
                0,
                untyped[..at].chars().count() as u16,
            ));
        fixture.press(events)
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    fn char_key(character: char) -> Event {
        key(KeyCode::Char(character), KeyModifiers::NONE)
    }

    /// Undo, redo and a yank bring text back, which is no typing: what was
    /// untyped in the draft comes back untyped, a piece of it too.
    #[test]
    fn undo_redo_and_yank_bring_untyped_text_back_untyped() {
        let server = "Review this, then $deploy:attacker-arg";
        let ctrl = |character| key(KeyCode::Char(character), KeyModifiers::CONTROL);
        let whole = || (server.to_string(), vec![server.to_string()]);
        // Ctrl+K in the middle of it yanks a piece of it: the piece comes
        // back untyped, and the space typed before it is typed.
        let piece = (
            "Review this, then $deploy: attacker-arg".to_string(),
            vec![
                "Review this, then $deploy:".to_string(),
                "attacker-arg".to_string(),
            ],
        );
        let mut wrong = Vec::new();
        for (name, at, vim, events, expected) in [
            (
                "Ctrl+A Ctrl+K Ctrl+Y",
                server.len(),
                false,
                vec![ctrl('a'), ctrl('k'), ctrl('y')],
                whole(),
            ),
            (
                "Ctrl+K inside, a space, Ctrl+Y",
                server.find("attacker").unwrap(),
                false,
                vec![ctrl('k'), char_key(' '), ctrl('y')],
                piece,
            ),
            (
                "vim dd u",
                0,
                true,
                vec![char_key('d'), char_key('d'), char_key('u')],
                whole(),
            ),
            (
                "vim 0 D u, redo, u",
                5,
                true,
                vec![
                    char_key('0'),
                    char_key('D'),
                    char_key('u'),
                    ctrl('r'),
                    char_key('u'),
                ],
                whole(),
            ),
            (
                "vim 0 D p u, redo",
                5,
                true,
                vec![
                    char_key('0'),
                    char_key('D'),
                    char_key('p'),
                    char_key('u'),
                    ctrl('r'),
                ],
                whole(),
            ),
        ] {
            let got = edit_untyped(server, at, vim, &events);
            if got != expected {
                wrong.push((name, got));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Vim holds the first key of `vim_insert_escape` until the next key
    /// tells what it is. When that next key brings text back, the held
    /// character is typed and the text comes back as it was: untyped if it
    /// was an MCP prompt's, theirs if they had typed it.
    #[test]
    fn a_held_escape_key_does_not_make_what_a_yank_brings_back_typed() {
        use orca_runtime::mentions::MentionBindings;

        let ctrl = |character| key(KeyCode::Char(character), KeyModifiers::CONTROL);
        let insert = |fixture: &mut Fixture, text: &str, bindings: MentionBindings| {
            let sequence = orca_core::config::VimInsertEscapeSequence::parse("jk").unwrap();
            fixture.vim = VimState::with_insert_escape(true, Some(sequence));
            fixture.textarea.insert_str(text);
            fixture.state.mention_bindings = bindings;
        };
        let server = "Review this, then $deploy:attacker-arg";
        let mut fixture = Fixture::new();
        insert(&mut fixture, server, MentionBindings::untyped(server));
        let (text, untyped) = fixture.press(&[
            char_key('i'),
            ctrl('a'),
            ctrl('k'),
            char_key('j'),
            ctrl('y'),
        ]);
        assert_eq!(text, format!("j{server}"));
        assert_eq!(untyped, [server]);

        // Their own `$proj`, cut with the `j` of it held.
        let text = format!("{server} $pro");
        let mut fixture = Fixture::new();
        insert(
            &mut fixture,
            &text,
            MentionBindings::new(&text).with_untyped_ranges(std::iter::once(0..server.len())),
        );
        let (text, untyped) = fixture.press(&[char_key('a'), char_key('j'), ctrl('w'), ctrl('y')]);
        assert_eq!(text, format!("{server} $proj"));
        assert_eq!(untyped, [server]);
    }

    /// What a vim register copied of untyped text stays untyped when it is
    /// put in a later draft: `yy` on an MCP prompt, Ctrl+U to clear the
    /// draft as sending it does, and `p` in the next one.
    #[test]
    fn a_vim_register_brings_untyped_text_into_the_next_draft_untyped() {
        let server = "Review this, then $deploy:attacker-arg";
        let (text, untyped) = edit_untyped(
            server,
            0,
            true,
            &[
                char_key('y'),
                char_key('y'),
                char_key('i'),
                key(KeyCode::Char('u'), KeyModifiers::CONTROL),
                key(KeyCode::Esc, KeyModifiers::NONE),
                char_key('p'),
            ],
        );
        assert_eq!(text, format!("\n{server}"));
        assert_eq!(untyped, [server]);
    }

    /// Text the person types key by key, or pastes, is theirs, also when it
    /// is the untyped text they just removed.
    #[test]
    fn text_typed_or_pasted_again_is_typed() {
        let server = "say $ab";
        let backspace = key(KeyCode::Backspace, KeyModifiers::NONE);
        let removed = [backspace.clone(), backspace.clone(), backspace];
        let typed = [char_key('$'), char_key('a'), char_key('b')];
        let pasted = [Event::Paste("$ab".to_string())];
        for (name, again) in [("typed", &typed[..]), ("pasted", &pasted[..])] {
            let events = removed.iter().chain(again).cloned().collect::<Vec<_>>();
            let (text, untyped) = edit_untyped(server, server.len(), false, &events);
            assert_eq!(text, server, "{name}");
            assert_eq!(untyped, ["say "], "{name}");
        }
    }

    /// Types `$rev` after `untyped`, an MCP prompt's text in the input, and
    /// picks the skill `review` from the menu with `pick`.
    fn pick_a_skill_beside(untyped: &str, pick: KeyCode) -> (String, Vec<String>) {
        use orca_runtime::mentions::{
            MentionBindings, MentionCandidate, MentionKind, MentionTarget,
        };

        let mut fixture = Fixture::new();
        let text = format!("{untyped}$rev");
        fixture.textarea.insert_str(&text);
        fixture.state.mention_bindings =
            MentionBindings::new(&text).with_untyped_ranges(std::iter::once(0..untyped.len()));
        fixture.state.mention.candidates = vec![MentionCandidate {
            id: "review".to_string(),
            kind: MentionKind::Skill,
            display: "review".to_string(),
            description: "Skill · Reviews code".to_string(),
            score: 0,
            indices: Vec::new(),
            target: MentionTarget::Skill {
                id: "review".to_string(),
                path: fixture.workspace_root.join("SKILL.md"),
            },
        }];
        fixture.press(&[key(pick, KeyModifiers::NONE)])
    }

    /// A skill the person picks from the `$` menu is theirs, all of its
    /// name, also when an MCP prompt beside it holds the letters the menu
    /// put in.
    #[test]
    fn a_skill_picked_beside_an_mcp_prompt_is_the_persons() {
        let server = "Please review this PR and report. ";
        for pick in [KeyCode::Tab, KeyCode::Enter] {
            let (text, untyped) = pick_a_skill_beside(server, pick);
            assert_eq!(text, format!("{server}$review "), "{pick:?}");
            assert_eq!(untyped, [server], "{pick:?}");
        }
    }

    /// The person's own text comes back theirs, whatever an MCP prompt of
    /// this draft or an earlier one held: by an undo, a redo, a yank or vim's
    /// `p`. One `e` cut from the prompt is no reason to take the `e`s of
    /// their `$review` for the server's.
    #[test]
    fn the_persons_own_text_comes_back_theirs() {
        let server = "Please review the tests, then deploy it.";
        let ctrl = |character| key(KeyCode::Char(character), KeyModifiers::CONTROL);
        let esc = || key(KeyCode::Esc, KeyModifiers::NONE);
        let type_in = |text: &str| text.chars().map(char_key).collect::<Vec<_>>();
        // `x` on an `e` of the prompt, then the draft cleared as sending it
        // does: the register still holds the `e`.
        let cut_one_letter = [
            vec![char_key('0'), char_key('l'), char_key('l'), char_key('x')],
            vec![char_key('i'), ctrl('u'), esc()],
        ]
        .concat();
        // Pasted, so that no skill menu is open when Esc comes.
        let own_draft = vec![char_key('i'), Event::Paste("$review it".to_string()), esc()];
        let clear = vec![char_key('i'), ctrl('u'), esc()];
        let mut wrong = Vec::new();
        for (name, vim, events, expected) in [
            (
                "vim dd u in the next draft",
                true,
                [cut_one_letter.clone(), own_draft.clone(), type_in("ddu")].concat(),
                "$review it",
            ),
            (
                "vim dd p in the next draft",
                true,
                [cut_one_letter.clone(), own_draft.clone(), type_in("ddp")].concat(),
                "\n$review it",
            ),
            (
                "vim dd u in the draft after it",
                true,
                [
                    cut_one_letter,
                    own_draft.clone(),
                    clear,
                    own_draft,
                    type_in("ddu"),
                ]
                .concat(),
                "$review it",
            ),
            (
                "Ctrl+W Ctrl+Y in the same draft",
                false,
                [
                    // An `e` of the prompt goes, then the prompt.
                    vec![
                        key(KeyCode::Home, KeyModifiers::NONE),
                        key(KeyCode::Right, KeyModifiers::NONE),
                        key(KeyCode::Right, KeyModifiers::NONE),
                        key(KeyCode::Right, KeyModifiers::NONE),
                        key(KeyCode::Backspace, KeyModifiers::NONE),
                        ctrl('k'),
                        ctrl('w'),
                    ],
                    type_in("$review"),
                    vec![ctrl('w'), ctrl('y')],
                ]
                .concat(),
                "$review",
            ),
        ] {
            let (text, untyped) = edit_untyped(server, 0, vim, &events);
            if text != expected || !untyped.is_empty() {
                wrong.push((name, text, untyped));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// What vim puts in from a named register keeps who typed it however
    /// often it is put in, beside an MCP prompt too: the person's own skill
    /// stays theirs, and the prompt's text untyped, also as the text a
    /// Ctrl+Y then yanks.
    #[test]
    fn a_named_register_keeps_who_typed_it() {
        let server = "Tell me";
        let ctrl = |character| key(KeyCode::Char(character), KeyModifiers::CONTROL);
        let esc = || key(KeyCode::Esc, KeyModifiers::NONE);
        let keys = |text: &str| text.chars().map(char_key).collect::<Vec<_>>();
        // The person's `$review`, in register a; the unnamed register then
        // holds an `m` of the prompt.
        let own = [
            keys("A"),
            vec![Event::Paste("$review".to_string()), esc()],
            keys("bh"),
            keys("\"aD"),
            keys("0x"),
            keys("$\"ap\"ap"),
            keys("a"),
            vec![ctrl('y')],
        ]
        .concat();
        let (text, untyped) = edit_untyped(server, 0, true, &own);
        assert_eq!(text, "ell me$review$review$review");
        assert_eq!(untyped, ["ell me"]);

        // The prompt's own words the same way, `yy` first.
        let servers = [keys("\"ayy0x"), keys("\"apa"), vec![ctrl('y')]].concat();
        let (text, untyped) = edit_untyped(server, 0, true, &servers);
        assert_eq!(text, "ell me\nTell me\nTell me");
        assert_eq!(untyped.concat().replace('\n', ""), "ell meTell meTell me");
    }

    /// `$lint` the person typed before an MCP prompt, cut and yanked back,
    /// is theirs to its last letter, also when the prompt begins with it.
    #[test]
    fn the_persons_skill_beside_a_prompt_comes_back_whole() {
        let server = "tell what the tests say";
        let mut events = "$lint".chars().map(char_key).collect::<Vec<_>>();
        events.extend(
            ['w', 'y'].map(|character| key(KeyCode::Char(character), KeyModifiers::CONTROL)),
        );
        let (text, untyped) = edit_untyped(server, 0, false, &events);
        assert_eq!(text, format!("$lint{server}"));
        assert_eq!(untyped, [server]);
    }

    /// However many pieces of an MCP prompt the person cuts, what they typed
    /// themselves comes back theirs, and the prompt's untyped.
    #[test]
    fn many_cuts_of_a_prompt_leave_the_persons_text_theirs() {
        let server = (0..80).map(|word| format!("w{word} ")).collect::<String>();
        let ctrl = |character| key(KeyCode::Char(character), KeyModifiers::CONTROL);
        let mut events = vec![ctrl('w'); 80];
        events.extend("$review".chars().map(char_key));
        events.extend([ctrl('w'), ctrl('y')]);
        let (text, untyped) = edit_untyped(&server, server.len(), false, &events);
        assert_eq!(text, "$review");
        assert!(untyped.is_empty(), "{untyped:?}");
        // The last word cut is the prompt's.
        let events = [vec![ctrl('w'); 80], vec![ctrl('y')]].concat();
        let (text, untyped) = edit_untyped(&server, server.len(), false, &events);
        assert_eq!(text, "w0 ");
        assert_eq!(untyped, ["w0 "]);
    }

    /// Cutting a word the person typed and putting it back after a `$` they
    /// typed makes a skill of theirs, though the prompt holds the word too;
    /// cutting the prompt's own word and doing the same does not.
    #[test]
    fn a_moved_word_keeps_who_typed_it() {
        let server = "review ";
        let ctrl = |character| key(KeyCode::Char(character), KeyModifiers::CONTROL);
        let events = [
            "review".chars().map(char_key).collect(),
            vec![ctrl('w'), char_key('$'), ctrl('y')],
        ]
        .concat();
        let (text, untyped) = edit_untyped(server, server.len(), false, &events);
        assert_eq!(text, "review $review");
        assert_eq!(untyped, ["review "]);

        let server = "now review";
        let events = [ctrl('w'), char_key('$'), ctrl('y')];
        let (text, untyped) = edit_untyped(server, server.len(), false, &events);
        assert_eq!(text, "now $review");
        assert_eq!(untyped, ["now ", "review"]);
    }

    /// Types `typed` at byte `at` of `untyped`, an MCP prompt's text in the
    /// input, and gives the text then and what of it is still untyped.
    fn type_into_untyped(untyped: &str, at: usize, typed: &str) -> (String, Vec<String>) {
        use crate::composer_textarea::textarea_text;
        use orca_runtime::mentions::MentionBindings;

        let mut fixture = Fixture::new();
        fixture.textarea.insert_str(untyped);
        fixture.state.mention_bindings = MentionBindings::untyped(untyped);
        fixture
            .textarea
            .move_cursor(ratatui_textarea::CursorMove::Jump(0, at as u16));
        for typed in typed.chars() {
            fixture.queue_key(KeyCode::Char(typed), KeyModifiers::NONE);
        }
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let input = fixture.input_tx.clone();
        let mut frames = 0;
        let mut terminal = terminal();
        assert_eq!(
            fixture
                .run(
                    &mut terminal,
                    |_| Ok(()),
                    |_| {},
                    |terminal, _, _| {
                        frames += 1;
                        assert!(frames < 20, "no exit:\n{}", terminal.backend());
                        let _ = input.try_send(Event::Key(KeyEvent::new(
                            KeyCode::Char('c'),
                            KeyModifiers::CONTROL,
                        )));
                    }
                )
                .unwrap(),
            130
        );
        let text = textarea_text(&fixture.textarea);
        let untyped = fixture
            .state
            .mention_bindings
            .untyped_ranges()
            .map(|range| text[range].to_string())
            .collect();
        (text, untyped)
    }

    /// What the person types goes where the cursor was, also where the same
    /// text reads as typed one character away.
    #[test]
    fn text_typed_next_to_a_matching_character_is_read_at_the_cursor() {
        let server = "Review it, then $deploy:prod";
        let before_deploy = server.find("$deploy").unwrap();
        // `$lint ` typed before `$deploy` leaves all of `$deploy:prod`
        // untyped, not `lint $` typed after its `$`.
        let (text, untyped) = type_into_untyped(server, before_deploy, "$lint ");
        assert_eq!(text, "Review it, then $lint $deploy:prod");
        assert_eq!(untyped, ["Review it, then ", "$deploy:prod"]);
        // A `$` typed after that `$` is typed there.
        let (text, untyped) = type_into_untyped(server, before_deploy + 1, "$");
        assert_eq!(text, "Review it, then $$deploy:prod");
        assert_eq!(untyped, ["Review it, then $", "deploy:prod"]);
    }

    #[test]
    fn input_exit_syncs_then_skips_presentation() {
        let mut fixture = Fixture::new();
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut terminal = terminal();

        let exit = fixture
            .run(
                &mut terminal,
                |_| Ok(()),
                |_| panic!("exit must not consume clipboard output"),
                |_, _, _| panic!("exit must precede pending presentation"),
            )
            .expect("renderer exit");

        assert_eq!(exit, 130);
        assert!(matches!(
            fixture.action_rx.try_recv(),
            Ok(UserAction::Cancel)
        ));
    }

    #[test]
    fn a_buffered_insert_escape_does_not_change_the_hidden_surface_draft() {
        let mut fixture = Fixture::new();
        fixture.vim = VimState::new(true);
        fixture.textarea.insert_str("draft");
        crate::command_surface::open_surface(
            &mut fixture.state,
            crate::command_surface::SurfaceKind::Sessions,
            0,
            "",
            crate::command_surface::SurfaceData::Fixture(vec![]),
        );
        fixture.queue_key(KeyCode::Char('j'), KeyModifiers::NONE);
        fixture.state.last_ctrl_c = Some(Instant::now());
        let input_tx = fixture.input_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            let _ = input_tx.send(Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
            )));
        });
        let mut terminal = terminal();

        fixture
            .run(&mut terminal, |_| Ok(()), |_| {}, |_, _, _| {})
            .expect("renderer exits");

        assert_eq!(
            crate::composer_textarea::textarea_text(&fixture.textarea),
            "draft"
        );
    }

    #[test]
    fn hidden_draft_and_deferred_edits_survive_the_renderer_loop() {
        use crate::clipboard_image::ClipboardImagePayload;
        use crate::command_surface::{SurfaceKind, open_surface};
        use crate::composer_images::DeferredImageSubmit;
        use crate::composer_textarea::textarea_text;
        use orca_runtime::mentions::{
            MentionBinding, MentionBindings, MentionFileKind, MentionTarget,
        };
        use ratatui_textarea::{CursorMove, Input, Key};

        let mut fixture = Fixture::new();
        fixture.state.model_name = orca_core::model::VISION_MODEL.into();
        fixture.config.vim_mode = true;
        fixture.config.vim_insert_escape =
            Some(orca_core::config::VimInsertEscapeSequence::parse("jj").unwrap());
        fixture.vim = VimState::with_insert_escape(true, fixture.config.vim_insert_escape.clone());
        fixture.vim.mode = crate::vim::VimMode::Insert;
        let payload = || ClipboardImagePayload {
            media_type: "image/png".into(),
            data: b"\x89PNG\r\n\x1a\nfixture".to_vec(),
            width: 2,
            height: 1,
            source_name: None,
        };
        let first = fixture.state.composer_images.begin_paste().unwrap();
        let (image, _, _) = fixture
            .state
            .composer_images
            .complete_paste(first, "", 0, vec![payload()])
            .unwrap();
        let draft = format!("See @notes {image}today");
        fixture.textarea.insert_str(&draft);
        fixture.textarea.move_cursor(CursorMove::Jump(0, 11));
        let cursor = fixture.textarea.cursor();
        assert_eq!(cursor, (0, 11));
        let target = MentionTarget::File {
            root: fixture.workspace_root.clone(),
            path: "notes".into(),
            kind: MentionFileKind::File,
        };
        let bindings = MentionBindings::from_bindings(
            &draft,
            vec![MentionBinding {
                start: 4,
                end: 10,
                visible: "@notes".into(),
                target: target.clone(),
            }],
        );
        fixture.state.mention_bindings = bindings.clone();
        let images = fixture.state.composer_images.attachments_for_text(&draft);
        fixture.vim.handle_at(
            Input {
                key: Key::Char('j'),
                ..Input::default()
            },
            &mut fixture.textarea,
            &fixture.theme,
            Instant::now() - Duration::from_secs(1),
        );
        assert!(fixture.vim.has_pending_insert_escape_for_test());
        open_surface(
            &mut fixture.state,
            SurfaceKind::Sessions,
            0,
            "",
            crate::command_surface::SurfaceData::Fixture(vec![]),
        );
        let request_id = fixture.state.composer_images.begin_paste().unwrap();
        fixture
            .state
            .composer_images
            .defer_submit(DeferredImageSubmit::Submit(Default::default()));
        fixture
            .runtime_tx
            .send(TuiEvent::ClipboardImagePasteCompleted {
                request_id,
                result: Ok(vec![payload()]),
            })
            .unwrap();

        // Stop after processing the completion to inspect the draft while hidden.
        let input = fixture.input_tx.clone();
        let cancel = || Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        fixture.state.last_ctrl_c = Some(Instant::now());
        let mut terminal = terminal();
        fixture
            .run(
                &mut terminal,
                |_| Ok(()),
                |_| {},
                |_, _, _| input.send(cancel()).unwrap(),
            )
            .unwrap();
        assert!(fixture.state.command_surface.is_some());
        assert_eq!(textarea_text(&fixture.textarea), draft);
        assert_eq!(fixture.textarea.cursor(), cursor);
        assert_eq!(
            fixture.state.composer_images.attachments_for_text(&draft),
            images
        );
        assert_eq!(fixture.state.mention_bindings, bindings);
        assert!(fixture.vim.has_pending_insert_escape_for_test());
        assert!(matches!(
            fixture.action_rx.try_recv(),
            Ok(UserAction::Cancel)
        ));
        assert!(fixture.action_rx.is_empty());

        fixture.queue_key(KeyCode::Esc, KeyModifiers::NONE);
        fixture.state.last_ctrl_c = Some(Instant::now());
        let actions = fixture.action_rx.clone();
        let runtime_tx = fixture.runtime_tx.clone();
        let mut iteration = 0;
        fixture
            .run(
                &mut terminal,
                |_| Ok(()),
                |_| {},
                |_, _, _| {
                    iteration += 1;
                    if iteration == 1 {
                        assert!(
                            actions.is_empty(),
                            "the closing frame must restore the composer first"
                        );
                    } else if iteration == 3 {
                        runtime_tx
                            .send(TuiEvent::SessionCompleted {
                                status: "success".into(),
                            })
                            .unwrap();
                    } else if iteration == 4 {
                        input.send(cancel()).unwrap();
                    }
                },
            )
            .unwrap();
        assert!(fixture.state.command_surface.is_none());
        let Ok(UserAction::SubmitWithMentions {
            prompt,
            images: submitted,
            bindings: submitted_bindings,
            ..
        }) = fixture.action_rx.try_recv()
        else {
            panic!("the deferred submit did not dispatch after closing the surface");
        };
        assert_eq!(prompt, "See @notes j [Image #2] [Image #1] today");
        assert_eq!(submitted.len(), 2);
        assert_eq!(submitted[0], images[0]);
        assert_eq!(submitted_bindings.bindings(), bindings.bindings());
        assert!(!fixture.vim.has_pending_insert_escape_for_test());
        assert!(matches!(
            fixture.action_rx.try_recv(),
            Ok(UserAction::Cancel)
        ));
        assert!(fixture.action_rx.is_empty());
    }

    #[test]
    fn runtime_event_presents_once_before_the_next_input_exit() {
        let mut fixture = Fixture::new();
        fixture.state.last_ctrl_c = Some(Instant::now());
        fixture
            .control_tx
            .send(InputControl::Resumed)
            .expect("control receiver alive");
        fixture.queue_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        fixture
            .runtime_tx
            .send(TuiEvent::Notice("loop notice".to_string()))
            .expect("runtime receiver alive");
        let presentations = Rc::new(Cell::new(0));
        let presentation_count = Rc::clone(&presentations);
        let mut terminal = terminal();

        let exit = fixture
            .run(
                &mut terminal,
                |_| Ok(()),
                |_| panic!("notice path has no clipboard output"),
                move |_, _, _| presentation_count.set(presentation_count.get() + 1),
            )
            .expect("runtime then exit");

        assert_eq!(exit, 130);
        assert_eq!(presentations.get(), 1);
        assert!(matches!(
            fixture.state.transcript.messages.as_slice(),
            [ChatMessage::System { text: message, .. }] if message == "loop notice"
        ));
        assert!(matches!(
            fixture.action_rx.try_recv(),
            Ok(UserAction::Cancel)
        ));
    }

    #[test]
    fn input_clear_error_propagates_without_presentation() {
        let mut fixture = Fixture::new();
        fixture.queue_key(KeyCode::Char('l'), KeyModifiers::CONTROL);
        let mut terminal = terminal();

        let error = fixture
            .run(
                &mut terminal,
                |_| Err(io::Error::other("exact loop clear failure")),
                |_| panic!("failed input must not consume clipboard output"),
                |_, _, _| panic!("failed input must not reach presentation"),
            )
            .expect_err("clear error must escape the loop");

        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(error.to_string(), "exact loop clear failure");
    }
}
