//! The console's terminal drawer: main's background commands, polled while
//! the console is open, with a bounded copy of each one's output.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Position;

use orca_runtime::terminal_view::{TerminalOutputPage, TerminalTaskState, TerminalTaskView};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::chrome::{self, HINT_SEPARATOR};

use crate::protocol::{TerminalReadRequest, TerminalReadResult, UserAction};
use crate::theme::Theme;
use crate::types::AppState;

/// Read tokens rise for the whole process, so a late answer meant for an
/// earlier drawer never matches a new one's read.
static NEXT_READ_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    /// How many times the output rows were built from a buffer.
    static ROW_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often the console asks for main's background commands.
pub(crate) const LIST_INTERVAL: Duration = Duration::from_secs(1);
/// How often an open drawer asks for a running command's new output.
pub(crate) const PAGE_INTERVAL: Duration = Duration::from_millis(250);
/// The most output the drawer keeps for one command.
pub(crate) const KEPT_BYTES: usize = 256 * 1024;
/// A read still unanswered after this no longer holds back the next one.
const READ_GRACE: Duration = Duration::from_secs(5);
/// Shown above the kept output once earlier output was dropped.
pub(crate) const DROPPED_LINE: &str = "… earlier output not kept";
/// Shown before the first page of a command arrives.
const READING_LINE: &str = "Reading output…";
/// The widest a command's tab gets in the header.
const TAB_MAX_WIDTH: usize = 20;
/// Shown when the runtime no longer has the command's output.
pub(crate) const FALLBACK_LINE: &str =
    "Live output is no longer kept. Showing what the conversation recorded.";

#[derive(Default)]
pub(crate) struct TerminalDrawer {
    open: bool,
    selected: Option<String>,
    tasks: Vec<TerminalTaskView>,
    buffers: HashMap<String, TerminalBuffer>,
    /// Whether the body follows new output.
    pub(crate) follow: bool,
    /// The output line shown at the top while not following; `None` is the
    /// top of what is kept.
    anchor: Option<RowAnchor>,
    /// Said in the header until the next drawer key.
    notice: Option<String>,
    in_flight: Option<(u64, Instant)>,
    /// Main's thread, as the last read said.
    thread: Option<String>,
    /// Why the last read failed, until a read succeeds.
    error: Option<String>,
    next_list_at: Option<Instant>,
    next_page_at: Option<Instant>,
    /// Where the last frame drew the drawer, for the mouse.
    pub(crate) painted: TerminalHits,
    rows: RowsCache,
}

/// The drawer's clickable areas, as last painted.
#[derive(Default)]
pub(crate) struct TerminalHits {
    pub(crate) header: Option<Rect>,
    /// The `▾ Terminal` title, which closes the drawer.
    title: Option<Rect>,
    pub(crate) tabs: Vec<(Rect, String)>,
    pub(crate) body: Option<Rect>,
    /// The output lines last drawn, the first one shown, and the rows for
    /// them, so the keys scroll what is on screen.
    lines: usize,
    start: usize,
    rows: usize,
}

/// The drawer's rows as last built, kept while the output and width stay the
/// same, so a frame with nothing new does not rebuild them.
#[derive(Default)]
struct RowsCache {
    key: Option<RowKey>,
    lines: Vec<Line<'static>>,
    /// Which output line each row shows.
    anchors: Vec<Option<RowAnchor>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RowKey {
    id: String,
    epoch: u64,
    revision: u64,
    width: u16,
}

/// An output row by the line it shows: the line's number since the command
/// started (in this run of the buffer) and the wrapped row within it. Lines
/// dropped from the front don't move it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RowAnchor {
    epoch: u64,
    line: usize,
    row: usize,
}

const TITLE: &str = "▾ Terminal";
const ENDED_NOTICE: &str = "This command has ended.";
const STOP_BODY: &str = "The process is ended. The model sees the command as stopped.";

#[derive(Default)]
struct TerminalBuffer {
    raw: String,
    next_offset: usize,
    dropped: bool,
    eof: bool,
    /// The runtime no longer has this command's output.
    gone: bool,
    /// The next page starts mid-stream, so its first, partial line is left out.
    mid_line: bool,
    /// A page has arrived.
    read: bool,
    /// Lines trimmed from the front, so line numbers stay put.
    dropped_lines: usize,
    /// Bumped when the kept text restarts, which renumbers the lines.
    epoch: u64,
    /// Bumped on every change, so built rows can be reused until then.
    revision: u64,
}

impl TerminalBuffer {
    /// A buffer that starts reading at `offset`, leaving out what came before.
    fn starting_at(offset: usize) -> Self {
        Self {
            next_offset: offset,
            dropped: offset > 0,
            mid_line: offset > 0,
            ..Self::default()
        }
    }

    fn append(&mut self, page: TerminalOutputPage) {
        if page.offset != self.next_offset {
            return;
        }
        if page.omitted_before > 0 {
            // What came between is gone, so the kept text would not join up.
            self.raw.clear();
            self.dropped = true;
            self.dropped_lines = 0;
            self.epoch += 1;
        }
        self.read = true;
        self.revision += 1;
        let mut text = page.text.as_str();
        if std::mem::take(&mut self.mid_line)
            && let Some(line_end) = text.find('\n')
        {
            text = &text[line_end + 1..];
        }
        self.raw.push_str(text);
        self.next_offset = page.next_offset;
        self.eof = page.eof;
        if self.raw.len() > KEPT_BYTES {
            let excess = ceil_char_boundary(&self.raw, self.raw.len() - KEPT_BYTES);
            let cut = self.raw[excess..]
                .find('\n')
                .map_or(excess, |line_end| excess + line_end + 1);
            self.dropped_lines += self.raw[..cut].matches('\n').count();
            self.raw.drain(..cut);
            self.dropped = true;
        }
    }
}

fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

impl TerminalDrawer {
    /// The command whose output the open drawer still needs to read.
    fn page_wanted(&self) -> Option<&str> {
        let id = self.selected.as_deref().filter(|_| self.open)?;
        let finished = self
            .buffers
            .get(id)
            .is_some_and(|buffer| buffer.eof || buffer.gone);
        (!finished).then_some(id)
    }
}

/// Main's background commands, as last read.
pub(crate) fn listed(state: &AppState) -> &[TerminalTaskView] {
    state
        .console
        .as_ref()
        .map_or(&[], |console| console.terminal.tasks.as_slice())
}

impl super::ConsoleState {
    pub(crate) fn terminal_is_open(&self) -> bool {
        self.terminal.open
    }
}

pub(crate) fn is_open(state: &AppState) -> bool {
    state
        .console
        .as_ref()
        .is_some_and(|console| console.terminal.open)
}

