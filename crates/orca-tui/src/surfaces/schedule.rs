use std::sync::atomic::{AtomicU64, Ordering};

use orca_runtime::runtime_host::AlarmControl;
use orca_runtime::schedules::{
    Cleared, LiveRun, Outcome, PausedBy, RecordsSize, SchedulesView, Task, TaskState,
    display_schedule_time, outcome_word, rule_words, task_details,
};
use orca_runtime::{Alarm, AlarmHold, AlarmsView, MAX_UNATTENDED_ALARM_WAKES};
use ratatui::text::Line;

use super::SurfaceCommand;
use crate::command_surface::{
    CommandSurface, ConfirmRequest, SurfaceData, SurfaceItem, SurfaceKind, SurfaceOutcome,
    SurfaceView, open_surface, single_line,
};
use crate::protocol::{
    ScheduleCommand, ScheduleReadKind, ScheduleReadRequest, ScheduleReadResult, ScheduleRunRequest,
    ScheduleRunRow, UserAction,
};
use crate::types::AppState;

pub(super) const SHORTCUTS: &[(char, &str)] = &[
    ('d', "cancel the alarm"),
    ('s', "pause or resume"),
    ('r', "run now"),
];

pub(crate) fn open(state: &mut AppState) {
    open_surface(
        state,
        SurfaceKind::Schedule,
        0,
        "",
        SurfaceData::Schedule(ScheduleList::default()),
    );
}

pub(crate) const RUN_PAGE_SIZE: usize = 20;

#[derive(Default)]
pub(crate) struct ScheduleList {
    requested: Option<ScheduleReadRequest>,
    size: Option<(String, RecordsSize)>,
}

pub(crate) struct RunsPage {
    task_id: String,
    task_name: String,
    list: Box<CommandSurface>,
    rows: Vec<ScheduleRunRow>,
    size: Option<RecordsSize>,
    requested: Option<ScheduleReadRequest>,
    exhausted: bool,
    clear_preview: Option<ScheduleReadRequest>,
    clearing: Option<ScheduleReadRequest>,
    stayed: usize,
    restore_run: Option<String>,
}

pub(crate) struct RunVisit {
    pub(crate) request: ScheduleRunRequest,
    parent: Option<CommandSurface>,
}

fn request(state: &AppState, task_id: String, kind: ScheduleReadKind) -> ScheduleReadRequest {
    static TOKEN: AtomicU64 = AtomicU64::new(1);
    ScheduleReadRequest {
        token: TOKEN.fetch_add(1, Ordering::Relaxed),
        attachment: state.active_session_attachment,
        owner: state.surface_session.thread_id(),
        task_id,
        kind,
    }
}

fn next_read(state: &AppState, surface: &mut CommandSurface) -> Option<ScheduleReadRequest> {
    match &mut surface.data {
        SurfaceData::Schedule(list) => {
            let rows = matching(
                state.alarms.as_ref(),
                state.schedules.as_ref(),
                &surface.query,
            );
            let Some(Entry::Task(task)) = rows.get(surface.selected) else {
                list.requested = None;
                return None;
            };
            if list
                .requested
                .as_ref()
                .is_some_and(|read| read.task_id == task.id)
            {
                return None;
            }
            let read = request(state, task.id.clone(), ScheduleReadKind::Size);
            list.requested = Some(read.clone());
            Some(read)
        }
        SurfaceData::ScheduleRuns(page)
            if page.clearing.is_none()
                && !page.exhausted
                && page.requested.is_none()
                && surface.selected + 1
                    >= page.rows.len()
                        + usize::from(live_row(&state.schedules, page).is_some()) =>
        {
            let before = page.rows.last().map(|row| row.record.run_id.clone());
            let read = request(
                state,
                page.task_id.clone(),
                ScheduleReadKind::Page { before },
            );
            page.requested = Some(read.clone());
            Some(read)
        }
        _ => None,
    }
}

pub(crate) fn request_records(state: &mut AppState, tx: &crossbeam_channel::Sender<UserAction>) {
    let Some(mut surface) = state.command_surface.take() else {
        return;
    };
    if let Some(request) = next_read(state, &mut surface)
        && tx.try_send(UserAction::ReadSchedule(request)).is_err()
    {
        match &mut surface.data {
            SurfaceData::Schedule(list) => list.requested = None,
            SurfaceData::ScheduleRuns(page) => page.requested = None,
            _ => {}
        }
    }
    state.command_surface = Some(surface);
}

pub(crate) fn apply_read(
    state: &mut AppState,
    read: ScheduleReadRequest,
    result: Result<ScheduleReadResult, String>,
) {
    if read.attachment != state.active_session_attachment
        || read.owner != state.surface_session.thread_id()
    {
        return;
    }
    let Some(surface) = &mut state.command_surface else {
        return;
    };
    match &mut surface.data {
        SurfaceData::Schedule(list) if list.requested.as_ref() == Some(&read) => {
            if let Ok(ScheduleReadResult::Size(size)) = result {
                list.size = Some((read.task_id, size));
            }
        }
        SurfaceData::ScheduleRuns(page) if page.requested.as_ref() == Some(&read) => {
            page.requested = None;
            match result {
                Ok(ScheduleReadResult::Page { rows, size }) => {
                    page.exhausted = rows.len() < RUN_PAGE_SIZE;
                    page.rows.extend(rows);
                    if size.is_some() {
                        page.size = size;
                    }
                    if let Some(id) = page.restore_run.take() {
                        let live = live_for_task(state.schedules.as_ref(), &page.task_id);
                        let offset = usize::from(live.is_some_and(|live| {
                            !page.rows.iter().any(|row| row.record.run_id == live.run_id)
                        }));
                        surface.selected = page
                            .rows
                            .iter()
                            .position(|row| row.record.run_id == id)
                            .map_or(0, |index| index + offset);
                    }
                }
                Err(error) => {
                    page.exhausted = true;
                    surface.notice = Some(error);
                }
                _ => {}
            }
        }
        SurfaceData::ScheduleRuns(page) if page.clear_preview.as_ref() == Some(&read) => {
            page.clear_preview = None;
            match result {
                Ok(ScheduleReadResult::ClearPreview(size)) => {
                    let bytes = size.journal_bytes.saturating_add(size.conversation_bytes);
                    state.confirm = Some(ConfirmRequest {
                        title: format!("Clear the history of {}?", page.task_name),
                        body: vec![format!(
                            "{} and {}, {}. This cannot be undone.",
                            counted(size.runs, "run record"),
                            counted(size.conversations, "conversation"),
                            shown_size(bytes)
                        )],
                        confirm_label: "Clear history".into(),
                        action: UserAction::ScheduleCommand(ScheduleCommand::ClearHistory(read))
                            .into(),
                    });
                    state.confirm_visible = false;
                    state.confirm_body_scroll = 0;
                }
                Err(error) => {
                    surface.notice = Some(error);
                }
                _ => {}
            }
        }
        _ => return,
    }
    state.surface_geometry = None;
}

