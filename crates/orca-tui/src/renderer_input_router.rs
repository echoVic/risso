use std::io;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crossbeam_channel as mpsc;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui_textarea::TextArea;

use orca_core::config::RunConfig;
use orca_runtime::history::SessionTranscript;

use crate::composer_textarea::clear_composer_hint;
use crate::input_event_actions::{
    BatchedInputEvent, MouseFlow, consume_focus_event, handle_mouse_event, handle_paste_event,
    handle_resize_event, handle_scroll_lines,
};
use crate::insert_escape::{
    PendingInsertEscapeRouting, flush_pending_insert_escape_before_non_key,
    resolve_pending_insert_escape_before_routing,
};
use crate::key_event_actions::{KeyEventFlow, handle_key_event_preflight};
use crate::protocol::UserAction;
use crate::status_key_actions::{StatusKeyFlow, handle_status_key};
use crate::terminal_presentation::TerminalPresentation;
use crate::theme::Theme;
use crate::types::{AppState, BlockingLayer};
use crate::vim::VimState;

pub(crate) struct RendererInputRouter<'a, 'text> {
    state: &'a mut AppState,
    config: &'a mut RunConfig,
    shared_config: &'a Arc<Mutex<RunConfig>>,
    action_tx: &'a mpsc::Sender<UserAction>,
    preloaded_transcript: &'a Arc<Mutex<Option<SessionTranscript>>>,
    textarea: &'a mut TextArea<'text>,
    vim_state: &'a mut VimState,
    theme: &'a Theme,
    presentation: &'a mut TerminalPresentation,
    initial_prompt: &'a Option<String>,
}