/// Opens the drawer on a command; its output is read from the next tick.
pub(crate) fn open_on(state: &mut AppState, task_id: &str) {
    let Some(console) = state.console.as_mut() else {
        return;
    };
    let drawer = &mut console.terminal;
    drawer.open = true;
    drawer.selected = Some(task_id.to_owned());
    drawer.follow = true;
    drawer.anchor = None;
    drawer.notice = None;
    drawer.next_page_at = None;
}

/// Opens the drawer on a command and gives it the keyboard.
pub(crate) fn open_and_focus(state: &mut AppState, task_id: &str) {
    open_on(state, task_id);
    if let Some(console) = state.console.as_mut() {
        console.focus = super::ConsoleFocus::Drawer;
    }
}

/// Esc in the drawer: closes it and gives the keyboard back to the composer.
pub(crate) fn escape(state: &mut AppState) -> bool {
    let Some(console) = state.console.as_mut() else {
        return false;
    };
    if console.focus != super::ConsoleFocus::Drawer {
        return false;
    }
    console.terminal.open = false;
    console.focus = super::ConsoleFocus::Center;
    true
}

/// Keys while the drawer has focus. Every key is the drawer's.
pub(crate) fn handle_key(state: &mut AppState, key: KeyEvent) -> bool {
    if !is_open(state) {
        if let Some(console) = state.console.as_mut() {
            console.focus = super::ConsoleFocus::Center;
        }
        return false;
    }
    if !(key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT) {
        return true;
    }
    let drawer = &mut state.console.as_mut().expect("console is open").terminal;
    drawer.notice = None;
    let page = drawer.painted.rows.saturating_sub(1).max(1) as isize;
    match key.code {
        KeyCode::Up => scroll_by(drawer, -1),
        KeyCode::Down => scroll_by(drawer, 1),
        KeyCode::PageUp => scroll_by(drawer, -page),
        KeyCode::PageDown => scroll_by(drawer, page),
        KeyCode::Home => {
            drawer.follow = drawer.painted.lines <= drawer.painted.rows;
            drawer.anchor = None;
        }
        KeyCode::End => drawer.follow = true,
        KeyCode::Left => switch(state, -1),
        KeyCode::Right => switch(state, 1),
        KeyCode::Char('x') => request_stop(state),
        _ => {}
    }
    true
}

fn scroll_by(drawer: &mut TerminalDrawer, delta: isize) {
    let bottom = drawer.painted.lines.saturating_sub(drawer.painted.rows);
    let current = if drawer.follow {
        bottom
    } else {
        drawer.painted.start.min(bottom)
    };
    let next = current.saturating_add_signed(delta).min(bottom);
    drawer.anchor = drawer.rows.anchors.get(next).copied().flatten();
    drawer.follow = next >= bottom;
}

/// Selects the command `step` tabs away, if there is one.
fn switch(state: &mut AppState, step: isize) {
    let tabs = tabs(state);
    let drawer = &state.console.as_ref().expect("console is open").terminal;
    let Some(index) = tabs
        .iter()
        .position(|tab| Some(tab.id.as_str()) == drawer.selected.as_deref())
    else {
        return;
    };
    if let Some(tab) = index
        .checked_add_signed(step)
        .and_then(|index| tabs.get(index))
    {
        let id = tab.id.clone();
        open_on(state, &id);
    }
}

/// `x`: asks before stopping a running command, or says it has ended.
fn request_stop(state: &mut AppState) {
    let drawer = &state.console.as_ref().expect("console is open").terminal;
    let Some(id) = drawer.selected.clone() else {
        return;
    };
    let running = drawer
        .tasks
        .iter()
        .find(|task| task.task_id == id)
        .filter(|task| task.state.is_running());
    let Some(task) = running else {
        state
            .console
            .as_mut()
            .expect("console is open")
            .terminal
            .notice = Some(ENDED_NOTICE.into());
        return;
    };
    let name = crate::command_surface::single_line(&task.description);
    state.confirm = Some(crate::command_surface::ConfirmRequest {
        title: format!("Stop {name}"),
        body: vec![STOP_BODY.into()],
        confirm_label: "Stop".into(),
        action: UserAction::StopTerminalTask { task_id: id }.into(),
    });
}

/// What a stop the drawer asked for came to.
pub(crate) fn apply_stopped(state: &mut AppState, task_id: &str, result: Result<bool, String>) {
    let name = command_name(state, task_id);
    let Some(console) = state.console.as_mut() else {
        return;
    };
    let drawer = &mut console.terminal;
    drawer.notice = Some(match result {
        Ok(true) => format!("Stopped {name}."),
        Ok(false) => format!("{name} had already ended."),
        Err(error) => error,
    });
    // Show how it ended without waiting for the next poll.
    drawer.next_list_at = None;
}

fn command_name(state: &AppState, task_id: &str) -> String {
    let listed = listed(state)
        .iter()
        .find(|task| task.task_id == task_id)
        .map(|task| task.description.as_str());
    let recorded = state
        .command_tasks()
        .iter()
        .find(|task| task.id == task_id)
        .map(|task| task.description.as_str());
    crate::command_surface::single_line(listed.or(recorded).unwrap_or(task_id))
}

/// A click in the drawer: a tab selects its command, the title closes the
/// drawer, anywhere else gives the drawer the keyboard.
pub(crate) fn click(state: &mut AppState, position: Position) -> bool {
    let Some(console) = state.console.as_mut() else {
        return false;
    };
    let painted = &console.terminal.painted;
    let inside = |area: Option<Rect>| area.is_some_and(|area| area.contains(position));
    if !inside(painted.header) && !inside(painted.body) {
        return false;
    }
    if inside(painted.title) {
        console.terminal.open = false;
        console.focus = super::ConsoleFocus::Center;
        return true;
    }
    let tab = painted
        .tabs
        .iter()
        .find(|(area, _)| area.contains(position))
        .map(|(_, id)| id.clone());
    match tab {
        Some(id) => open_and_focus(state, &id),
        None => console.focus = super::ConsoleFocus::Drawer,
    }
    true
}

/// The wheel over the drawer scrolls its output.
pub(crate) fn scroll(state: &mut AppState, position: Position, lines: i32) -> bool {
    let Some(console) = state.console.as_mut() else {
        return false;
    };
    let drawer = &mut console.terminal;
    let over = [drawer.painted.header, drawer.painted.body]
        .into_iter()
        .flatten()
        .any(|area| area.contains(position));
    if !drawer.open || !over {
        return false;
    }
    scroll_by(drawer, lines as isize);
    true
}

/// Closes the drawer and keeps what it read. Says whether it was open.
pub(crate) fn close(state: &mut AppState) -> bool {
    let Some(console) = state.console.as_mut() else {
        return false;
    };
    if console.focus == super::ConsoleFocus::Drawer {
        console.focus = super::ConsoleFocus::Center;
    }
    std::mem::take(&mut console.terminal.open)
}

/// A new, resumed or switched conversation: its commands are not these.
pub(crate) fn conversation_changed(state: &mut AppState) {
    close(state);
    if let Some(console) = state.console.as_mut() {
        console.terminal = TerminalDrawer::default();
    }
}