pub(crate) fn confirm_clear(state: &mut AppState, request: &ScheduleReadRequest) {
    if let Some(surface) = state.command_surface.as_mut()
        && let SurfaceData::ScheduleRuns(page) = &mut surface.data
        && page.task_id == request.task_id
    {
        page.clearing = Some(request.clone());
    }
}

pub(crate) fn apply_clear_result(
    state: &mut AppState,
    request: ScheduleReadRequest,
    result: Result<Cleared, String>,
) {
    if request.attachment != state.active_session_attachment
        || request.owner != state.surface_session.thread_id()
    {
        return;
    }
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    let SurfaceData::ScheduleRuns(page) = &mut surface.data else {
        return;
    };
    if page.clearing.as_ref() != Some(&request) {
        return;
    }
    page.clearing = None;
    match result {
        Ok(cleared) => {
            page.stayed = cleared.stayed;
            page.rows.clear();
            page.size = None;
            page.requested = None;
            page.exhausted = false;
            page.restore_run = None;
            surface.selected = 0;
            surface.scroll = 0;
            surface.detail_scroll = 0;
            surface.notice = None;
        }
        Err(error) => surface.notice = Some(error),
    }
    state.surface_geometry = None;
}

pub(crate) fn begin_visit(state: &mut AppState, request: ScheduleRunRequest) {
    if state.schedule_run_visit.is_some() {
        return;
    }
    let parent = state.command_surface.take_if(|surface| {
        matches!(&surface.data, SurfaceData::ScheduleRuns(page) if page.task_id == request.task_id)
    });
    state.schedule_run_visit = Some(RunVisit { request, parent });
}

pub(crate) fn end_visit(state: &mut AppState, request: ScheduleRunRequest) {
    if request.attachment != state.active_session_attachment
        || request.owner != state.surface_session.thread_id()
        || state.conversation_target().task_id().is_some()
    {
        return;
    }
    if let Some(mut visit) = state
        .schedule_run_visit
        .take_if(|visit| visit.request == request)
        && let Some(mut surface) = visit.parent.take()
        && let SurfaceData::ScheduleRuns(page) = &mut surface.data
    {
        let live = live_row(&state.schedules, page);
        let offset = usize::from(live.is_some());
        let selected = if live.is_some_and(|live| live.run_id == request.run_id) {
            Some(0)
        } else {
            page.rows
                .iter()
                .position(|row| row.record.run_id == request.run_id)
                .map(|index| index + offset)
        };
        if let Some(selected) = selected {
            surface.selected = selected;
            surface.scroll = surface.scroll.min(selected);
        } else {
            page.restore_run = Some(request.run_id);
            page.rows.clear();
            page.size = None;
            page.exhausted = false;
            surface.selected = 0;
            surface.scroll = 0;
        }
        page.requested = None;
        page.clear_preview = None;
        state.command_surface = Some(surface);
        state.surface_geometry = None;
    }
}

pub(crate) fn back_to_tasks(state: &AppState, surface: &mut CommandSurface) -> bool {
    if !matches!(surface.data, SurfaceData::ScheduleRuns(_)) {
        return false;
    }
    let SurfaceData::ScheduleRuns(mut page) =
        std::mem::replace(&mut surface.data, SurfaceData::Help)
    else {
        unreachable!("schedule runs surface checked above");
    };
    if let SurfaceData::Schedule(list) = &mut page.list.data {
        list.requested = None;
        if let Some(size) = page.size {
            list.size = Some((page.task_id.clone(), size));
        }
    }
    let selected = matching(
        state.alarms.as_ref(),
        state.schedules.as_ref(),
        &page.list.query,
    )
    .iter()
    .position(|row| row.id() == page.task_id);
    page.list.selected = selected.unwrap_or_default();
    page.list.scroll = page.list.scroll.min(page.list.selected);
    *surface = *page.list;
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry<'a> {
    Alarm(&'a Alarm),
    Task(&'a Task),
}

impl Entry<'_> {
    fn id(&self) -> &str {
        match self {
            Self::Alarm(alarm) => &alarm.id,
            Self::Task(task) => &task.id,
        }
    }

    fn order(&self) -> (u8, i64, u64) {
        match self {
            Self::Alarm(alarm) => (0, alarm.due_at_ms, 0),
            Self::Task(task) => {
                let id = task.id.trim_start_matches('s').parse().unwrap_or(u64::MAX);
                match (task.state, task.next_due_at_ms) {
                    (TaskState::Active, Some(due)) => (0, due, id),
                    (TaskState::Active, None) => (1, 0, id),
                    (
                        TaskState::Paused {
                            by: PausedBy::Person,
                        },
                        _,
                    ) => (2, 0, id),
                    (
                        TaskState::Paused {
                            by: PausedBy::Failures,
                        },
                        _,
                    ) => (3, 0, id),
                    (TaskState::Deleted, _) => {
                        unreachable!("the schedule view omits deleted tasks")
                    }
                }
            }
        }
    }
}

fn matching<'a>(
    alarms: Option<&'a AlarmsView>,
    schedules: Option<&'a SchedulesView>,
    query: &str,
) -> Vec<Entry<'a>> {
    let query = query.to_lowercase();
    let alarms = alarms
        .filter(|view| !view.read_only)
        .into_iter()
        .flat_map(|view| &view.alarms)
        .filter(|alarm| {
            query.is_empty()
                || alarm.id.contains(&query)
                || alarm.note.to_lowercase().contains(&query)
        })
        .map(Entry::Alarm);
    let tasks = schedules
        .into_iter()
        .flat_map(|view| &view.tasks)
        .filter(|task| {
            query.is_empty()
                || task.id.contains(&query)
                || task.name.to_lowercase().contains(&query)
                || rule_words(&task.rule).to_lowercase().contains(&query)
        })
        .map(Entry::Task);
    let mut rows: Vec<_> = alarms.chain(tasks).collect();
    // The stable sort preserves the alarm store order at equal due times.
    rows.sort_by_key(Entry::order);
    rows
}

