//! Insert-escape flush orchestration: input-ownership preprocessing that
//! flushes a pending Vim insert-escape sequence before paste/submit/shortcut
//! routing. Extracted from `app.rs` (TUI convergence slice 1); the routing
//! enum lives beside the policy it serves.

use ratatui::crossterm::event::{Event, KeyEventKind};
use std::time::Instant;

use crate::composer_input_actions::{refresh_input_menus, sync_vim_mode_label};
use crate::composer_textarea::textarea_typing_range;
use crate::theme::Theme;
use crate::types::AppState;
use crate::untyped_memory::InputBefore;
use crate::vim::{PendingInsertEscapeFlow, VimState};
use orca_core::config::RunConfig;
use ratatui_textarea::{Input, TextArea};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PendingInsertEscapeRouting {
    Continue,
    Consumed,
}

/// Writes the key vim held, if any, as what the person typed. Within an input
/// event, the renderer loop reads that edit with the event's own; outside
/// one, nothing else would.
pub(crate) fn write_held_key(
    state: &mut AppState,
    vim_state: &mut VimState,
    textarea: &mut TextArea<'_>,
) -> bool {
    write_held_key_when(state, vim_state, textarea, |vim_state, textarea| {
        vim_state.flush_pending_insert_escape(textarea)
    })
}

fn write_held_key_when(
    state: &mut AppState,
    vim_state: &mut VimState,
    textarea: &mut TextArea<'_>,
    write: impl FnOnce(&mut VimState, &mut TextArea<'_>) -> bool,
) -> bool {
    if vim_state.held_key().is_none() {
        return false;
    }
    let before = InputBefore::read(&state.mention_bindings, textarea, vim_state);
    let replaced = textarea_typing_range(textarea);
    if !write(vim_state, textarea) {
        return false;
    }
    state.untyped_memory.after_event(
        &mut state.mention_bindings,
        before,
        Some(replaced),
        textarea,
        vim_state,
    );
    true
}

fn refresh_after_insert_escape_flush(
    state: &mut AppState,
    config: &RunConfig,
    textarea: &TextArea<'_>,
) {
    state.reset_history_navigation();
    refresh_input_menus(textarea, state, config);
}

pub(crate) fn resolve_pending_insert_escape_before_routing(
    event: &Event,
    now: Instant,
    vim_state: &mut VimState,
    textarea: &mut TextArea<'_>,
    state: &mut AppState,
    config: &RunConfig,
    theme: &Theme,
) -> PendingInsertEscapeRouting {
    let Event::Key(key) = event else {
        return PendingInsertEscapeRouting::Continue;
    };
    if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return PendingInsertEscapeRouting::Continue;
    }
    match vim_state.resolve_pending_insert_escape(&Input::from(event.clone()), now, textarea) {
        PendingInsertEscapeFlow::Consumed => {
            vim_state.configure_textarea(textarea, theme);
            sync_vim_mode_label(state, vim_state);
            PendingInsertEscapeRouting::Consumed
        }
        PendingInsertEscapeFlow::Flushed => {
            refresh_after_insert_escape_flush(state, config, textarea);
            PendingInsertEscapeRouting::Continue
        }
        PendingInsertEscapeFlow::NoPending => PendingInsertEscapeRouting::Continue,
    }
}

pub(crate) fn flush_pending_insert_escape_before_non_key(
    vim_state: &mut VimState,
    textarea: &mut TextArea<'_>,
    state: &mut AppState,
    config: &RunConfig,
) -> bool {
    if !vim_state.flush_pending_insert_escape(textarea) {
        return false;
    }
    refresh_after_insert_escape_flush(state, config, textarea);
    true
}

pub(crate) fn flush_expired_insert_escape(
    now: Instant,
    vim_state: &mut VimState,
    textarea: &mut TextArea<'_>,
    state: &mut AppState,
    config: &RunConfig,
) -> bool {
    if !write_held_key_when(state, vim_state, textarea, |vim_state, textarea| {
        vim_state.flush_expired_insert_escape(now, textarea)
    }) {
        return false;
    }
    refresh_after_insert_escape_flush(state, config, textarea);
    true
}