/// Sends the next read when one is due. Returns how long until the next one
/// is due, or `None` when nothing will be read.
pub(crate) fn tick(state: &mut AppState, now: Instant) -> Option<Duration> {
    if state.console_layout() == super::ConsoleLayout::Off {
        return None;
    }
    let event_tx = state.event_tx.clone();
    let drawer = &mut state.console.as_mut()?.terminal;
    if let Some((_, sent)) = drawer.in_flight {
        let waited = now.saturating_duration_since(sent);
        if waited < READ_GRACE {
            return Some(READ_GRACE - waited);
        }
        drawer.in_flight = None;
    }
    let page_task = drawer.page_wanted().map(str::to_owned);
    let due = |at: Option<Instant>| at.is_none_or(|at| now >= at);
    let page_due = page_task.is_some() && due(drawer.next_page_at);
    let list_due = due(drawer.next_list_at);
    if list_due || page_due {
        let token = NEXT_READ_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let offset = page_task.as_deref().map_or(0, |id| read_offset(drawer, id));
        let request = TerminalReadRequest {
            token,
            task_id: page_task.clone(),
            offset,
            list: list_due,
        };
        // Never wait on the action channel from the frame: when it is full,
        // try again shortly instead.
        if event_tx
            .try_send(UserAction::ReadTerminal(request))
            .is_err()
        {
            return Some(PAGE_INTERVAL);
        }
        drawer.in_flight = Some((token, now));
        if list_due {
            drawer.next_list_at = Some(now + LIST_INTERVAL);
        }
        if page_task.is_some() {
            drawer.next_page_at = Some(now + PAGE_INTERVAL);
        }
        return Some(READ_GRACE);
    }
    let page_at = page_task.and(drawer.next_page_at);
    let next = [drawer.next_list_at, page_at].into_iter().flatten().min()?;
    Some(next.saturating_duration_since(now))
}

/// Where the next read of `id` starts. A command is read from where the kept
/// output would start, so opening a long one shows its end, and one that has
/// printed more than can be kept since the last read jumps ahead.
fn read_offset(drawer: &mut TerminalDrawer, id: &str) -> usize {
    let total = drawer
        .tasks
        .iter()
        .find(|task| task.task_id == id)
        .map_or(0, |task| task.output_bytes);
    let tail = total.saturating_sub(KEPT_BYTES);
    let buffer = drawer
        .buffers
        .entry(id.to_owned())
        .or_insert_with(|| TerminalBuffer::starting_at(tail));
    if tail > buffer.next_offset {
        let epoch = buffer.epoch + 1;
        *buffer = TerminalBuffer {
            epoch,
            ..TerminalBuffer::starting_at(tail)
        };
    }
    buffer.next_offset
}

/// Applies an answered read. A read the drawer no longer waits for, from
/// before a conversation change, is dropped.
pub(crate) fn apply_read(
    state: &mut AppState,
    request: TerminalReadRequest,
    result: Result<TerminalReadResult, String>,
) {
    let Some(console) = state.console.as_mut() else {
        return;
    };
    let drawer = &mut console.terminal;
    if drawer.in_flight.map(|(token, _)| token) != Some(request.token) {
        return;
    }
    drawer.in_flight = None;
    // A failed read keeps what is shown and says why; the next poll tries
    // again.
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            drawer.error = Some(error);
            return;
        }
    };
    drawer.error = None;
    // Main's thread changed: a resumed or switched conversation. Its commands
    // are not the ones shown, and a page asked for the old ones is dropped.
    if drawer
        .thread
        .as_deref()
        .is_some_and(|thread| thread != result.thread_id)
    {
        conversation_changed(state);
        if let Some(console) = state.console.as_mut() {
            console.terminal.thread = Some(result.thread_id);
            console.terminal.tasks = result.tasks.unwrap_or_default();
        }
        return;
    }
    drawer.thread = Some(result.thread_id);
    if let Some(tasks) = result.tasks {
        drawer.tasks = tasks;
        let tasks = &drawer.tasks;
        let selected = drawer.selected.as_deref();
        drawer.buffers.retain(|id, _| {
            selected == Some(id.as_str()) || tasks.iter().any(|task| task.task_id == *id)
        });
    }
    let Some(task_id) = request.task_id else {
        return;
    };
    let total = drawer
        .tasks
        .iter()
        .find(|task| task.task_id == task_id)
        .map(|task| task.output_bytes);
    let buffer = drawer.buffers.entry(task_id).or_default();
    match result.page {
        Some(page) => {
            buffer.gone = false;
            // A full page means more is probably waiting; a page rounds down
            // to a character boundary, so allow a few bytes short.
            let full = page.next_offset.saturating_sub(page.offset)
                >= crate::protocol::TERMINAL_PAGE_BYTES.saturating_sub(3);
            buffer.append(page);
            // More is already waiting: ask for it without the usual wait.
            let behind = total.is_some_and(|total| total > buffer.next_offset);
            if (full || behind) && !buffer.eof {
                drawer.next_page_at = None;
            }
        }
        None => buffer.gone = true,
    }
}

/// The selected command's output as drawer lines, wrapped to `width`.
#[cfg(test)]
pub(crate) fn visible_lines(state: &AppState, theme: &Theme, width: u16) -> Vec<Line<'static>> {
    output_rows(state, theme, width)
        .into_iter()
        .map(|(line, _)| line)
        .collect()
}

/// The drawer's rows, each with the output line it shows, if any.
fn output_rows(
    state: &AppState,
    theme: &Theme,
    width: u16,
) -> Vec<(Line<'static>, Option<RowAnchor>)> {
    let Some(drawer) = state.console.as_ref().map(|console| &console.terminal) else {
        return Vec::new();
    };
    let Some(id) = drawer.selected.as_deref() else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    let Some(buffer) = drawer
        .buffers
        .get(id)
        .filter(|buffer| buffer.read || buffer.gone)
    else {
        lines.push((Line::styled(READING_LINE, theme.muted_style()), None));
        return lines;
    };
    if buffer.gone {
        lines.push((Line::styled(FALLBACK_LINE, theme.muted_style()), None));
        if let Some(message) = recorded_output(state, id) {
            lines.extend(
                crate::ui::build_lines_for_message_after(
                    None,
                    message,
                    theme,
                    usize::from(width),
                    state.tick,
                    true,
                    None,
                )
                .into_iter()
                .map(|line| (line, None)),
            );
        }
        return lines;
    }
    if buffer.dropped {
        lines.push((Line::styled(DROPPED_LINE, theme.muted_style()), None));
    }
    #[cfg(test)]
    ROW_BUILDS.with(|builds| builds.set(builds.get() + 1));
    let text = crate::terminal_output::printable_output(&buffer.raw);
    for (index, line) in text.lines().enumerate() {
        let wrapped = crate::transcript_view::wrap_styled_line(Line::raw(line.to_owned()), width);
        lines.extend(wrapped.into_iter().enumerate().map(|(row, line)| {
            let anchor = RowAnchor {
                epoch: buffer.epoch,
                line: buffer.dropped_lines + index,
                row,
            };
            (line, Some(anchor))
        }));
    }
    lines
}