pub(crate) fn update_selection(
    state: &mut AppState,
    previous_alarms: Option<Option<&AlarmsView>>,
    previous_schedules: Option<Option<&SchedulesView>>,
) {
    if let Some(surface) = state.command_surface.as_mut()
        && let SurfaceData::ScheduleRuns(page) = &mut surface.data
    {
        if let Some(previous) = previous_schedules {
            let old_live = live_for_task(previous, &page.task_id);
            let live = live_row(&state.schedules, page);
            let old_id = old_live.map(|run| run.run_id.as_str());
            let live_id = live.map(|run| run.run_id.as_str());
            if old_id != live_id {
                if let Some(old_id) = old_id
                    && live_for_task(state.schedules.as_ref(), &page.task_id).is_none()
                    && !page.rows.iter().any(|row| row.record.run_id == old_id)
                {
                    page.restore_run = (surface.selected == 0).then(|| old_id.to_owned());
                    page.rows.clear();
                    page.size = None;
                    page.requested = None;
                    page.exhausted = false;
                    surface.selected = 0;
                    surface.scroll = 0;
                } else if old_id.is_none() && !page.rows.is_empty() {
                    surface.selected += 1;
                }
                state.surface_geometry = None;
            }
        }
        return;
    }
    let Some(surface) = state
        .command_surface
        .as_mut()
        .filter(|surface| matches!(surface.data, SurfaceData::Schedule(_)))
    else {
        return;
    };
    let alarms = state.alarms.as_ref();
    let schedules = state.schedules.as_ref();
    let old = matching(
        previous_alarms.unwrap_or(alarms),
        previous_schedules.unwrap_or(schedules),
        &surface.query,
    )
    .get(surface.selected)
    .copied();
    let rows = matching(alarms, schedules, &surface.query);
    let mut new = None;
    for (index, entry) in rows.into_iter().enumerate() {
        new = Some(entry);
        surface.selected = index;
        if old.as_ref().is_none_or(|old| old.id() == entry.id()) {
            break;
        }
    }
    if new.is_none() {
        surface.selected = 0;
        surface.detail_open = false;
    }
    surface.scroll = surface.scroll.min(surface.selected);
    if old != new {
        surface.detail_scroll = 0;
        if let SurfaceData::Schedule(list) = &mut surface.data {
            list.requested = None;
        }
    }
    state.surface_geometry = None;
}

fn alarm_time<Tz: chrono::TimeZone>(due: i64, now_ms: Option<i64>, zone: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let time = format_due_time(due, now_ms, zone);
    let Some(now) = now_ms else {
        return time;
    };
    if due >= now {
        let minutes = due.saturating_sub(now).saturating_add(59_999) / 60_000;
        let duration = orca_core::alarm_display::format_alarm_minutes(minutes);
        format!("{time} (in {duration})")
    } else {
        let minutes = now.saturating_sub(due) / 60_000;
        match minutes {
            0 => format!("{time} (on time)"),
            _ => {
                let duration = orca_core::alarm_display::format_alarm_minutes(minutes);
                format!("{time} ({duration} late)")
            }
        }
    }
}