impl<'a, 'text> RendererInputRouter<'a, 'text> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        state: &'a mut AppState,
        config: &'a mut RunConfig,
        shared_config: &'a Arc<Mutex<RunConfig>>,
        action_tx: &'a mpsc::Sender<UserAction>,
        preloaded_transcript: &'a Arc<Mutex<Option<SessionTranscript>>>,
        textarea: &'a mut TextArea<'text>,
        vim_state: &'a mut VimState,
        theme: &'a Theme,
        presentation: &'a mut TerminalPresentation,
        initial_prompt: &'a Option<String>,
    ) -> Self {
        Self {
            state,
            config,
            shared_config,
            action_tx,
            preloaded_transcript,
            textarea,
            vim_state,
            theme,
            presentation,
            initial_prompt,
        }
    }

    fn route_scroll(
        &mut self,
        lines: i32,
        position: Option<ratatui::layout::Position>,
        now: Instant,
    ) {
        clear_composer_hint(self.textarea);
        let layer = self.state.blocking_layer();
        if layer.is_none() {
            flush_pending_insert_escape_before_non_key(
                self.vim_state,
                self.textarea,
                self.state,
                self.config,
            );
        }
        self.vim_state.cancel_pending_command();
        if position.is_some_and(|position| {
            crate::console::actions::scroll_column(self.state, position, lines)
        }) {
            return;
        }
        if position.is_some_and(|position| {
            self.state
                .console
                .as_ref()
                .and_then(|console| console.preview.area)
                .is_some_and(|area| area.contains(position))
        }) && crate::console::preview::scroll(self.state, lines as isize)
        {
            return;
        }
        if layer == Some(BlockingLayer::CommandSurface)
            && position.is_some_and(|position| {
                crate::command_surface_actions::scroll_external_detail(self.state, position, lines)
            })
        {
            return;
        }
        if self.state.console_layout() != crate::console::ConsoleLayout::Off
            && matches!(layer, None | Some(BlockingLayer::CommandSurface))
            && position.is_some_and(|position| {
                self.state
                    .viewport
                    .stack_area
                    .is_none_or(|area| !area.contains(position))
            })
        {
            return;
        }
        let over_transcript = position.is_some_and(|position| {
            matches!(
                layer,
                Some(
                    BlockingLayer::ImageViewer
                        | BlockingLayer::Setup
                        | BlockingLayer::FullAccess
                        | BlockingLayer::Approval
                        | BlockingLayer::Recovery
                        | BlockingLayer::Questionnaire
                )
            ) || layer == Some(BlockingLayer::CommandSurface)
                && self
                    .state
                    .viewport
                    .transcript_area
                    .is_some_and(|area| area.contains(position))
                && self
                    .state
                    .painted_surface_area
                    .is_none_or(|area| !area.contains(position))
        });
        if over_transcript {
            crate::input_event_actions::scroll_conversation(self.state, lines, now);
        } else {
            handle_scroll_lines(self.state, lines, now);
            crate::surfaces::schedule::request_records(self.state, self.action_tx);
        }
    }

    pub(crate) fn route(
        mut self,
        input: BatchedInputEvent,
        now: Instant,
        mut clear_terminal: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Option<i32>> {
        match input {
            #[cfg(test)]
            BatchedInputEvent::ScrollLines(lines) => {
                self.route_scroll(lines, None, now);
                Ok(None)
            }
            BatchedInputEvent::ScrollAt { lines, column, row } => {
                self.route_scroll(
                    lines,
                    Some(ratatui::layout::Position::new(column, row)),
                    now,
                );
                Ok(None)
            }
            BatchedInputEvent::Event(event) => {
                if matches!(&event, Event::Key(key) if key.kind != KeyEventKind::Release)
                    || matches!(event, Event::Paste(_))
                    || matches!(&event, Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::Down(_)))
                {
                    clear_composer_hint(self.textarea);
                }
                if consume_focus_event(&event, self.presentation) {
                    if matches!(event, Event::FocusGained) && self.state.can_request_auto_recap(now)
                    {
                        let _ = self.action_tx.try_send(UserAction::RequestAutomaticRecap {
                            focus_cycle: self.state.mark_focus_cycle(),
                        });
                    }
                    return Ok(None);
                }
                let surface_owns_input = matches!(
                    self.state.blocking_layer(),
                    Some(BlockingLayer::CommandSurface | BlockingLayer::Confirm)
                );
                if !surface_owns_input
                    && resolve_pending_insert_escape_before_routing(
                        &event,
                        now,
                        self.vim_state,
                        self.textarea,
                        self.state,
                        self.config,
                        self.theme,
                    ) == PendingInsertEscapeRouting::Consumed
                {
                    return Ok(None);
                }
                if let Event::Paste(text) = &event
                    && crate::console::actions::paste_into_column(self.state, text)
                {
                    self.vim_state.cancel_pending_command();
                    return Ok(None);
                }
                if !surface_owns_input && matches!(event, Event::Paste(_)) {
                    flush_pending_insert_escape_before_non_key(
                        self.vim_state,
                        self.textarea,
                        self.state,
                        self.config,
                    );
                }
                if handle_paste_event(
                    &event,
                    self.state,
                    self.config,
                    self.action_tx,
                    self.textarea,
                ) {
                    self.vim_state.cancel_pending_command();
                    return Ok(None);
                }
                if handle_resize_event(&event, self.state) {
                    return Ok(None);
                }
                if !surface_owns_input && matches!(event, Event::Mouse(_)) {
                    flush_pending_insert_escape_before_non_key(
                        self.vim_state,
                        self.textarea,
                        self.state,
                        self.config,
                    );
                }
                if let Event::Mouse(mouse) = event
                    && crate::console::actions::handle_column_click(
                        self.state,
                        mouse,
                        self.config,
                        self.shared_config,
                        self.action_tx,
                    )
                {
                    self.vim_state.cancel_pending_command();
                    return Ok(None);
                }
                match handle_mouse_event(&event, self.state, self.textarea, now) {
                    MouseFlow::NotMouse => {}
                    MouseFlow::Handled => {
                        crate::surfaces::schedule::request_records(self.state, self.action_tx);
                        self.vim_state.cancel_pending_command();
                        return Ok(None);
                    }
                    MouseFlow::SyntheticEnter => {
                        self.vim_state.cancel_pending_command();
                        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
                        let event = Event::Key(key);
                        return self.route_status_key(&event, &key, &mut clear_terminal);
                    }
                    MouseFlow::OpenAgent(task_id) => {
                        self.vim_state.cancel_pending_command();
                        crate::agent_workspace_actions::open_agent_task(
                            self.state,
                            self.action_tx,
                            &task_id,
                        );
                        return Ok(None);
                    }
                    MouseFlow::ReturnToMain => {
                        self.vim_state.cancel_pending_command();
                        crate::agent_workspace_actions::return_to_main(self.state, self.action_tx);
                        return Ok(None);
                    }
                }
                let Event::Key(key) = &event else {
                    return Ok(None);
                };
                if self.state.review_comment_waits_for_enter
                    && key.code == KeyCode::Enter
                    && key.modifiers.is_empty()
                {
                    match key.kind {
                        crossterm::event::KeyEventKind::Repeat => return Ok(None),
                        crossterm::event::KeyEventKind::Press => {
                            self.state.review_comment_waits_for_enter = false;
                        }
                        crossterm::event::KeyEventKind::Release => {}
                    }
                }
                match handle_key_event_preflight(
                    *key,
                    self.state,
                    self.config,
                    self.action_tx,
                    self.vim_state,
                    !self.textarea.is_empty(),
                    || clear_terminal(),
                )? {
                    KeyEventFlow::Continue => return Ok(None),
                    KeyEventFlow::Exit(code) => return Ok(Some(code)),
                    KeyEventFlow::Unhandled => {}
                }
                self.route_status_key(&event, key, &mut clear_terminal)
            }
        }
    }

    fn route_status_key(
        &mut self,
        event: &Event,
        key: &KeyEvent,
        clear_terminal: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<Option<i32>> {
        match handle_status_key(
            event,
            key,
            self.state,
            self.config,
            self.shared_config,
            self.action_tx,
            self.preloaded_transcript,
            self.textarea,
            self.vim_state,
            self.theme,
            self.initial_prompt.clone(),
            clear_terminal,
        )? {
            StatusKeyFlow::Continue => Ok(None),
            StatusKeyFlow::Exit(code) => Ok(Some(code)),
        }
    }
}

#[cfg(test)]
mod tests;