/// The transcript row that last reported this command.
fn recorded_output<'a>(
    state: &'a AppState,
    task_id: &str,
) -> Option<&'a crate::transcript_state::ChatMessage> {
    state
        .transcript
        .messages
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, message)| {
            state
                .command_row_task(index)
                .is_some_and(|(id, _)| id == task_id)
                .then_some(message)
        })
}

/// The drawer's height in a center column of `center_height` rows: a third,
/// from six to sixteen rows, or the header alone in a short center.
pub(crate) fn drawer_height(center_height: u16) -> u16 {
    if center_height < 16 {
        1
    } else {
        (center_height / 3).clamp(6, 16)
    }
}

/// How the selected command stands, as the header's right end says it.
fn state_label(state: &TerminalTaskState, started_at_ms: i64, now_ms: i64) -> String {
    match state {
        TerminalTaskState::Running => {
            let elapsed = u64::try_from((now_ms - started_at_ms).max(0) / 1000).unwrap_or(0);
            format!(
                "running{HINT_SEPARATOR}{}",
                crate::ui::format_elapsed_compact(elapsed)
            )
        }
        TerminalTaskState::Exited { code: Some(code) }
        | TerminalTaskState::Failed { code: Some(code) } => format!("exit {code}"),
        TerminalTaskState::Exited { code: None } | TerminalTaskState::Failed { code: None } => {
            "failed".into()
        }
        TerminalTaskState::Stopped => "stopped".into(),
        TerminalTaskState::TimedOut => "timed out".into(),
    }
}

/// A command's tab: its status marker and its command, truncated.
struct Tab {
    id: String,
    name: String,
    status: orca_core::task_types::TaskStatus,
}

fn tabs(state: &AppState) -> Vec<Tab> {
    let drawer = &state.console.as_ref().expect("console is open").terminal;
    let mut tabs: Vec<Tab> = drawer
        .tasks
        .iter()
        .map(|task| Tab {
            id: task.task_id.clone(),
            name: crate::command_surface::single_line(&task.description),
            status: super::overview::terminal_status(&task.state),
        })
        .collect();
    // A command the runtime no longer lists still gets its tab, from the
    // task list, so the drawer says what it shows.
    if let Some(id) = drawer.selected.as_deref()
        && !tabs.iter().any(|tab| tab.id == id)
    {
        let task = state.command_tasks().iter().find(|task| task.id == id);
        tabs.push(Tab {
            id: id.to_owned(),
            name: crate::command_surface::single_line(
                task.map_or(id, |task| task.description.as_str()),
            ),
            status: task.map_or(orca_core::task_types::TaskStatus::Completed, |task| {
                task.status
            }),
        });
    }
    tabs
}

/// The header row, with each tab's columns, as `(line, [(start, width, id)])`.
fn header_parts(
    state: &AppState,
    theme: &Theme,
    width: u16,
    now_ms: i64,
) -> (Line<'static>, Vec<(u16, u16, String)>) {
    let drawer = &state.console.as_ref().expect("console is open").terminal;
    let selected = drawer.selected.as_deref();
    let width = usize::from(width);
    let focused =
        state.console.as_ref().expect("console is open").focus == super::ConsoleFocus::Drawer;
    let mut right = String::new();
    if let Some(notice) = drawer.notice.as_ref().or(drawer.error.as_ref()) {
        right.push_str(notice);
    } else {
        if !drawer.follow {
            right.push_str("End to follow");
            right.push_str(HINT_SEPARATOR);
        }
        let selected_task = drawer
            .tasks
            .iter()
            .find(|task| Some(task.task_id.as_str()) == selected);
        match selected_task {
            Some(task) => right.push_str(&state_label(&task.state, task.started_at_ms, now_ms)),
            None => {
                if let Some(task) =
                    selected.and_then(|id| state.command_tasks().iter().find(|task| task.id == id))
                {
                    right.push_str(super::overview::task_status(task.status));
                }
            }
        }
    }
    let title = TITLE;
    let tabs = tabs(state);
    let tab_text = |tab: &Tab| {
        format!(
            "● {}",
            chrome::truncate_renderer_width(&tab.name, TAB_MAX_WIDTH)
        )
    };
    let selected_index = tabs
        .iter()
        .position(|tab| Some(tab.id.as_str()) == selected);
    // The selected tab always shows; the state or notice gets what is left
    // after it, with room for a `+N`.
    let selected_cost = selected_index.map_or(0, |index| 2 + tab_text(&tabs[index]).width());
    let right_room = width.saturating_sub(title.width() + selected_cost + 6);
    let right = chrome::truncate_renderer_width(&right, right_room);
    let overflow_width = |hidden: usize| {
        if hidden == 0 {
            0
        } else {
            format!("  +{hidden}").width()
        }
    };
    // Room for the other tabs between the title and the state.
    let budget = width.saturating_sub(title.width() + right.width() + 2);
    let mut shown = vec![false; tabs.len()];
    let mut used = 0;
    if let Some(index) = selected_index {
        shown[index] = true;
        used = selected_cost;
    }
    for index in (0..tabs.len()).filter(|index| Some(*index) != selected_index) {
        let cost = 2 + tab_text(&tabs[index]).width();
        let hidden_after = shown.iter().filter(|shown| !**shown).count() - 1;
        if used + cost + overflow_width(hidden_after) <= budget {
            shown[index] = true;
            used += cost;
        }
    }
    let hidden = shown.iter().filter(|shown| !**shown).count();

    let mut spans = vec![Span::styled(title, theme.accent_style())];
    let mut column = title.width();
    let mut hits = Vec::new();
    for tab in tabs
        .iter()
        .enumerate()
        .filter(|(index, _)| shown[*index])
        .map(|(_, tab)| tab)
    {
        spans.push(Span::raw("  "));
        column += 2;
        let text = tab_text(tab);
        let tab_width = text.width();
        let is_selected = Some(tab.id.as_str()) == selected;
        spans.push(chrome::surface_item_marker(
            theme.task_status_style(tab.status),
        ));
        let name = text.trim_start_matches('●').to_owned();
        let style = if !is_selected {
            theme.muted_style()
        } else if focused {
            theme.accent_style().add_modifier(Modifier::UNDERLINED)
        } else {
            ratatui::style::Style::default()
                .fg(theme.text)
                .add_modifier(Modifier::UNDERLINED)
        };
        spans.push(Span::styled(name, style));
        hits.push((column as u16, tab_width as u16, tab.id.clone()));
        column += tab_width;
    }
    if hidden > 0 {
        let more = format!("  +{hidden}");
        column += more.width();
        spans.push(Span::styled(more, theme.muted_style()));
    }
    let gap = width.saturating_sub(column + right.width());
    if gap > 0 && !right.is_empty() {
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(right, theme.muted_style()));
    }
    (Line::from(spans), hits)
}