pub(crate) fn format_due_time<Tz: chrono::TimeZone>(
    due_ms: i64,
    now_ms: Option<i64>,
    zone: &Tz,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    const DAY_MS: u64 = 24 * 60 * 60 * 1000;
    let format = if now_ms.is_some_and(|now| due_ms.abs_diff(now) < DAY_MS) {
        "%H:%M"
    } else {
        "%b %-d %H:%M"
    };
    chrono::DateTime::from_timestamp_millis(due_ms).map_or_else(
        || due_ms.to_string(),
        |due| due.with_timezone(zone).format(format).to_string(),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::protocol::TuiEvent;
    use orca_runtime::schedules::{
        LiveRun, Outcome, PausedBy, Rule, RunEnd, ScheduleStore, Task, TaskDraft, TaskMode, Unit,
    };
    use std::sync::Arc;

    pub(crate) fn create_task(store: &ScheduleStore, name: &str, minutes: u32) -> Task {
        let draft = TaskDraft {
            name: name.into(),
            prompt: "Check the repository".into(),
            mode: TaskMode::AutoEdit,
            model: None,
            rule: Rule::Every {
                n: minutes,
                unit: Unit::Minutes,
            },
            run_limit_secs: None,
            failure_limit: None,
        };
        store
            .commit(store.normalize(None, draft, &chrono::Utc).unwrap())
            .unwrap()
    }

    #[test]
    fn task_records_load_off_the_render_thread_and_end_the_detail() {
        let store = ScheduleStore::restore(None, None);
        let task = create_task(&store, "Commit digest", 10);
        let mut state = crate::test_support::test_state();
        state.schedules = Some(store.view());
        open(&mut state);
        let mut surface = state.command_surface.take().unwrap();
        let request = next_read(&state, &mut surface).unwrap();
        assert_eq!(request.task_id, task.id);
        assert_eq!(request.kind, ScheduleReadKind::Size);
        state.command_surface = Some(surface);
        for (runs, journal_bytes, conversation_bytes, expected) in [
            (3, 1024, 1126, "Records:   3 runs · 2.1 KiB"),
            (1, 1024, 1126, "Records:   1 run · 2.1 KiB"),
            (0, 2150, 0, "Records:   0 runs · 2.1 KiB"),
            (0, 312, 0, "Records:   0 runs · 312 B"),
            (2, 1024, 1_483_264, "Records:   2 runs · 1.4 MiB"),
        ] {
            state.update(TuiEvent::ScheduleRead {
                request: request.clone(),
                result: Ok(ScheduleReadResult::Size(RecordsSize {
                    runs,
                    journal_bytes,
                    conversation_bytes,
                    conversations: runs.min(2),
                })),
            });
            let view = view(&state, state.command_surface.as_ref().unwrap());
            assert_eq!(view.detail.last().unwrap().to_string(), expected);
        }
    }

    #[test]
    fn runs_page_renders_details_and_loads_twenty_more_at_the_last_row() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let store = ScheduleStore::restore(None, None);
        let task = create_task(&store, "Commit digest", 10);
        let mut state = crate::test_support::test_state();
        state.schedules = Some(store.view());
        state.alarm_time_zone = chrono::FixedOffset::east_opt(0);
        open(&mut state);
        let (tx, rx) = crossbeam_channel::unbounded();
        let key = |state: &mut AppState, code| {
            crate::command_surface_actions::handle_command_surface_key(
                state,
                KeyEvent::new(code, KeyModifiers::NONE),
                &tx,
            );
        };
        key(&mut state, KeyCode::Enter);
        let UserAction::ReadSchedule(request) = rx.try_recv().unwrap() else {
            panic!("first page")
        };
        assert_eq!(request.kind, ScheduleReadKind::Page { before: None });
        let rows = (0..20)
            .rev()
            .map(|index| {
                let (tokens, cost) = match index {
                    18 => (19_698, 0.0019078799999999998),
                    17 => (42, 0.001974852),
                    _ => (42, 0.25),
                };
                ScheduleRunRow {
                    record: serde_json::from_value(serde_json::json!({
                        "run_id": format!("run-{index}"), "due_at_ms": index * 60000,
                        "started_at_ms": index * 60000 + 1000, "ended_at_ms": index * 60000 + 3000,
                        "outcome": "failed", "reason": "Fixture failed", "duration_ms": 2000,
                        "tokens": tokens, "cost": cost, "run_session": "gone", "makes_up": true,
                        "task_revision": 1, "background_stopped": if index == 19 { 2 } else { 0 },
                    }))
                    .unwrap(),
                    conversation_bytes: (index == 18).then_some(1_484_288),
                }
            })
            .collect();
        state.update(TuiEvent::ScheduleRead {
            request,
            result: Ok(ScheduleReadResult::Page {
                rows,
                size: Some(RecordsSize {
                    runs: 45,
                    journal_bytes: 1_288_490_189,
                    ..Default::default()
                }),
            }),
        });
        let surface = state.command_surface.as_ref().unwrap();
        let view = view(&state, surface);
        assert_eq!(view.title, "Commit digest · 45 runs · 1.2 GiB");
        assert_eq!(view.items.len(), 20);
        assert_eq!(
            view.items[0].title,
            "1970-01-01 00:19 · failed · 2s · made up · Fixture failed"
        );
        let detail = view
            .detail
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        for text in [
            "Due:",
            "Start:",
            "End:",
            "Outcome:",
            "Reason:",
            "Duration:",
            "Tokens: 42",
            "Cost: $0.25",
            "Made up: Yes",
            "Background commands stopped: 2",
            "removed by risso storage",
        ] {
            assert!(detail.contains(text), "{detail}");
        }
        use ratatui::layout::Rect;
        let wide =
            crate::surface_view::surface_geometry(Rect::new(0, 0, 140, 32), None, &view, surface);
        let narrow =
            crate::surface_view::surface_geometry(Rect::new(0, 0, 90, 32), None, &view, surface);
        assert!(wide.detail_contains(ratatui::layout::Position::new(90, 5)));
        assert!(narrow.detail_contains(ratatui::layout::Position::new(0, 24)));
        let detail_text = |state: &AppState| {
            super::view(state, state.command_surface.as_ref().unwrap())
                .detail
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        };
        key(&mut state, KeyCode::Down);
        let second = detail_text(&state);
        assert!(second.contains("Made up: Yes"), "{second}");
        assert!(!second.contains("Background commands"), "{second}");
        assert!(
            second.lines().any(|line| line == "Conversation: 1.4 MiB"),
            "{second}"
        );
        key(&mut state, KeyCode::Down);
        let third = detail_text(&state);
        let usage = [&second, &third].map(|detail| {
            detail
                .lines()
                .filter(|line| line.starts_with("Tokens:") || line.starts_with("Cost:"))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            usage,
            [
                ["Tokens: 19.7k", "Cost: $0.0019"],
                ["Tokens: 42", "Cost: $0.0020"],
            ]
        );
        key(&mut state, KeyCode::Up);
        key(&mut state, KeyCode::Up);

        key(&mut state, KeyCode::End);
        let UserAction::ReadSchedule(request) = rx.try_recv().unwrap() else {
            panic!("next page")
        };
        assert_eq!(
            request.kind,
            ScheduleReadKind::Page {
                before: Some("run-0".into())
            }
        );
        for (runs, expected) in [
            (1, "Commit digest · 1 run · 1.2 GiB"),
            (0, "Commit digest · 0 runs · 1.2 GiB"),
        ] {
            let surface = state.command_surface.as_mut().unwrap();
            let SurfaceData::ScheduleRuns(page) = &mut surface.data else {
                panic!("runs page")
            };
            page.size.as_mut().unwrap().runs = runs;
            let surface = state.command_surface.as_ref().unwrap();
            assert_eq!(super::view(&state, surface).title, expected);
        }
        key(&mut state, KeyCode::Esc);
        let surface = state.command_surface.as_ref().unwrap();
        assert_eq!(
            super::view(&state, surface).items[surface.selected].id,
            task.id
        );
    }

    #[test]
    fn clear_preview_can_be_cancelled_and_reports_records_that_stayed() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let store = ScheduleStore::restore(None, None);
        let task = create_task(&store, "Commit digest", 10);
        let mut state = crate::test_support::test_state();
        state.schedules = Some(store.view());
        open(&mut state);
        let (tx, rx) = crossbeam_channel::unbounded();
        let key = |state: &mut AppState, code, modifiers| {
            crate::command_surface_actions::handle_command_surface_key(
                state,
                KeyEvent::new(code, modifiers),
                &tx,
            );
        };
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        let UserAction::ReadSchedule(request) = rx.try_recv().unwrap() else {
            panic!("page read")
        };
        let preview = RecordsSize {
            runs: 2,
            journal_bytes: 1024,
            conversation_bytes: 1126,
            conversations: 1,
        };
        state.update(TuiEvent::ScheduleRead {
            request,
            result: Ok(ScheduleReadResult::Page {
                rows: vec![],
                size: Some(preview),
            }),
        });
        for (confirm, preview, expected) in [
            (
                false,
                RecordsSize { runs: 1, ..preview },
                "1 run record and 1 conversation, 2.1 KiB. This cannot be undone.",
            ),
            (
                true,
                RecordsSize {
                    journal_bytes: 1 << 30,
                    conversation_bytes: 0,
                    conversations: 0,
                    ..preview
                },
                "2 run records and 0 conversations, 1.0 GiB. This cannot be undone.",
            ),
        ] {
            key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
            let UserAction::ReadSchedule(request) = rx.try_recv().expect("clear preview read")
            else {
                panic!("clear preview read")
            };
            assert_eq!(request.kind, ScheduleReadKind::ClearPreview);
            state.update(TuiEvent::ScheduleRead {
                request,
                result: Ok(ScheduleReadResult::ClearPreview(preview)),
            });
            let dialog = state.confirm.as_ref().unwrap();
            assert_eq!(dialog.title, "Clear the history of Commit digest?");
            assert_eq!(dialog.body, [expected]);
            state.confirm_visible = true;
            let code = if confirm {
                KeyCode::Enter
            } else {
                KeyCode::Esc
            };
            crate::command_surface_actions::handle_confirm_key(
                &mut state,
                KeyEvent::new(code, KeyModifiers::NONE),
                &tx,
            );
            assert!(state.confirm.is_none());
            if !confirm {
                assert!(rx.is_empty());
            }
        }
        let UserAction::ScheduleCommand(ScheduleCommand::ClearHistory(request)) =
            rx.try_recv().unwrap()
        else {
            panic!("clear confirmed")
        };
        assert_eq!(request.task_id, task.id);
        for (stayed, expected) in [
            (1, Some("1 run could not be cleared; try again.")),
            (2, Some("2 runs could not be cleared; try again.")),
            (0, None),
        ] {
            if stayed != 1 {
                confirm_clear(&mut state, &request);
            }
            state.update(TuiEvent::ScheduleHistoryCleared {
                request: request.clone(),
                result: Ok(orca_runtime::schedules::Cleared {
                    records: 1,
                    conversations: 1,
                    stayed,
                }),
            });
            let current = state.command_surface.as_ref().unwrap();
            assert_eq!(view(&state, current).title_note.as_deref(), expected);
        }
    }

    #[test]
    fn recurring_detail_frame_preserves_card_columns_and_prompt_indent() {
        let store = ScheduleStore::restore(None, None);
        store.set_clock(Arc::new(|| 0));
        let mut task = create_task(&store, "Commit digest", 10);
        task.revision += 1;
        task.prompt =
            "Review the changes and summarize the tests and failures before reporting.".into();
        store.commit(task).unwrap();
        let mut state = crate::test_support::test_state();
        state.schedules = Some(store.view());
        state.alarms = Some(AlarmsView {
            alarms: vec![Alarm {
                id: "a1".into(),
                note: "Alarm:    keep old wrapping".into(),
                set_at_ms: 0,
                due_at_ms: 1_000,
            }],
            ..AlarmsView::default()
        });
        open(&mut state);
        let surface = state.command_surface.as_mut().unwrap();
        surface.selected = 1;
        surface.detail_open = true;
        let frame = crate::test_support::frame_string(&mut state, 46, 44);
        let lines: Vec<_> = frame.lines().collect();
        assert!(frame.contains("Name:      Commit digest"), "{frame}");
        let prompt = lines
            .iter()
            .position(|line| line.contains("Each run is given:"))
            .unwrap();
        let column = lines[prompt].find("Each run is given:").unwrap();
        assert!(
            lines[prompt + 1][column..].starts_with("  Review"),
            "{frame}"
        );
        assert!(lines[prompt + 2][column..].starts_with("  "), "{frame}");
        assert!(lines[prompt + 2].contains("reporting."), "{frame}");
        state.command_surface.as_mut().unwrap().selected = 0;
        let frame = crate::test_support::frame_string(&mut state, 46, 44);
        assert!(frame.contains("Alarm: keep old wrapping"), "{frame}");
    }

    #[test]
    fn recurring_schedule_rows_order_search_and_offer_only_applicable_controls() {
        let store = ScheduleStore::restore(None, None);
        store.set_clock(Arc::new(|| 0));
        let failure = create_task(&store, "Nightly tests", 120);
        let person = create_task(&store, "On hold", 60);
        let active = create_task(&store, "Commit digest", 30);
        let running = create_task(&store, "Health check", 90);
        store.pause(&person.id, PausedBy::Person).unwrap();
        let run = store.run_now(&failure.id, &chrono::Utc).unwrap();
        store
            .settle(
                &run.run_id,
                RunEnd {
                    outcome: Outcome::Failed,
                    reason: None,
                    text: None,
                    ended_at_ms: 0,
                    tokens: 0,
                    cost: 0.0,
                    run_session: None,
                },
                &chrono::Utc,
            )
            .unwrap();
        store.pause(&failure.id, PausedBy::Failures).unwrap();
        let run = store.run_now(&running.id, &chrono::Utc).unwrap();
        store.set_live(LiveRun {
            task_id: running.id.clone(),
            task_name: running.name.clone(),
            run_id: run.run_id,
            agent_task_id: "agent".into(),
            thread_id: None,
            started_at_ms: 0,
        });
        let mut state = crate::test_support::test_state();
        state.alarms = Some(AlarmsView {
            alarms: vec![Alarm {
                id: "a1".into(),
                note: "Check CI".into(),
                set_at_ms: 0,
                due_at_ms: 30 * 60_000,
            }],
            ..AlarmsView::default()
        });
        state.schedules = Some(store.view());
        state.alarm_now_ms = Some(Box::new(|| Some(0)));
        state.schedule_now_ms = Some(Box::new(|| Some(60_000)));
        state.alarm_time_zone = chrono::FixedOffset::east_opt(0);
        open(&mut state);
        let mut surface = state.command_surface.take().unwrap();
        let display =
            |state: &AppState, surface: &CommandSurface| super::super::view(state, surface, 120);
        let page = display(&state, &surface);
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            [
                "a1 · 00:30 (in 30 min) · Check CI",
                "s3 · 00:30 (in 29 min) · Commit digest · Every 30 minutes",
                "s4 · 01:30 (in 89 min) · Health check · Every 90 minutes · running",
                "s2 · paused · On hold · Every 60 minutes",
                "s1 · paused after 1 failed runs · Nightly tests · Every 120 minutes · last failed",
            ]
        );
        for (index, expected) in [
            vec!["Ctrl+D to cancel the alarm"],
            vec![
                "Ctrl+S to pause",
                "Ctrl+R to run now",
                "Ctrl+D to delete",
                "Enter to open runs",
            ],
            vec!["Ctrl+S to pause", "Ctrl+D to delete", "Enter to open runs"],
            vec![
                "Ctrl+S to resume",
                "Ctrl+R to run now",
                "Ctrl+D to delete",
                "Enter to open runs",
            ],
            vec![
                "Ctrl+S to resume",
                "Ctrl+R to run now",
                "Ctrl+D to delete",
                "Enter to open runs",
            ],
        ]
        .into_iter()
        .enumerate()
        {
            surface.selected = index;
            let page = display(&state, &surface);
            assert_eq!(
                page.hints
                    .iter()
                    .filter(
                        |hint| ["Ctrl+D ", "Ctrl+S ", "Ctrl+R ", "Enter to open runs"]
                            .iter()
                            .any(|prefix| hint.starts_with(prefix))
                    )
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                expected
            );
        }
        for (query, id) in [
            ("s3", &active.id),
            ("HEALTH CHECK", &running.id),
            ("every 60 minutes", &person.id),
        ] {
            surface.query = query.into();
            surface.selected = 0;
            let page = display(&state, &surface);
            assert_eq!(page.items.len(), 1);
            assert_eq!(&page.items[0].id, id);
        }
        surface.query = "does not exist".into();
        let page = display(&state, &surface);
        assert!(page.items.is_empty());
        assert_eq!(page.empty_text, "Nothing matches.");
        surface.query.clear();
        for (index, running) in [(1, false), (2, true)] {
            surface.selected = index;
            let SurfaceOutcome::Confirm(confirm) =
                task_command(&state, &surface, SurfaceCommand::Shortcut('d'))
            else {
                panic!("expected confirmation")
            };
            assert_eq!(
                confirm.title,
                format!("Delete recurring task s{}?", index + 2)
            );
            assert_eq!(confirm.confirm_label, "Delete task");
            assert_eq!(confirm.body[1], "Its history is kept.");
            assert_eq!(
                confirm.body.get(2).map(String::as_str),
                running.then_some("The current run will continue.")
            );
        }
        state.schedules.as_mut().unwrap().read_only = true;
        let page = display(&state, &surface);
        assert_eq!(
            page.title_note.as_deref(),
            Some("Saved by a newer version of Risso: read-only")
        );
        assert_eq!(page.items.len(), 5);
        assert!(!page.hints.iter().any(|hint| hint.starts_with("Ctrl+D")));
        assert!(matches!(
            task_command(&state, &surface, SurfaceCommand::Shortcut('d')),
            SurfaceOutcome::Stay
        ));
        state.alarms.as_mut().unwrap().hold = Some(AlarmHold::Interrupted);
        let page = display(&state, &surface);
        assert_eq!(
            page.title_note.as_deref(),
            Some("Waiting for your next message · Saved by a newer version of Risso: read-only")
        );
        assert!(matches!(
            task_command(&state, &surface, SurfaceCommand::Primary),
            SurfaceOutcome::Dispatch(UserAction::AlarmControl(AlarmControl::Continue))
        ));
        state.alarms.as_mut().unwrap().hold = None;
        state.alarms.as_mut().unwrap().alarms.clear();
        state.schedules = Some(SchedulesView::default());
        assert_eq!(
            display(&state, &surface).empty_text,
            "Nothing is scheduled. The agent sets an alarm with its alarm tool and proposes a recurring task with its schedule tool."
        );
    }

    #[test]
    fn recurring_schedule_renders_s61_states_and_orders_untimed_tasks_by_id() {
        let store = ScheduleStore::restore(None, None);
        store.set_clock(Arc::new(|| 10 * 60_000));
        let untimed = create_task(&store, "No dates", 10);
        let paused = create_task(&store, "Paused", 10);
        let timed = create_task(&store, "Timed", 10);
        let second_untimed = create_task(&store, "Also no dates", 10);
        store.pause(&paused.id, PausedBy::Person).unwrap();
        let run = store.run_now(&untimed.id, &chrono::Utc).unwrap();
        store.set_live(LiveRun {
            task_id: untimed.id.clone(),
            task_name: untimed.name.clone(),
            run_id: run.run_id.clone(),
            agent_task_id: "agent".into(),
            thread_id: None,
            started_at_ms: 10 * 60_000,
        });
        store
            .settle(
                &run.run_id,
                RunEnd {
                    outcome: Outcome::Report,
                    reason: None,
                    text: None,
                    ended_at_ms: 11 * 60_000,
                    tokens: 0,
                    cost: 0.0,
                    run_session: None,
                },
                &chrono::Utc,
            )
            .unwrap();
        let mut schedules = store.view();
        for task in &mut schedules.tasks {
            if task.id == untimed.id || task.id == second_untimed.id {
                task.next_due_at_ms = None;
            }
        }
        schedules.tasks.reverse();
        let mut state = crate::test_support::test_state();
        state.alarm_time_zone = chrono::FixedOffset::east_opt(0);
        state.schedules = Some(schedules);
        open(&mut state);
        let mut surface = state.command_surface.take().unwrap();
        surface.selected = 1;
        let page = view(&state, &surface);
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            [&timed.id, &untimed.id, &second_untimed.id, &paused.id]
        );
        assert_eq!(
            page.items[1].title,
            "s1 · no next run · No dates · Every 10 minutes · running · last report"
        );
        assert_eq!(
            page.items[2].title,
            "s4 · no next run · Also no dates · Every 10 minutes"
        );
        let detail = page
            .detail
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        assert_eq!(detail[0], "Recurring task s1 · running");
        assert!(detail.contains(&"Next runs: ".to_owned()));
        assert!(!detail.iter().any(|line| line.starts_with("Started:")));
        assert_eq!(
            detail.last().unwrap(),
            "Last run:  1970-01-01 00:10 · report"
        );
        surface.selected = 2;
        let page = view(&state, &surface);
        assert_eq!(
            page.hints,
            [
                "Ctrl+S to pause",
                "Ctrl+R to run now",
                "Ctrl+D to delete",
                "Enter to open runs"
            ]
        );
    }

    #[test]
    fn schedule_words_waits_of_two_hours_or_more_in_hours() {
        for (minutes, expected) in [
            (119, "01:59 (in 119 min)"),
            (120, "02:00 (in 2 h 0 min)"),
            (2558, "Jan 2 18:38 (in 42 h 38 min)"),
        ] {
            assert_eq!(
                alarm_time(minutes * 60_000, Some(0), &chrono::Utc),
                expected
            );
        }
    }
}

fn task_is_running(view: Option<&SchedulesView>, task: &Task) -> bool {
    view.is_some_and(|view| view.live.iter().any(|run| run.task_id == task.id))
}

fn live_for_task<'a>(view: Option<&'a SchedulesView>, task_id: &str) -> Option<&'a LiveRun> {
    view?.live.iter().find(|run| run.task_id == task_id)
}

fn live_row<'a>(view: &'a Option<SchedulesView>, page: &RunsPage) -> Option<&'a LiveRun> {
    live_for_task(view.as_ref(), &page.task_id)
        .filter(|run| !page.rows.iter().any(|row| row.record.run_id == run.run_id))
}

fn schedule_view<Tz: chrono::TimeZone>(
    state: &AppState,
    surface: &CommandSurface,
    zone: &Tz,
) -> SurfaceView
where
    Tz::Offset: std::fmt::Display,
{
    if let SurfaceData::ScheduleRuns(page) = &surface.data {
        return runs_view(state, surface, page, zone);
    }
    let alarms = state.alarms.as_ref();
    let schedules = state.schedules.as_ref();
    let alarm_now = state.alarm_now_ms.as_ref().and_then(|now| now());
    let task_now = state.schedule_now_ms.as_ref().and_then(|now| now());
    let rows = matching(alarms, schedules, &surface.query);
    let items = rows
        .iter()
        .map(|entry| {
            let title = match entry {
                Entry::Alarm(alarm) => format!(
                    "{} · {} · {}",
                    alarm.id,
                    alarm_time(alarm.due_at_ms, alarm_now, zone),
                    single_line(&alarm.note)
                ),
                Entry::Task(task) => {
                    use std::fmt::Write;

                    let next = match task.state {
                        TaskState::Active => task.next_due_at_ms.map_or_else(
                            || "no next run".into(),
                            |due| alarm_time(due, task_now, zone),
                        ),
                        TaskState::Paused {
                            by: PausedBy::Person,
                        } => "paused".into(),
                        TaskState::Paused {
                            by: PausedBy::Failures,
                        } => format!("paused after {} failed runs", task.failures_in_a_row),
                        TaskState::Deleted => unreachable!("the schedule view omits deleted tasks"),
                    };
                    let mut row = format!(
                        "{} · {next} · {} · {}",
                        task.id,
                        single_line(&task.name),
                        rule_words(&task.rule)
                    );
                    if task_is_running(schedules, task) {
                        row.push_str(" · running");
                    }
                    if let Some(outcome) = task.last_outcome {
                        write!(row, " · last {}", outcome_word(outcome)).expect("write to string");
                    }
                    row
                }
            };
            SurfaceItem {
                id: entry.id().into(),
                title,
                meta: vec![],
                marker: None,
                group: None,
            }
        })
        .collect();
    let hold = alarms
        .filter(|view| !view.read_only)
        .and_then(|view| view.hold);
    let mut title_note = hold.map(|hold| match hold {
        AlarmHold::Limit => format!("Held after {MAX_UNATTENDED_ALARM_WAKES} wakes without you"),
        AlarmHold::Interrupted => "Waiting for your next message".into(),
    });
    let read_only = schedules.is_some_and(|view| view.read_only);
    if read_only {
        let note = "Saved by a newer version of Risso: read-only";
        title_note =
            Some(title_note.map_or_else(|| note.into(), |hold| format!("{hold} · {note}")));
    }
    let empty_text = if !surface.query.is_empty() {
        "Nothing matches."
    } else {
        match alarms {
            None if schedules.is_none() => {
                "Alarms are available only in the main conversation of the terminal UI."
            }
            Some(view) if view.read_only => {
                "This conversation's alarms were saved by a newer version of Risso."
            }
            _ => {
                "Nothing is scheduled. The agent sets an alarm with its alarm tool and proposes a recurring task with its schedule tool."
            }
        }
    };
    let mut hints: Vec<_> = hold.iter().map(|_| "Enter to continue".into()).collect();
    let detail = match rows.get(surface.selected) {
        Some(Entry::Alarm(alarm)) => {
            hints.push("Ctrl+D to cancel the alarm".into());
            alarm.note.clone()
        }
        Some(Entry::Task(task)) => {
            let running = task_is_running(schedules, task);
            if !read_only {
                hints.push(
                    if task.state == TaskState::Active {
                        "Ctrl+S to pause"
                    } else {
                        "Ctrl+S to resume"
                    }
                    .into(),
                );
                if !running {
                    hints.push("Ctrl+R to run now".into());
                }
                hints.push("Ctrl+D to delete".into());
            }
            // With an unchanged rule the card previews the saved due time.
            if hold.is_none() {
                hints.push("Enter to open runs".into());
            }
            let mut detail = task_details(task, running, task_now.unwrap_or_default(), zone);
            if let SurfaceData::Schedule(list) = &surface.data
                && let Some((id, size)) = &list.size
                && *id == task.id
            {
                detail.push_str(&format!("\nRecords:   {}", records_label(size)));
            }
            detail
        }
        None => String::new(),
    };
    SurfaceView {
        title: SurfaceKind::Schedule.title().into(),
        title_note,
        form_error: None,
        tabs: vec![],
        search_placeholder: "Search alarms and tasks".into(),
        items,
        empty_text: empty_text.into(),
        detail: detail
            .lines()
            .map(|line| Line::from(line.to_owned()))
            .collect(),
        hints,
    }
}