#[cfg(test)]
pub(crate) fn header_line(
    state: &AppState,
    theme: &Theme,
    width: u16,
    now_ms: i64,
) -> Line<'static> {
    header_parts(state, theme, width, now_ms).0
}

/// Draws the drawer: its header, then the selected command's output, and
/// its keys while it has focus.
pub(crate) fn render_drawer(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    theme: &Theme,
    now_ms: i64,
) {
    let (header, tab_columns) = header_parts(state, theme, area.width, now_ms);
    let header_area = Rect { height: 1, ..area };
    frame.render_widget(Paragraph::new(header), header_area);
    let focused =
        state.console.as_ref().expect("console is open").focus == super::ConsoleFocus::Drawer;
    let mut body = Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(1),
        ..area
    };
    if focused && body.height >= 2 {
        let hints = hint_line(state, theme, body.width);
        body.height -= 1;
        frame.render_widget(
            Paragraph::new(hints),
            Rect::new(body.x, body.bottom(), body.width, 1),
        );
    }
    let key = row_key(state, body.width);
    let fresh = key.is_some()
        && state
            .console
            .as_ref()
            .expect("console is open")
            .terminal
            .rows
            .key
            == key;
    if !fresh {
        let (lines, anchors) = output_rows(state, theme, body.width).into_iter().unzip();
        state
            .console
            .as_mut()
            .expect("console is open")
            .terminal
            .rows = RowsCache {
            key,
            lines,
            anchors,
        };
    }
    let drawer = &mut state.console.as_mut().expect("console is open").terminal;
    let rows = usize::from(body.height);
    let count = drawer.rows.lines.len();
    let bottom = count.saturating_sub(rows);
    let start = if drawer.follow {
        bottom
    } else {
        anchored_row(&drawer.rows.anchors, drawer.anchor).min(bottom)
    };
    let visible: Vec<_> = drawer
        .rows
        .lines
        .iter()
        .skip(start)
        .take(rows)
        .cloned()
        .collect();
    if body.height > 0 {
        frame.render_widget(Paragraph::new(visible), body);
    }
    drawer.painted = TerminalHits {
        header: Some(header_area),
        title: Some(Rect::new(area.x, area.y, TITLE.width() as u16, 1)),
        tabs: tab_columns
            .into_iter()
            .map(|(start, width, id)| (Rect::new(area.x + start, area.y, width, 1), id))
            .collect(),
        body: (area.height > 1).then(|| Rect {
            y: area.y + 1,
            height: area.height - 1,
            ..area
        }),
        lines: count,
        start,
        rows,
    };
}

/// What the built rows depend on, when they come from kept output. Other
/// rows (reading, or the recorded fallback) are cheap and built each frame.
fn row_key(state: &AppState, width: u16) -> Option<RowKey> {
    let drawer = &state.console.as_ref()?.terminal;
    let id = drawer.selected.as_deref()?;
    let buffer = drawer
        .buffers
        .get(id)
        .filter(|buffer| buffer.read && !buffer.gone)?;
    Some(RowKey {
        id: id.to_owned(),
        epoch: buffer.epoch,
        revision: buffer.revision,
        width,
    })
}

/// The row an anchor is on now: the first row at or after its line. An
/// anchor from before the kept text restarted, or none, is the top.
fn anchored_row(anchors: &[Option<RowAnchor>], anchor: Option<RowAnchor>) -> usize {
    let Some(anchor) = anchor else {
        return 0;
    };
    let mut rows = anchors
        .iter()
        .enumerate()
        .filter_map(|(index, row)| Some((index, (*row)?)));
    match rows.clone().find(|(_, row)| row.epoch == anchor.epoch) {
        None => 0,
        Some(_) => rows
            .find(|(_, row)| row.epoch == anchor.epoch && *row >= anchor)
            .map_or(anchors.len(), |(index, _)| index),
    }
}

/// The drawer's keys, as far as they apply to the selected command.
fn hint_line(state: &AppState, theme: &Theme, width: u16) -> Line<'static> {
    let drawer = &state.console.as_ref().expect("console is open").terminal;
    let running = drawer.tasks.iter().any(|task| {
        Some(task.task_id.as_str()) == drawer.selected.as_deref() && task.state.is_running()
    });
    let mut items = Vec::new();
    if tabs(state).len() > 1 {
        items.push(("←→", "command"));
    }
    items.push(("↑↓", "scroll"));
    if !drawer.follow {
        items.push(("End", "follow"));
    }
    if running {
        items.push(("x", "stop"));
    }
    items.push(("Esc", "close"));
    chrome::hint_line(theme, usize::from(width), &items)
}