pub(super) fn view(state: &AppState, surface: &CommandSurface) -> SurfaceView {
    #[cfg(test)]
    if let Some(zone) = state.alarm_time_zone {
        return schedule_view(state, surface, &zone);
    }
    schedule_view(state, surface, &chrono::Local)
}

fn task_command(
    state: &AppState,
    surface: &CommandSurface,
    command: SurfaceCommand,
) -> SurfaceOutcome {
    let alarms = state.alarms.as_ref();
    if matches!(command, SurfaceCommand::Primary)
        && alarms.is_some_and(|view| !view.read_only && view.hold.is_some())
    {
        return SurfaceOutcome::Dispatch(UserAction::AlarmControl(AlarmControl::Continue));
    }
    let schedules = state.schedules.as_ref();
    match (
        matching(alarms, schedules, &surface.query).get(surface.selected),
        command,
    ) {
        (Some(Entry::Alarm(alarm)), SurfaceCommand::Shortcut('d')) => {
            SurfaceOutcome::Confirm(ConfirmRequest {
                title: format!("Cancel alarm {}?", alarm.id),
                body: alarm.note.lines().map(str::to_owned).collect(),
                confirm_label: "Cancel alarm".into(),
                action: UserAction::AlarmControl(AlarmControl::Cancel {
                    id: alarm.id.clone(),
                })
                .into(),
            })
        }
        (Some(Entry::Task(task)), SurfaceCommand::Shortcut(key))
            if schedules.is_some_and(|view| !view.read_only) =>
        {
            let id = task.id.clone();
            let running = task_is_running(schedules, task);
            let action = match key {
                's' if task.state == TaskState::Active => ScheduleCommand::Pause { id },
                's' => ScheduleCommand::Resume { id },
                'r' if !running => ScheduleCommand::RunNow { id },
                'd' => {
                    let mut body = vec![task.name.clone(), "Its history is kept.".into()];
                    if running {
                        body.push("The current run will continue.".into());
                    }
                    return SurfaceOutcome::Confirm(ConfirmRequest {
                        title: format!("Delete recurring task {id}?"),
                        body,
                        confirm_label: "Delete task".into(),
                        action: UserAction::ScheduleCommand(ScheduleCommand::Delete { id }).into(),
                    });
                }
                _ => return SurfaceOutcome::Stay,
            };
            SurfaceOutcome::Dispatch(UserAction::ScheduleCommand(action))
        }
        _ => SurfaceOutcome::Stay,
    }
}