#[cfg(test)]
pub(crate) fn kept_text(state: &AppState, task_id: &str) -> String {
    state
        .console
        .as_ref()
        .and_then(|console| console.terminal.buffers.get(task_id))
        .map_or_else(String::new, |buffer| buffer.raw.clone())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use orca_runtime::terminal_view::{TerminalOutputPage, TerminalTaskState, TerminalTaskView};
    use ratatui::layout::Rect;

    use super::*;
    use crate::protocol::{TerminalReadRequest, TerminalReadResult, UserAction};
    use crate::theme::Theme;
    use crate::types::AppState;

    fn console_state() -> (AppState, crossbeam_channel::Receiver<UserAction>) {
        let (action_tx, action_rx) = crossbeam_channel::unbounded();
        let mut state = AppState::new(action_tx, "test".into(), "mock".into(), "/tmp".into());
        state.console = Some(Default::default());
        state.viewport.frame_area = Some(Rect::new(0, 0, 160, 40));
        (state, action_rx)
    }

    fn task(id: &str, state: TerminalTaskState) -> TerminalTaskView {
        TerminalTaskView {
            task_id: id.into(),
            description: format!("command {id}"),
            started_at_ms: 1,
            state,
            output_bytes: 0,
        }
    }

    fn page(id: &str, offset: usize, text: &str, eof: bool) -> TerminalOutputPage {
        TerminalOutputPage {
            task_id: id.into(),
            text: text.into(),
            offset,
            next_offset: offset + text.len(),
            omitted_before: 0,
            eof,
            state: if eof {
                TerminalTaskState::Exited { code: Some(0) }
            } else {
                TerminalTaskState::Running
            },
        }
    }

    /// The one read the drawer sent, if any.
    fn sent(actions: &crossbeam_channel::Receiver<UserAction>) -> Option<TerminalReadRequest> {
        let request = match actions.try_recv().ok()? {
            UserAction::ReadTerminal(request) => request,
            other => panic!("unexpected action {other:?}"),
        };
        assert!(actions.try_recv().is_err(), "one read at a time");
        Some(request)
    }

    fn answer(
        state: &mut AppState,
        request: TerminalReadRequest,
        tasks: Vec<TerminalTaskView>,
        page: Option<TerminalOutputPage>,
    ) {
        answer_from(state, "main-thread", request, tasks, page);
    }

    fn answer_from(
        state: &mut AppState,
        thread: &str,
        request: TerminalReadRequest,
        tasks: Vec<TerminalTaskView>,
        page: Option<TerminalOutputPage>,
    ) {
        let result = TerminalReadResult {
            thread_id: thread.into(),
            tasks: Some(tasks),
            page,
        };
        apply_read(state, request, Ok(result));
    }

    fn text_lines(state: &AppState) -> Vec<String> {
        visible_lines(state, &Theme::named(orca_core::config::ThemeName::Dark), 80)
            .into_iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn polling_reads_only_while_needed() {
        let (mut state, actions) = console_state();
        let start = Instant::now();
        let list = sent_after_tick(&mut state, &actions, start).expect("a first list read");
        assert_eq!(list.task_id, None);
        assert!(
            sent_after_tick(&mut state, &actions, start + Duration::from_millis(10)).is_none(),
            "one read in flight"
        );
        answer(
            &mut state,
            list,
            vec![task("a", TerminalTaskState::Running)],
            None,
        );
        assert!(
            sent_after_tick(&mut state, &actions, start + Duration::from_millis(500)).is_none(),
            "the list is read every second"
        );
        let list = sent_after_tick(&mut state, &actions, start + LIST_INTERVAL)
            .expect("the next list read");
        assert_eq!(list.task_id, None);
        answer(
            &mut state,
            list,
            vec![task("a", TerminalTaskState::Running)],
            None,
        );

        open_on(&mut state, "a");
        let at = start + LIST_INTERVAL + Duration::from_millis(10);
        let first = sent_after_tick(&mut state, &actions, at).expect("a page read");
        assert_eq!((first.task_id.as_deref(), first.offset), (Some("a"), 0));
        answer(
            &mut state,
            first,
            vec![task("a", TerminalTaskState::Running)],
            Some(page("a", 0, "one\n", false)),
        );
        assert!(sent_after_tick(&mut state, &actions, at + Duration::from_millis(100)).is_none());
        let next =
            sent_after_tick(&mut state, &actions, at + PAGE_INTERVAL).expect("the next page read");
        assert_eq!((next.task_id.as_deref(), next.offset), (Some("a"), 4));
        answer(
            &mut state,
            next,
            vec![task("a", TerminalTaskState::Running)],
            Some(page("a", 4, "", false)),
        );

        state.console = None;
        assert!(
            sent_after_tick(&mut state, &actions, at + Duration::from_secs(5)).is_none(),
            "nothing with the console closed"
        );
    }

    fn sent_after_tick(
        state: &mut AppState,
        actions: &crossbeam_channel::Receiver<UserAction>,
        now: Instant,
    ) -> Option<TerminalReadRequest> {
        tick(state, now);
        sent(actions)
    }

    #[test]
    fn a_noisy_command_keeps_the_buffer_bounded_and_reads_small() {
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let line = format!("{}\n", "x".repeat(99));
        let chunk = line.repeat(640); // 64 000 bytes per page
        let mut now = Instant::now();
        let mut offset = 0;
        for _ in 0..16 {
            let request = sent_after_tick(&mut state, &actions, now).expect("a read");
            assert_eq!(
                request.offset, offset,
                "each read continues where the last ended"
            );
            answer(
                &mut state,
                request,
                vec![task("a", TerminalTaskState::Running)],
                Some(page("a", offset, &chunk, false)),
            );
            offset += chunk.len();
            now += PAGE_INTERVAL;
        }
        let kept = kept_text(&state, "a");
        assert!(kept.len() <= KEPT_BYTES, "kept {} bytes", kept.len());
        assert!(
            kept.starts_with('x') && kept.ends_with('\n'),
            "trimmed at a line break"
        );
        assert_eq!(text_lines(&state)[0], DROPPED_LINE);
    }

    #[test]
    fn carriage_returns_and_escape_sequences_render_as_plain_text() {
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let now = Instant::now();
        let request = sent_after_tick(&mut state, &actions, now).unwrap();
        // The escape sequence is split across the two pages.
        answer(
            &mut state,
            request,
            vec![task("a", TerminalTaskState::Running)],
            Some(page("a", 0, "progress 10%\rprogress 100%\n\u{1b}[3", false)),
        );
        let request = sent_after_tick(&mut state, &actions, now + PAGE_INTERVAL).unwrap();
        let offset = request.offset;
        answer(
            &mut state,
            request,
            vec![task("a", TerminalTaskState::Running)],
            Some(page("a", offset, "1mred\u{1b}[0m done\n", false)),
        );
        assert_eq!(text_lines(&state), ["progress 100%", "red done"]);
    }

    #[test]
    fn an_ended_command_is_read_to_eof_then_left_alone() {
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let now = Instant::now();
        let request = sent_after_tick(&mut state, &actions, now).unwrap();
        answer(
            &mut state,
            request,
            vec![task("a", TerminalTaskState::Exited { code: Some(0) })],
            Some(page("a", 0, "done\n", true)),
        );
        for step in 1..=8 {
            if let Some(request) = sent_after_tick(&mut state, &actions, now + PAGE_INTERVAL * step)
            {
                assert_eq!(request.task_id, None, "only the list after EOF");
                answer(
                    &mut state,
                    request,
                    vec![task("a", TerminalTaskState::Exited { code: Some(0) })],
                    None,
                );
            }
        }
        assert_eq!(text_lines(&state), ["done"]);
    }

    #[test]
    fn dropped_output_falls_back_to_the_transcript() {
        use crate::transcript_state::ChatMessage;
        let (mut state, actions) = console_state();
        state.push_message(ChatMessage::ToolCall {
            id: "call".into(),
            name: "bash".into(),
            status: "completed".into(),
            target: None,
            memory_heading: None,
            output: Some(
                serde_json::json!({
                    "task_id": "a", "state": "running", "return_reason": "yielded",
                    "output": "recorded line\n",
                })
                .to_string(),
            ),
            diff: None,
            kind: None,
            expanded: true,
        });
        open_on(&mut state, "a");
        let request = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        answer(&mut state, request, Vec::new(), None);
        let lines = text_lines(&state);
        assert_eq!(lines[0], FALLBACK_LINE);
        assert!(
            lines.iter().any(|line| line.contains("recorded line")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_new_thread_closes_the_drawer_and_ignores_late_reads() {
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let request = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        state.console.as_mut().unwrap().focus = super::super::ConsoleFocus::Drawer;
        state.update(crate::protocol::TuiEvent::NewSessionStarted);
        assert!(!is_open(&state));
        assert_eq!(
            state.console.as_ref().unwrap().focus,
            super::super::ConsoleFocus::Center,
            "the keyboard goes back to the composer"
        );
        answer(
            &mut state,
            request,
            vec![task("a", TerminalTaskState::Running)],
            Some(page("a", 0, "late\n", false)),
        );
        assert!(listed(&state).is_empty(), "a late read is dropped");
        assert_eq!(kept_text(&state, "a"), "");
    }

    #[test]
    fn projection_resets_keep_the_drawer() {
        // Opening an agent, `/side`, or returning to main resets the view
        // projection; main's commands are the same, so the drawer stays.
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let request = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        let tasks = vec![task("a", TerminalTaskState::Running)];
        answer(
            &mut state,
            request,
            tasks,
            Some(page("a", 0, "kept\n", false)),
        );
        state.reset_view_projection();
        assert!(is_open(&state));
        assert_eq!(kept_text(&state, "a"), "kept\n");
    }

    #[test]
    fn a_new_main_thread_closes_the_drawer() {
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let now = Instant::now();
        let request = sent_after_tick(&mut state, &actions, now).unwrap();
        let tasks = vec![task("a", TerminalTaskState::Running)];
        answer_from(
            &mut state,
            "first",
            request,
            tasks,
            Some(page("a", 0, "old\n", false)),
        );
        let request = sent_after_tick(&mut state, &actions, now + LIST_INTERVAL).unwrap();
        let tasks = vec![task("b", TerminalTaskState::Running)];
        answer_from(&mut state, "second", request, tasks, None);
        assert!(
            !is_open(&state),
            "a resumed or switched conversation closes it"
        );
        assert_eq!(
            kept_text(&state, "a"),
            "",
            "the old commands' output is dropped"
        );
        assert_eq!(listed(&state).len(), 1);
        assert_eq!(listed(&state)[0].task_id, "b");
    }

    #[test]
    fn read_tokens_keep_rising_across_a_new_drawer() {
        let (mut state, actions) = console_state();
        let first = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        state.console = Some(Default::default());
        let second = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        assert!(
            second.token > first.token,
            "{} then {}",
            first.token,
            second.token
        );
        // The first drawer's late answer is not taken for the new one's.
        let tasks = vec![task("late", TerminalTaskState::Running)];
        answer(&mut state, first, tasks, None);
        assert!(listed(&state).is_empty());
    }

    #[test]
    fn drawer_height_follows_the_center() {
        assert_eq!(drawer_height(23), 7);
        assert_eq!(drawer_height(33), 11);
        assert_eq!(drawer_height(39), 13);
        assert_eq!(drawer_height(16), 6, "at least six rows");
        assert_eq!(drawer_height(60), 16, "at most sixteen rows");
        assert_eq!(drawer_height(15), 1, "the header only");
    }

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn the_header_lists_commands_and_the_selected_state() {
        use unicode_width::UnicodeWidthStr;
        let (mut state, actions) = console_state();
        let now_ms = 1_000_000;
        let listed = |id: &str, name: &str, ago: i64, state| TerminalTaskView {
            task_id: id.into(),
            description: name.into(),
            started_at_ms: now_ms - ago,
            state,
            output_bytes: 0,
        };
        open_on(&mut state, "dev");
        let request = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        answer(
            &mut state,
            request,
            vec![
                listed("dev", "npm run dev", 12_000, TerminalTaskState::Running),
                listed(
                    "test",
                    "cargo test",
                    50_000,
                    TerminalTaskState::Failed { code: Some(2) },
                ),
                listed("watch", "tsc --watch", 60_000, TerminalTaskState::Stopped),
            ],
            None,
        );
        let theme = Theme::named(orca_core::config::ThemeName::Dark);
        let header =
            |state: &AppState, width| line_text(&header_line(state, &theme, width, now_ms));

        let wide = header(&state, 160);
        assert!(wide.starts_with("▾ Terminal"), "{wide}");
        for name in ["npm run dev", "cargo test", "tsc --watch"] {
            assert!(wide.contains(name), "{wide}");
        }
        assert!(wide.ends_with("running · 12s"), "{wide}");
        assert!(wide.width() <= 160);
        open_on(&mut state, "test");
        assert!(header(&state, 160).ends_with("exit 2"));
        open_on(&mut state, "watch");
        let selected = header(&state, 160);
        assert!(selected.ends_with("stopped"), "{selected}");

        // Narrow: the selected command stays and the rest collapse into +N.
        let narrow = header(&state, 44);
        assert!(narrow.width() <= 44, "{narrow}");
        assert!(
            narrow.contains("tsc --watch") && narrow.contains("+2"),
            "{narrow}"
        );
    }

    #[test]
    fn a_long_command_keeps_its_tab_and_its_notice_in_the_header() {
        use unicode_width::UnicodeWidthStr;
        let (mut state, actions) = console_state();
        let long = "echo drawer-start; while [ ! -f release ]; do sleep 0.05; done; echo drawer-done; sleep 30";
        open_on(&mut state, "a");
        let request = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        let mut listed = task("a", TerminalTaskState::Stopped);
        listed.description = long.into();
        let mut other = task("b", TerminalTaskState::Exited { code: Some(0) });
        other.description = "for i in $(seq 1 50); do echo line $i; sleep 0.2; done".into();
        answer(&mut state, request, vec![other, listed], None);
        apply_stopped(&mut state, "a", Ok(true));
        let theme = Theme::named(orca_core::config::ThemeName::Dark);
        let header = line_text(&header_line(&state, &theme, 77, 0));
        assert!(header.width() <= 77, "{header}");
        assert!(
            header.contains("● echo drawer-start"),
            "the selected tab shows: {header}"
        );
        assert!(
            header.contains("Stopped echo drawer-start"),
            "the notice shows: {header}"
        );
        assert!(
            header.contains("+1") || header.contains("● for i in"),
            "{header}"
        );
    }

    fn big(id: &str, output_bytes: usize) -> TerminalTaskView {
        TerminalTaskView {
            output_bytes,
            ..task(id, TerminalTaskState::Running)
        }
    }

    #[test]
    fn a_drawer_opened_on_a_long_command_starts_near_the_end() {
        let (mut state, actions) = console_state();
        let now = Instant::now();
        let total = 5 * 1024 * 1024;
        let list = sent_after_tick(&mut state, &actions, now).unwrap();
        answer(&mut state, list, vec![big("a", total)], None);
        open_on(&mut state, "a");
        let read = sent_after_tick(&mut state, &actions, now).unwrap();
        assert_eq!(
            read.offset,
            total - KEPT_BYTES,
            "start where the kept output would start"
        );
        // The page starts mid-line; the partial line is not shown.
        let text = "tial line\nline 1\nline 2\n";
        answer(
            &mut state,
            read,
            vec![big("a", total)],
            Some(page("a", total - KEPT_BYTES, text, false)),
        );
        assert_eq!(text_lines(&state), [DROPPED_LINE, "line 1", "line 2"]);
    }

    #[test]
    fn a_full_page_reads_the_next_at_once() {
        let (mut state, actions) = console_state();
        let now = Instant::now();
        let total = 200 * 1024;
        let list = sent_after_tick(&mut state, &actions, now).unwrap();
        answer(&mut state, list, vec![big("a", total)], None);
        open_on(&mut state, "a");
        let read = sent_after_tick(&mut state, &actions, now).unwrap();
        assert_eq!(read.offset, 0);
        let chunk = "x".repeat(99) + "\n";
        let first = chunk.repeat(640);
        answer(
            &mut state,
            read,
            vec![big("a", total)],
            Some(page("a", 0, &first, false)),
        );
        // More is waiting, so the next page is asked for without the wait.
        let next = sent_after_tick(&mut state, &actions, now).expect("the next page at once");
        assert_eq!(next.offset, first.len());
    }

    #[test]
    fn falling_far_behind_jumps_to_the_tail() {
        let (mut state, actions) = console_state();
        let now = Instant::now();
        open_on(&mut state, "a");
        let read = sent_after_tick(&mut state, &actions, now).unwrap();
        answer(
            &mut state,
            read,
            vec![big("a", 6)],
            Some(page("a", 0, "start\n", false)),
        );
        let read = sent_after_tick(&mut state, &actions, now + PAGE_INTERVAL).unwrap();
        let total = 10 * 1024 * 1024;
        answer(
            &mut state,
            read,
            vec![big("a", total)],
            Some(page("a", 6, "more\n", false)),
        );
        let read = sent_after_tick(&mut state, &actions, now + PAGE_INTERVAL * 2).unwrap();
        assert_eq!(
            read.offset,
            total - KEPT_BYTES,
            "skip what can't be kept anyway"
        );
        answer(
            &mut state,
            read,
            vec![big("a", total)],
            Some(page("a", total - KEPT_BYTES, "x\ntail\n", false)),
        );
        assert_eq!(text_lines(&state), [DROPPED_LINE, "tail"]);
    }

    #[test]
    fn the_drawer_says_it_is_reading_until_the_first_page() {
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let read = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        assert_eq!(text_lines(&state), [READING_LINE]);
        let tasks = vec![task("a", TerminalTaskState::Running)];
        answer(
            &mut state,
            read,
            tasks,
            Some(page("a", 0, "first\n", false)),
        );
        assert_eq!(text_lines(&state), ["first"]);
    }

    #[test]
    fn a_full_action_channel_never_holds_up_the_frame() {
        let (action_tx, _action_rx) = crossbeam_channel::bounded(1);
        action_tx.send(UserAction::Interrupt).unwrap();
        let mut state = AppState::new(action_tx, "test".into(), "mock".into(), "/tmp".into());
        state.console = Some(Default::default());
        state.viewport.frame_area = Some(Rect::new(0, 0, 160, 40));
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let wait = tick(&mut state, Instant::now());
            let _ = done_tx.send((wait, state.console.unwrap().terminal.in_flight.is_some()));
        });
        let (wait, in_flight) = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("tick returns while the channel is full");
        assert!(!in_flight, "a read that was not sent is not waited for");
        assert!(
            wait.is_some_and(|wait| wait <= LIST_INTERVAL),
            "it tries again soon"
        );
    }

    #[test]
    fn page_reads_leave_the_list_alone() {
        let (mut state, actions) = console_state();
        let now = Instant::now();
        let list = sent_after_tick(&mut state, &actions, now).unwrap();
        assert!(list.list, "the first read lists");
        answer(
            &mut state,
            list,
            vec![task("a", TerminalTaskState::Running)],
            None,
        );
        open_on(&mut state, "a");
        let page_read = sent_after_tick(&mut state, &actions, now).unwrap();
        assert!(
            !page_read.list,
            "a page read between lists doesn't list again"
        );
        let result = TerminalReadResult {
            thread_id: "main-thread".into(),
            tasks: None,
            page: Some(page("a", 0, "one\n", false)),
        };
        apply_read(&mut state, page_read, Ok(result));
        assert_eq!(listed(&state).len(), 1, "the list is kept");
        let both = sent_after_tick(&mut state, &actions, now + LIST_INTERVAL).unwrap();
        assert!(both.list && both.task_id.is_some());
    }

    #[test]
    fn a_full_page_without_a_list_still_reads_on() {
        let (mut state, actions) = console_state();
        let now = Instant::now();
        open_on(&mut state, "a");
        let read = sent_after_tick(&mut state, &actions, now).unwrap();
        let line = "x".repeat(99) + "\n";
        let full = line.repeat(crate::protocol::TERMINAL_PAGE_BYTES / line.len() + 1);
        let full = &full[..crate::protocol::TERMINAL_PAGE_BYTES];
        let result = TerminalReadResult {
            thread_id: "main-thread".into(),
            tasks: None,
            page: Some(page("a", 0, full, false)),
        };
        apply_read(&mut state, read, Ok(result));
        let next = sent_after_tick(&mut state, &actions, now).expect("the next page at once");
        assert_eq!(next.offset, full.len());
    }

    #[test]
    fn a_failed_read_is_said_in_the_header() {
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let read = sent_after_tick(&mut state, &actions, Instant::now()).unwrap();
        apply_read(
            &mut state,
            read,
            Err("could not read background commands: disk full".into()),
        );
        let theme = Theme::named(orca_core::config::ThemeName::Dark);
        let header = line_text(&header_line(&state, &theme, 160, 0));
        assert!(header.contains("disk full"), "{header}");
    }

    #[test]
    fn an_unchanged_drawer_reuses_its_rows() {
        let (mut state, actions) = console_state();
        open_on(&mut state, "a");
        let now = Instant::now();
        let read = sent_after_tick(&mut state, &actions, now).unwrap();
        let tasks = vec![task("a", TerminalTaskState::Running)];
        answer(
            &mut state,
            read,
            tasks,
            Some(page("a", 0, "one\ntwo\n", false)),
        );
        let theme = Theme::named(orca_core::config::ThemeName::Dark);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 12)).unwrap();
        let mut draw = |state: &mut AppState| {
            terminal
                .draw(|frame| render_drawer(frame, Rect::new(0, 0, 80, 12), state, &theme, 0))
                .unwrap();
        };
        let builds = || ROW_BUILDS.with(std::cell::Cell::get);
        let before = builds();
        draw(&mut state);
        draw(&mut state);
        assert_eq!(
            builds() - before,
            1,
            "a frame with nothing new reuses the rows"
        );
        let read = sent_after_tick(&mut state, &actions, now + PAGE_INTERVAL).unwrap();
        let tasks = vec![task("a", TerminalTaskState::Running)];
        answer(
            &mut state,
            read,
            tasks,
            Some(page("a", 8, "three\n", false)),
        );
        draw(&mut state);
        assert_eq!(builds() - before, 2, "new output builds them again");
    }
}