fn shown_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;

    let (divisor, unit) = match bytes {
        ..KIB => return format!("{bytes} B"),
        KIB..MIB => (KIB, "KiB"),
        MIB..GIB => (MIB, "MiB"),
        _ => (GIB, "GiB"),
    };
    format!("{:.1} {unit}", bytes as f64 / divisor as f64)
}

fn counted(count: usize, noun: &str) -> String {
    let suffix = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{suffix}")
}

fn records_label(size: &RecordsSize) -> String {
    let bytes = size.journal_bytes.saturating_add(size.conversation_bytes);
    format!("{} · {}", counted(size.runs, "run"), shown_size(bytes))
}

fn run_duration(ms: i64) -> String {
    let secs = ms / 1000;
    match secs {
        0 => format!("{ms}ms"),
        1..60 => format!("{secs}s"),
        _ => orca_core::alarm_display::format_alarm_minutes(secs / 60),
    }
}

fn runs_view(
    state: &AppState,
    surface: &CommandSurface,
    page: &RunsPage,
    zone: &impl chrono::TimeZone,
) -> SurfaceView {
    let title = page.size.map_or_else(
        || page.task_name.clone(),
        |size| format!("{} · {}", page.task_name, records_label(&size)),
    );
    let live = live_row(&state.schedules, page);
    let active = live.and_then(|run| {
        state
            .schedules
            .as_ref()?
            .tasks
            .iter()
            .find(|task| task.id == page.task_id)?
            .in_flight
            .as_ref()
            .filter(|flight| flight.run_id == run.run_id)
    });
    let mut items: Vec<_> = page
        .rows
        .iter()
        .map(|row| {
            use std::fmt::Write;
            let record = &row.record;
            let mut title = format!(
                "{} · {} · {}",
                display_schedule_time(record.due_at_ms, zone),
                outcome_word(record.outcome),
                run_duration(record.duration_ms)
            );
            if record.makes_up {
                title.push_str(" · made up");
            }
            if matches!(
                record.outcome,
                Outcome::Failed | Outcome::Skipped | Outcome::Interrupted
            ) && let Some(reason) = &record.reason
            {
                let _ = write!(title, " · {}", single_line(reason));
            }
            SurfaceItem {
                id: record.run_id.clone(),
                title,
                meta: vec![],
                marker: None,
                group: None,
            }
        })
        .collect();
    if let Some(run) = live {
        let due = active.map_or(run.started_at_ms, |flight| flight.due_at_ms);
        let made_up = if active.is_some_and(|flight| flight.makes_up) {
            " · made up"
        } else {
            ""
        };
        items.insert(
            0,
            SurfaceItem {
                id: run.run_id.clone(),
                title: format!("{} · running{made_up}", display_schedule_time(due, zone)),
                meta: vec![],
                marker: None,
                group: None,
            },
        );
    }
    let offset = usize::from(live.is_some());
    let selected = surface
        .selected
        .checked_sub(offset)
        .and_then(|index| page.rows.get(index));
    let mut detail = selected.map_or_else(Vec::new, |row| {
        let record = &row.record;
        let mut detail = vec![
            format!("Due: {}", display_schedule_time(record.due_at_ms, zone)),
            format!(
                "Start: {}",
                display_schedule_time(record.started_at_ms, zone)
            ),
            format!("End: {}", display_schedule_time(record.ended_at_ms, zone)),
            format!("Outcome: {}", outcome_word(record.outcome)),
        ];
        if let Some(reason) = &record.reason {
            detail.push(format!("Reason: {}", single_line(reason)));
        }
        detail.extend([
            format!("Duration: {}", run_duration(record.duration_ms)),
            format!("Tokens: {}", crate::ui::format_token_count(record.tokens)),
            format!("Cost: {}", crate::ui::format_cost(record.cost)),
            format!("Made up: {}", if record.makes_up { "Yes" } else { "No" }),
        ]);
        if record.background_stopped > 0 {
            detail.push(format!(
                "Background commands stopped: {}",
                record.background_stopped
            ));
        }
        if record.run_session.is_some() {
            let size = row
                .conversation_bytes
                .map_or_else(|| "removed by risso storage".into(), shown_size);
            detail.push(format!("Conversation: {size}"));
        }
        detail.into_iter().map(Line::from).collect()
    });
    if let Some(run) = live.filter(|_| surface.selected == 0) {
        let due = active.map_or(run.started_at_ms, |flight| flight.due_at_ms);
        detail = vec![
            Line::from(format!("Due: {}", display_schedule_time(due, zone))),
            Line::from(format!(
                "Start: {}",
                display_schedule_time(run.started_at_ms, zone)
            )),
            Line::from("Outcome: running"),
            Line::from(format!(
                "Made up: {}",
                if active.is_some_and(|flight| flight.makes_up) {
                    "Yes"
                } else {
                    "No"
                }
            )),
        ];
    }
    let mut hints = Vec::new();
    if run_to_open(state, surface, page).is_some() {
        hints.push("Enter to open conversation".into());
    }
    if can_clear(state, page) {
        hints.push("Ctrl+D to clear history".into());
    }
    hints.push("Esc to return".into());
    SurfaceView {
        title,
        title_note: (page.stayed > 0).then(|| {
            format!(
                "{} could not be cleared; try again.",
                counted(page.stayed, "run")
            )
        }),
        form_error: None,
        tabs: vec![],
        search_placeholder: String::new(),
        items,
        empty_text: if page.exhausted {
            "No runs".into()
        } else {
            String::new()
        },
        detail,
        hints,
    }
}

fn run_to_open<'a>(
    state: &'a AppState,
    surface: &CommandSurface,
    page: &'a RunsPage,
) -> Option<&'a str> {
    let live = live_row(&state.schedules, page);
    if let Some(run) = live.filter(|_| surface.selected == 0) {
        return run.thread_id.as_ref().map(|_| run.run_id.as_str());
    }
    let index = surface.selected.checked_sub(usize::from(live.is_some()))?;
    let row = page.rows.get(index)?;
    row.record
        .run_session
        .as_ref()
        .map(|_| row.record.run_id.as_str())
}

fn can_clear(state: &AppState, page: &RunsPage) -> bool {
    page.clear_preview.is_none()
        && page.clearing.is_none()
        && state.schedules.as_ref().is_some_and(|view| !view.read_only)
}

pub(super) fn on_command(
    state: &AppState,
    surface: &mut CommandSurface,
    command: SurfaceCommand,
) -> SurfaceOutcome {
    if let SurfaceData::ScheduleRuns(page) = &surface.data {
        return match command {
            SurfaceCommand::Primary if page.clearing.is_none() && page.clear_preview.is_none() => {
                run_to_open(state, surface, page).map_or(SurfaceOutcome::Stay, |run_id| {
                    SurfaceOutcome::Dispatch(UserAction::FocusScheduleRun(ScheduleRunRequest {
                        attachment: state.active_session_attachment,
                        owner: state.surface_session.thread_id(),
                        task_id: page.task_id.clone(),
                        run_id: run_id.to_owned(),
                    }))
                })
            }
            SurfaceCommand::Shortcut('d') if can_clear(state, page) => {
                let read = request(state, page.task_id.clone(), ScheduleReadKind::ClearPreview);
                let SurfaceData::ScheduleRuns(page) = &mut surface.data else {
                    unreachable!()
                };
                page.clear_preview = Some(read.clone());
                SurfaceOutcome::Dispatch(UserAction::ReadSchedule(read))
            }
            _ => SurfaceOutcome::Stay,
        };
    }
    if matches!(command, SurfaceCommand::Primary)
        && !state
            .alarms
            .as_ref()
            .is_some_and(|view| !view.read_only && view.hold.is_some())
        && let Some(Entry::Task(task)) = matching(
            state.alarms.as_ref(),
            state.schedules.as_ref(),
            &surface.query,
        )
        .get(surface.selected)
    {
        let mut runs = CommandSurface {
            kind: SurfaceKind::Schedule,
            tab: 0,
            query: String::new(),
            query_cursor: 0,
            selected: 0,
            scroll: 0,
            detail_open: false,
            detail_scroll: 0,
            painted_width: 0,
            painted_page: false,
            form: None,
            notice: None,
            data: SurfaceData::Help,
        };
        std::mem::swap(surface, &mut runs);
        surface.data = SurfaceData::ScheduleRuns(RunsPage {
            task_id: task.id.clone(),
            task_name: single_line(&task.name),
            list: Box::new(runs),
            rows: Vec::new(),
            size: None,
            requested: None,
            exhausted: false,
            clear_preview: None,
            clearing: None,
            stayed: 0,
            restore_run: None,
        });
        return SurfaceOutcome::Stay;
    }
    task_command(state, surface, command)
}
