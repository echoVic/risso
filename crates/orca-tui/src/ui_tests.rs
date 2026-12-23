use super::*;
use crate::protocol::{TuiEvent, TuiInteractionKey, TuiInteractionKind};
use crate::surface_projection::SurfaceProjectionState;
use crate::test_support::{assert_golden, frame_string, golden_state, test_state};
use crate::types::{ApprovalDialog, PlanApprovalDialog, RewindState, SlashMenu, SlashMenuItem};
use crossbeam_channel as mpsc;
use orca_core::config::ThemeName;
use orca_core::goal_types::{ThreadGoal, ThreadGoalStatus};
use orca_core::plan_types::{PlanItem, PlanStatus};
use orca_core::task_types::TaskLifetime;
use ratatui::backend::Backend;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

std::thread_local! {
    // Count actual marker classification work, without elapsed-time thresholds.
    pub(super) static TOOL_IMAGE_MARKER_CHECKS: std::cell::Cell<usize> = const {
        std::cell::Cell::new(0)
    };
}

fn alarm_dock_fixture() -> (AlarmsView, i64) {
    use chrono::TimeZone;
    let now = chrono::Utc
        .with_ymd_and_hms(2026, 12, 1, 14, 30, 0)
        .unwrap()
        .timestamp_millis();
    let alarm = orca_runtime::Alarm {
        id: "a1".into(),
        note: "look at CI run 123".into(),
        set_at_ms: now,
        due_at_ms: now + 120_000,
    };
    (
        AlarmsView {
            alarms: vec![alarm],
            ..AlarmsView::default()
        },
        now,
    )
}

#[test]
fn recurring_dock_combines_pending_held_and_failure_paused_tasks() {
    use orca_runtime::schedules::{PausedBy, ScheduleStore};
    let (mut alarms, now) = alarm_dock_fixture();
    alarms.alarms[0].due_at_ms = now + 360_000;
    let store = ScheduleStore::restore(None, None);
    store.set_clock(Arc::new(move || now));
    let task =
        crate::surfaces::schedule::tests::create_task(&store, "Weekly dependency digest", 5);
    let failed = crate::surfaces::schedule::tests::create_task(&store, "Tests", 10);
    store.pause(&failed.id, PausedBy::Person).unwrap();
    let theme = Theme::named(ThemeName::Dark);
    let row = |alarms: Option<&AlarmsView>, width| {
        schedule_activity_row(
            alarms.map(|view| (view, now)),
            Some((&store.view(), now)),
            &chrono::Utc,
            width,
            &theme,
        )
        .map(|line| line.to_string())
    };
    assert_eq!(
        row(None, 120).unwrap(),
        " ◷ 14:35 · Weekly dependency digest"
    );
    assert_eq!(
        row(Some(&alarms), 120).unwrap(),
        " ◷ 14:35 · Weekly dependency digest · 1 more"
    );
    let narrow = row(Some(&alarms), 25).unwrap();
    assert!(
        narrow.starts_with(" ◷ 14:35 · Week") && narrow.ends_with("… · 1 more"),
        "{narrow}"
    );
    alarms.alarms[0].due_at_ms = now + 300_000;
    assert_eq!(
        row(Some(&alarms), 120).unwrap(),
        " ◷ 14:35 · look at CI run 123 · 1 more"
    );
    alarms.hold = Some(AlarmHold::Interrupted);
    assert_eq!(
        row(Some(&alarms), 120).unwrap(),
        " ◷ 1 alarm waiting for your next message · next task 14:35 · Weekly dependency digest"
    );
    store.pause(&failed.id, PausedBy::Failures).unwrap();
    assert_eq!(
        row(Some(&alarms), 120).unwrap(),
        " ◷ 1 alarm waiting for your next message · next task 14:35 · Weekly dependency digest · 1 task paused after failed runs"
    );
    store.pause(&task.id, PausedBy::Person).unwrap();
    assert_eq!(
        row(None, 120).unwrap(),
        " ◷ 1 task paused after failed runs · /schedule"
    );
    store.pause(&failed.id, PausedBy::Person).unwrap();
    assert!(row(None, 120).is_none());
}

#[test]
fn recurring_dock_ignores_active_tasks_without_a_due_time() {
    let (alarms, now) = alarm_dock_fixture();
    let store = orca_runtime::schedules::ScheduleStore::restore(None, None);
    crate::surfaces::schedule::tests::create_task(&store, "No dates", 10);
    let mut schedules = store.view();
    schedules.tasks[0].next_due_at_ms = None;
    let theme = Theme::named(ThemeName::Dark);
    let render = |alarm_view| {
        schedule_activity_row(
            alarm_view,
            Some((&schedules, now)),
            &chrono::Utc,
            80,
            &theme,
        )
    };
    assert!(render(None).is_none());
    assert_eq!(
        render(Some((&alarms, now))).unwrap().to_string(),
        " ◷ 14:32 · look at CI run 123"
    );
}

#[test]
fn the_dock_shows_the_nearest_alarm_and_a_count() {
    use chrono::TimeZone;
    let (mut view, now) = alarm_dock_fixture();
    let theme = Theme::named(ThemeName::Dark);
    let row = |view: &AlarmsView| {
        alarm_activity_row(view, now, &chrono::Utc, 100, &theme)
            .unwrap()
            .to_string()
    };
    assert_eq!(row(&view), " ◷ 14:32 · look at CI run 123");
    for offset in 1..=2 {
        let mut alarm = view.alarms[0].clone();
        alarm.due_at_ms += offset * 60_000;
        view.alarms.push(alarm);
    }
    assert_eq!(row(&view), " ◷ 14:32 · look at CI run 123 · 2 more");
    view.alarms.truncate(1);
    view.alarms[0].due_at_ms = chrono::Utc
        .with_ymd_and_hms(2026, 12, 3, 9, 0, 0)
        .unwrap()
        .timestamp_millis();
    assert_eq!(row(&view), " ◷ Dec 3 09:00 · look at CI run 123");
    assert!(
        alarm_activity_row(&AlarmsView::default(), now, &chrono::Utc, 40, &theme).is_none()
    );
}

#[test]
fn the_dock_says_when_alarms_are_held_or_waiting() {
    let (mut view, now) = alarm_dock_fixture();
    let theme = Theme::named(ThemeName::Dark);
    view.hold = Some(AlarmHold::Interrupted);
    for width in [40, 100] {
        let row = alarm_activity_row(&view, now, &chrono::Utc, width, &theme).unwrap();
        assert_eq!(row.to_string(), " ◷ 1 alarm waiting for your next message");
    }
    view.alarms.resize(3, view.alarms[0].clone());
    view.hold = Some(AlarmHold::Limit);
    let limit = alarm_activity_row(&view, now, &chrono::Utc, 100, &theme).unwrap();
    assert_eq!(
        limit.to_string(),
        " ◷ 3 alarms held after 20 wakes without you · /schedule to continue"
    );
    let narrow = alarm_activity_row(&view, now, &chrono::Utc, 40, &theme).unwrap();
    assert_eq!(
        narrow.to_string(),
        " ◷ 3 alarms held after 20 wakes without…"
    );
    assert!(narrow.width() <= 40);
}

#[test]
fn the_dock_row_fits_the_console_centre() {
    let (mut view, now) = alarm_dock_fixture();
    let theme = Theme::named(ThemeName::Dark);
    view.alarms[0].note = "確認します CI check ".repeat(10);
    view.alarms.resize(3, view.alarms[0].clone());
    for width in [40, 68, 72, 100] {
        let row = alarm_activity_row(&view, now, &chrono::Utc, width, &theme).unwrap();
        let text = row.to_string();
        assert!(row.width() <= width as usize, "{text}");
        assert!(text.starts_with(" ◷ 14:32 · 確認"), "{text}");
        assert!(text.ends_with("… · 2 more"), "{text}");
    }
}

#[test]
fn an_agents_view_shows_no_alarm_row() {
    let (view, now) = alarm_dock_fixture();
    let theme = Theme::named(ThemeName::Dark);
    let mut state = test_state();
    state.alarm_now_ms = Some(Box::new(move || Some(now)));
    state.alarms = Some(view.clone());
    let has_alarm = |state: &AppState| {
        activity_lines(state, &theme, 80)
            .iter()
            .any(|row| row.to_string().contains('◷'))
    };
    assert!(has_alarm(&state));
    state.panel_mode = PanelMode::Agents;
    assert!(!has_alarm(&state));
    state.panel_mode = PanelMode::Conversation;
    state.set_conversation_target(orca_core::conversation::ConversationTarget::subagent(
        "agent",
    ));
    assert!(!has_alarm(&state));
    state.set_conversation_target(orca_core::conversation::ConversationTarget::Main);
    state.alarms = Some(view);
    state.side_conversation_visible = true;
    assert!(!has_alarm(&state));
}

fn set_surface_metrics(
    state: &mut AppState,
    used_tokens: usize,
    limit_tokens: usize,
    usage: orca_core::cost_types::UsageTotals,
) {
    state.update(TuiEvent::SurfaceProjectionSynced(Box::new(
        SurfaceProjectionState {
            cursor: crate::surface_projection::test_surface_cursor(1),
            session_id: Some(
                state
                    .current_session_id()
                    .unwrap_or("metrics-test")
                    .to_string(),
            ),
            title: state
                .current_session_title()
                .unwrap_or("Metrics test")
                .to_string(),
            usage_revision: 1,
            usage,
            context_revision: 1,
            context_used_tokens: used_tokens,
            context_limit_tokens: limit_tokens,
            workflow_tasks: state.workflow_tasks().to_vec(),
            current_goal: state.current_goal().cloned(),
            foreground_operation_id: None,
            recoverable_operation_id: None,
            goal_presentation: None,
            session_presentation: None,
            mcp_catalog: Default::default(),
        },
    )));
}

fn set_surface_context(state: &mut AppState, used_tokens: usize, limit_tokens: usize) {
    set_surface_metrics(
        state,
        used_tokens,
        limit_tokens,
        orca_core::cost_types::UsageTotals::default(),
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CursorEvent {
    Show,
    Hide,
    Move(Position),
}

struct RecordingBackend {
    inner: ratatui::backend::TestBackend,
    events: Arc<Mutex<Vec<CursorEvent>>>,
}

impl RecordingBackend {
    fn new(width: u16, height: u16) -> (Self, Arc<Mutex<Vec<CursorEvent>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                inner: ratatui::backend::TestBackend::new(width, height),
                events: Arc::clone(&events),
            },
            events,
        )
    }
}

/// `TestBackend` cannot fail, so its results pass through unchanged.
fn infallible<T>(result: Result<T, std::convert::Infallible>) -> std::io::Result<T> {
    result.map_err(|never| match never {})
}

impl Backend for RecordingBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        infallible(self.inner.draw(content))
    }

    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.events.lock().unwrap().push(CursorEvent::Hide);
        infallible(self.inner.hide_cursor())
    }

    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.events.lock().unwrap().push(CursorEvent::Show);
        infallible(self.inner.show_cursor())
    }

    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        infallible(self.inner.get_cursor_position())
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> std::io::Result<()> {
        let position = position.into();
        self.events
            .lock()
            .unwrap()
            .push(CursorEvent::Move(position));
        infallible(self.inner.set_cursor_position(position))
    }

    fn clear(&mut self) -> std::io::Result<()> {
        infallible(self.inner.clear())
    }

    fn clear_region(&mut self, clear_type: ratatui::backend::ClearType) -> std::io::Result<()> {
        infallible(self.inner.clear_region(clear_type))
    }

    fn append_lines(&mut self, line_count: u16) -> std::io::Result<()> {
        infallible(self.inner.append_lines(line_count))
    }

    fn size(&self) -> std::io::Result<ratatui::layout::Size> {
        infallible(self.inner.size())
    }

    fn window_size(&mut self) -> std::io::Result<ratatui::backend::WindowSize> {
        infallible(self.inner.window_size())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        infallible(self.inner.flush())
    }

    fn scroll_region_up(&mut self, region: Range<u16>, line_count: u16) -> std::io::Result<()> {
        infallible(self.inner.scroll_region_up(region, line_count))
    }

    fn scroll_region_down(
        &mut self,
        region: Range<u16>,
        line_count: u16,
    ) -> std::io::Result<()> {
        infallible(self.inner.scroll_region_down(region, line_count))
    }
}

fn take_cursor_events(events: &Arc<Mutex<Vec<CursorEvent>>>) -> Vec<CursorEvent> {
    std::mem::take(&mut *events.lock().unwrap())
}

fn foregrounds(line: &Line<'static>) -> HashSet<Color> {
    line.spans.iter().filter_map(|span| span.style.fg).collect()
}

fn rendered_text(lines: &[Line<'static>]) -> Vec<String> {
    lines.iter().map(ToString::to_string).collect()
}

#[test]
fn errors_render_cause_next_step_and_stable_diagnostic_code() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let lines = build_lines_for_message(
        &ChatMessage::Error("DeepSeek provider error: 429 rate limit exceeded".to_string()),
        &theme,
        100,
        0,
        false,
        None,
    );
    let rendered = rendered_text(&lines);

    assert_eq!(
        rendered,
        [
            "    ✗ Provider limit reached  [provider.rate_limit]",
            "      cause  DeepSeek provider error: 429 rate limit exceeded",
            "      next   Wait before retrying and check the provider account quota if the error persists.",
        ]
    );
    assert_eq!(lines[0].spans[1].style.fg, Some(theme.error));
    assert_eq!(lines[0].spans[2].style.fg, Some(theme.error));
    assert_eq!(lines[1].spans[0].style.fg, Some(theme.muted));
    assert_eq!(lines[1].spans[1].style.fg, Some(theme.muted));
}

const REFINED_TOOL_DIFF: &str = "\
--- a/item.py
+++ b/item.py
@@ -1,2 +1,2 @@
-value = 1
+value = 2
 print(value)
";

fn refined_tool_message() -> ChatMessage {
    ChatMessage::ToolCall {
        id: "edit-1".to_string(),
        name: "edit".to_string(),
        target: Some("item.py".to_string()),
        status: "completed".to_string(),
        output: None,
        diff: Some(REFINED_TOOL_DIFF.to_string()),
        kind: None,
        memory_heading: None,
        expanded: false,
    }
}

#[test]
fn live_subagent_progress_label_leads_with_activity() {
    let mut task = workflow_task_for_agent_dashboard(
        "auth audit",
        "auth",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.task_type = TaskType::Subagent;
    task.workflow_agents.clear();
    task.agent_type = Some("general".to_string());
    task.subagent_turn = Some(3);
    task.subagent_current_activity = Some("bash: cargo test auth".to_string());

    let label = subagent_progress_label_with_activity_limit(&task, None);

    assert!(label.starts_with("bash: cargo test auth"));
    assert!(label.contains("general"));
}

fn queued(text: &str) -> crate::queued_input::QueuedUserMessage {
    crate::queued_input::QueuedUserMessage::from_composer(
        text.to_string(),
        Vec::new(),
        orca_runtime::mentions::MentionBindings::default(),
    )
    .unwrap()
}

#[test]
fn queued_preview_uses_two_three_and_exactly_three_rows() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    for (count, expected_rows) in [(1, 2), (2, 3), (3, 3), (10, 3), (64, 3)] {
        let mut state = test_state();
        for index in 0..count {
            state
                .enqueue_user_message(queued(&format!("item {index}")))
                .unwrap();
        }
        let lines = queued_preview_lines(&state, 80, &theme);
        assert_eq!(lines.len(), expected_rows, "count={count}");
        assert!(lines[0].to_string().contains(&format!("Queued {count}")));
        assert!(lines[1].to_string().contains("item 0"));
        if count > 2 {
            assert!(
                lines[2]
                    .to_string()
                    .contains(&format!("item {}", count - 1))
            );
        }
    }
}

#[test]
fn a_closed_agent_queue_keeps_its_unsent_snapshot_without_showing_rows() {
    use orca_runtime::prompt_queue::{
        PromptQueueAction, PromptQueueClosed, PromptQueueState, QueueCloseReason,
    };

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.set_conversation_target(orca_core::conversation::ConversationTarget::subagent(
        "agent",
    ));
    let mut queue = PromptQueueState::from_snapshot(Default::default());
    let snapshot = queue
        .apply(
            PromptQueueAction::Add {
                input: "unsent agent input".into(),
            },
            1,
        )
        .unwrap();
    let paused = queue
        .apply(
            PromptQueueAction::Pause {
                expected_revision: snapshot.revision,
            },
            2,
        )
        .unwrap();
    state
        .child_queue
        .replace_runtime_projection(paused.clone(), None);
    let lines = queued_preview_lines(&state, 80, &theme);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1].to_string(), " ↳ unsent agent input");

    let mut closed = paused;
    closed.closed = Some(PromptQueueClosed {
        reason: QueueCloseReason::Stopped,
    });
    state.child_queue.replace_runtime_projection(closed, None);
    assert!(queued_preview_lines(&state, 80, &theme).is_empty());
    assert_eq!(
        state.child_queue.snapshot().items[0].input.text,
        "unsent agent input"
    );
}

#[test]
fn held_messages_are_listed_above_the_composer_until_the_conversation_starts() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.startup_history_pending = true;
    for text in ["first", "second", "third"] {
        state
            .held_submissions
            .push(crate::queued_input::HeldSubmission::FollowUp(
                queued(text),
                Default::default(),
                crate::queued_input_actions::FollowUp::Queue,
            ));
    }

    let lines = queued_preview_lines(&state, 80, &theme)
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();

    assert_eq!(
        lines,
        [
            " Held until the conversation starts · 3",
            " ↳ first",
            " … 2 more · latest: third",
        ]
    );
    // Not under the runtime's header: its keys act on its queue.
    assert!(!lines.iter().any(|line| line.contains("Ctrl+Enter")));
    // Running as far as the TUI knows, as it is once the prompt is sent.
    state.enter_running();
    assert_eq!(queued_preview_lines(&state, 80, &theme).len(), 3);
}

/// The queued message the runtime has sent is the turn under way, shown
/// in the conversation as the user's message: the strip lists only the
/// ones still waiting, as the queue it is.
#[test]
fn a_sent_queued_message_leaves_the_strip() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.update(TuiEvent::PromptQueueUpdated(
        crate::test_support::runtime_queue_running_the_first(&["sent", "waiting"]),
    ));

    let lines = queued_preview_lines(&state, 80, &theme)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();

    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("Queued 1"), "{lines:?}");
    assert!(lines[1].contains("waiting"), "{lines:?}");
    assert!(!lines.iter().any(|line| line.contains("sent")), "{lines:?}");
}

#[test]
fn held_messages_leave_the_strip_to_the_runtimes_queue_once_it_has_them() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.awaited_turn = Some(crate::protocol::SubmitToken::new(1));
    state
        .held_submissions
        .push(crate::queued_input::HeldSubmission::FollowUp(
            queued("held"),
            Default::default(),
            crate::queued_input_actions::FollowUp::Queue,
        ));
    assert!(
        queued_preview_lines(&state, 80, &theme)[0]
            .to_string()
            .contains("Held until")
    );

    // Released: the runtime's queue lists it, and the held list does not.
    state.awaited_turn = None;
    state.held_submissions.clear();
    state.enqueue_user_message(queued("held")).unwrap();
    let lines = queued_preview_lines(&state, 80, &theme);

    assert_eq!(lines.len(), 2);
    assert!(lines[0].to_string().contains("Queued 1"));
    assert!(lines[1].to_string().contains("held"));
}

/// Held messages stay on screen until the conversation starts, whatever
/// runs before it: a `/compact` typed before the history, or a turn that
/// waits for an approval or an answer in a panel that takes the
/// composer's place. The strip lists them above what holds the input.
#[test]
fn held_messages_stay_listed_while_a_command_or_a_prompt_runs_before_the_history() {
    let compacting: fn(&mut AppState) = |state| state.status = AppStatus::Compacting;
    let waiting_for_approval: fn(&mut AppState) = |state| {
        state.status = AppStatus::WaitingApproval;
        state.approval_dialog = Some(ApprovalDialog {
            id: "1".into(),
            interaction: None,
            tool: "bash".into(),
            target: Some("cargo test".into()),
            permission_kind: None,
            background_task_id: None,
            shown_mcp_definition_digest: None,
            selected: 0,
            options: ApprovalDialog::options_for("bash", Some("cargo test")),
            diff: None,
            diff_scroll: 0,
        });
    };
    let waiting_for_an_answer: fn(&mut AppState) = |state| {
        state.status = AppStatus::WaitingUserInput;
        state.user_input_dialog = Some(UserInputDialog::new(
            crate::protocol::TuiUserInputQuestionnaire {
                questions: vec![crate::protocol::TuiUserInputQuestion {
                    id: "question-1".to_string(),
                    header: "Task".to_string(),
                    question: "Which path?".to_string(),
                    options: vec![crate::protocol::TuiUserInputOption {
                        label: "Audit".to_string(),
                        description: "Run existing checks".to_string(),
                        preview: None,
                    }],
                    multi_select: false,
                }],
            },
        ));
    };
    for (running, enter) in [
        ("a /compact", compacting),
        ("an approval prompt", waiting_for_approval),
        ("a question", waiting_for_an_answer),
    ] {
        let mut state = test_state();
        state.startup_history_pending = true;
        state
            .held_submissions
            .push(crate::queued_input::HeldSubmission::FollowUp(
                queued("typed before the history"),
                Default::default(),
                crate::queued_input_actions::FollowUp::Queue,
            ));
        enter(&mut state);

        let frame = frame_string(&mut state, 80, 24);
        let rows = frame.lines().collect::<Vec<_>>();

        let header = rows
            .iter()
            .position(|row| row.contains("Held until the conversation starts · 1"))
            .unwrap_or_else(|| panic!("no held messages during {running}:\n{frame}"));
        assert!(
            rows[header + 1].contains("typed before the history"),
            "during {running}:\n{frame}"
        );
        let input = state.viewport.input_area.expect("what holds the input");
        assert!(
            header + 2 <= usize::from(input.y),
            "the strip runs into {input:?} during {running}:\n{frame}"
        );
    }
}

#[test]
fn nothing_is_listed_when_nothing_is_held() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.startup_history_pending = true;

    assert!(queued_preview_lines(&state, 80, &theme).is_empty());
}

#[test]
fn queued_preview_projects_exact_error_header_and_style() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.enqueue_user_message(queued("first")).unwrap();
    state.report_queued_input_error("follow-up action queue is full".to_string());

    let lines = queued_preview_lines(&state, 80, &theme);

    assert_eq!(
        lines[0].to_string(),
        " Queue error · follow-up action queue is full"
    );
    assert_eq!(lines[0].spans[0].style.fg, Some(theme.error));
}

#[test]
#[ignore = "runtime queue persists normalized input rather than widget placeholders"]
fn queued_preview_keeps_unicode_clusters_and_paste_placeholders() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    let visible = "e\u{301} 👍🏽 👨‍👩‍👧‍👦 1️⃣ 中文 [Pasted Content 1001 chars]";
    state
        .enqueue_user_message(
            crate::queued_input::QueuedUserMessage::from_composer(
                visible.to_string(),
                vec![(
                    "[Pasted Content 1001 chars]".to_string(),
                    "secret payload".repeat(100),
                )],
                orca_runtime::mentions::MentionBindings::default(),
            )
            .unwrap(),
        )
        .unwrap();
    let rendered = queued_preview_lines(&state, 80, &theme)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    for cluster in ["e\u{301}", "👍🏽", "👨‍👩‍👧‍👦", "1️⃣", "中文"] {
        assert!(rendered.contains(cluster), "{cluster:?}: {rendered:?}");
    }
    assert!(rendered.contains("[Pasted Content 1001 chars]"));
    assert!(!rendered.contains("secret payload"));
}

#[test]
fn queued_preview_is_hidden_outside_conversation_idle_or_running() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.enqueue_user_message(queued("queued")).unwrap();
    for (status, panel, visible) in [
        (AppStatus::Idle, PanelMode::Conversation, true),
        (AppStatus::Running, PanelMode::Conversation, true),
        (AppStatus::WaitingUserInput, PanelMode::Conversation, false),
        (AppStatus::WaitingApproval, PanelMode::Conversation, false),
        (AppStatus::Compacting, PanelMode::Conversation, false),
        (AppStatus::Idle, PanelMode::Agents, false),
    ] {
        state.status = status;
        state.panel_mode = panel;
        assert_eq!(
            !queued_preview_lines(&state, 80, &theme).is_empty(),
            visible,
            "{status:?} {panel:?}"
        );
    }
}

#[test]
fn queued_preview_never_overlaps_search_composer_status_or_cursor() {
    let mut state = test_state();
    state.enter_running();
    state
        .enqueue_user_message(queued("queued follow up"))
        .unwrap();
    state.open_transcript_search();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::from(["draft"]);
    let (backend, events) = RecordingBackend::new(40, 10);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    let rendered = format!("{:?}", terminal.backend().inner.buffer());
    assert!(rendered.contains("Queued 1"));
    let search = state.viewport.search_area.unwrap();
    let input = state.viewport.input_area.unwrap();
    assert!(search.bottom() <= input.y);
    let cursor = terminal.backend_mut().get_cursor_position().unwrap();
    assert!(search.contains(cursor));
    assert!(
        take_cursor_events(&events)
            .iter()
            .any(|event| matches!(event, CursorEvent::Move(_)))
    );
}

#[test]
fn compact_queued_preview_frames_never_panic_or_escape_bounds() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    for width in [0, 1, 2, 8] {
        for height in 1..=8 {
            let mut state = test_state();
            state.enter_running();
            state.enqueue_user_message(queued("queued")).unwrap();
            let textarea = TextArea::from(["draft"]);
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
                    .unwrap();

            terminal
                .draw(|frame| render(frame, &mut state, &textarea, &theme))
                .unwrap();

            if let Some(input) = state.viewport.input_area {
                assert!(input.bottom() <= height, "{width}x{height}: {input:?}");
            }
            assert_eq!(terminal.backend().buffer().area.width, width);
            assert_eq!(terminal.backend().buffer().area.height, height);
        }
    }
}

fn line_containing<'a>(lines: &'a [Line<'static>], needle: &str) -> &'a Line<'static> {
    let (marker, source) = needle
        .strip_prefix('+')
        .map(|source| (Some('+'), source))
        .or_else(|| needle.strip_prefix('-').map(|source| (Some('-'), source)))
        .unwrap_or((None, needle));
    lines
        .iter()
        .find(|line| {
            line.to_string().contains(source)
                // The diff rail (`    │ `) always leads a diff line now, so the
                // marker (e.g. "+ "/"- ") can be any later span, not just the first.
                && marker.is_none_or(|marker| {
                    line.spans
                        .iter()
                        .any(|span| span.content.ends_with(&format!("{marker} ")))
                })
        })
        .unwrap_or_else(|| panic!("rendered line containing {needle:?}"))
}

#[test]
fn tool_message_uses_refined_new_side_styles_but_keeps_delete_hunk_styles() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let tool = refined_tool_message();
    let refined = crate::diff_highlight::RefinedDiffStyles::from([
        (
            1,
            vec![Span::styled(
                "value = 2",
                Style::default().fg(Color::Magenta),
            )],
        ),
        (
            2,
            vec![Span::styled(
                "print(value)",
                Style::default().fg(Color::Cyan),
            )],
        ),
    ]);
    let cold = build_lines_for_message(&tool, &theme, 80, 0, false, None);
    let warm = build_lines_for_message(&tool, &theme, 80, 0, false, Some(&refined));

    let cold_delete = line_containing(&cold, "-value = 1");
    let warm_delete = line_containing(&warm, "-value = 1");
    let warm_insert = line_containing(&warm, "+value = 2");
    let warm_context = line_containing(&warm, "print(value)");

    // spans[0] is the `    │ ` output rail; the diff gutter and content follow it.
    assert_eq!(warm_insert.spans[1].content.as_ref(), "  1 + ");
    assert_eq!(warm_insert.spans[2].style.fg, Some(Color::Magenta));
    assert_eq!(warm_context.spans[1].content.as_ref(), "2 2   ");
    assert_eq!(warm_context.spans[2].style.fg, Some(Color::Cyan));
    assert_eq!(cold_delete.spans, warm_delete.spans);
}

#[test]
fn tool_message_rejects_mismatched_refined_text() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let tool = refined_tool_message();
    let refined = crate::diff_highlight::RefinedDiffStyles::from([(
        2,
        vec![Span::styled(
            "different text",
            Style::default().fg(Color::Magenta),
        )],
    )]);
    let cold = build_lines_for_message(&tool, &theme, 80, 0, false, None);
    let warm = build_lines_for_message(&tool, &theme, 80, 0, false, Some(&refined));

    assert_eq!(
        line_containing(&cold, "print(value)").spans,
        line_containing(&warm, "print(value)").spans
    );
}

#[test]
fn single_message_none_and_non_tool_refined_rendering_keep_existing_behavior() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let tool = refined_tool_message();
    let assistant = ChatMessage::Assistant("plain response".to_string());
    let irrelevant = crate::diff_highlight::RefinedDiffStyles::from([(
        1,
        vec![Span::styled(
            "plain response",
            Style::default().fg(Color::Magenta),
        )],
    )]);

    assert_eq!(
        build_lines_for_message(&tool, &theme, 80, 0, false, None),
        build_lines_for_messages(std::slice::from_ref(&tool), &theme, 80, 0, false)
    );
    assert_eq!(
        build_lines_for_message(&assistant, &theme, 80, 0, false, Some(&irrelevant)),
        build_lines_for_message(&assistant, &theme, 80, 0, false, None)
    );
}

#[test]
fn search_overlay_styles_only_visible_matches_and_selection_wins() {
    use crate::selection::{SelectionGranularity, SelectionPos, TranscriptSelection};
    use crate::transcript_search::{
        TranscriptLineIdentity, TranscriptSearchMatch, TranscriptSearchState,
    };

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let lines = vec![Line::from("alpha beta"), Line::from("tail")];
    let mut search = TranscriptSearchState::default();
    search.open_new();
    search.replace_query("alpha");
    search.refresh_with(1, 0, |_| {
        vec![
            TranscriptSearchMatch::new(
                SelectionPos { row: 0, col: 0 },
                SelectionPos { row: 0, col: 5 },
                TranscriptLineIdentity {
                    message_revision: 1,
                    line_index: 0,
                },
                0..5,
            ),
            TranscriptSearchMatch::new(
                SelectionPos { row: 100, col: 0 },
                SelectionPos { row: 100, col: 4 },
                TranscriptLineIdentity {
                    message_revision: 2,
                    line_index: 0,
                },
                0..4,
            ),
        ]
    });
    let mut selection = TranscriptSelection::unit(
        SelectionGranularity::Cell,
        SelectionPos { row: 0, col: 1 },
        SelectionPos { row: 0, col: 2 },
    );
    selection.dragging = false;

    let overlaid = apply_transcript_overlays(lines, &search, Some(selection), 0, &theme);
    assert_eq!(search.visible_matches(0, 2).count(), 1);
    assert!(
        overlaid[0]
            .spans
            .iter()
            .any(|span| { span.style.bg == theme.search_match_active_style().bg })
    );
    assert!(
        overlaid[0]
            .spans
            .iter()
            .any(|span| { span.style.bg == theme.selection_style().bg })
    );
}

#[test]
fn visible_match_iterator_bounds_overlay_work_to_viewport() {
    use crate::selection::SelectionPos;
    use crate::transcript_search::{
        TranscriptLineIdentity, TranscriptSearchMatch, TranscriptSearchState,
    };

    let mut search = TranscriptSearchState::default();
    search.open_new();
    search.replace_query("needle");
    search.refresh_with(1, 0, |_| {
        (0..10_001)
            .map(|row| {
                TranscriptSearchMatch::new(
                    SelectionPos { row, col: 0 },
                    SelectionPos { row, col: 6 },
                    TranscriptLineIdentity {
                        message_revision: row as u64 + 1,
                        line_index: 0,
                    },
                    0..6,
                )
            })
            .collect()
    });

    assert_eq!(search.visible_matches(5_000, 5_020).count(), 20);
}

#[test]
fn open_search_reserves_one_row_without_squeezing_composer_or_status() {
    let area = Rect::new(0, 0, 80, 20);
    let chunks = main_layout(area, [0, 0, 2, 0, 1, 3, 1]);
    assert_eq!(chunks[5].height, 1);
    assert_eq!(chunks[6].height, 3);
    assert_eq!(chunks[7].height, 1);
    assert_eq!(chunks[5].bottom(), chunks[6].y);
}

#[test]
fn compact_search_layout_preserves_fixed_chrome_before_transcript() {
    let chunks = main_layout(Rect::new(0, 0, 20, 6), [0, 0, 0, 0, 1, 3, 1]);
    assert_eq!(chunks[1].height, 1);
    assert_eq!(chunks[5].height, 1);
    assert_eq!(chunks[6].height, 3);
    assert_eq!(chunks[7].height, 1);
}

#[test]
fn queue_preview_yields_before_search_composer_and_status() {
    let area = Rect::new(0, 0, 20, 5);
    let without_queue = main_layout(area, [0, 0, 0, 0, 1, 3, 1]);
    let with_queue = main_layout(area, [0, 0, 0, 3, 1, 3, 1]);

    assert_eq!(with_queue[4].height, 0);
    assert_eq!(with_queue[5].height, without_queue[5].height);
    assert_eq!(with_queue[6].height, without_queue[6].height);
    assert_eq!(with_queue[7].height, without_queue[7].height);
}

#[test]
fn crowded_bottom_chrome_stays_non_overlapping() {
    let area = Rect::new(0, 0, 50, 14);
    let chunks = main_layout(area, [0, 0, 5, 3, 1, 3, 1]);
    for pair in chunks.windows(2) {
        assert!(
            pair[0].bottom() <= pair[1].y,
            "layout regions overlap: {:?} then {:?}",
            pair[0],
            pair[1]
        );
    }
    assert_eq!(chunks[7].bottom(), area.bottom());
}

#[test]
fn search_frame_shows_query_count_and_hardware_cursor() {
    let mut state = test_state();
    state.push_message(ChatMessage::Assistant("alpha beta alpha".to_string()));
    state.open_transcript_search();
    state.replace_transcript_search_query("alpha");
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 12))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("Find:"));
    assert!(rendered.contains("alpha"));
    assert!(rendered.contains("1/2"));
    let cursor = terminal.get_cursor_position().expect("hardware cursor");
    assert!(
        state
            .viewport
            .search_area
            .expect("search area")
            .contains(cursor)
    );
}

#[test]
fn help_in_a_short_window_keeps_its_search_and_navigation_hint() {
    let mut state = test_state();
    crate::surfaces::help::open(&mut state);
    let top = frame_string(&mut state, 90, 20);
    assert!(top.contains("Search shortcuts"), "{top}");
    assert!(top.contains("Esc to close"), "{top}");
    let tx = state.event_tx.clone();
    crate::command_surface_actions::handle_command_surface_key(
        &mut state,
        crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::End,
            crossterm::event::KeyModifiers::NONE,
        ),
        &tx,
    );
    let bottom = frame_string(&mut state, 90, 20);
    assert!(bottom.contains("ctrl+shift+o"), "{bottom}");
    assert!(bottom.contains("Esc to close"), "{bottom}");
}

#[test]
fn full_access_confirmation_keeps_both_choices_in_a_small_window() {
    // Capped at 14 rows, the dialog cut off "Cancel", the default, and
    // its keys, leaving "Continue with Full Access" alone on screen.
    let mut state = test_state();
    state.full_access_confirmation = Some(crate::types::FullAccessConfirmation {
        reply_id: None,
        selected: 1,
        model: None,
        reasoning_effort: None,
    });
    for (width, height) in [(52, 14), (40, 24), (60, 16), (84, 12)] {
        let screen = frame_string(&mut state, width, height);
        for expected in ["Continue with Full Access", "› Cancel", "Enter confirm"] {
            assert!(
                screen.contains(expected),
                "{width}x{height} lacks {expected:?}\n{screen}"
            );
        }
    }
    let narrow = frame_string(&mut state, 40, 24);
    assert!(narrow.contains("policy they started with."), "{narrow}");
}

#[test]
fn full_access_confirmation_renders_risk_and_defaults_to_cancel() {
    let mut state = test_state();
    state.full_access_confirmation = Some(crate::types::FullAccessConfirmation {
        reply_id: None,
        selected: 1,
        model: None,
        reasoning_effort: None,
    });
    let theme = Theme::named(ThemeName::Dark);
    let textarea = TextArea::from([""]);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(84, 22))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("Enable Full Access?"));
    assert!(rendered.contains("OS sandbox restrictions"));
    assert!(rendered.contains("next tool call"));
    assert!(rendered.contains("Tools already running keep the policy they started with."));
    assert!(rendered.contains("› Cancel"));
}

#[test]
fn user_input_questionnaire_renders_inline_without_skill_popup() {
    let mut state = test_state();
    state.set_status(AppStatus::WaitingUserInput);
    state.push_message(ChatMessage::System {
        text: "conversation context remains visible".to_string(),
        expanded: false,
    });
    state.user_input_dialog = Some(UserInputDialog::new(
        crate::protocol::TuiUserInputQuestionnaire {
            questions: vec![
                crate::protocol::TuiUserInputQuestion {
                    id: "question-1".to_string(),
                    header: "Task".to_string(),
                    question: "Which path?".to_string(),
                    options: vec![
                        crate::protocol::TuiUserInputOption {
                            label: "Audit".to_string(),
                            description: "Run existing checks".to_string(),
                            preview: Some("cargo test --workspace".to_string()),
                        },
                        crate::protocol::TuiUserInputOption {
                            label: "Improve".to_string(),
                            description: "Replace placeholders".to_string(),
                            preview: None,
                        },
                    ],
                    multi_select: false,
                },
                crate::protocol::TuiUserInputQuestion {
                    id: "question-2".to_string(),
                    header: "Scope".to_string(),
                    question: "Which scope?".to_string(),
                    options: vec![
                        crate::protocol::TuiUserInputOption {
                            label: "Focused".to_string(),
                            description: "Only this feature".to_string(),
                            preview: None,
                        },
                        crate::protocol::TuiUserInputOption {
                            label: "Broad".to_string(),
                            description: "Include related cleanup".to_string(),
                            preview: None,
                        },
                    ],
                    multi_select: false,
                },
            ],
        },
    ));
    state.mention.phase = Some(SearchPhase::Complete);
    let theme = Theme::named(ThemeName::Dark);
    let textarea = TextArea::from(["$harness-creator: reply in Chinese"]);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("▸ Task"));
    assert!(rendered.contains("1/2"));
    assert!(rendered.contains("Which path?"));
    assert!(rendered.contains("Audit"));
    assert!(rendered.contains("Improve"));
    assert!(rendered.contains("Scope"));
    assert!(rendered.contains("preview"));
    assert!(rendered.contains("cargo test --workspace"));
    assert!(rendered.contains("conversation context remains visible"));
    assert!(!rendered.contains("No matching skills"));
    let width = terminal.backend().buffer().area.width as usize;
    let task_rows = terminal
        .backend()
        .buffer()
        .content
        .chunks(width)
        .filter(|row| {
            row.iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("Task")
        })
        .count();
    assert_eq!(task_rows, 1, "current header must render on one row");
}

#[test]
fn user_input_choice_descriptions_share_one_display_column() {
    let mut state = test_state();
    state.set_status(AppStatus::WaitingUserInput);
    state.user_input_dialog = Some(UserInputDialog::new(
        crate::protocol::TuiUserInputQuestionnaire {
            questions: vec![crate::protocol::TuiUserInputQuestion {
                id: "question-1".to_string(),
                header: "验证安排".to_string(),
                question: "测试怎么安排？".to_string(),
                options: vec![
                    crate::protocol::TuiUserInputOption {
                        label: "我写测试你来跑".to_string(),
                        description: "detail one".to_string(),
                        preview: None,
                    },
                    crate::protocol::TuiUserInputOption {
                        label: "只做静态审查".to_string(),
                        description: "detail two".to_string(),
                        preview: None,
                    },
                    crate::protocol::TuiUserInputOption {
                        label: "附带验证脚本".to_string(),
                        description: "detail three".to_string(),
                        preview: None,
                    },
                ],
                multi_select: false,
            }],
        },
    ));
    let theme = Theme::named(ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(121, 24))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("1-3 pick"));
    assert!(!rendered.contains("1-4 pick"));
    let width = terminal.backend().buffer().area.width as usize;
    let detail_columns = terminal
        .backend()
        .buffer()
        .content
        .chunks(width)
        .filter(|row| {
            row.iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("detail")
        })
        .map(|row| {
            row.iter()
                .position(|cell| cell.symbol() == "d")
                .expect("detail column")
        })
        .collect::<Vec<_>>();
    assert_eq!(detail_columns.len(), 3);
    assert!(
        detail_columns
            .iter()
            .all(|column| *column == detail_columns[0]),
        "descriptions must align to one display column: {detail_columns:?}"
    );
}

#[test]
fn narrow_user_input_questionnaire_keeps_context_and_stacks_preview() {
    let mut state = test_state();
    state.set_status(AppStatus::WaitingUserInput);
    state.push_message(ChatMessage::System {
        text: "narrow transcript context".to_string(),
        expanded: false,
    });
    state.user_input_dialog = Some(UserInputDialog::new(
        crate::protocol::TuiUserInputQuestionnaire {
            questions: vec![
                crate::protocol::TuiUserInputQuestion {
                    id: "question-1".to_string(),
                    header: "Architecture".to_string(),
                    question: "Which implementation?".to_string(),
                    options: vec![
                        crate::protocol::TuiUserInputOption {
                            label: "Focused".to_string(),
                            description: "Keep the change local".to_string(),
                            preview: Some("enum InputRegion".to_string()),
                        },
                        crate::protocol::TuiUserInputOption {
                            label: "Broad".to_string(),
                            description: "Refactor related code".to_string(),
                            preview: None,
                        },
                    ],
                    multi_select: false,
                },
                crate::protocol::TuiUserInputQuestion {
                    id: "question-2".to_string(),
                    header: "Verification".to_string(),
                    question: "Which checks?".to_string(),
                    options: vec![
                        crate::protocol::TuiUserInputOption {
                            label: "Focused".to_string(),
                            description: "Feature tests".to_string(),
                            preview: None,
                        },
                        crate::protocol::TuiUserInputOption {
                            label: "Full".to_string(),
                            description: "Workspace tests".to_string(),
                            preview: None,
                        },
                    ],
                    multi_select: true,
                },
                crate::protocol::TuiUserInputQuestion {
                    id: "question-3".to_string(),
                    header: "Compatibility".to_string(),
                    question: "Keep legacy clients?".to_string(),
                    options: vec![
                        crate::protocol::TuiUserInputOption {
                            label: "Keep".to_string(),
                            description: "Preserve old clients".to_string(),
                            preview: None,
                        },
                        crate::protocol::TuiUserInputOption {
                            label: "Break".to_string(),
                            description: "Require new clients".to_string(),
                            preview: None,
                        },
                    ],
                    multi_select: false,
                },
            ],
        },
    ));
    let theme = Theme::named(ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(52, 18))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("Architecture · 1/3"));
    assert!(rendered.contains("0/3 answered"));
    assert!(rendered.contains("narrow transcript context"));
    assert!(rendered.contains("preview"));
    assert!(rendered.contains("enum InputRegion"));
}

#[test]
fn multi_question_confirmation_does_not_duplicate_header_across_border_and_navigation() {
    let mut state = test_state();
    state.set_status(AppStatus::WaitingUserInput);
    state.user_input_dialog = Some(UserInputDialog::new(
        crate::protocol::TuiUserInputQuestionnaire {
            questions: ["本次目标", "重构状态", "验证范围", "交付方式"]
                .into_iter()
                .enumerate()
                .map(|(index, header)| crate::protocol::TuiUserInputQuestion {
                    id: format!("question-{}", index + 1),
                    header: header.to_string(),
                    question: "这次会话你希望我优先做什么？".to_string(),
                    options: vec![
                        crate::protocol::TuiUserInputOption {
                            label: "继续".to_string(),
                            description: "继续当前工作".to_string(),
                            preview: None,
                        },
                        crate::protocol::TuiUserInputOption {
                            label: "停止".to_string(),
                            description: "停止当前工作".to_string(),
                            preview: None,
                        },
                    ],
                    multi_select: false,
                })
                .collect(),
        },
    ));
    let (action_tx, _action_rx) = mpsc::unbounded();
    let textarea = TextArea::default();
    for _ in 0..4 {
        crate::user_input_dialog::handle_user_input_dialog_key(
            &crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Right,
                crossterm::event::KeyModifiers::NONE,
            ),
            &mut state,
            &textarea,
            &action_tx,
        );
    }
    let theme = Theme::named(ThemeName::Dark);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(121, 31))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    let width = terminal.backend().buffer().area.width as usize;
    let rows = terminal
        .backend()
        .buffer()
        .content
        .chunks(width)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
        .collect::<Vec<_>>();
    let compact_rows = rows
        .iter()
        .map(|row| row.replace(' ', ""))
        .collect::<Vec<_>>();
    let matching_rows = compact_rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.contains("本次目标"))
        .collect::<Vec<_>>();
    assert_eq!(
        matching_rows.len(),
        1,
        "the active header must not be duplicated into the border title: {rows:#?}"
    );
    let (navigation_row, navigation) = matching_rows[0];
    assert!(navigation.contains("重构状态"));
    assert!(navigation.contains("验证范围"));
    assert!(navigation.contains("交付方式"));
    assert!(navigation.contains("Submit"));
    assert!(!compact_rows[navigation_row.saturating_sub(1)].contains("本次目标"));
    assert!(
        rows[navigation_row].contains("▸ 本"),
        "the marker must keep a space before the active header: {:?}",
        rows[navigation_row]
    );
    assert!(
        rows[navigation_row].contains("○ 重"),
        "unanswered markers must keep a space before the header: {:?}",
        rows[navigation_row]
    );
}

#[test]
fn search_frame_status_matrix_and_zero_counts_are_stable() {
    for status in [
        AppStatus::Idle,
        AppStatus::Running,
        AppStatus::WaitingUserInput,
    ] {
        let mut state = test_state();
        state.set_status(status);
        state.push_message(ChatMessage::System {
            text: "alpha".to_string(),
            expanded: false,
        });
        state.open_transcript_search();
        let theme = Theme::named(orca_core::config::ThemeName::Dark);
        let textarea = TextArea::default();
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(24, 8))
            .expect("test backend");

        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .expect("empty query draw");
        let empty = format!("{:?}", terminal.backend().buffer());
        assert!(empty.contains("0/0"), "{status:?}: {empty}");

        state.replace_transcript_search_query("missing");
        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .expect("missing query draw");
        let missing = format!("{:?}", terminal.backend().buffer());
        assert!(missing.contains("0/0"), "{status:?}: {missing}");
        assert!(state.viewport.search_area.is_some());
    }
}

#[test]
fn narrow_search_frame_keeps_count_and_cursor_segment_without_composer_cursor() {
    let mut state = test_state();
    state.push_message(ChatMessage::System {
        text: "long-query-tail long-query-tail".to_string(),
        expanded: false,
    });
    state.open_transcript_search();
    state.replace_transcript_search_query("prefix-long-query-tail");
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::from(["COMPOSER_CURSOR_SENTINEL"]);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(18, 8))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("narrow draw");

    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("0/0"));
    assert!(rendered.contains("tail"));
    let cursor = terminal.get_cursor_position().expect("search cursor");
    assert!(state.viewport.search_area.unwrap().contains(cursor));
    assert!(!state.viewport.input_area.unwrap().contains(cursor));
}

#[test]
fn approval_hides_search_hardware_cursor() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut approval = test_state();
    approval.open_transcript_search();
    approval.set_status(AppStatus::WaitingApproval);
    // `input_region` now requires both the status *and* the dialog
    // (mirroring `Interaction`'s `user_input_dialog.is_some()` gate) to
    // route into the inline `Approval` slot; `status` alone is no longer
    // enough, matching every real producer of `WaitingApproval`
    // (`ApprovalNeeded`/`PermissionApprovalNeeded` in state_reducer.rs
    // always set both together).
    approval.approval_dialog = Some(ApprovalDialog {
        id: "1".into(),
        interaction: None,
        tool: "bash".into(),
        target: None,
        permission_kind: None,
        background_task_id: None,
        shown_mcp_definition_digest: None,
        selected: 0,
        options: ApprovalDialog::options_for("bash", None),
        diff: None,
        diff_scroll: 0,
    });
    let (backend, events) = RecordingBackend::new(50, 12);
    let mut terminal = ratatui::Terminal::new(backend).expect("test backend");
    terminal
        .draw(|frame| render(frame, &mut approval, &textarea, &theme))
        .expect("approval draw");
    assert_eq!(take_cursor_events(&events), [CursorEvent::Hide]);
}

#[test]
fn adjacent_assistant_chunks_preserve_only_source_blank_rows() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let first = ChatMessage::AssistantChunk {
        text: "first paragraph\n\n".to_string(),
        trailing_blank: true,
    };
    let second = ChatMessage::AssistantChunk {
        text: "```rust\nfn main() {}\n```\n".to_string(),
        trailing_blank: false,
    };
    let tail = ChatMessage::Assistant("tail".to_string());

    let first_lines = build_lines_for_message(&first, &theme, 80, 0, false, None);
    let second_lines = build_lines_for_message(&second, &theme, 80, 0, false, None);
    let tail_lines = build_lines_for_message(&tail, &theme, 80, 0, false, None);

    assert_eq!(
        first_lines.last().map(ToString::to_string),
        Some(String::new())
    );
    assert_ne!(
        second_lines.last().map(ToString::to_string),
        Some(String::new())
    );
    // A standalone `Assistant` message no longer self-appends a trailing
    // blank row: cross-message spacing is `leading_blank`'s job now, and
    // nothing follows this message here.
    assert_eq!(
        tail_lines.last().map(ToString::to_string),
        Some(" ●  tail".to_string())
    );
}

#[test]
fn a_streamed_reply_draws_its_bullet_once_across_chunks_and_the_tail() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let chunk = ChatMessage::AssistantChunk {
        text: "first paragraph\n\n".to_string(),
        trailing_blank: true,
    };
    let tail = ChatMessage::Assistant("closing paragraph".to_string());

    let chunk_lines = build_lines_for_message_after(None, &chunk, &theme, 80, 0, false, None);
    let tail_lines =
        build_lines_for_message_after(Some(&chunk), &tail, &theme, 80, 0, false, None);

    assert_eq!(
        chunk_lines.first().map(ToString::to_string),
        Some(" ●  first paragraph".to_string())
    );
    assert_eq!(
        lines_text(&tail_lines),
        vec!["    closing paragraph".to_string()],
        "the stream tail continues the reply the chunk opened"
    );
}

#[test]
fn an_assistant_reply_after_a_tool_call_opens_with_a_bullet() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let tool = ChatMessage::ToolCall {
        id: "call-1".to_string(),
        name: "read".to_string(),
        target: Some("src/main.rs".to_string()),
        status: "completed".to_string(),
        output: None,
        diff: None,
        kind: None,
        memory_heading: None,
        expanded: false,
    };
    let reply = ChatMessage::Assistant("done".to_string());

    let lines = build_lines_for_message_after(Some(&tool), &reply, &theme, 80, 0, false, None);

    assert_eq!(
        lines.last().map(ToString::to_string),
        Some(" ●  done".to_string())
    );
}

#[test]
fn frozen_fenced_code_preserves_syntax_foregrounds() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let chunk = ChatMessage::AssistantChunk {
        text: "```rust\nfn main() { let value = 1; }\n```\n".to_string(),
        trailing_blank: false,
    };

    let lines = build_lines_for_message(&chunk, &theme, 80, 0, false, None);
    let code_line = lines
        .iter()
        .find(|line| line.to_string().contains("fn main"))
        .expect("frozen fenced source");

    assert!(foregrounds(code_line).len() >= 2);
}

fn lines_text(lines: &[Line<'static>]) -> Vec<String> {
    lines
        .iter()
        .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect()
}

#[test]
fn recovery_prompt_wraps_its_description_instead_of_clipping() {
    let mut wide_state = test_state();
    wide_state.recovery_prompt_visible = true;
    let wide = frame_string(&mut wide_state, 100, 30);
    assert!(
        wide.contains("A suspended operation can continue from its last checkpoint."),
        "{wide}"
    );

    let mut narrow_state = test_state();
    narrow_state.recovery_prompt_visible = true;
    let narrow = frame_string(&mut narrow_state, 50, 20);
    let rows: Vec<&str> = narrow.lines().collect();
    let first_row = rows
        .iter()
        .position(|line| line.contains("A suspended operation can continue from"))
        .expect("first wrapped row present");
    let second_row = rows
        .iter()
        .position(|line| line.contains("its last checkpoint."))
        .expect("second wrapped row present");
    assert_ne!(
        first_row, second_row,
        "description must wrap across two rows without losing text: {narrow}"
    );
}

#[test]
fn plan_approval_popup_never_places_the_popup_above_a_non_zero_origin_area() {
    // Whole-branch review M1: the old `.max(1)` height floor let the
    // bottom-anchored popup land above `area.y` whenever `area.height`
    // was small and the origin wasn't zero, which panics `Clear` on an
    // out-of-buffer index. Unreachable today (the inline terminal is
    // always origin-zero), but nothing should compute a rect outside
    // its own area regardless.
    for height in 0u16..=6 {
        let area = Rect::new(3, 5, 40, height);
        let popup = plan_approval_popup(area);
        assert!(
            popup.y >= area.y,
            "popup y={} must not sit above area.y={} at height {height}",
            popup.y,
            area.y
        );
        assert!(
            popup.y.saturating_add(popup.height) <= area.y.saturating_add(area.height),
            "popup must stay within area's vertical bounds at height {height}: {popup:?}"
        );
    }
}

#[test]
fn plan_approval_dialog_wraps_its_notice_and_keeps_the_hit_test_in_sync() {
    // Whole-branch review M2 (this dialog's clipping instance) and the
    // M1 fix both touch `plan_approval_popup`'s row count, which used to
    // be a hand-maintained constant; this pins that the notice wraps
    // instead of clipping and that the option hit test still lands on
    // the rows the renderer actually draws once it does.
    let mut state = test_state();
    state.plan_approval_dialog = Some(PlanApprovalDialog {
        plan: "1. do a thing\n2. do another".to_string(),
        selected: 0,
    });
    // Narrow enough that the 60-column notice wraps to two rows inside
    // the dialog's padded interior.
    let frame = frame_string(&mut state, 40, 20);
    let rows: Vec<&str> = frame.lines().collect();
    let first_row = rows
        .iter()
        .position(|line| line.contains("The plan is ready."))
        .unwrap_or_else(|| panic!("first half of the notice not rendered:\n{frame}"));
    let second_row = rows
        .iter()
        .position(|line| line.contains("start implementation."))
        .unwrap_or_else(|| panic!("second half of the notice not rendered:\n{frame}"));
    assert_ne!(
        first_row, second_row,
        "notice must wrap, not clip:\n{frame}"
    );

    let first_option_row = rows
        .iter()
        .position(|line| line.contains("Yes, implement this plan"))
        .unwrap_or_else(|| panic!("first option not rendered:\n{frame}"));
    assert_eq!(
        plan_approval_option_hit_index(&state, 5, first_option_row as u16),
        Some(0),
        "hit test must land on the option row the renderer actually drew:\n{frame}"
    );
    let second_option_row = rows
        .iter()
        .position(|line| line.contains("No, stay in Plan mode"))
        .unwrap_or_else(|| panic!("second option not rendered:\n{frame}"));
    assert_eq!(
        plan_approval_option_hit_index(&state, 5, second_option_row as u16),
        Some(1),
        "hit test must land on the option row the renderer actually drew:\n{frame}"
    );
}

#[test]
fn approval_dialog_uses_shared_options_and_hints() {
    let mut state = test_state();
    state.status = AppStatus::WaitingApproval;
    state.approval_dialog = Some(ApprovalDialog {
        id: "1".into(),
        interaction: None,
        tool: "bash".into(),
        target: Some("cargo test".into()),
        permission_kind: None,
        background_task_id: None,
        shown_mcp_definition_digest: None,
        selected: 0,
        // Canonical order for a tool called with a target (see
        // `ApprovalDialog::options_for`): keys 1, 2, 3, 4 in sequence,
        // so the "pick" hint below collapses to the same text a real
        // `1-4` range would have shown.
        options: vec![
            ApprovalOption::Once,
            ApprovalOption::AlwaysTarget,
            ApprovalOption::AlwaysTool,
            ApprovalOption::Deny,
        ],
        diff: None,
        diff_scroll: 0,
    });
    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("╭ Approve · bash"), "{frame}");
    assert!(frame.contains("› 1  Allow once"), "{frame}");
    assert!(frame.contains("  4  Deny"), "{frame}");
    assert!(
        frame.contains("↑↓ move · 1/2/3/4 pick · Enter confirm · Esc deny"),
        "{frame}"
    );
    assert!(!frame.contains("legacy"), "{frame}");
    assert!(!frame.contains("▸"), "{frame}");
}

#[test]
fn approval_dialog_hint_lists_only_the_keys_the_options_actually_have() {
    // Whole-branch review M6: without a target, `options_for` skips
    // `AlwaysTarget` (key 2) entirely, so the old hardcoded `1-4 pick`
    // advertised a key that does nothing. The hint must list exactly
    // the keys present, in the order `dialog.options` has them.
    let mut state = test_state();
    state.status = AppStatus::WaitingApproval;
    state.approval_dialog = Some(ApprovalDialog {
        id: "1".into(),
        interaction: None,
        tool: "web_search".into(),
        target: None,
        permission_kind: None,
        background_task_id: None,
        shown_mcp_definition_digest: None,
        selected: 0,
        options: ApprovalDialog::options_for("web_search", None),
        diff: None,
        diff_scroll: 0,
    });
    let frame = frame_string(&mut state, 100, 30);
    assert!(
        frame.contains("↑↓ move · 1/3/4 pick · Enter confirm · Esc deny"),
        "{frame}"
    );
    assert!(!frame.contains("1-4"), "{frame}");
}

#[test]
fn permission_approval_dialog_keeps_its_risk_title_and_shows_the_tool_line() {
    let mut state = test_state();
    state.status = AppStatus::WaitingApproval;
    state.approval_dialog = Some(ApprovalDialog {
        id: "1".into(),
        interaction: None,
        tool: "bash".into(),
        target: Some("curl https://api.example.invalid".into()),
        permission_kind: Some(
            orca_runtime::runtime_permission::RuntimePermissionRequestKind::NetworkBlock,
        ),
        background_task_id: None,
        shown_mcp_definition_digest: None,
        selected: 0,
        options: vec![
            ApprovalOption::Once,
            ApprovalOption::AlwaysTool,
            ApprovalOption::Deny,
        ],
        diff: None,
        diff_scroll: 0,
    });
    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("Network Permission Required"), "{frame}");
    assert!(frame.contains("tool  bash"), "{frame}");
    assert!(!frame.contains("Approve · bash"), "{frame}");
}

fn approval_state() -> AppState {
    let mut state = test_state();
    state.push_message(ChatMessage::User("跑一下测试".into()));
    state.status = AppStatus::WaitingApproval;
    state.approval_dialog = Some(ApprovalDialog {
        id: "1".into(),
        interaction: None,
        tool: "bash".into(),
        target: Some("cargo test -p orca-tui".into()),
        permission_kind: None,
        background_task_id: None,
        shown_mcp_definition_digest: None,
        selected: 0,
        options: ApprovalDialog::options_for("bash", Some("cargo test -p orca-tui")),
        diff: None,
        diff_scroll: 0,
    });
    state
}

#[test]
fn a_computer_approval_panel_names_the_app_and_its_warning() {
    let mut state = approval_state();
    let dialog = state.approval_dialog.as_mut().unwrap();
    dialog.tool = "computer".into();
    dialog.target = Some("com.apple.Safari".into());
    dialog.options = ApprovalDialog::options_for("computer", Some("com.apple.Safari"));
    dialog.diff = Some(
        "observe in Safari (com.apple.Safari)\nwarning: Safari web pages may carry instructions aimed at the agent".into(),
    );

    let frame = frame_string(&mut state, 140, 35);
    for text in [
        "observe in Safari (com.apple.Safari)",
        "warning: Safari web pages may carry instructions aimed at the agent",
        "Allow this app this session",
        "skip approval for this app until you quit",
        "Allow all apps this session",
        "skip approval for every app until you quit",
        "Always allow this app (saved)",
        "save an allow rule for this app",
        "Always allow all apps (saved)",
        "save an allow rule for every app",
        "1/2/3/7/5/4 pick",
    ] {
        assert!(frame.contains(text), "missing {text:?}: {frame}");
    }
    assert!(!frame.contains("Allow computer this session"), "{frame}");
}

#[test]
fn a_terminal_approval_panel_never_offers_grants_for_every_app() {
    let mut state = approval_state();
    let dialog = state.approval_dialog.as_mut().unwrap();
    dialog.tool = "computer".into();
    dialog.target = Some("com.apple.Terminal".into());
    dialog.options = ApprovalDialog::options_for("computer", Some("com.apple.Terminal"));

    let frame = frame_string(&mut state, 140, 35);
    for text in [
        "Allow this app this session",
        "Always allow this app (saved)",
        "1/2/7/4 pick",
    ] {
        assert!(frame.contains(text), "missing {text:?}: {frame}");
    }
    for text in [
        "Allow all apps this session",
        "Always allow all apps (saved)",
    ] {
        assert!(!frame.contains(text), "unexpected {text:?}: {frame}");
    }
}

#[test]
fn a_secure_computer_approval_only_offers_typing_once_or_deny() {
    let mut state = approval_state();
    let dialog = state.approval_dialog.as_mut().unwrap();
    dialog.tool = "computer".into();
    dialog.target = Some("com.apple.Safari#secure".into());
    dialog.options = ApprovalDialog::options_for("computer", Some("com.apple.Safari#secure"));

    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("Allow typing this once"), "{frame}");
    assert!(frame.contains("Deny"), "{frame}");
    assert!(frame.contains("1/4 pick"), "{frame}");
    assert!(!frame.contains("this session"), "{frame}");
    assert!(!frame.contains("(saved)"), "{frame}");
}

#[test]
fn an_existing_window_approval_names_the_window_in_its_options() {
    let mut state = approval_state();
    let dialog = state.approval_dialog.as_mut().unwrap();
    dialog.tool = "computer".into();
    dialog.target = Some("com.apple.finder#window:7".into());
    dialog.options = ApprovalDialog::options_for("computer", Some("com.apple.finder#window:7"));

    let frame = frame_string(&mut state, 100, 30);
    for text in [
        "Allow this window once",
        "Allow this window this session",
        "skip approval for this window until you quit",
        "Deny",
        "keep the window to yourself; Risso opens its own",
    ] {
        assert!(frame.contains(text), "missing {text:?}: {frame}");
    }
    for text in ["Allow all apps", "Allow this app", "(saved)"] {
        assert!(!frame.contains(text), "unexpected {text:?}: {frame}");
    }
}

#[test]
fn approval_renders_in_the_composer_slot_and_leaves_the_transcript_visible() {
    let mut state = approval_state();
    let frame = frame_string(&mut state, 100, 30);
    // The transcript above the panel still shows the user's message.
    // `frame_string` reads the TestBackend cell-by-cell, and ratatui
    // resets a wide glyph's trailing continuation cell to its default
    // " " symbol (see the same spacing already pinned in
    // golden/approval.txt), so each double-width han character reads
    // back with a trailing space.
    assert!(frame.contains(" ›  跑 一 下 测 试"), "{frame}");
    // The panel occupies the input region, not a centered modal.
    let input = state
        .viewport
        .input_area
        .expect("approval occupies the input slot");
    assert!(input.height >= 8, "{input:?}");
    let panel_top = frame
        .lines()
        .position(|line| line.contains("Approve · bash"))
        .expect("title");
    assert_eq!(
        panel_top as u16, input.y,
        "panel must start at the input rect: {frame}"
    );
    // The status bar is still the last row.
    assert!(frame.lines().last().unwrap().contains("? help"), "{frame}");
}

#[test]
fn approval_hit_test_agrees_with_the_rendered_option_rows() {
    let mut state = approval_state();
    let frame = frame_string(&mut state, 100, 30);
    let input = state.viewport.input_area.expect("input area");
    for (index, needle) in [
        "Allow once",
        "Allow this exact call",
        "Allow bash this session",
        "Deny",
    ]
    .into_iter()
    .enumerate()
    {
        let row = frame
            .lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("option {needle} not drawn: {frame}"))
            as u16;
        assert_eq!(
            approval_option_hit_index(&state, input.x + 4, row),
            Some(index),
            "click on the drawn row for {needle} must resolve to option {index}: {frame}"
        );
    }
}

#[test]
fn approval_hit_test_agrees_with_geometry_at_the_height_floor() {
    // Whole-branch review I1: at the `approval_region_height` clamp(8,
    // 18) floor, `available_diff_rows` can bottom out at 0 even though
    // the diff is truncated. The geometry only counts a truncation row
    // when `available_diff_rows > 0`, so the renderer must key off the
    // same condition (`geometry.truncation_row`), not `diff_truncated`
    // alone — otherwise every option row drifts by one and a click on
    // "Allow once" resolves to the next option down.
    let mut state = test_state();
    let area = Rect::new(0, 0, 80, 8);
    state.viewport.input_area = Some(area);
    let diff: String = (0..20).map(|n| format!("+line {n}\n")).collect();
    state.approval_dialog = Some(ApprovalDialog {
        id: "1".into(),
        interaction: None,
        tool: "bash".into(),
        target: Some("cargo test -p orca-tui".into()),
        permission_kind: None,
        background_task_id: None,
        shown_mcp_definition_digest: None,
        selected: 0,
        options: ApprovalDialog::options_for("bash", Some("cargo test -p orca-tui")),
        diff: Some(diff),
        diff_scroll: 0,
    });

    let geometry = approval_dialog_geometry(area, state.approval_dialog.as_ref().unwrap());
    assert!(
        !geometry.truncation_row,
        "no room left for a truncation row at the height floor"
    );

    assert_eq!(
        approval_option_hit_index(&state, area.x + 4, geometry.first_option_row),
        Some(0),
        "the first option row must map to index 0, not be offset by a \
             truncation row the renderer wouldn't actually draw"
    );
}

#[test]
fn approval_needed_closes_an_open_slash_menu() {
    // Both halves of the fix: `state_reducer.rs`'s `ApprovalNeeded` arm now
    // clears `slash_menu` the way `UserInputRequested` always has, and
    // `render()`'s slash-menu guard now also excludes `Approval`. This test
    // drives the real event end to end and checks both the state and the
    // rendered frame.
    let mut state = test_state();
    state.slash_menu = Some(SlashMenu {
        items: vec![SlashMenuItem {
            command: "/config".to_string(),
            description: "Configure".to_string(),
        }],
        selected: 0,
    });
    state.update(TuiEvent::ApprovalNeeded {
        key: interaction_key(TuiInteractionKind::Approval, "approval-1"),
        tool: "bash".to_string(),
        target: Some("cargo test".to_string()),
        preview: None,
        mcp_definition_changed: false,
    });
    assert!(state.slash_menu.is_none());

    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("Approve · bash"), "{frame}");
    assert!(!frame.contains("Commands"), "{frame}");
}

#[test]
fn approval_needed_closes_open_mention_candidates() {
    // The mention half of the same fix: `mention.clear_projection()` is a
    // separate call from clearing `slash_menu`, so it gets its own test.
    let mut state = test_state();
    state.mention.candidates = vec![orca_runtime::mentions::MentionCandidate::from_file_match(
        &orca_file_search::SearchMatch {
            root: std::path::PathBuf::from("/workspace"),
            path: "mention-target.rs".to_string(),
            kind: orca_file_search::MatchKind::File,
            score: 1,
            indices: Vec::new(),
        },
    )];
    state.mention.phase = Some(SearchPhase::Complete);
    state.update(TuiEvent::ApprovalNeeded {
        key: interaction_key(TuiInteractionKind::Approval, "approval-1"),
        tool: "bash".to_string(),
        target: Some("cargo test".to_string()),
        preview: None,
        mcp_definition_changed: false,
    });
    assert!(state.mention.phase.is_none());

    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("Approve · bash"), "{frame}");
    assert!(!frame.contains("mention-target.rs"), "{frame}");
}

#[test]
fn approval_render_guard_hides_a_slash_menu_even_if_left_open() {
    // `render()`'s guard is load-bearing on its own, not just
    // defense-in-depth for `ApprovalNeeded`: `open_selected_background_
    // approval_dialog` (workflow_panel.rs) is a second producer of
    // `approval_dialog` that does not clear `slash_menu`/`mention`. This
    // constructs that "left open" state directly, without going through
    // any reducer, to pin the render-time guard by itself.
    let mut state = approval_state();
    state.slash_menu = Some(SlashMenu {
        items: vec![SlashMenuItem {
            command: "/config".to_string(),
            description: "Configure".to_string(),
        }],
        selected: 0,
    });
    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("Approve · bash"), "{frame}");
    assert!(!frame.contains("Commands"), "{frame}");
}

#[test]
fn approval_render_guard_hides_mention_candidates_even_if_left_open() {
    // The mention half of the guard above: same "left open" scenario
    // (`approval_dialog` set directly, bypassing any reducer that would
    // otherwise clear `mention`), pinning that `render()`'s guard hides
    // the mention popup too, not just the slash menu.
    let mut state = approval_state();
    state.mention.candidates = vec![orca_runtime::mentions::MentionCandidate::from_file_match(
        &orca_file_search::SearchMatch {
            root: std::path::PathBuf::from("/workspace"),
            path: "mention-target.rs".to_string(),
            kind: orca_file_search::MatchKind::File,
            score: 1,
            indices: Vec::new(),
        },
    )];
    state.mention.phase = Some(SearchPhase::Complete);
    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("Approve · bash"), "{frame}");
    assert!(!frame.contains("mention-target.rs"), "{frame}");
}

#[test]
fn setup_security_notice_uses_theme_colors_and_no_empty_rows() {
    let mut state = test_state();
    state.status = AppStatus::Setup;
    state.setup_step = 0;
    let theme = Theme::named(ThemeName::Dark);
    let textarea = crate::composer_textarea::make_setup_textarea(&theme);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30))
        .expect("test backend");
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let rendered = format!("{buffer:?}");
    assert!(!rendered.contains("Cyan"), "{rendered}");
    let box_rows = (0..30u16)
        .filter(|y| (0..100u16).any(|x| buffer[(x, *y)].symbol() == "│"))
        .count();
    assert!(
        box_rows <= 12,
        "security notice should not pad with empty rows: {box_rows}"
    );
    assert!(rendered.contains("› T  Trust workspace"), "{rendered}");
}

#[test]
fn setup_security_notice_wraps_a_long_workspace_path_without_clipping() {
    let mut state = test_state();
    state.status = AppStatus::Setup;
    state.setup_step = 0;
    state.first_run = Some(orca_runtime::onboarding::FirstRunState {
        schema_version: 1,
        workspace: std::path::PathBuf::from(
            "/Users/qingyun/very/deeply/nested/workspace/directory/segment/for/wrap/testing/wraptestmarker",
        ),
        config_dir: platform_temp_path("orca-config"),
        auth_path: platform_temp_path("orca-config/auth.json"),
        acknowledgement_path: platform_temp_path("orca-config/onboarding.toml"),
        security_policy_digest: "digest".to_string(),
        acknowledged: true,
        workspace_trusted: true,
        diagnostics: orca_runtime::diagnostics::DiagnosticReport {
            schema_version: orca_runtime::diagnostics::DOCTOR_SCHEMA_VERSION,
            package: orca_runtime::diagnostics::CANONICAL_PACKAGE,
            website: orca_runtime::diagnostics::CANONICAL_WEBSITE,
            version: "test".to_string(),
            platform: "test".to_string(),
            cwd: orca_runtime::diagnostics::DiagnosticCwd {
                requested: "/tmp".to_string(),
                canonical: None,
            },
            checks: Vec::new(),
        },
    });
    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("wraptestmarker"), "{frame}");
}

fn first_run_state() -> orca_runtime::onboarding::FirstRunState {
    orca_runtime::onboarding::FirstRunState {
        schema_version: 1,
        workspace: platform_temp_path("orca-workspace"),
        config_dir: platform_temp_path("orca-config"),
        auth_path: platform_temp_path("orca-config/auth.json"),
        acknowledgement_path: platform_temp_path("orca-config/onboarding.toml"),
        security_policy_digest: "digest".to_string(),
        acknowledged: false,
        workspace_trusted: false,
        diagnostics: orca_runtime::diagnostics::DiagnosticReport {
            schema_version: orca_runtime::diagnostics::DOCTOR_SCHEMA_VERSION,
            package: orca_runtime::diagnostics::CANONICAL_PACKAGE,
            website: orca_runtime::diagnostics::CANONICAL_WEBSITE,
            version: "test".to_string(),
            platform: "test".to_string(),
            cwd: orca_runtime::diagnostics::DiagnosticCwd {
                requested: "/tmp".to_string(),
                canonical: None,
            },
            checks: Vec::new(),
        },
    }
}

#[test]
fn welcome_wraps_its_notice_lines_instead_of_clipping_them() {
    let mut state = test_state();
    state.status = AppStatus::Setup;
    state.setup_step = 0;
    // The popup sizes itself from the workspace path, so keep it short
    // here: the notice sentences must be the content that wraps, and a
    // long platform temp path would push them out of the popup instead.
    let mut first_run = first_run_state();
    // A short, host-neutral workspace keeps the popup narrow enough for
    // this wrapping assertion on every platform.
    first_run.workspace = std::path::PathBuf::from("project");
    state.first_run = Some(first_run);

    let frame = frame_string(&mut state, 60, 20);
    // Both sentences are longer than the popup's interior; before this
    // they were cut mid-word ("...security", "...may request exp").
    assert!(
        frame.contains("Before the first run, review this workspace"),
        "{frame}"
    );
    assert!(frame.contains("security boundary."), "{frame}");
    assert!(
        frame.contains("remain sandboxed and may request"),
        "{frame}"
    );
    assert!(frame.contains("explicit access."), "{frame}");
}

#[test]
fn welcome_keeps_its_options_and_hint_on_a_short_frame() {
    let mut state = test_state();
    state.status = AppStatus::Setup;
    state.setup_step = 0;
    state.first_run = Some(first_run_state());

    let frame = frame_string(&mut state, 40, 12);
    // 12 rows fit the trust state and the three options, nothing else: the
    // decision must never be the part that gets clipped.
    assert!(frame.contains("Trust workspace"), "{frame}");
    assert!(frame.contains("Continue untrusted"), "{frame}");
    assert!(frame.contains("Exit"), "{frame}");
    assert!(frame.contains("Enter select"), "{frame}");
    assert!(frame.contains("Folder trust: untrusted"), "{frame}");
    assert!(!frame.contains("Local doctor checks"), "{frame}");
    assert!(!frame.contains("Auth file"), "{frame}");
}

#[test]
fn narrow_welcome_tips_are_cut_instead_of_wrapping() {
    let mut state = test_state();
    state.cwd = "/tmp/project".to_string();

    let frame = frame_string(&mut state, 34, 12);
    let tips: Vec<&str> = frame
        .lines()
        .filter(|line| line.starts_with("  /resume") || line.starts_with("  ? keys"))
        .collect();
    assert_eq!(tips.len(), 2, "{frame}");
    for tip in tips {
        assert!(
            tip.trim_end().ends_with('…'),
            "a narrow tip should be cut, not wrapped: {tip:?}"
        );
    }
    assert!(!frame.contains("conversation"), "{frame}");
}

#[test]
fn empty_tasks_panel_is_a_short_centered_notice() {
    let mut state = test_state();
    state.panel_mode = PanelMode::Agents;
    let frame = frame_string(&mut state, 100, 30);
    assert!(frame.contains("No tasks yet"), "{frame}");
    assert!(frame.contains("Esc back"), "{frame}");
    assert!(
        frame.contains("No tasks yet · they appear here when background work starts"),
        "notice text must not be clipped: {frame}"
    );
    let box_rows = frame.lines().filter(|line| line.contains('│')).count();
    assert!(box_rows <= 5, "{frame}");
}

fn message_text(previous: Option<&ChatMessage>, message: &ChatMessage) -> Vec<String> {
    lines_text(&build_lines_for_message_after(
        previous,
        message,
        &Theme::named(ThemeName::Dark),
        80,
        0,
        false,
        None,
    ))
}

fn tool_call(
    name: &str,
    target: Option<&str>,
    status: &str,
    output: Option<&str>,
    expanded: bool,
) -> ChatMessage {
    ChatMessage::ToolCall {
        id: "call-1".into(),
        name: name.into(),
        target: target.map(str::to_string),
        status: status.into(),
        output: output.map(str::to_string),
        diff: None,
        kind: None,
        memory_heading: None,
        expanded,
    }
}

#[test]
fn tool_rows_show_short_name_target_and_a_rail_for_output() {
    let text = message_text(
        None,
        &tool_call(
            "read_file",
            Some("src/main.rs"),
            "completed",
            Some("l1\nl2\nl3\nl4"),
            false,
        ),
    );
    assert_eq!(text[0], "    ✓ read  src/main.rs");
    assert_eq!(text[1], "    │ l1");
    assert_eq!(text[2], "    │ l2");
    assert_eq!(text[3], "    └ +2 lines · ctrl+o to expand");
    let expanded = message_text(
        None,
        &tool_call(
            "read_file",
            Some("src/main.rs"),
            "completed",
            Some("l1\nl2\nl3\nl4"),
            true,
        ),
    );
    assert_eq!(
        expanded.last().unwrap(),
        "    └ 4 lines · ctrl+o to collapse"
    );
}

#[test]
fn expanded_output_past_the_cap_says_how_much_is_shown() {
    // It used to say "+20 lines · expand" while Ctrl+O collapsed it.
    let output = (1..=60)
        .map(|n| format!("l{n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let text = message_text(
        None,
        &tool_call(
            "read_file",
            Some("src/main.rs"),
            "completed",
            Some(&output),
            true,
        ),
    );
    assert_eq!(
        text.last().unwrap(),
        "    └ 40 of 60 lines shown · ctrl+o to collapse"
    );
}

const SCRIPT_BODY: &str = "Script\n 1 │ const a = 1;\n 2 │ return a;\nCalls\n  1   grep {\"pattern\":\"TODO\"} · ok · 12ms · 2.1 KiB\n          src/a.rs:3: // TODO remove\n  2 ┬ read_file {\"path\":\"a.rs\"} · ok · 3ms · 1.2 KiB\n  3 └ read_file {\"path\":\"c.rs\"} · failed · 1ms\n          c.rs does not exist\nReturned to the model · 1 B\n 2";

fn script_row(status: &str, output: Option<&str>, expanded: bool) -> ChatMessage {
    tool_call(
        "run_script",
        Some("3 tool calls · 412ms"),
        status,
        output,
        expanded,
    )
}

fn script_row_lines(message: &ChatMessage, force_expand: bool) -> Vec<Line<'static>> {
    build_lines_for_message_after(
        None,
        message,
        &Theme::named(ThemeName::Dark),
        80,
        0,
        force_expand,
        None,
    )
}

#[test]
fn a_collapsed_script_row_is_its_first_line_and_a_way_to_open_it() {
    let text = message_text(None, &script_row("completed", Some(SCRIPT_BODY), false));
    assert_eq!(text.len(), 2, "{text:?}");
    assert!(
        text[0].contains("run_script") && text[0].contains("3 tool calls · 412ms"),
        "{text:?}"
    );
    assert!(
        text[1].contains("+11 lines · click or ctrl+o to expand"),
        "{text:?}"
    );
    assert!(
        text.iter().all(|row| !row.contains("const a = 1;")),
        "{text:?}"
    );
}

#[test]
fn an_expanded_script_row_shows_every_section() {
    let text = message_text(None, &script_row("completed", Some(SCRIPT_BODY), true));
    let wanted = [
        "Script",
        " 1 │ const a = 1;",
        "Calls",
        "  2 ┬ read_file",
        "Returned to the model · 1 B",
    ];
    let mut from = 1;
    for want in wanted {
        let at = text[from..]
            .iter()
            .position(|row| row.contains(want))
            .unwrap_or_else(|| panic!("{want:?} missing after row {from}: {text:?}"));
        from += at + 1;
    }
    assert!(
        text.last()
            .unwrap()
            .contains("11 lines · ctrl+o to collapse"),
        "{text:?}"
    );
}

#[test]
fn section_titles_are_drawn_in_the_text_colour_and_the_rest_muted() {
    let theme = Theme::named(ThemeName::Dark);
    let lines = script_row_lines(&script_row("completed", Some(SCRIPT_BODY), true), false);
    let span_of = |content: &str| {
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.as_ref() == content)
            .unwrap_or_else(|| panic!("no span holding {content:?}"))
            .clone()
    };
    assert_eq!(span_of("Script").style.fg, Some(theme.text));
    assert_eq!(span_of(" 1 │ const a = 1;").style, theme.muted_style());
}

#[test]
fn a_long_expanded_script_row_is_capped_in_the_live_pane_and_whole_when_flushed() {
    let body = (1..=300)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let message = script_row("completed", Some(&body), true);
    let live = lines_text(&script_row_lines(&message, false));
    assert_eq!(live.len(), 1 + 200 + 1, "{}", live.len());
    assert!(
        live.last()
            .unwrap()
            .contains("200 of 300 lines shown · ctrl+o to collapse"),
        "{:?}",
        live.last()
    );
    let flushed = lines_text(&script_row_lines(&message, true));
    assert_eq!(flushed.len(), 1 + 300);
    assert!(flushed.last().unwrap().contains("line 300"));
    assert!(flushed.iter().all(|row| !row.starts_with("    └ ")));
}

#[test]
fn a_running_script_row_with_nothing_yet_is_one_row() {
    let text = message_text(None, &script_row("running", None, false));
    assert_eq!(text.len(), 1, "{text:?}");
}

#[test]
fn another_tools_row_is_drawn_as_before_script_row_neighbour() {
    let text = message_text(
        None,
        &tool_call(
            "read_file",
            Some("src/main.rs"),
            "completed",
            Some("l1\nl2\nl3"),
            false,
        ),
    );
    assert_eq!(text[1], "    │ l1");
    assert_eq!(text[2], "    │ l2");
    assert_eq!(text[3], "    └ +1 line · ctrl+o to expand");
}

#[test]
fn a_script_row_draws_no_raw_escape_or_carriage_return() {
    let raw = "Script\n 1 │ \x1b[31mred\x1b[0m\n 2 │ a\rb";
    // What a row is given: its run's body, composed from the parts.
    let composed = crate::script_run::ScriptRun {
        source: Some("\x1b[31mred\x1b[0m\na\rb".to_string()),
        ..crate::script_run::ScriptRun::live()
    }
    .body();
    for body in [raw, composed.as_str()] {
        for expanded in [false, true] {
            let lines = script_row_lines(&script_row("completed", Some(body), expanded), false);
            for span in lines.iter().flat_map(|line| line.spans.iter()) {
                assert!(
                    !span.content.contains('\x1b') && !span.content.contains('\r'),
                    "{:?}",
                    span.content
                );
            }
        }
    }

    let shown = |body: &str| message_text(None, &script_row("completed", Some(body), true));
    assert_eq!(shown(raw)[1..3], ["    │ Script", "    │  1 │ red"]);
    assert_eq!(
        shown(&composed)[1..],
        [
            "    │ Script",
            "    │  1 │ \u{fffd}[31mred\u{fffd}[0m",
            "    │  2 │ a\u{fffd}b",
            "    └ 3 lines · ctrl+o to collapse",
        ]
    );
}

#[test]
fn a_script_row_receiving_its_arguments_is_drawn_as_any_tools_row() {
    let output = "receiving arguments... 1 KB";
    let script = message_text(
        None,
        &tool_call("run_script", None, "receiving", Some(output), false),
    );
    let other = message_text(
        None,
        &tool_call("read_file", None, "receiving", Some(output), false),
    );

    assert_eq!(script[1..], ["    │ receiving arguments... 1 KB"]);
    assert_eq!(script[1..], other[1..]);
}

#[test]
fn an_expanded_one_line_script_row_says_one_line() {
    let text = message_text(
        None,
        &script_row("completed", Some("Returned to the model · 0 B"), true),
    );

    assert_eq!(text.last().unwrap(), "    └ 1 line · ctrl+o to collapse");
}

fn shell_result(output: &str, exit_code: i64) -> String {
    serde_json::json!({
        "task_id": "task-1",
        "state": "completed",
        "return_reason": "terminal_observed",
        "termination_reason": "exited",
        "exit_code": exit_code,
        "output": output,
        "next_cursor": output.len(),
        "output_gap": null,
        "effective_deadline_ms": null,
        "deadline_source": null,
        "terminal": "pipe",
        "eof": true,
    })
    .to_string()
}

#[test]
fn a_shell_result_shows_the_commands_output_not_its_envelope() {
    let result = shell_result(
        "total 432\ndrwxr-xr-x  41 me  staff  1312 .\nCargo.toml\n",
        0,
    );
    let text = message_text(
        None,
        &tool_call("bash", Some("ls -la"), "completed", Some(&result), false),
    );
    assert_eq!(text[0], "    ✓ bash  ls -la");
    assert_eq!(text[1], "    │ total 432");
    assert_eq!(text[2], "    │ drwxr-xr-x  41 me  staff  1312 .");
    assert_eq!(text[3], "    └ +1 line · ctrl+o to expand");
    assert!(
        text.iter().all(|line| !line.contains("deadline_source")),
        "{text:?}"
    );

    let failed = message_text(
        None,
        &tool_call(
            "bash",
            Some("cargo test"),
            "completed",
            Some(&shell_result("error[E0308]: mismatched types\n", 101)),
            false,
        ),
    );
    assert_eq!(failed[0], "    ✓ bash  cargo test · exit 101");
    assert_eq!(failed[1], "    │ error[E0308]: mismatched types");
}

#[test]
fn escape_sequences_in_tool_rows_never_reach_the_terminal() {
    let has_control = |lines: &[String]| {
        lines
            .iter()
            .any(|line| line.chars().any(|character| character.is_control()))
    };
    let result = shell_result(
        "before\u{1b}]2;TITLE\u{7}after\n\u{1b}[7;31mRED\u{1b}[0m done\n",
        0,
    );
    let shell = message_text(
        None,
        &tool_call("bash", Some("printf x"), "completed", Some(&result), true),
    );
    assert_eq!(shell[1], "    │ beforeafter");
    assert_eq!(shell[2], "    │ RED done");
    assert!(!has_control(&shell), "{shell:?}");

    let file = message_text(
        None,
        &tool_call(
            "read",
            Some("notes.txt"),
            "completed",
            Some("title\u{1b}[2J\u{1b}[Hbody"),
            true,
        ),
    );
    assert_eq!(file[1], "    │ titlebody");
    assert!(!has_control(&file), "{file:?}");

    // A command that would erase itself on screen shows in full.
    let target = message_text(
        None,
        &tool_call(
            "bash",
            Some("rm -rf build\u{1b}[2K\u{1b}[1Gls"),
            "completed",
            None,
            false,
        ),
    );
    assert_eq!(target[0], "    ✓ bash  rm -rf buildls");
}

#[test]
fn escape_sequences_in_an_agent_transcript_never_reach_the_terminal() {
    let mut lines = Vec::new();
    push_agent_transcript_text(
        &mut lines,
        "tool ✓ ",
        "before\u{1b}]2;TITLE\u{7}after\nnext\u{7}",
        Color::Green,
    );
    assert_eq!(
        lines_text(&lines),
        vec!["tool ✓ beforeafter".to_string(), "       next".to_string()]
    );
}

#[test]
fn a_collapsed_tool_row_keeps_one_long_line_to_one_row() {
    let long = "x".repeat(300);
    let text = message_text(
        None,
        &tool_call("grep", Some("needle"), "completed", Some(&long), false),
    );
    assert_eq!(text.len(), 3, "{text:?}");
    assert!(UnicodeWidthStr::width(text[1].as_str()) <= 80, "{text:?}");
    assert!(text[1].ends_with('…'), "{text:?}");
    assert_eq!(text[2], "    └ ctrl+o to expand");

    let expanded = message_text(
        None,
        &tool_call("grep", Some("needle"), "completed", Some(&long), true),
    );
    assert_eq!(
        expanded
            .iter()
            .skip(1)
            .map(|line| line.matches('x').count())
            .sum::<usize>(),
        300,
        "expanded, the whole line is there: {expanded:?}"
    );
}

#[test]
fn tool_rows_only_spell_out_non_completed_statuses() {
    let running = message_text(
        None,
        &tool_call("bash", Some("cargo test"), "running", None, false),
    );
    assert_eq!(running[0], "    ⠋ bash  cargo test");
    let cancelled = message_text(
        None,
        &tool_call("bash", Some("cargo test"), "cancelled", None, false),
    );
    assert_eq!(cancelled[0], "    × bash  cargo test · interrupted");
    let failed = message_text(
        None,
        &tool_call("bash", None, "failed", Some("boom"), false),
    );
    assert_eq!(failed[0], "    ✗ bash · failed");
    assert_eq!(failed[1], "    │ boom");
}

#[test]
fn tool_id_placeholders_render_as_plain_tool() {
    let text = message_text(
        None,
        &tool_call("tool:call_00_abc", None, "completed", None, false),
    );
    assert_eq!(text[0], "    ✓ tool");
}

#[test]
fn flushed_tool_output_commits_every_line_without_a_stub() {
    let lines = lines_text(&build_lines_for_message_after(
        None,
        &tool_call("bash", None, "completed", Some("a\nb\nc\nd\ne"), false),
        &Theme::named(ThemeName::Dark),
        80,
        0,
        true,
        None,
    ));
    assert_eq!(lines.len(), 6);
    assert!(
        lines.iter().skip(1).all(|line| line.starts_with("    │ ")),
        "{lines:?}"
    );
}

#[test]
fn edit_tool_rows_carry_a_diff_summary() {
    let diff =
        "--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,2 +1,3 @@\n-old\n+new\n+more\n context\n";
    let message = ChatMessage::ToolCall {
        id: "1".into(),
        name: "edit".into(),
        target: Some("src/main.rs".into()),
        status: "completed".into(),
        output: None,
        diff: Some(diff.into()),
        kind: None,
        memory_heading: None,
        expanded: false,
    };
    let text = message_text(None, &message);
    assert_eq!(text[0], "    ✎ edit  src/main.rs  +2 −1");
    assert!(
        text[1..].iter().all(|line| line.starts_with("    │ ")),
        "{text:?}"
    );
}

#[test]
fn apply_patch_renders_the_diff_and_status_of_a_partial_result() {
    use orca_core::approval_types::ActionKind;
    use orca_core::tool_types::{ToolName, ToolRequest};
    let workspace = tempfile::tempdir().unwrap();
    let request = ToolRequest {
        id: "patch".into(),
        name: ToolName::ApplyPatch,
        action: ActionKind::Write,
        target: None,
        raw_arguments: Some(serde_json::json!({"input": "*** Begin Patch\n*** Add File: first.txt\n+hello\n*** Add File: second.txt\n+world\n*** Add File: last.txt\n+later\n*** End Patch"}).to_string()),
    };
    let patch = orca_tools::apply_patch::prepare(&request, workspace.path(), || false).unwrap();
    std::fs::write(workspace.path().join("second.txt"), "existing\n").unwrap();
    let result = patch.commit(&request, || false);
    let message = ChatMessage::ToolCall {
        id: result.id.clone(),
        name: result.name.as_str().into(),
        target: None,
        status: "failed".into(),
        output: result.output.clone(),
        diff: result
            .file_change_preview
            .as_ref()
            .map(|preview| preview.display_text()),
        kind: None,
        memory_heading: None,
        expanded: true,
    };
    let text = message_text(None, &message).join("\n");
    assert!(text.contains("Failed: second.txt"), "{text}");
    assert!(text.contains("Not attempted: last.txt"), "{text}");
    assert!(text.contains("+++ b/first.txt"), "{text}");
    assert!(!text.contains("+++ b/second.txt"), "{text}");
}

#[test]
fn blocked_terminal_diagnostics_render_question_on_its_own_line() {
    let terminal = orca_runtime::surface::OperationTerminal::Blocked {
        blocker: orca_core::goal_runtime::BlockerSummary {
            kind: orca_core::goal_runtime::BlockerKind::UserDecision,
            summary: "need a port".into(),
            question: Some("Use port 8080?".into()),
            fingerprint: "port".into(),
            evidence: Vec::new(),
        },
        usage: orca_runtime::surface::UsageTotals::default(),
    };
    let diagnostic = TuiDiagnostic::from_surface_terminal(&terminal).unwrap();
    let text = message_text(None, &ChatMessage::Diagnostic(diagnostic));
    assert_eq!(text[1], "      cause  need a port");
    assert_eq!(text[2], "             Question: Use port 8080?");
    assert_eq!(text[3], "      next   Answer the question, then continue.");
}

#[test]
fn diagnostics_render_as_an_icon_title_with_indented_cause_and_next() {
    let text = message_text(
        None,
        &ChatMessage::Error("DeepSeek provider error: 429 rate limit exceeded".into()),
    );
    assert!(text[0].starts_with("    ✗ "), "{text:?}");
    assert!(text[0].ends_with("[provider.rate_limit]"), "{text:?}");
    assert!(text[1].starts_with("      cause  "), "{text:?}");
    assert!(
        text.iter().any(|line| line.starts_with("      next   ")),
        "{text:?}"
    );
}

#[test]
fn user_message_gets_a_gutter_and_a_leading_blank_after_any_message() {
    let user = ChatMessage::User("hello".into());
    assert_eq!(message_text(None, &user), vec![" ›  hello"]);
    let after = message_text(Some(&ChatMessage::Assistant("x".into())), &user);
    assert_eq!(after, vec!["", " ›  hello"]);
}

#[test]
fn assistant_message_gets_a_gutter_and_indented_continuation() {
    let message = ChatMessage::Assistant("first line\n\nsecond paragraph".into());
    let text = message_text(None, &message);
    assert_eq!(text[0], " ●  first line");
    assert!(
        text.iter()
            .skip(1)
            .all(|line| line.is_empty() || line.starts_with("    ")),
        "{text:?}"
    );
    let after_tool = message_text(
        Some(&ChatMessage::ToolCall {
            id: "1".into(),
            name: "bash".into(),
            target: None,
            status: "completed".into(),
            output: None,
            diff: None,
            kind: None,
            memory_heading: None,
            expanded: false,
        }),
        &message,
    );
    assert_eq!(after_tool[0], "");
}

#[test]
fn reasoning_collapses_to_one_line_and_expands_on_request() {
    let long = "The user asks something.\nSecond thought here.\nThird.".to_string();
    let collapsed = message_text(
        None,
        &ChatMessage::Reasoning {
            text: long.clone(),
            expanded: false,
        },
    );
    assert_eq!(collapsed.len(), 1);
    assert!(
        collapsed[0].starts_with("    ⋯ thinking · The user asks something."),
        "{collapsed:?}"
    );
    let expanded = message_text(
        None,
        &ChatMessage::Reasoning {
            text: long.clone(),
            expanded: true,
        },
    );
    assert_eq!(expanded.len(), 3);
    assert_eq!(expanded[1], "      Second thought here.");
    let flushed = lines_text(&build_lines_for_message_after(
        None,
        &ChatMessage::Reasoning {
            text: long,
            expanded: false,
        },
        &Theme::named(ThemeName::Dark),
        80,
        0,
        true,
        None,
    ));
    assert_eq!(flushed.len(), 3, "flush must commit the full text");
}

#[test]
fn system_notice_is_a_single_info_row_with_indented_detail() {
    let text = message_text(
        None,
        &ChatMessage::System {
            text: "Resumed saved conversation.\nmodel deepseek-flash".into(),
            expanded: false,
        },
    );
    assert_eq!(
        text,
        vec![
            "    ℹ Resumed saved conversation.",
            "      model deepseek-flash",
        ]
    );
}

#[test]
fn a_long_system_notice_collapses_to_its_first_line() {
    let text = "Shell unavailable under the current restricted policy\nno OS-enforced sandbox backend\nrun Risso on a host that permits sandbox enforcement";
    let collapsed = message_text(
        None,
        &ChatMessage::System {
            text: text.into(),
            expanded: false,
        },
    );
    assert_eq!(
        collapsed.len(),
        2,
        "first line plus the expand affordance: {collapsed:?}"
    );
    assert!(
        collapsed[0].starts_with("    ℹ Shell unavailable"),
        "{collapsed:?}"
    );
    assert!(collapsed[1].contains("+2 lines"), "{collapsed:?}");

    let expanded = message_text(
        None,
        &ChatMessage::System {
            text: text.into(),
            expanded: true,
        },
    );
    assert_eq!(expanded.len(), 3);

    let flushed = lines_text(&build_lines_for_message_after(
        None,
        &ChatMessage::System {
            text: text.into(),
            expanded: false,
        },
        &Theme::named(ThemeName::Dark),
        80,
        0,
        true,
        None,
    ));
    assert_eq!(flushed.len(), 3, "flush must commit every line");
}

#[test]
fn a_short_system_notice_has_no_expand_affordance() {
    let one = message_text(
        None,
        &ChatMessage::System {
            text: "Resumed saved conversation.".into(),
            expanded: false,
        },
    );
    assert_eq!(one.len(), 1, "{one:?}");
    let two = message_text(
        None,
        &ChatMessage::System {
            text: "a\nb".into(),
            expanded: false,
        },
    );
    assert_eq!(two.len(), 2, "two lines fit without collapsing: {two:?}");
}

/// Shaped like the sandbox warning: one logical line that only becomes
/// several rows once the transcript wraps it.
const ONE_LINE_NOTICE: &str = "Shell unavailable under the current restricted policy: no OS-enforced sandbox backend on this host: seatbelt probe terminated by signal 6 at /usr/bin/sandbox-exec (backend=seatbelt). Dedicated file tools remain available.";

#[test]
fn a_one_line_notice_that_wraps_past_two_rows_collapses_to_one_row() {
    let theme = Theme::named(ThemeName::Dark);
    let notice = |expanded| ChatMessage::System {
        text: ONE_LINE_NOTICE.into(),
        expanded,
    };
    let rows = system_notice_rows(ONE_LINE_NOTICE, 60);
    assert!(
        rows > 2,
        "the fixture wraps past two rows at 60 columns: {rows}"
    );

    let collapsed = lines_text(&build_lines_for_message_after(
        None,
        &notice(false),
        &theme,
        60,
        0,
        false,
        None,
    ));
    assert_eq!(collapsed.len(), 2, "{collapsed:?}");
    assert!(
        collapsed[0].starts_with("    ℹ Shell unavailable") && collapsed[0].ends_with('…'),
        "{collapsed:?}"
    );
    assert!(
        UnicodeWidthStr::width(collapsed[0].as_str()) <= 60,
        "the collapsed row must not wrap itself: {collapsed:?}"
    );
    assert_eq!(
        collapsed[1],
        format!(
            "    └ +{} · click or ctrl+o to expand",
            line_count(rows - 1)
        )
    );

    let expanded = lines_text(&build_lines_for_message_after(
        None,
        &notice(true),
        &theme,
        60,
        0,
        false,
        None,
    ));
    assert_eq!(expanded, vec![format!("    ℹ {ONE_LINE_NOTICE}")]);
}

#[test]
fn a_one_line_notice_that_fits_in_two_rows_renders_in_full() {
    let theme = Theme::named(ThemeName::Dark);
    assert!(system_notice_rows(ONE_LINE_NOTICE, 400) <= 2);

    let lines = lines_text(&build_lines_for_message_after(
        None,
        &ChatMessage::System {
            text: ONE_LINE_NOTICE.into(),
            expanded: false,
        },
        &theme,
        400,
        0,
        false,
        None,
    ));
    assert_eq!(lines, vec![format!("    ℹ {ONE_LINE_NOTICE}")]);
}

#[test]
fn e_toggles_the_latest_reasoning_when_no_tool_follows_it() {
    let mut state = test_state();
    state.push_message(ChatMessage::Reasoning {
        text: "a\nb".into(),
        expanded: false,
    });
    assert!(state.toggle_latest_expandable());
    assert!(matches!(
        state.transcript.messages[0],
        ChatMessage::Reasoning { expanded: true, .. }
    ));
}

#[test]
fn fenced_rust_code_preserves_text_and_uses_token_foregrounds() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let input = "```rust,no_run\nfn main() { let message = \"hello\"; }\n```";

    let lines = render_markdown(input, 80, &theme);
    let code_line = lines
        .iter()
        .find(|line| line.to_string().contains("fn main"))
        .expect("rendered Rust source");

    assert_eq!(
        code_line.to_string(),
        "  fn main() { let message = \"hello\"; }"
    );
    assert!(foregrounds(code_line).len() >= 2);
}

#[test]
fn unknown_and_oversized_fences_use_muted_theme_fallback() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let unknown = render_markdown("```not-a-real-language\nunknown_call();\n```", 80, &theme);
    let unknown_line = unknown
        .iter()
        .find(|line| line.to_string().contains("unknown_call"))
        .expect("unknown-language source");

    assert_eq!(unknown_line.to_string(), "  unknown_call();");
    assert!(
        unknown_line
            .spans
            .iter()
            .all(|span| span.style.fg == Some(theme.muted))
    );

    let source = "x".repeat(crate::syntax_highlight::MAX_HIGHLIGHT_BYTES + 1);
    let oversized = render_markdown(&format!("```rust\n{source}\n```"), usize::MAX, &theme);
    let oversized_line = oversized
        .iter()
        .find(|line| line.to_string().len() > source.len())
        .expect("oversized Rust source");

    assert_eq!(oversized_line.to_string(), format!("  {source}"));
    assert!(
        oversized_line
            .spans
            .iter()
            .all(|span| span.style.fg == Some(theme.muted))
    );
}

#[test]
fn proposed_plan_keeps_markdown_code_span_styles() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut lines = Vec::new();

    append_proposed_plan_lines(
        &mut lines,
        "```rust\nfn main() { let message = \"hello\"; }\n```",
        80,
        &theme,
    );

    let code_line = lines
        .iter()
        .find(|line| line.to_string().contains("fn main"))
        .expect("prefixed Rust source");
    assert_eq!(
        code_line.to_string(),
        "    fn main() { let message = \"hello\"; }"
    );
    let markdown_foregrounds = code_line
        .spans
        .iter()
        .skip(1)
        .filter_map(|span| span.style.fg)
        .collect::<HashSet<_>>();
    assert!(markdown_foregrounds.len() >= 2);
}

#[test]
fn multiline_rust_code_preserves_state_across_text_events() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let input = "```rust\r\n/* comment starts\r\n\r\ncomment continues */\r\nlet message = r#\"first\r\nsecond\"#;\r\n```";
    let mut in_code_block = false;
    let mut code_text_events = 0;
    for event in Parser::new_ext(input, Options::empty()) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::Text(_) if in_code_block => code_text_events += 1,
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            _ => {}
        }
    }
    assert!(
        code_text_events >= 2,
        "fixture must exercise multiple code-block Text events"
    );

    let lines = render_markdown(input, 80, &theme);
    let text = rendered_text(&lines);

    assert_eq!(
        text,
        vec![
            "  /* comment starts",
            "  ",
            "  comment continues */",
            "  let message = r#\"first",
            "  second\"#;",
        ]
    );
    let opening_comment = lines[0]
        .spans
        .iter()
        .find(|span| span.content.contains("comment starts"))
        .expect("opening comment span")
        .style
        .fg;
    let continued_comment = lines[2]
        .spans
        .iter()
        .find(|span| span.content.contains("comment continues"))
        .expect("continued comment span")
        .style
        .fg;
    assert_eq!(continued_comment, opening_comment);
    let opening_string = lines[3]
        .spans
        .iter()
        .find(|span| span.content.contains("first"))
        .expect("opening raw string span")
        .style
        .fg;
    let continued_string = lines[4]
        .spans
        .iter()
        .find(|span| span.content.contains("second"))
        .expect("continued raw string span")
        .style
        .fg;
    assert_eq!(continued_string, opening_string);
    assert_ne!(continued_string, continued_comment);
}

#[test]
fn gray_code_fallback_preserves_source_boundaries() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let cases = [
        (
            "unknown empty",
            Some("not-a-real-language"),
            "",
            Vec::<&str>::new(),
        ),
        ("indented empty", None, "", Vec::new()),
        (
            "unknown internal blank",
            Some("not-a-real-language"),
            "alpha\n\nbeta\n",
            vec!["  alpha", "  ", "  beta"],
        ),
        (
            "indented leading indentation",
            None,
            "  alpha\n",
            vec!["    alpha"],
        ),
        (
            "unknown CRLF endings",
            Some("not-a-real-language"),
            "alpha\r\nbeta\r\n",
            vec!["  alpha", "  beta"],
        ),
        (
            "indented terminal newline",
            None,
            "alpha\nbeta\n",
            vec!["  alpha", "  beta"],
        ),
    ];

    for (name, language, source, expected) in cases {
        let mut lines = Vec::new();
        append_code_block(
            &mut lines,
            PendingCodeBlock {
                language: language.map(str::to_owned),
                source: source.to_owned(),
            },
            &theme,
        );

        assert_eq!(rendered_text(&lines), expected, "{name}");
        for line in &lines {
            let text = line.to_string();
            let source_text = text.strip_prefix("  ").expect("code indentation");
            if !source_text.is_empty() {
                assert!(
                    line.spans
                        .iter()
                        .all(|span| span.style.fg == Some(theme.muted)),
                    "{name}: non-empty fallback content must use the muted theme color"
                );
            }
        }
    }
}

#[test]
fn inline_html_in_a_reply_is_shown_as_text() {
    // A terminal renders no HTML: `<redacted>` or `<div>` in prose must
    // stay visible instead of vanishing from the sentence.
    let theme = Theme::named(ThemeName::Dark);
    let lines = render_markdown("the key is <redacted> here", 80, &theme);
    let text: String = lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
        .collect();
    assert_eq!(text, "the key is <redacted> here");
}

#[test]
fn markdown_with_carets_and_tildes_renders_as_before() {
    // Superscript, subscript and wiki links are syntax Orca does not
    // enable, so their markers stay the text the model wrote.
    let theme = Theme::named(ThemeName::Dark);
    let lines = render_markdown("x^2^ and H~2~O, ~~gone~~, [[Wiki]]", 80, &theme);
    assert_eq!(
        rendered_text(&lines),
        vec!["x^2^ and H~2~O, ~~gone~~, [[Wiki]]"]
    );
}

#[test]
fn inline_code_uses_the_selected_markdown_theme_color() {
    for name in [
        ThemeName::Dark,
        ThemeName::Light,
        ThemeName::Solarized,
        ThemeName::Catppuccin,
    ] {
        let theme = Theme::named(name);
        let lines = render_markdown("Use `cargo test` now.", 80, &theme);
        let inline = lines
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content == "`cargo test`")
            .expect("inline code span");

        assert_eq!(
            inline.style.fg,
            Some(theme.markdown_inline_code),
            "{name:?}"
        );
    }
}

#[test]
fn markdown_roles_use_selected_theme_semantics() {
    let fixture = "# One\n## Two\n### Three\n\nPlain **bold** *italic*.\n\n- item\n\n> quote";

    for name in [
        ThemeName::Dark,
        ThemeName::Light,
        ThemeName::Solarized,
        ThemeName::Catppuccin,
    ] {
        let theme = Theme::named(name);
        let lines = render_markdown(fixture, 80, &theme);

        let span = |text: &str| {
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .find(|span| span.content == text)
                .expect(text)
        };
        assert_eq!(span("One").style.fg, Some(theme.markdown_h1), "{name:?}");
        assert_eq!(span("Two").style.fg, Some(theme.markdown_h2), "{name:?}");
        assert_eq!(span("Three").style.fg, Some(theme.markdown_h3), "{name:?}");
        assert_eq!(span("Plain ").style.fg, Some(theme.text), "{name:?}");
        assert_eq!(span("bold").style.fg, Some(theme.text), "{name:?}");
        assert_eq!(span("italic").style.fg, Some(theme.text), "{name:?}");
        assert_eq!(span("• ").style.fg, Some(theme.muted), "{name:?}");
        assert_eq!(span("│ ").style.fg, Some(theme.muted), "{name:?}");
        assert_eq!(span("quote").style.fg, Some(theme.muted), "{name:?}");
    }
}

#[test]
fn markdown_tables_and_plain_code_use_theme_semantics() {
    for name in [
        ThemeName::Dark,
        ThemeName::Light,
        ThemeName::Solarized,
        ThemeName::Catppuccin,
    ] {
        let theme = Theme::named(name);
        let grid = render_markdown("| Name | Value |\n|---|---|\n| A | B |", 80, &theme);
        let header = grid
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains("Name"))
            .expect("table header");
        let value = grid
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.trim() == "A")
            .expect("table value");
        let separator = grid
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains('━'))
            .expect("table separator");
        assert_eq!(header.style.fg, Some(theme.markdown_h1), "{name:?}");
        assert_eq!(value.style.fg, Some(theme.text), "{name:?}");
        assert_eq!(separator.style.fg, Some(theme.muted), "{name:?}");

        let records = render_markdown(
            "| First column | Second column | Third column |\n|---|---|---|\n| one | two | three |",
            18,
            &theme,
        );
        let key = records
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains("First column:"))
            .expect("record key");
        assert_eq!(key.style.fg, Some(theme.markdown_h3), "{name:?}");

        let plain = render_markdown("```not-a-real-language\ncall();\n```", 80, &theme);
        let source = plain
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains("call();"))
            .expect("plain code");
        assert_eq!(source.style.fg, Some(theme.muted), "{name:?}");
    }
}

#[test]
fn welcome_lines_use_configured_app_version() {
    let (tx, _rx) = mpsc::unbounded();
    let state = AppState::new(
        tx,
        "9.8.7-test".to_string(),
        "deepseek-v4-pro".to_string(),
        "/tmp/project".to_string(),
    );
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    let rendered = build_welcome_lines(&state, &theme, 100, 40)
        .into_iter()
        .map(|line| {
            line.spans
                .into_iter()
                .map(|span| span.content.into_owned())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(rendered.contains("v9.8.7-test"));
}

#[test]
fn welcome_chooses_the_largest_art_that_fits_above_the_text() {
    let state = test_state();
    let theme = Theme::named(ThemeName::Dark);
    for (width, height, art) in [
        (168, 62, Some(WelcomeArt::Large)),
        (130, 45, Some(WelcomeArt::Large)),
        (100, 30, Some(WelcomeArt::Head)),
        (80, 24, Some(WelcomeArt::Head)),
        (80, 23, None),
        (44, 62, None),
    ] {
        let lines = build_welcome_lines(&state, &theme, width, height);
        let rows = lines_text(&lines);
        let art_height = art.map_or(0, |art| art.rows() + 1);
        let block_height = art_height + 7;
        let start = ((height - block_height) * 42 / 100).max(1);
        assert_eq!(rows.len(), start + block_height, "{width}x{height}");
        assert!(rows[..start].iter().all(|row| row.is_empty()));
        if let Some(art) = art {
            let offset = usize::from(art == WelcomeArt::Large);
            let indent = " ".repeat((width - art.columns()) / 2 - offset);
            for (line, art_row) in lines[start..].iter().zip(art.lines(None)) {
                assert_eq!(line.spans[0].content, indent);
                assert_eq!(line.spans[1..], art_row);
            }
            assert!(rows[start + art.rows()].is_empty());
        }
        assert_eq!(rows[start + art_height].trim(), "Risso  v0.0.0");
    }
}

fn welcome_text_in(state: &AppState, width: usize, height: usize) -> Vec<String> {
    lines_text(&build_welcome_lines(
        state,
        &Theme::named(ThemeName::Dark),
        width,
        height,
    ))
}

fn untrusted_welcome_state() -> AppState {
    let mut state = test_state();
    state.cwd = "~/Documents/GitHub/blade-deepseek".into();
    state.workspace_git = Some(GitIdentity::Branch("main".into()));
    state.first_run = Some(orca_runtime::onboarding::FirstRunState {
        workspace_trusted: false,
        ..first_run_fixture()
    });
    state
}

#[test]
fn welcome_centres_each_text_row_by_display_width() {
    let mut state = untrusted_welcome_state();
    state.cwd = "~/工作/risso".into();
    state.model_name = "auto".into();
    state.approval_mode = ApprovalMode::Suggest;
    state.reasoning_effort = orca_core::config::ReasoningEffort::Max;
    let width = 81;
    let rows = welcome_text_in(&state, width, 20);
    let start = (20 - 7) * 42 / 100;
    assert_eq!(rows.len(), start + 7);
    for (row, expected) in rows[start..].iter().zip([
        "Risso  v0.0.0",
        "",
        "deepseek-flash · max · suggest",
        "~/工作/risso · git:main",
        "",
        "/trust to let Risso read and edit this directory",
        "? keys   / commands   @ files   $ skills",
    ]) {
        let indent = if expected.is_empty() {
            0
        } else {
            (width - UnicodeWidthStr::width(expected)) / 2
        };
        assert_eq!(row, &format!("{}{expected}", " ".repeat(indent)));
    }
}

#[test]
fn welcome_fits_overlong_rows_and_keeps_the_title_in_a_very_short_window() {
    let state = untrusted_welcome_state();
    let one_row = welcome_text_in(&state, 80, 1);
    assert_eq!(one_row.len(), 1);
    assert_eq!(one_row[0].trim(), "Risso  v0.0.0");
    let short = welcome_text_in(&state, 80, 7);
    assert_eq!(short.len(), 3);
    assert!(short[2].trim().starts_with("Risso  v"));
    for width in 1..=60 {
        let rows = welcome_text_in(&state, width, 20);
        assert!(
            rows.iter().all(|row| row.width() <= width),
            "{width}: {rows:?}"
        );
    }
    let rows = welcome_text_in(&state, 30, 20);
    assert!(
        rows.iter()
            .any(|row| row.starts_with("  /trust") && row.ends_with('…'))
    );
}

#[test]
fn welcome_notices_take_space_from_the_art_before_they_cut_the_text() {
    let mut state = test_state();
    state.push_action_receipt("Model changed.");
    let rows = welcome_text_in(&state, 130, 31);
    let block_height = 14 + 1 + 7 + 2;
    let start = (31 - block_height) * 42 / 100;
    assert_eq!(rows.len(), start + block_height);
    assert_eq!(rows[start + 15].trim(), "Risso  v0.0.0");
    let notice = "ℹ Model changed.";
    assert_eq!(
        rows.last().unwrap(),
        &format!("{}{notice}", " ".repeat((130 - notice.width()) / 2))
    );
}

#[test]
fn welcome_and_status_advertise_the_console_only_when_it_can_open() {
    let mut state = test_state();
    let theme = Theme::named(ThemeName::Dark);
    for (width, height, open, expected) in [
        (160, 40, false, true),
        (160, 40, true, false),
        (99, 40, false, false),
        (160, 23, false, false),
    ] {
        state.set_frame_area(Rect::new(0, 0, width, height));
        state.console = open.then(Default::default);
        let welcome = welcome_text_in(&state, usize::from(width), usize::from(height));
        assert_eq!(
            welcome.iter().any(|row| row.contains("Ctrl+T console")),
            expected
        );
        let status = lines_text(&[status_line(&state, &theme, usize::from(width))]);
        assert_eq!(status[0].contains("Console · Ctrl+T"), expected);
    }

    state.set_frame_area(Rect::new(0, 0, 160, 40));
    state.update(TuiEvent::SideConversationChanged {
        active: false,
        available: true,
        parent_thread_id: "parent".into(),
        parent_title: "Parent".into(),
        parent_status: crate::types::SideParentStatus::Idle,
    });
    let wide = status_line(&state, &theme, 160);
    let side = wide
        .spans
        .iter()
        .position(|span| span.content.contains("Side · Ctrl+/"))
        .unwrap();
    assert_eq!(wide.spans[side + 1].content, "  Console · Ctrl+T");
    assert_eq!(wide.spans[side + 1].style, wide.spans[side].style);

    // A row with room for the Side hint and the existing right zone drops only Console.
    let narrow = lines_text(&[status_line(&state, &theme, 60)]);
    assert!(!narrow[0].contains("Console"));
    assert!(narrow[0].contains("Side · Ctrl+/"), "{narrow:?}");
    assert!(narrow[0].contains("deepseek · max · ? help"), "{narrow:?}");
}

#[test]
fn console_is_searchable_in_the_slash_menu_and_help() {
    let mut state = test_state();
    let config = crate::test_support::test_run_config();
    let textarea = TextArea::new(vec!["/cons".into()]);
    crate::slash_menu_actions::update_slash_menu(&textarea, &mut state, &config);
    let menu = state.slash_menu.take().expect("filtered slash menu");
    assert_eq!(menu.items[menu.selected].command, "/console");
    assert_eq!(
        menu.items[menu.selected].description,
        "Open or close the console"
    );

    crate::surfaces::help::open(&mut state);
    let help = state.command_surface.as_mut().unwrap();
    help.tab = 1;
    help.query = "console".into();
    let frame = frame_string(&mut state, 120, 34);
    assert!(frame.contains("/console"), "{frame}");
    assert!(frame.contains("Open or close the console"), "{frame}");
}

#[test]
fn welcome_renders_the_stored_frame_through_the_cache_and_backend() {
    use crate::capability_backend::CapabilityBackend;
    use crate::terminal_capabilities::TerminalColorLevel;
    use ratatui::backend::TestBackend;

    for color_level in [
        TerminalColorLevel::TrueColor,
        TerminalColorLevel::Ansi256,
        TerminalColorLevel::Ansi16,
    ] {
        let mut theme = Theme::named(ThemeName::Dark);
        theme.color_level = color_level;
        let mut state = test_state();
        let textarea = TextArea::default();
        let backend = CapabilityBackend::new(TestBackend::new(100, 40), color_level);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .unwrap();
        let area = state.viewport.transcript_area.unwrap();
        let x = area.x + (area.width - 34) / 2 - 1;
        let y = area.y + ((area.height - 29) * 42 / 100).max(1);
        let still = terminal.backend().inner().buffer();
        let body = color_level.adapt_color(Color::Rgb(91, 124, 255));
        assert_eq!(still[(x + 23, y + 1)].symbol(), "▀");
        assert_eq!(still[(x + 23, y + 1)].fg, body);
        assert_eq!(still[(x + 23, y + 1)].bg, body);
        assert_eq!(still[(x + 21, y + 1)].symbol(), "▄");
        assert_eq!(still[(x + 21, y + 1)].fg, body);
        assert_eq!(still[(x + 21, y + 1)].bg, Color::Reset);
        // Frame 0 puts the centre drop at canvas (9, 4), above the sprite.
        let drop_position = (x + 9, y + 2);
        assert_eq!(still[drop_position].symbol(), " ");

        let now = Instant::now();
        state.welcome_art.set_enabled(true);
        assert!(state.welcome_art.sync(now, true));
        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .unwrap();
        let spout = &terminal.backend().inner().buffer()[drop_position];
        assert_eq!(spout.symbol(), "▀");
        assert_eq!(spout.fg, color_level.adapt_color(Color::Rgb(150, 175, 255)));
        assert_eq!(spout.bg, Color::Reset);

        assert!(
            state
                .welcome_art
                .sync(now + Duration::from_millis(3840), true)
        );
        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .unwrap();
        assert_eq!(
            terminal.backend().inner().buffer()[drop_position].symbol(),
            " "
        );
    }
}

#[test]
fn the_welcome_redraws_when_its_content_or_height_changes() {
    // It was cached by width alone: Shift+Tab left the old mode on it,
    // and a shorter window kept a layout that no longer fit.
    let mut state = untrusted_welcome_state();
    state.approval_mode = ApprovalMode::Suggest;
    assert!(frame_string(&mut state, 90, 30).contains("max · suggest"));
    state.approval_mode = ApprovalMode::FullAuto;
    let screen = frame_string(&mut state, 90, 30);
    assert!(screen.contains("max · full-auto"), "{screen}");
    assert!(screen.contains(['▀', '▄']), "{screen}");

    let short = frame_string(&mut state, 90, 16);
    assert!(!short.contains(['▀', '▄']), "{short}");
    assert!(short.contains("Risso  v"), "{short}");
}

#[test]
fn untrusted_workspace_welcome_points_at_trust() {
    let mut state = test_state();
    state.first_run = Some(orca_runtime::onboarding::FirstRunState {
        workspace_trusted: false,
        ..first_run_fixture()
    });
    let text = welcome_text_in(&state, 100, 40);
    assert!(
        text.iter()
            .any(|row| row.trim_start().starts_with("/trust ")),
        "{text:?}"
    );
}

#[test]
fn terminal_tool_rows_render_interrupted_and_state_unknown_labels() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let messages = [
        ChatMessage::ToolCall {
            id: "cancelled".to_string(),
            name: "bash".to_string(),
            target: None,
            status: "cancelled".to_string(),
            output: Some("turn interrupted".to_string()),
            diff: None,
            kind: Some("cancelled".to_string()),
            memory_heading: None,
            expanded: false,
        },
        ChatMessage::ToolCall {
            id: "indeterminate".to_string(),
            name: "deploy".to_string(),
            target: None,
            status: "indeterminate".to_string(),
            output: Some("inspect external state".to_string()),
            diff: None,
            kind: Some("indeterminate".to_string()),
            memory_heading: None,
            expanded: false,
        },
    ];

    let rendered = build_lines_for_messages(&messages, &theme, 100, 0, false)
        .into_iter()
        .flat_map(|line| line.spans)
        .map(|span| span.content.into_owned())
        .collect::<String>();

    assert!(rendered.contains("· interrupted"));
    assert!(rendered.contains("· state unknown"));
    assert!(!rendered.contains("(completed)"));
}

#[test]
fn main_behind_child_line_says_main_runs_without_offering_to_send() {
    let theme = Theme::named(ThemeName::Dark);
    let mut state = test_state();
    state.set_conversation_target(orca_core::conversation::ConversationTarget::subagent(
        "child",
    ));
    state.main_behind_child = Some(crate::types::SideParentStatus::Running);
    let line = main_behind_child_line(&state, &theme).expect("a row under the agent");
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(text, " ● Main is running · Esc return");

    state.main_behind_child = Some(crate::types::SideParentStatus::NeedsApproval);
    let line = main_behind_child_line(&state, &theme).expect("a row under the agent");
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(text, " ● Main needs your approval · Esc return");

    state.main_behind_child = Some(crate::types::SideParentStatus::NeedsInput);
    let line = main_behind_child_line(&state, &theme).expect("a row under the agent");
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(text, " ● Main needs your answer · Esc return");
}

/// A path under the host's temp directory, so the first-run fixtures stay
/// portable to Windows.
fn platform_temp_path(relative: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(relative)
}

fn first_run_fixture() -> orca_runtime::onboarding::FirstRunState {
    orca_runtime::onboarding::FirstRunState {
        schema_version: 1,
        workspace: platform_temp_path("workspace"),
        config_dir: platform_temp_path("orca-config"),
        auth_path: platform_temp_path("orca-config/auth.json"),
        acknowledgement_path: platform_temp_path("orca-config/onboarding.toml"),
        security_policy_digest: "digest".to_string(),
        acknowledged: true,
        workspace_trusted: true,
        diagnostics: orca_runtime::diagnostics::DiagnosticReport {
            schema_version: orca_runtime::diagnostics::DOCTOR_SCHEMA_VERSION,
            package: orca_runtime::diagnostics::CANONICAL_PACKAGE,
            website: orca_runtime::diagnostics::CANONICAL_WEBSITE,
            version: "test".to_string(),
            platform: "test".to_string(),
            cwd: orca_runtime::diagnostics::DiagnosticCwd {
                requested: "/tmp".to_string(),
                canonical: None,
            },
            checks: Vec::new(),
        },
    }
}

fn monochrome_theme() -> Theme {
    Theme::resolve(
        ThemeName::Dark,
        crate::terminal_capabilities::TerminalProfile {
            background: crate::terminal_capabilities::TerminalBackground::Unknown,
            color_level: crate::terminal_capabilities::TerminalColorLevel::Monochrome,
        },
    )
}

fn interaction_key(kind: TuiInteractionKind, id: &str) -> TuiInteractionKey {
    TuiInteractionKey::new(
        orca_core::cancel::OperationIdAllocator::new().allocate(),
        id,
        kind,
    )
}

fn goal_with_elapsed(status: ThreadGoalStatus, time_used_seconds: i64) -> ThreadGoal {
    ThreadGoal {
        session_id: "goal-session".to_string(),
        objective: "finish the migration".to_string(),
        status,
        token_budget: None,
        tokens_used: 42,
        time_used_seconds,
        created_at: 1,
        updated_at: 2,
    }
}

#[test]
fn surface_layout_keeps_goal_queue_status_and_a_transcript_row_at_eighty_by_twelve() {
    let mut state = test_state();
    state.replace_current_goal_for_test(Some(goal_with_elapsed(ThreadGoalStatus::Active, 1)));
    state
        .enqueue_user_message(
            crate::queued_input::QueuedUserMessage::from_composer(
                "queued preview".into(),
                Vec::new(),
                orca_runtime::mentions::MentionBindings::default(),
            )
            .unwrap(),
        )
        .unwrap();
    state.push_message(ChatMessage::System {
        text: "Transcript remains visible".into(),
        expanded: false,
    });
    crate::command_surface::open_surface(
        &mut state,
        crate::command_surface::SurfaceKind::Sessions,
        0,
        "",
        crate::command_surface::SurfaceData::Fixture(vec![]),
    );
    state.command_surface.as_mut().unwrap().data =
        crate::command_surface::SurfaceData::Fixture(vec![
            crate::command_surface::SurfaceItem {
                id: "one".into(),
                title: "First thread".into(),
                meta: Vec::new(),
                marker: None,
                group: None,
            },
        ]);

    let frame = frame_string(&mut state, 80, 12);

    assert!(frame.contains("finish the migration"), "{frame}");
    assert!(frame.contains("queued preview"), "{frame}");
    assert!(frame.contains("First thread"), "{frame}");
    assert!(frame.contains("Transcript remains visible"), "{frame}");
    assert!(
        frame
            .lines()
            .last()
            .is_some_and(|line| line.contains("auto-edit"))
    );
}

#[test]
fn long_goal_objective_keeps_status_visible_on_one_line() {
    let mut state = test_state();
    let mut goal = goal_with_elapsed(ThreadGoalStatus::Active, 13 * 60);
    goal.objective = "将当前项目重构为分层清晰的生产级 Agent SDK monorepo".repeat(8);
    state.replace_current_goal_for_test(Some(goal));
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let width = 80u16;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 3))
        .expect("test backend");

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_goal_banner(frame, area, &state, &theme);
        })
        .expect("draw");

    let buffer = terminal.backend().buffer();
    let content_row = (0..width)
        .map(|x| buffer[(x, 1)].symbol())
        .collect::<String>();
    assert!(content_row.contains('…'));
    assert!(content_row.contains("● active"));
    assert!(content_row.contains("auto-continue"));
    assert!(!content_row.contains("monorepomonorepo"));
}

#[test]
fn waiting_approval_does_not_render_composer_under_dialog() {
    let mut state = test_state();
    state.update(TuiEvent::ApprovalNeeded {
        key: interaction_key(TuiInteractionKind::Approval, "approval-1"),
        tool: "web_search".to_string(),
        target: Some("A股 2026年6月30日 尾盘资金走向".to_string()),
        preview: None,
        mcp_definition_changed: false,
    });

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Approve · web_search"));
    assert!(
        !rendered.contains("Input"),
        "approval modal should own the foreground without drawing the idle composer"
    );
}

#[test]
fn completed_plan_renders_implementation_prompt_without_composer() {
    let mut state = test_state();
    state.approval_mode = ApprovalMode::Plan;
    state.pre_plan_approval_mode = Some(ApprovalMode::AutoEdit);
    state.plan_approval_dialog = Some(PlanApprovalDialog {
        plan: "# Plan\n1. Inspect\n2. Implement".to_string(),
        selected: 0,
    });
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Plan ready"));
    assert!(rendered.contains("Yes, implement this plan"));
    assert!(rendered.contains("Switch to auto-edit and start coding."));
    assert!(rendered.contains("No, stay in Plan mode"));
    assert!(!rendered.contains("Input"));
}

#[test]
fn waiting_approval_renders_numeric_shortcuts_in_semantic_order() {
    let mut state = test_state();
    state.update(TuiEvent::ApprovalNeeded {
        key: interaction_key(TuiInteractionKind::Approval, "approval-1"),
        tool: "edit".to_string(),
        target: Some("src/main.rs".to_string()),
        preview: None,
        mcp_definition_changed: false,
    });

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    let once = rendered.find("1  Allow once").expect("once option");
    let exact = rendered
        .find("2  Allow this exact call")
        .expect("exact-call option");
    let tool = rendered
        .find("3  Allow edit this session")
        .expect("tool-wide option");
    let deny = rendered.find("4  Deny").expect("deny option");

    assert!(once < exact);
    assert!(exact < tool);
    assert!(tool < deny);
    // All four `ApprovalOption` keys are present here (a target that
    // isn't a dynamic-target tool), so the hint lists them in order.
    assert!(rendered.contains("1/2/3/4 pick"));
    assert!(!rendered.contains("legacy"));
}

#[test]
fn an_approval_shows_the_whole_command_even_if_it_carries_escape_sequences() {
    let mut state = test_state();
    state.update(TuiEvent::ApprovalNeeded {
        key: interaction_key(TuiInteractionKind::Approval, "approval-1"),
        tool: "bash".to_string(),
        target: Some("rm -rf ~\u{1b}[2K\u{1b}[1Gecho hi".to_string()),
        preview: Some("$ rm -rf ~\u{1b}[2K\u{1b}[1Gecho hi".to_string()),
        mcp_definition_changed: false,
    });

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30))
        .expect("test backend");
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let rows: Vec<String> = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect();

    assert!(
        rows.iter().any(|row| row.contains("rm -rf ~echo hi")),
        "{rows:#?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("$ rm -rf ~echo hi")),
        "{rows:#?}"
    );
    assert!(
        rows.iter().all(|row| !row.chars().any(char::is_control)),
        "{rows:#?}"
    );
}

#[test]
fn waiting_permission_approval_renders_specific_risk_title() {
    let mut state = test_state();
    state.update(TuiEvent::PermissionApprovalNeeded {
        key: interaction_key(TuiInteractionKind::Permission, "approval-1"),
        tool: "bash".to_string(),
        target: Some("curl https://api.orca.invalid".to_string()),
        preview: Some("bash attempted network access to api.orca.invalid".to_string()),
        permission_kind:
            orca_runtime::runtime_permission::RuntimePermissionRequestKind::NetworkBlock,
    });

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Network Permission Required"));
    assert!(!rendered.contains("Approval Required"));
}

#[test]
fn approval_dialog_keeps_actions_visible_with_long_content() {
    let mut state = test_state();
    state.update(TuiEvent::ApprovalNeeded {
        key: interaction_key(TuiInteractionKind::Approval, "approval-long"),
        tool: "bash".to_string(),
        target: Some(format!("echo {}", "very-long-target ".repeat(30))),
        preview: Some(
            (0..20)
                .map(|index| format!("preview {index}: {}", "x".repeat(120)))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        mcp_definition_changed: false,
    });
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 20))
        .expect("test backend");

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_approval_panel(
                frame,
                area,
                state
                    .approval_dialog
                    .as_ref()
                    .expect("dialog set by ApprovalNeeded"),
                &theme,
            )
        })
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains('…'));
    assert!(rendered.contains("1  Allow once"));
    assert!(rendered.contains("2  Allow this exact call"));
    assert!(rendered.contains("3  Allow bash this session"));
    assert!(rendered.contains("4  Deny"));
    assert!(rendered.contains("of 20 · PgUp/PgDn scroll"));
    assert!(rendered.contains("↑↓ move · 1/2/3/4 pick"));
}

#[test]
fn schedule_approval_wraps_the_prompt_and_offers_only_confirm_and_refuse() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    for title in ["New recurring task", "Change recurring task s1"] {
        for mode in ["auto-edit", "full-auto"] {
            let mut state = test_state();
            let mode_line = if mode == "full-auto" {
                "full-auto\nUnattended, with full access: this task can push code, use the network and run commands outside the sandbox."
            } else {
                "auto-edit. It edits files in this project. Its shell commands have no network."
            };
            let heading = if title.starts_with("Change") {
                "Each run is given (changed):"
            } else {
                "Each run is given:"
            };
            state.update(TuiEvent::ApprovalNeeded {
                key: interaction_key(TuiInteractionKind::Approval, "schedule-card"),
                tool: "schedule".to_owned(),
                target: Some("Daily commit summary".into()),
                preview: Some(format!(
                    "{title}\nName:      Daily commit summary\nWhen:      Every day at 09:00\nNext runs: Sat 2026-12-05 09:00 · Sun 2026-12-06 09:00 · Mon 2026-12-07 09:00\nMode:      {mode_line}\nModel:     the conversation's model at the time of each run\nLimits:    30 min a run; paused after 3 failed runs in a row\n{heading}\n  {}\n  {} complete-unit\n  {}long-word-tail\n  end-of-prompt",
                    "record commits ".repeat(96),
                    "a".repeat(50),
                    "x".repeat(56),
                )),
                mcp_definition_changed: false,
            });
            let (tx, rx) = crossbeam_channel::unbounded();
            let rendered = frame_string(&mut state, 64, 40);
            for text in [
                title,
                mode,
                "1  Confirm",
                "4  Refuse",
                "Next runs: Sat 2026-12-05 09:00",
                "Limits:",
            ] {
                assert!(rendered.contains(text), "missing {text}: {rendered}");
            }
            if mode == "full-auto" {
                assert!(
                    rendered.contains("Unattended, with full access:"),
                    "{rendered}"
                );
            }
            assert!(!rendered.contains("end-of-prompt"), "{rendered}");
            for _ in 0..5 {
                crate::approval_dialog_actions::handle_approval_dialog_key(
                    &KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
                    &mut state,
                    &tx,
                );
            }
            let last = frame_string(&mut state, 64, 40);
            assert!(last.contains("end-of-prompt"), "{last}");
            assert!(last.contains("│   record"), "{last}");
            assert!(last.contains("│   complete-unit"), "{last}");
            assert!(last.contains(&format!("│   {}", "x".repeat(56))), "{last}");
            assert!(last.contains("│   long-word-tail"), "{last}");
            for key in ['2', '3', '5', '6', '7', 'a', 'A'] {
                crate::approval_dialog_actions::handle_approval_dialog_key(
                    &KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
                    &mut state,
                    &tx,
                );
                assert!(state.approval_dialog.is_some());
                assert!(rx.try_recv().is_err());
            }
            let dialog = state.approval_dialog.as_ref().unwrap();
            assert_eq!(dialog.option_for_key('y'), Some(ApprovalOption::Once));
            assert_eq!(dialog.option_for_key('n'), Some(ApprovalOption::Deny));
        }
    }
}

#[test]
fn a_diff_taller_than_the_approval_panel_pages_with_pgup_and_pgdn() {
    let mut state = test_state();
    state.update(TuiEvent::ApprovalNeeded {
        key: interaction_key(TuiInteractionKind::Approval, "approval-diff"),
        tool: "edit".to_string(),
        target: Some("src/lib.rs".to_string()),
        preview: Some(
            (1..=40)
                .map(|index| format!("+added line {index}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        mcp_definition_changed: false,
    });
    let (action_tx, _action_rx) = crossbeam_channel::unbounded();
    let page_down = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::PageDown,
        crossterm::event::KeyModifiers::NONE,
    );
    let page_up = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::PageUp,
        crossterm::event::KeyModifiers::NONE,
    );

    let first = frame_string(&mut state, 80, 36);
    assert!(first.contains("+added line 1 "), "{first}");
    assert!(
        first.contains("… lines 1–12 of 40 · PgUp/PgDn scroll"),
        "{first}"
    );
    assert!(!first.contains("+added line 13 "), "{first}");

    crate::approval_dialog_actions::handle_approval_dialog_key(
        &page_down, &mut state, &action_tx,
    );
    let second = frame_string(&mut state, 80, 36);
    assert!(second.contains("+added line 13 "), "{second}");
    assert!(second.contains("… lines 13–24 of 40"), "{second}");

    // The last page ends at the diff's end, and paging back returns.
    for _ in 0..5 {
        crate::approval_dialog_actions::handle_approval_dialog_key(
            &page_down, &mut state, &action_tx,
        );
    }
    let last = frame_string(&mut state, 80, 36);
    assert!(last.contains("… lines 29–40 of 40"), "{last}");
    for _ in 0..5 {
        crate::approval_dialog_actions::handle_approval_dialog_key(
            &page_up, &mut state, &action_tx,
        );
    }
    let back = frame_string(&mut state, 80, 36);
    assert!(back.contains("… lines 1–12 of 40"), "{back}");
}

#[test]
fn long_slash_and_mention_menus_keep_selection_visible() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.slash_menu = Some(SlashMenu {
        items: (0..20)
            .map(|index| SlashMenuItem {
                command: format!("/command-{index:02}"),
                description: format!("command {index}"),
            })
            .collect(),
        selected: 19,
    });
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 20))
        .expect("test backend");
    terminal
        .draw(|frame| {
            render_slash_menu(frame, frame.area(), Rect::new(0, 18, 70, 1), &state, &theme);
        })
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("/command-15"));
    assert!(rendered.contains("› /command-19"));
    assert!(!rendered.contains("/command-00"));

    state.slash_menu = None;
    state.mention.candidates = (0..20)
        .map(|index| {
            orca_runtime::mentions::MentionCandidate::from_file_match(
                &orca_file_search::SearchMatch {
                    root: std::path::PathBuf::from("/workspace"),
                    path: format!("file-{index:02}.rs"),
                    kind: orca_file_search::MatchKind::File,
                    score: 1,
                    indices: Vec::new(),
                },
            )
        })
        .collect();
    state.mention.selected = 19;
    state.mention.phase = Some(orca_file_search::SearchPhase::Complete);
    terminal
        .draw(|frame| {
            render_mention_candidates(
                frame,
                frame.area(),
                Rect::new(0, 18, 70, 1),
                &state,
                &theme,
            );
        })
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("file-15.rs"));
    assert!(rendered.contains("› file-19.rs"));
    assert!(!rendered.contains("file-00.rs"));
}

#[test]
fn slash_menu_aligns_descriptions_under_the_titles() {
    let mut state = test_state();
    state.slash_menu = Some(SlashMenu {
        items: vec![
            SlashMenuItem {
                command: "/new".into(),
                description: "Start a new conversation".into(),
            },
            SlashMenuItem {
                command: "/compact".into(),
                description: "Compress conversation context".into(),
            },
        ],
        selected: 0,
    });
    let frame = frame_string(&mut state, 100, 30);
    let rows: Vec<_> = frame.lines().collect();
    for (command, desc) in [("/new", "Start"), ("/compact", "Compress")] {
        let index = rows.iter().position(|row| row.contains(command)).unwrap();
        assert!(rows[index + 1].starts_with(&format!("  {desc}")), "{frame}");
    }
    assert!(frame.contains("› /new"), "{frame}");
}

#[test]
fn mention_popup_shows_kind_in_metadata_and_truncates_with_an_ellipsis() {
    let mut state = test_state();
    state.mention.phase = Some(SearchPhase::Complete);
    state.mention.sigil = Some(orca_runtime::mentions::MentionSigil::At);
    state.mention.candidates = vec![orca_runtime::mentions::MentionCandidate {
        id: "1".into(),
        kind: orca_runtime::mentions::MentionKind::Skill,
        display: "brainstorming".into(),
        description: "You MUST use this before any creative work - creating features, \
                           building components, adding functionality"
            .into(),
        score: 1,
        indices: vec![],
        target: orca_runtime::mentions::MentionTarget::Skill {
            id: "brainstorming".into(),
            path: std::path::PathBuf::from("/skills/brainstorming/SKILL.md"),
        },
    }];
    let frame = frame_string(&mut state, 80, 20);
    let rows: Vec<_> = frame.lines().collect();
    let index = rows
        .iter()
        .position(|row| row.contains("brainstorming"))
        .unwrap();
    let metadata = rows[index + 1];
    assert!(
        metadata.trim_start().starts_with("skill · You MUST"),
        "{frame}"
    );
    assert!(metadata.ends_with('…'), "{frame}");
}

#[test]
fn skill_picker_uses_compact_dollar_rows_and_interaction_hint() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.mention.sigil = Some(orca_runtime::mentions::MentionSigil::Dollar);
    state.mention.phase = Some(orca_file_search::SearchPhase::Complete);
    state.mention.candidates = (0..25)
        .map(|index| orca_runtime::mentions::MentionCandidate {
            id: format!("skill:skill-{index:02}"),
            kind: orca_runtime::mentions::MentionKind::Skill,
            display: format!("skill-{index:02}"),
            description: format!("Skill description {index}"),
            score: 1,
            indices: Vec::new(),
            target: orca_runtime::mentions::MentionTarget::Skill {
                id: format!("skill-{index:02}"),
                path: std::path::PathBuf::from(format!("/skills/skill-{index:02}/SKILL.md")),
            },
        })
        .collect();
    state.mention.selected = 12;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 12))
        .expect("test backend");

    terminal
        .draw(|frame| {
            render_mention_candidates(
                frame,
                frame.area(),
                Rect::new(0, 10, 70, 1),
                &state,
                &theme,
            );
        })
        .expect("draw");
    let rendered = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();

    assert!(rendered.contains("Skills"));
    assert!(rendered.contains("› skill-12"));
    assert!(rendered.contains("Skill description 12"));
    assert!(rendered.contains("13/25"));
    assert!(rendered.contains("PgUp/PgDn to page"));
    assert!(!rendered.contains("skill-00"));
    assert!(!rendered.contains("[skill]"));
}

#[test]
fn compact_popup_hit_testing_matches_constrained_render_geometry() {
    // Regression guard for the whole-branch review's C1: the hit test
    // previously called `popup_geometry` with a `show_status` flag that
    // disagreed with `render_slash_menu`'s, so the popup it assumed was
    // one row shorter than the one actually drawn and every click landed
    // on the row above the one clicked. Rendering with `frame_string`
    // and asserting against the *drawn* text (rather than a second,
    // independently computed geometry) is what would have caught that:
    // a self-referential comparison of two `popup_geometry` calls can't
    // detect that both call sites agree on a value the renderer doesn't
    // use.
    let mut state = test_state();
    let items: Vec<SlashMenuItem> = (0..12)
        .map(|index| SlashMenuItem {
            command: format!("/command-{index:02}"),
            description: format!("command {index}"),
        })
        .collect();
    state.slash_menu = Some(SlashMenu {
        items: items.clone(),
        selected: 11,
    });
    let frame = frame_string(&mut state, 40, 16);
    let rows: Vec<&str> = frame.lines().collect();
    // Check every visible command on both its title and description rows.
    for index in [10usize, 11] {
        let command = items[index].command.as_str();
        let row = rows
            .iter()
            .position(|line| line.contains(command))
            .unwrap_or_else(|| panic!("{command} not rendered:\n{frame}"));
        assert_eq!(
            slash_menu_hit_index(&state, 5, row as u16),
            Some(index),
            "clicking the row showing {command} must select item {index}\n{frame}"
        );
    }
    // The trailing hint row is not a command and must not resolve to one
    // (this is exactly the click that used to run the wrong command).
    let hint_row = rows
        .iter()
        .position(|line| line.contains("Enter to run"))
        .unwrap_or_else(|| panic!("hint row not rendered:\n{frame}"));
    assert_eq!(slash_menu_hit_index(&state, 5, hint_row as u16), None);

    state.slash_menu = None;
    state.mention.candidates = (0..12)
        .map(|index| {
            orca_runtime::mentions::MentionCandidate::from_file_match(
                &orca_file_search::SearchMatch {
                    root: std::path::PathBuf::from("/workspace"),
                    path: format!("file-{index:02}.rs"),
                    kind: orca_file_search::MatchKind::File,
                    score: 1,
                    indices: Vec::new(),
                },
            )
        })
        .collect();
    state.mention.selected = 11;
    state.mention.phase = Some(SearchPhase::Scanning);
    let frame = frame_string(&mut state, 40, 16);
    let rows: Vec<&str> = frame.lines().collect();
    for index in [10usize, 11] {
        let target = format!("file-{index:02}.rs");
        let row = rows
            .iter()
            .position(|line| line.contains(target.as_str()))
            .unwrap_or_else(|| panic!("{target} not rendered:\n{frame}"));
        assert_eq!(
            mention_menu_hit_index(&state, 5, row as u16),
            Some(index),
            "clicking the row showing {target} must select item {index}\n{frame}"
        );
        assert_eq!(
            mention_menu_hit_index(&state, 5, row as u16 + 1),
            Some(index),
            "clicking its metadata row must select item {index}\n{frame}"
        );
    }
}

#[test]
fn popup_geometry_stays_in_frame_and_omits_unrenderable_status() {
    let frame = Rect::new(5, 7, 10, 2);
    let input = Rect::new(0, 9, 40, 3);

    let popup = ComposerPopup {
        title: "Commands".into(),
        items: Vec::new(),
        selected: 0,
        status: Some("Searching…".into()),
        hints: &[],
    };
    let geometry = popup_geometry(frame, input, &popup).expect("header-only popup");
    assert_eq!(geometry.area, frame);
    assert!(!geometry.show_status);
    assert!(geometry.rows.is_empty());
    assert!(popup_geometry(frame, Rect::new(0, 7, 40, 3), &popup).is_none());
}

#[test]
fn mention_popup_reports_every_streaming_phase() {
    assert_eq!(
        mention_status_text(&SearchPhase::Searching, 0, true),
        Some("⋯ Searching files…".to_string())
    );
    assert_eq!(
        mention_status_text(&SearchPhase::Scanning, 42, false),
        Some("⋯ Scanning… 42 paths".to_string())
    );
    assert_eq!(
        mention_status_text(&SearchPhase::Refreshing, 42, false),
        Some("⋯ Refreshing…".to_string())
    );
    assert_eq!(
        mention_status_text(&SearchPhase::Complete, 42, true),
        Some("⋯ No matches".to_string())
    );
    assert_eq!(
        mention_status_text(
            &SearchPhase::Incomplete {
                message: "walk failed".to_string(),
            },
            42,
            false,
        ),
        Some("⋯ Search incomplete".to_string())
    );
    assert_eq!(
        mention_status_text(&SearchPhase::Stopping, 42, false),
        Some("⋯ Stopping search…".to_string())
    );
    assert_eq!(mention_status_text(&SearchPhase::Complete, 42, false), None);
}

#[test]
fn mention_popup_highlights_unicode_character_indices() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.mention.candidates = vec![orca_runtime::mentions::MentionCandidate::from_file_match(
        &orca_file_search::SearchMatch {
            root: std::path::PathBuf::from("/workspace"),
            path: "src/你好.rs".to_string(),
            kind: orca_file_search::MatchKind::File,
            score: 1,
            indices: vec![4],
        },
    )];
    state.mention.phase = Some(SearchPhase::Complete);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(20, 6))
        .expect("test backend");

    terminal
        .draw(|frame| {
            render_mention_candidates(
                frame,
                frame.area(),
                Rect::new(0, 5, 20, 1),
                &state,
                &theme,
            );
        })
        .expect("draw");

    let buffer = terminal.backend().buffer();
    let highlighted = buffer
        .content()
        .iter()
        .find(|cell| cell.symbol() == "你")
        .unwrap();
    assert_eq!(highlighted.style().fg, Some(theme.warning));
}

#[test]
fn mention_popup_renders_in_a_narrow_terminal() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.mention.candidates = vec![orca_runtime::mentions::MentionCandidate::from_file_match(
        &orca_file_search::SearchMatch {
            root: std::path::PathBuf::from("/workspace"),
            path: "src/a-very-long-file-name.rs".to_string(),
            kind: orca_file_search::MatchKind::File,
            score: 1,
            indices: Vec::new(),
        },
    )];
    state.mention.phase = Some(SearchPhase::Scanning);
    state.mention.progress.scanned_paths = 10;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(12, 5))
        .expect("test backend");

    terminal
        .draw(|frame| {
            render_mention_candidates(
                frame,
                frame.area(),
                Rect::new(0, 4, 12, 1),
                &state,
                &theme,
            );
        })
        .expect("draw");

    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("Mentions"));
}

#[test]
fn cached_frames_do_not_scan_offscreen_tool_outputs_for_image_markers() {
    let theme = Theme::named(ThemeName::Dark);
    let tool = ChatMessage::ToolCall {
        id: "computer-image".into(),
        name: "computer".into(),
        target: Some("com.apple.Safari".into()),
        status: "completed".into(),
        output: Some(format!("{}[1 image attached]", "element\n".repeat(256))),
        diff: None,
        kind: None,
        memory_heading: None,
        expanded: false,
    };
    let mut state = test_state();
    state.push_message(ChatMessage::Assistant("older\n".repeat(20)));
    state.push_message(tool.clone());
    state.push_message(ChatMessage::Assistant("newer\n".repeat(20)));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 6))
        .expect("test backend");

    for follow_tail in [true, false] {
        state.viewport.auto_scroll = follow_tail;
        state.viewport.scroll_offset = 0;
        // Warm the real render cache before measuring the per-frame hit-area scan.
        terminal
            .draw(|frame| render_live_messages(frame, frame.area(), &mut state, &theme))
            .expect("warm frame");
        TOOL_IMAGE_MARKER_CHECKS.with(|checks| checks.set(0));
        terminal
            .draw(|frame| render_live_messages(frame, frame.area(), &mut state, &theme))
            .expect("cached frame");

        let range = state.transcript.render_cache.message_row_range(1).unwrap();
        let visible_start = state.viewport.viewport_base_row;
        let visible_end = visible_start + state.viewport.visible_height;
        assert!(range.end <= visible_start || range.start >= visible_end);
        assert!(state.image_hit_areas.is_empty());
        assert_eq!(
            TOOL_IMAGE_MARKER_CHECKS.with(std::cell::Cell::get),
            0,
            "an offscreen tool output must not be scanned on a cached frame"
        );
    }

    // The same folded output still exposes its image marker when visible.
    let mut visible = test_state();
    visible.push_message(tool);
    terminal
        .draw(|frame| render_live_messages(frame, frame.area(), &mut visible, &theme))
        .expect("visible frame");
    let hit = visible
        .image_hit_areas
        .first()
        .expect("image marker hit area");
    assert!(matches!(
        &hit.target,
        crate::image_preview::ImageHitTarget::ToolResult { call_id }
            if call_id == "computer-image"
    ));
    assert!(terminal.backend().buffer()[(hit.rect.x + 6, hit.rect.y)].symbol() == "[");
}

#[test]
fn live_pane_honours_scroll_offset_when_content_overflows() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    let body = (0..50)
        .map(|i| format!("L{i}"))
        .collect::<Vec<_>>()
        .join("\n");

    // Auto-scroll on: the pane pins to the bottom and shows the last lines.
    let mut auto = test_state();
    auto.transcript
        .messages
        .push(ChatMessage::Assistant(body.clone()));
    auto.viewport.auto_scroll = true;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(20, 6))
        .expect("test backend");
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_live_messages(frame, area, &mut auto, &theme);
        })
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("L49"), "auto-scroll should show the tail");
    assert!(
        !rendered.contains("L0 "),
        "auto-scroll should not show the very first line"
    );

    // Scrolled to the top: the pane shows the earliest lines instead of the tail.
    let mut scrolled = test_state();
    scrolled
        .transcript
        .messages
        .push(ChatMessage::Assistant(body));
    scrolled.viewport.auto_scroll = false;
    scrolled.viewport.scroll_offset = 0;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(20, 6))
        .expect("test backend");
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_live_messages(frame, area, &mut scrolled, &theme);
        })
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(
        rendered.contains("L0"),
        "scroll-to-top should show the first line"
    );
    assert!(
        !rendered.contains("L49"),
        "scroll-to-top should not show the tail"
    );
}

#[test]
fn live_pane_auto_scrolls_cjk_content_to_the_tail() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let body = (0..24)
        .map(|i| format!("第{i}行中文内容，用来测试首问长答案是否能正确顶到底部"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut state = test_state();
    state.transcript.messages.push(ChatMessage::Assistant(body));
    state.viewport.auto_scroll = true;

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(24, 8))
        .expect("test backend");
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_live_messages(frame, area, &mut state, &theme);
        })
        .expect("draw");

    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(
        rendered.contains("第23行"),
        "auto-scroll should pin the tail of long CJK content"
    );
}

#[test]
fn completed_turn_auto_scrolls_markdown_table_tail_above_composer() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let diff = (0..96)
        .map(|_| {
            "+ .hero .meta-row { margin-top: 28px; display: flex; justify-content: center; gap: 32px; flex-wrap: wrap; font-size: 14px; opacity: 0.8; }"
        })
        .collect::<Vec<_>>()
        .join("\n");
    let answer =
        r#"报告已生成，保存在 `tavily-research-report.html`。下面是这份报告覆盖的核心内容概要：

📋 报告结构 (10 大章节)

| 章节 | 要点 |
| --- | --- |
| 一、公司概览 | 2024 年成立于以色列，CEO Rotem Weiss，定位 "AI Agent 的 Google" |
| 二、发展历程 | 成立 → 2025 年 17x 增长 → $25M Series A → 2026.02 被 Nebius $2.75 亿收购 |
| 三、核心产品与技术 | Search/Extract/Crawl/Research/MCP 五大 API，GAIA Benchmark SOTA |
| 四、定价模型 | Free (1K/月) → Developer ($20) → Pro ($150) → Enterprise 定制 |
| 五、竞争格局 | 与 Exa、Brave、Serper、Perplexity 的 8 维度横向对比 |
| 六、Nebius 收购分析 | $275M-$400M 交易，战略意义：补全 AI 云平台搜索能力 |
| 七、应用场景 | 编码助手/RAG/市场调研/新闻监控/学术文献 六大场景 |
| 八、关键洞察 | 成功原因 + 风险挑战 + 未来趋势判断 |
| 九、开发者资源 | SDK、MCP、LangChain、文档等速查链接 |
| 十、总结 | Agentic Search 正在成为 AI 基础设施标配 |

你可以直接在浏览器中打开 `tavily-research-report.html`
查看完整的可视化报告，支持响应式布局，手机和桌面均可阅读。"#
            .to_string();

    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    for (width, height) in [
        (90, 24),
        (120, 32),
        (150, 42),
        (180, 52),
        (180, 63),
        (200, 70),
    ] {
        let mut state = test_state();
        state.status = AppStatus::Idle;
        state.viewport.auto_scroll = true;
        state.transcript.messages.push(ChatMessage::ToolCall {
            id: "tool-1".to_string(),
            name: "edit".to_string(),
            target: Some("site/styles.css".to_string()),
            status: "completed".to_string(),
            output: None,
            diff: Some(diff.clone()),
            kind: None,
            memory_heading: None,
            expanded: false,
        });
        state.transcript.messages.push(ChatMessage::Reasoning {
            text: "The HTML report has been created. Let me verify it and provide a summary to the user."
                .to_string(),
            expanded: false,
        });
        state
            .transcript
            .messages
            .push(ChatMessage::Assistant(answer.clone()));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
                .expect("test backend");

        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .expect("draw");
        let rendered = format!("{:?}", terminal.backend().buffer());

        assert!(
            rendered.contains("支持响应式布局"),
            "completed answer tail should be visible immediately at {width}x{height}, not only after the next prompt"
        );

        // Pin the composer's own rows rather than checking for "─" anywhere on
        // screen: every rounded panel border also draws that glyph, so a bare
        // substring check can pass even if the composer itself were squeezed off.
        let input = state
            .viewport
            .input_area
            .unwrap_or_else(|| panic!("composer area at {width}x{height}"));
        let buffer = terminal.backend().buffer();
        let composer_row = |y: u16| -> String {
            (0..input.width)
                .map(|x| buffer[(input.x + x, y)].symbol().to_string())
                .collect()
        };
        assert_eq!(
            composer_row(input.y),
            "─".repeat(input.width as usize),
            "composer top rule should remain pinned below the transcript at {width}x{height}"
        );
        assert_eq!(
            composer_row(input.y + input.height - 1),
            "─".repeat(input.width as usize),
            "composer bottom rule should remain pinned below the transcript at {width}x{height}"
        );
        assert!(
            composer_row(input.y + 1).starts_with(" › "),
            "composer prompt should remain pinned below the transcript at {width}x{height}"
        );
    }
}

#[test]
fn context_cell_is_hidden_until_a_budget_is_known() {
    let state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    // limit_tokens == 0 means no turn has reported a budget yet.
    assert_eq!(context_cell(&state, &theme).content.as_ref(), "");
}

#[test]
fn context_cell_starts_empty_when_nothing_is_used() {
    let mut state = test_state();
    set_surface_context(&mut state, 0, 1_000_000);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let cell = context_cell(&state, &theme);

    assert_eq!(cell.content.as_ref(), " · ctx ○ 0%");
    assert_eq!(cell.style.fg, Some(theme.success));
}

#[test]
fn context_cell_shows_consumed_percentage_with_a_matching_ring() {
    let mut state = test_state();
    set_surface_context(&mut state, 250, 1_000);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let cell = context_cell(&state, &theme);
    // A quarter of the compaction line is consumed: the ring and the
    // number say the same thing, so neither can be read backwards.
    assert_eq!(cell.content.as_ref(), " · ctx ◔ 25%");
    assert_eq!(cell.style.fg, Some(theme.success));
}

#[test]
fn context_cell_clamps_used_at_full_window() {
    let mut state = test_state();
    set_surface_context(&mut state, 1_200, 1_000);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let cell = context_cell(&state, &theme);
    assert_eq!(cell.content.as_ref(), " · ctx ● 100%");
    assert_eq!(cell.style.fg, Some(theme.error));
}

#[test]
fn context_ring_rounds_to_the_nearest_quarter() {
    assert_eq!(context_ring(0), "○");
    assert_eq!(context_ring(12), "○");
    assert_eq!(context_ring(13), "◔");
    assert_eq!(context_ring(37), "◔");
    assert_eq!(context_ring(38), "◑");
    assert_eq!(context_ring(62), "◑");
    assert_eq!(context_ring(63), "◕");
    assert_eq!(context_ring(87), "◕");
    assert_eq!(context_ring(88), "●");
    assert_eq!(context_ring(100), "●");
}

#[test]
fn context_cell_warns_then_errors_as_consumed_context_grows() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    let mut plenty = test_state();
    set_surface_context(&mut plenty, 100, 1_000);
    assert_eq!(context_cell(&plenty, &theme).style.fg, Some(theme.success));

    let mut warn = test_state();
    set_surface_context(&mut warn, 700, 1_000);
    assert_eq!(context_cell(&warn, &theme).style.fg, Some(theme.warning));

    let mut danger = test_state();
    set_surface_context(&mut danger, 900, 1_000);
    assert_eq!(context_cell(&danger, &theme).style.fg, Some(theme.error));
}

#[test]
fn approval_modes_use_distinct_semantic_colors() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    assert_eq!(
        approval_mode_color(ApprovalMode::Suggest, &theme),
        theme.border
    );
    assert_eq!(
        approval_mode_color(ApprovalMode::AutoEdit, &theme),
        theme.approval
    );
    assert_eq!(
        approval_mode_color(ApprovalMode::FullAuto, &theme),
        theme.error
    );
    assert_eq!(
        approval_mode_color(ApprovalMode::Plan, &theme),
        theme.plan_mode
    );

    let colors = [theme.border, theme.approval, theme.error, theme.plan_mode];
    for (index, color) in colors.iter().enumerate() {
        assert!(!colors[..index].contains(color));
    }
}

fn status_text(state: &AppState, width: usize) -> String {
    status_line(state, &Theme::named(ThemeName::Dark), width)
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

#[test]
fn a_cancel_during_backoff_clears_the_retry_status() {
    let mut state = test_state();
    let retry = orca_core::provider_types::ProviderRetry {
        attempt: 1,
        max_attempts: 5,
        delay_ms: 1_500,
        kind: orca_core::provider_types::ProviderErrorKind::Server,
        reason: "provider is busy".into(),
    };
    state.update(crate::protocol::TuiEvent::ProviderRetry(Some(
        retry.clone(),
    )));
    assert!(
        status_text(&state, 120).contains("Retrying in 2s (attempt 1 of 5): provider is busy")
    );
    state.update(crate::protocol::TuiEvent::ProviderRetry(None));
    assert!(!status_text(&state, 120).contains("Retrying"));
    state.update(crate::protocol::TuiEvent::ProviderRetry(Some(retry)));
    state.update(crate::protocol::TuiEvent::SessionCompleted {
        status: "cancelled".into(),
    });
    assert!(!status_text(&state, 120).contains("Retrying"));
}

#[test]
fn workflow_retry_display_survives_launch_and_other_operations_finishing() {
    use orca_core::provider_types::{ProviderErrorKind, ProviderRetry};
    use orca_runtime::surface::SurfaceOperationId;
    let mut state = test_state();
    let first = SurfaceOperationId::try_from_bytes(*uuid::Uuid::now_v7().as_bytes()).unwrap();
    let second = SurfaceOperationId::try_from_bytes(*uuid::Uuid::now_v7().as_bytes()).unwrap();
    let retry = |reason: &str| ProviderRetry {
        attempt: 1,
        max_attempts: 5,
        delay_ms: 1000,
        kind: ProviderErrorKind::Server,
        reason: reason.to_owned(),
    };
    let workflow =
        |id: &SurfaceOperationId, retry| crate::protocol::TuiEvent::WorkflowProviderRetry {
            operation_id: id.clone(),
            retry,
        };
    state.update(workflow(&first, Some(retry("first workflow"))));
    state.update(crate::protocol::TuiEvent::SessionCompleted {
        status: "success".into(),
    });
    assert!(status_text(&state, 120).contains("first workflow"));
    state.update(workflow(&second, Some(retry("second workflow"))));
    state.update(crate::protocol::TuiEvent::ProviderRetry(Some(retry(
        "foreground",
    ))));
    state.update(workflow(&second, None));
    assert!(status_text(&state, 120).contains("foreground"));
    state.update(crate::protocol::TuiEvent::ProviderRetry(None));
    assert!(status_text(&state, 120).contains("first workflow"));
    state.update(workflow(&first, None));
    assert!(!status_text(&state, 120).contains("Retrying"));
}

#[test]
fn auto_displays_as_flash_and_explicit_models_pass_through() {
    assert_eq!(displayed_model_name("auto"), "deepseek-flash");
    assert_eq!(displayed_model_name("deepseek-v4-pro"), "deepseek-v4-pro");
}

#[test]
fn status_line_has_mode_chip_left_and_model_usage_right() {
    let mut state = test_state();
    state.approval_mode = ApprovalMode::AutoEdit;
    state.reasoning_effort = orca_core::config::ReasoningEffort::Max;
    state.model_name = "auto".to_string();
    let text = status_text(&state, 120);
    assert!(text.starts_with(" ⇧Tab auto-edit"), "{text}");
    assert!(text.trim_end().ends_with("? help"), "{text}");
    assert!(text.contains("deepseek-flash · max"), "{text}");
    assert!(!text.contains("F1"), "{text}");
    let line = status_line(&state, &Theme::named(ThemeName::Dark), 120);
    assert_eq!(
        line.spans[1].style.fg,
        Some(Theme::named(ThemeName::Dark).approval)
    );
}

#[test]
fn status_line_keeps_values_without_shortcut_labels_for_surface_layers() {
    let mut state = test_state();
    state.approval_mode = ApprovalMode::AutoEdit;
    crate::command_surface::open_surface(
        &mut state,
        crate::command_surface::SurfaceKind::Sessions,
        0,
        "",
        crate::command_surface::SurfaceData::Fixture(vec![]),
    );
    let surface = status_text(&state, 120);
    assert!(surface.contains("auto-edit"), "{surface}");
    assert!(!surface.contains("⇧Tab"), "{surface}");
    assert!(!surface.contains("? help"), "{surface}");

    state.command_surface = None;
    state.confirm = Some(crate::command_surface::ConfirmRequest {
        title: "Confirm".into(),
        body: vec![],
        confirm_label: "Continue".into(),
        action: crate::protocol::UserAction::GoalShow.into(),
    });
    let confirmation = status_text(&state, 120);
    assert!(confirmation.contains("auto-edit"), "{confirmation}");
    assert!(!confirmation.contains("⇧Tab"), "{confirmation}");
    assert!(!confirmation.contains("? help"), "{confirmation}");
}

#[test]
fn status_line_drops_workspace_before_mode_and_model_when_narrow() {
    let mut state = test_state();
    state.cwd = "/Users/someone/very/long/project/path/that/keeps/going".to_string();
    let wide = status_text(&state, 140);
    assert!(wide.contains("very/long"), "{wide}");
    let narrow = status_text(&state, 60);
    assert!(narrow.starts_with(" ⇧Tab"), "{narrow}");
    assert!(narrow.contains("? help"), "{narrow}");
    assert!(!narrow.contains("very/long"), "{narrow}");
}

#[test]
fn status_line_shows_vim_mode_label_next_to_the_chip() {
    let mut state = test_state();
    state.approval_mode = ApprovalMode::Suggest;
    state.vim_mode_label = Some("NORMAL");
    let text = status_text(&state, 120);
    assert!(text.contains("⇧Tab suggest  NORMAL"), "{text}");
}

#[test]
fn status_line_renders_each_approval_mode_in_its_semantic_color() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    for mode in [
        ApprovalMode::Suggest,
        ApprovalMode::AutoEdit,
        ApprovalMode::FullAuto,
        ApprovalMode::Plan,
    ] {
        let mut state = test_state();
        state.approval_mode = mode;
        let line = status_line(&state, &theme, 180);
        // spans[0] is the leading gutter space, spans[1] is the mode chip.
        assert_eq!(
            line.spans[1].content.as_ref(),
            format!("⇧Tab {}", mode.as_str()),
            "wrong chip text for {}",
            mode.as_str()
        );
        assert_eq!(
            line.spans[1].style.fg,
            Some(approval_mode_color(mode, &theme)),
            "wrong status color for {}",
            mode.as_str()
        );
    }
}

#[test]
fn workspace_status_spans_keep_full_then_compact_cwd_with_git() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.cwd = "~/Documents/GitHub/blade-deepseek".to_string();
    state.workspace_git = Some(GitIdentity::Branch("feature/footer".to_string()));

    assert_eq!(
        workspace_status_spans(&state, &theme, 80)
            .into_iter()
            .map(|span| span.content.into_owned())
            .collect::<String>(),
        "~/Documents/GitHub/blade-deepseek · git:feature/footer"
    );
    assert_eq!(
        workspace_status_spans(&state, &theme, 46)
            .into_iter()
            .map(|span| span.content.into_owned())
            .collect::<String>(),
        "~/…/blade-deepseek · git:feature/footer"
    );
}

#[test]
fn workspace_status_spans_drop_git_before_cwd_and_bound_unicode() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.cwd = "~/项目/👍🏽-workspace".to_string();
    state.workspace_git = Some(GitIdentity::Branch(
        "feature/a-branch-too-wide-for-the-cell".to_string(),
    ));

    let text = workspace_status_spans(&state, &theme, 18)
        .into_iter()
        .map(|span| span.content.into_owned())
        .collect::<String>();
    assert!(!text.is_empty(), "cwd should still be shown without git");
    assert!(!text.contains("git:"));
    assert!(UnicodeWidthStr::width(text.as_str()) <= 18);
    assert_eq!(text.contains('👍'), text.contains('🏽'));
}

#[test]
fn workspace_status_spans_label_detached_head() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.cwd = "/repo".to_string();
    state.workspace_git = Some(GitIdentity::Detached("5bbb60aa".to_string()));

    assert!(
        workspace_status_spans(&state, &theme, 40)
            .into_iter()
            .map(|span| span.content.into_owned())
            .collect::<String>()
            .contains("git:@5bbb60aa")
    );
}

#[test]
fn status_line_prioritizes_context_workspace_then_usage_and_shortcuts() {
    let mut state = test_state();
    set_surface_metrics(
        &mut state,
        250,
        1_000,
        orca_core::cost_types::UsageTotals {
            input_tokens: 8_000,
            output_tokens: 664,
            cache_tokens: 0,
            estimated_cost_usd: 0.003852,
            service: Default::default(),
        },
    );
    state.cwd = "~/Documents/GitHub/blade-deepseek".to_string();
    state.workspace_git = Some(GitIdentity::Branch("feature/footer".to_string()));
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    let wide = status_line(&state, &theme, 180).to_string();
    assert!(wide.contains("ctx ◔ 25%"));
    assert!(wide.contains("~/Documents/GitHub/blade-deepseek"));
    assert!(wide.contains("git:feature/footer"));
    assert!(wide.contains("8.7k"));
    assert!(wide.contains("? help"));

    // The workspace cell loses its git segment before the right zone
    // gives up anything: context and usage both survive.
    let medium = status_line(&state, &theme, 92).to_string();
    assert!(medium.contains("ctx ◔ 25%"));
    assert!(medium.contains("blade-deepseek"), "{medium}");
    assert!(!medium.contains("git:"));
    assert!(medium.contains("8.7k"));
    assert!(medium.contains("? help"));

    // Narrower still: usage (tokens/cost) is the first thing dropped from
    // the right zone; context survives a while longer.
    let narrow = status_line(&state, &theme, 60).to_string();
    assert!(narrow.contains("auto-edit"));
    assert!(narrow.contains("ctx ◔ 25%"));
    assert!(!narrow.contains("8.7k"));
    assert!(!narrow.contains("git:"));
    assert!(narrow.contains("? help"));

    // Narrower still: the model · effort cell truncates (ending in `…`)
    // rather than disappearing, and context keeps showing in full.
    let narrower = status_line(&state, &theme, 48).to_string();
    assert!(narrower.contains("auto-edit"));
    assert!(narrower.contains("ctx ◔ 25%"));
    assert!(!narrower.contains("8.7k"));
    assert!(!narrower.contains("git:"));
    assert!(narrower.contains('…'), "{narrower}");
    assert!(narrower.contains("? help"));

    // Narrowest: the context cell and the help hint are gone, but the
    // mode chip and a truncated model — the session's identity — remain.
    let narrowest = status_line(&state, &theme, 32).to_string();
    assert!(narrowest.contains("auto-edit"));
    assert!(!narrowest.contains("ctx"));
    assert!(!narrowest.contains("git:"));
    assert!(!narrowest.contains("blade-deepseek"));
    assert!(!narrowest.contains("? help"), "{narrowest}");
    assert!(narrowest.contains('…'), "{narrowest}");
    assert!(
        UnicodeWidthStr::width(narrowest.as_str()) <= 32,
        "{narrowest}"
    );
}

#[test]
fn status_line_keeps_the_model_before_the_help_hint_when_cramped() {
    let mut state = test_state();
    state.model_name = "deepseek-v4-pro".to_string();
    state.approval_mode = ApprovalMode::FullAuto;
    set_surface_context(&mut state, 250, 1_000);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    // At 40 cells the model and the hint both still fit beside the mode
    // chip: only the context meter is gone.
    let wide = status_line(&state, &theme, 40).to_string();
    assert!(wide.contains("full-auto"), "{wide}");
    assert!(wide.contains('…'), "{wide}");
    assert!(!wide.contains("ctx"), "{wide}");
    assert!(wide.contains("? help"), "{wide}");

    // Cramped below that, identity outranks the hint: a truncated model
    // replaces `? help` instead of vanishing.
    let crammed = status_line(&state, &theme, 30).to_string();
    assert!(crammed.contains("full-auto"), "{crammed}");
    assert!(crammed.contains('…'), "{crammed}");
    assert!(!crammed.contains("? help"), "{crammed}");
    assert!(UnicodeWidthStr::width(crammed.as_str()) <= 30, "{crammed}");
}

#[test]
fn equal_revision_surface_sync_keeps_committed_context_in_footer() {
    let mut state = test_state();
    let snapshot = SurfaceProjectionState {
        cursor: crate::surface_projection::test_surface_cursor(1),
        session_id: Some("goal-session".to_string()),
        title: "Goal session".to_string(),
        usage_revision: 1,
        usage: orca_core::cost_types::UsageTotals::default(),
        context_revision: 1,
        context_used_tokens: 393_527,
        context_limit_tokens: 1_000_000,
        workflow_tasks: Vec::new(),
        current_goal: None,
        foreground_operation_id: None,
        recoverable_operation_id: None,
        goal_presentation: None,
        session_presentation: None,
        mcp_catalog: Default::default(),
    };
    state.update(TuiEvent::SurfaceProjectionSynced(Box::new(
        snapshot.clone(),
    )));
    // A later operation batch carries the same committed context snapshot.
    state.update(TuiEvent::SurfaceProjectionSynced(Box::new(snapshot)));

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    assert!(
        status_line(&state, &theme, 100)
            .to_string()
            .contains("ctx ◑ 39%")
    );
}

#[test]
fn status_line_reserves_known_context_before_truncating_a_long_model() {
    // Context is protected ahead of the model/effort cell: a known `ctx
    // N%` keeps showing even when the model name is too long to fit, and
    // the model cell truncates (ending in `…`) rather than vanishing.
    let mut state = test_state();
    state.model_name = "a-very-long-model-name-that-would-fill-the-footer".to_string();
    set_surface_context(&mut state, 250, 1_000);
    state.cwd = "~/workspace".to_string();
    state.workspace_git = Some(GitIdentity::Branch("main".to_string()));
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    let narrow = status_line(&state, &theme, 48).to_string();
    assert!(narrow.contains("auto-edit"));
    assert!(narrow.contains("ctx ◔ 25%"), "{narrow}");
    assert!(
        narrow.contains('…'),
        "an oversized model cell should truncate, not vanish: {narrow}"
    );
    assert!(!narrow.contains("a-very-long-model-name-that-would-fill-the-footer"));
    assert!(!narrow.contains("~/workspace"));
    assert!(!narrow.contains("git:main"));
    assert!(narrow.contains("? help"));
    assert!(UnicodeWidthStr::width(narrow.as_str()) <= 48);

    let wide = status_line(&state, &theme, 124).to_string();
    assert!(wide.contains("auto-edit"));
    assert!(wide.contains("a-very-long-model-name-that-would-fill-the-footer · max"));
    assert!(wide.contains("ctx ◔ 25%"));
    assert!(wide.contains("~/workspace"), "{wide}");
    assert!(wide.contains("git:main"));
    assert!(wide.contains("? help"));
    assert!(UnicodeWidthStr::width(wide.as_str()) <= 124);
}

#[test]
fn status_line_is_pure_and_deterministic_for_captured_workspace_state() {
    let mut state = test_state();
    state.cwd = "~/repo".to_string();
    state.workspace_git = Some(GitIdentity::Branch("main".to_string()));
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    let first = status_line(&state, &theme, 120);
    let second = status_line(&state, &theme, 120);
    assert_eq!(first, second);
}

#[test]
fn responsive_status_line_keeps_mode_and_context_before_optional_metadata() {
    let mut state = test_state();
    set_surface_metrics(
        &mut state,
        250,
        1_000,
        orca_core::cost_types::UsageTotals {
            input_tokens: 8_000,
            output_tokens: 664,
            cache_tokens: 0,
            estimated_cost_usd: 0.003852,
            service: Default::default(),
        },
    );
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    // Usage (tokens/cost) is the first thing the right zone drops; the
    // mode chip, context and the help hint all survive at this width.
    let narrow = status_line(&state, &theme, 60).to_string();
    assert!(narrow.contains("auto-edit"));
    assert!(narrow.contains("ctx ◔ 25%"));
    assert!(!narrow.contains("8.7k"));
    assert!(narrow.contains("? help"));

    let wide = status_line(&state, &theme, 180).to_string();
    // Token counts humanize (8664 → 8.7k) and sub-cent costs keep 4 decimals.
    assert!(wide.contains("8.7k"));
    assert!(wide.contains("$0.0039"));
    // Drag-to-copy is native now; the old shift+drag hint is gone.
    assert!(!wide.contains("shift+drag"));
    assert!(wide.contains("? help"));
}

#[test]
fn status_line_hides_usage_until_tokens_accumulate() {
    let state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    let text = status_line(&state, &theme, 180).to_string();
    // A fresh session has neither a known context budget nor usage yet.
    assert!(!text.contains("ctx"));
    assert!(!text.contains('$'));
    assert!(text.contains("? help"));
}

#[test]
fn token_and_cost_formatting_scale_with_magnitude() {
    assert_eq!(format_token_count(950), "950");
    assert_eq!(format_token_count(8_664), "8.7k");
    assert_eq!(format_token_count(1_250_000), "1.2M");
    assert_eq!(format_cost(0.003852), "$0.0039");
    assert_eq!(format_cost(1.25), "$1.25");
}

#[test]
fn jump_pill_appears_when_scrolled_up_and_leaves_with_follow() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut state = test_state();
    for index in 0..80 {
        state.transcript.messages.push(ChatMessage::System {
            text: format!("line {index}"),
            expanded: false,
        });
    }
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(92, 24))
        .expect("test backend");
    let mut draw = |state: &mut AppState| {
        terminal
            .draw(|frame| render(frame, state, &textarea, &theme))
            .expect("draw");
        format!("{:?}", terminal.backend().buffer())
    };

    // Following the tail: no pill.
    let following = draw(&mut state);
    assert!(!following.contains("Jump to bottom"));
    assert_eq!(state.viewport.jump_to_bottom_area, None);

    // Scrolled up: the pill appears and registers its click target.
    state.scroll_up(10);
    let scrolled = draw(&mut state);
    assert!(scrolled.contains("Jump to bottom (click) ↓"));
    assert!(state.viewport.jump_to_bottom_area.is_some());

    // Messages landing while detached turn it into an unread counter.
    state.push_message(ChatMessage::System {
        text: "late one".to_string(),
        expanded: false,
    });
    let one = draw(&mut state);
    assert!(one.contains("1 new message (click) ↓"));
    state.push_message(ChatMessage::System {
        text: "late two".to_string(),
        expanded: false,
    });
    let two = draw(&mut state);
    assert!(two.contains("2 new messages (click) ↓"));

    // Back at the bottom: gone again, count cleared for the next detach.
    state.scroll_to_bottom();
    let back = draw(&mut state);
    assert!(!back.contains("Jump to bottom"));
    assert!(!back.contains("new message"));
    assert_eq!(state.viewport.jump_to_bottom_area, None);
    assert_eq!(state.viewport.unseen_messages, 0);

    // Messages arriving while FOLLOWING never count as unread.
    state.push_message(ChatMessage::System {
        text: "seen".to_string(),
        expanded: false,
    });
    assert_eq!(state.viewport.unseen_messages, 0);
    state.scroll_up(10);
    let detached_again = draw(&mut state);
    assert!(detached_again.contains("Jump to bottom (click) ↓"));
}

#[test]
fn monochrome_jump_pill_reverses_completed_buffer_cells() {
    let theme = monochrome_theme();
    let textarea = TextArea::default();
    let mut state = test_state();
    for index in 0..80 {
        state.transcript.messages.push(ChatMessage::System {
            text: format!("line {index}"),
            expanded: false,
        });
    }
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(92, 24))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    state.scroll_up(10);
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    let pill = state.viewport.jump_to_bottom_area.expect("jump pill area");
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(pill.x + 1, pill.y)].symbol(), "J");
    assert!(
        buffer[(pill.x + 1, pill.y)]
            .modifier
            .contains(Modifier::REVERSED)
    );
}

#[test]
fn jump_to_bottom_pill_sits_on_the_composer_rule_when_scrolled_up() {
    let mut state = test_state();
    for index in 0..40 {
        state.push_message(ChatMessage::Assistant(format!(
            "{} line {index}",
            "x".repeat(70)
        )));
    }
    state.viewport.auto_scroll = false;
    state.viewport.scroll_offset = 0;
    let theme = Theme::named(ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    let pill = state.viewport.jump_to_bottom_area.expect("pill");
    let input_area = state.viewport.input_area.expect("composer area");
    assert_eq!(
        pill.y, input_area.y,
        "pill should sit on the composer's top rule"
    );

    let buffer = terminal.backend().buffer();
    let pill_row: String = (pill.x..pill.x + pill.width)
        .map(|x| buffer[(x, pill.y)].symbol().to_string())
        .collect();
    assert!(pill_row.contains("Jump to bottom"), "{pill_row:?}");

    let transcript_area = state.viewport.transcript_area.expect("transcript area");
    let last_transcript_row = transcript_area.y + transcript_area.height - 1;
    let transcript_row: String = (0..80)
        .map(|x| buffer[(x, last_transcript_row)].symbol().to_string())
        .collect();
    assert!(
        !transcript_row.trim().is_empty(),
        "transcript's last row should still show transcript text: {transcript_row:?}"
    );
    assert!(
        !transcript_row.contains("Jump to bottom"),
        "pill must not be drawn over the transcript: {transcript_row:?}"
    );
}

#[test]
fn jump_to_bottom_pill_falls_back_below_the_transcript_when_the_composer_is_hidden() {
    let mut state = test_state();
    for index in 0..40 {
        state.push_message(ChatMessage::Assistant(format!(
            "{} line {index}",
            "x".repeat(70)
        )));
    }
    state.viewport.auto_scroll = false;
    state.viewport.scroll_offset = 0;
    // The approval dialog now renders inline in the composer slot and
    // sets `input_area` like the composer itself does (the pill then
    // docks on its top rule, covered by
    // `jump_to_bottom_pill_sits_on_the_composer_rule_when_scrolled_up`'s
    // sibling behavior), so it no longer exercises the "no input region
    // at all" fallback this test pins. `plan_approval_dialog` still
    // does: it is the one remaining state `input_region` maps to
    // `InputRegion::Hidden`, leaving `input_area` unset.
    state.plan_approval_dialog = Some(PlanApprovalDialog {
        plan: "# Plan\n1. Inspect\n2. Implement".to_string(),
        selected: 0,
    });

    let theme = Theme::named(ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    assert!(
        state.viewport.input_area.is_none(),
        "composer should be hidden behind the plan approval dialog"
    );
    let pill = state.viewport.jump_to_bottom_area.expect("pill");
    let transcript_area = state.viewport.transcript_area.expect("transcript area");
    assert!(
        pill.x >= transcript_area.x
            && pill.y >= transcript_area.y
            && pill.x + pill.width <= transcript_area.x + transcript_area.width
            && pill.y + pill.height <= transcript_area.y + transcript_area.height,
        "pill {pill:?} should fall back inside the transcript area {transcript_area:?} \
             when the composer is hidden"
    );
}

#[test]
fn monochrome_selection_reverses_completed_transcript_buffer_cells() {
    let theme = monochrome_theme();
    let textarea = TextArea::default();
    let mut state = test_state();
    state.push_message(ChatMessage::System {
        text: "abc".to_string(),
        expanded: false,
    });
    let pos = crate::selection::SelectionPos { row: 0, col: 0 };
    state.viewport.selection = Some(crate::selection::TranscriptSelection::begin(pos));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 8))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    // Column 0 is now the role gutter's leading space (`GUTTER_CONTINUATION`),
    // not the message text itself; the assertion cares about reversal being
    // applied to the selected cell and not its neighbor, not which glyph sits
    // there.
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(0, 0)].symbol(), " ");
    assert!(buffer[(0, 0)].modifier.contains(Modifier::REVERSED));
    assert!(!buffer[(1, 0)].modifier.contains(Modifier::REVERSED));
}

#[test]
fn copy_notice_overlays_input_border_and_expires() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let vim = crate::vim::VimState::new(false);
    let textarea = crate::composer_textarea::make_textarea(&vim, &theme);
    let mut state = test_state();
    let staged_at = std::time::Instant::now();
    state.stage_clipboard_copy("hello".to_string(), staged_at);
    assert_eq!(
        state.viewport.pending_clipboard_copy.as_deref(),
        Some("hello")
    );

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(92, 24))
        .expect("test backend");
    let mut draw = |state: &mut AppState| {
        terminal
            .draw(|frame| render(frame, state, &textarea, &theme))
            .expect("draw");
        format!("{:?}", terminal.backend().buffer())
    };

    // Fresh: the notice overlays the input box's top border, on the right.
    let fresh = draw(&mut state);
    assert!(fresh.contains("copied 5 chars to clipboard"));

    // Status line never carries the notice anymore.
    assert!(
        !status_line(&state, &theme, 120)
            .to_string()
            .contains("copied")
    );

    // Expired: gone again.
    state.viewport.copy_notice = state.viewport.copy_notice.take().map(|mut notice| {
        notice.at = staged_at
            .checked_sub(crate::types::AppState::COPY_NOTICE_TTL)
            .expect("test instant");
        notice
    });
    let expired = draw(&mut state);
    assert!(!expired.contains("copied"));

    // Oversized for OSC 52: the notice admits only the local clipboard
    // saw it instead of overclaiming a remote copy.
    state.stage_clipboard_copy(
        "x".repeat(crate::clipboard::OSC52_MAX_TEXT_BYTES + 1),
        staged_at,
    );
    let degraded = draw(&mut state);
    assert!(degraded.contains("(local clipboard only)"));
}

#[test]
fn welcome_notices_move_into_the_transcript_in_order() {
    let mut state = test_state();
    state.push_action_receipt("Model changed.");
    state.update(TuiEvent::Notice(
        "Stopped 1 run of a recurring task.".into(),
    ));
    let welcome = frame_string(&mut state, 100, 40);
    let rows: Vec<_> = welcome.lines().map(str::trim).collect();
    let keys = rows
        .iter()
        .position(|row| row.starts_with("? keys"))
        .unwrap();
    assert_eq!(rows[keys + 1], "");
    assert_eq!(rows[keys + 2], "ℹ Model changed.");
    assert_eq!(rows[keys + 3], "ℹ Stopped 1 run of a recurring task.");

    state.push_message(ChatMessage::User("First prompt".into()));
    let transcript = frame_string(&mut state, 100, 40);
    assert!(!transcript.contains("Risso  v"), "{transcript}");
    let first = transcript.find("ℹ Model changed.").unwrap();
    let second = transcript.find("ℹ Stopped 1 run").unwrap();
    assert!(first < second && second < transcript.find("First prompt").unwrap());
}

#[test]
fn overflowing_welcome_notices_keep_the_title_in_view_and_can_be_scrolled() {
    let mut state = test_state();
    for n in 1..=12 {
        state.push_action_receipt(&format!("Early notice {n}"));
    }

    let frame = frame_string(&mut state, 80, 12);
    assert!(frame.contains("Risso  v0.0.0"), "{frame}");
    assert!(frame.contains("ℹ Early notice 1"), "{frame}");
    assert!(!frame.contains("ℹ Early notice 12"), "{frame}");

    state.scroll_to_bottom();
    let frame = frame_string(&mut state, 80, 12);
    assert!(frame.contains("ℹ Early notice 12"), "{frame}");
}

#[test]
fn restored_history_is_rendered_after_early_notices_without_the_welcome() {
    let mut state = test_state();
    state.push_action_receipt("Early notice.");
    state.startup_history_pending = true;
    let loading = frame_string(&mut state, 100, 40);
    assert!(!loading.contains("Risso  v"), "{loading}");
    state.update(TuiEvent::HistoryLoaded {
        agent_lines: Default::default(),
        messages: vec![ChatMessage::Assistant("Restored reply".into())],
        plan: None,
        label: "Resumed saved conversation.".into(),
    });
    let frame = frame_string(&mut state, 100, 40);
    assert!(!frame.contains("Risso  v"), "{frame}");
    assert!(
        frame.find("ℹ Early notice.").unwrap() < frame.find("Restored reply").unwrap(),
        "{frame}"
    );
}

#[test]
fn a_fresh_welcome_does_not_inherit_the_previous_transcripts_scroll_height() {
    let mut state = test_state();
    for n in 1..=24 {
        state.push_message(ChatMessage::User(format!("Previous prompt {n}")));
    }
    frame_string(&mut state, 80, 12);
    assert!(state.viewport.scroll_offset > 0);

    state.reset_session_projection();
    state.update(TuiEvent::NewSessionStarted);
    // Runtime events can request the bottom before the next draw.
    state.scroll_to_bottom();
    for n in 1..=12 {
        state.push_action_receipt(&format!("Early notice {n}"));
    }
    let frame = frame_string(&mut state, 80, 12);
    assert!(frame.contains("Risso  v0.0.0"), "{frame}");
    assert!(frame.contains("ℹ Early notice 1"), "{frame}");
}

#[test]
fn welcome_screen_text_is_selectable_and_copyable() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut state = test_state();
    state.push_action_receipt("Model changed.");
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(92, 24)).expect("test backend");
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let area = state
        .viewport
        .transcript_area
        .expect("transcript area recorded");

    let notice_row = (area.y..area.bottom())
        .find(|&row| {
            (area.x..area.right())
                .map(|col| terminal.backend().buffer()[(col, row)].symbol())
                .collect::<String>()
                .contains("ℹ Model changed.")
        })
        .expect("notice below the welcome");
    let mut scratch = TextArea::default();
    let now = std::time::Instant::now();
    let event_at = |kind, column, row| {
        crossterm::event::Event::Mouse(crossterm::event::MouseEvent {
            kind,
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        })
    };
    crate::input_event_actions::handle_mouse_event(
        &event_at(
            crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            area.x,
            area.y,
        ),
        &mut state,
        &mut scratch,
        now,
    );
    crate::input_event_actions::handle_mouse_event(
        &event_at(
            crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left),
            area.x + area.width - 1,
            notice_row,
        ),
        &mut state,
        &mut scratch,
        now,
    );
    crate::input_event_actions::handle_mouse_event(
        &event_at(
            crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left),
            area.x + area.width - 1,
            notice_row,
        ),
        &mut state,
        &mut scratch,
        now,
    );

    let copied = state
        .viewport
        .pending_clipboard_copy
        .as_deref()
        .expect("welcome text should be copyable");
    assert!(copied.contains("Risso  v0.0.0"), "{copied}");
    assert!(copied.contains("ℹ Model changed."), "{copied}");
}

#[test]
fn long_plan_steps_and_tool_targets_stay_on_single_rows() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.replace_plan_for_test(Some((
        None,
        vec![
            PlanItem {
                step: "inspect the complete workspace topology and every package boundary"
                    .repeat(3),
                status: PlanStatus::InProgress,
            },
            PlanItem {
                step: "run verification".to_string(),
                status: PlanStatus::Pending,
            },
        ],
    )));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 4))
        .expect("test backend");
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_plan_panel(frame, area, &state, &theme);
        })
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let first_step = (0..40).map(|x| buffer[(x, 1)].symbol()).collect::<String>();
    let second_step = (0..40).map(|x| buffer[(x, 2)].symbol()).collect::<String>();
    assert!(first_step.contains('…'));
    assert!(second_step.contains("run verification"));

    let tool = ChatMessage::ToolCall {
        id: "tool-long".to_string(),
        name: "bash".to_string(),
        target: Some("cargo test --workspace --all-features ".repeat(20)),
        status: "completed".to_string(),
        output: None,
        diff: None,
        kind: Some("success".to_string()),
        memory_heading: None,
        expanded: false,
    };
    let rendered = build_lines_for_messages(&[tool], &theme, 40, 0, false);
    // The target is truncated to a fixed budget rather than filling the row exactly,
    // so only bound the width here; the row must still stay on a single line.
    assert!(rendered[0].width() <= 40);
    assert!(rendered[0].to_string().contains('…'));
    assert!(rendered[0].to_string().starts_with("    ✓ "));
    assert!(!rendered[0].to_string().contains("(completed)"));
}

fn rendered_memory_heading(
    tool: &str,
    args: serde_json::Value,
    status: &str,
    width: usize,
) -> String {
    let theme = Theme::named(ThemeName::Dark);
    let row = ChatMessage::ToolCall {
        id: "call-1".into(),
        name: tool.into(),
        target: None,
        memory_heading: orca_core::memory_display::memory_row(
            tool,
            &args.to_string(),
            status == "completed",
        ),
        status: status.into(),
        output: None,
        diff: None,
        kind: None,
        expanded: false,
    };
    let lines = build_lines_for_message(&row, &theme, width, 0, false, None);
    let [line] = lines.as_slice() else {
        panic!("expected one row: {lines:?}");
    };
    assert!(
        line.width() <= width,
        "{} columns used at width {width}",
        line.width()
    );
    line.to_string()
}

#[test]
fn memory_write_heading_fits_the_description_before_shortening_the_name() {
    let name = "a".repeat(64);
    let args =
        serde_json::json!({"action": "create", "name": name, "description": "汉".repeat(120)});
    for (width, expected) in [
        (
            120,
            format!("    ✓ Remembered {name} · {}…", "汉".repeat(17)),
        ),
        (86, format!("    ✓ Remembered {name}")),
        (81, format!("    ✓ Remembered {name}")),
        (60, format!("    ✓ Remembered {}…", "a".repeat(42))),
    ] {
        assert_eq!(
            rendered_memory_heading("memory_write", args.clone(), "completed", width),
            expected
        );
    }
    let delete = serde_json::json!({"action": "delete", "name": name});
    assert_eq!(
        rendered_memory_heading("memory_write", delete, "completed", 60),
        format!("    ✓ Forgot {}…", "a".repeat(46))
    );
}

#[test]
fn memory_read_heading_fits_the_names_or_query_and_status_on_one_line() {
    let names = serde_json::json!({"names": ["release", "a".repeat(64)]});
    assert_eq!(
        rendered_memory_heading("memory_read", names, "completed", 60),
        format!("    ✓ Read memory release, {}…", "a".repeat(32))
    );
    let query = serde_json::json!({"query": format!("CI · {}", "汉".repeat(40))});
    let text = rendered_memory_heading("memory_read", query, "failed", 60);
    assert!(
        text.starts_with(r#"    ✗ Searched memory "CI · 汉"#),
        "{text}"
    );
    assert!(text.contains('…') && text.ends_with(" · failed"), "{text}");
}

#[test]
fn running_activity_line_names_the_current_tool_and_how_to_interrupt() {
    let mut state = test_state();
    state.status = AppStatus::Running;
    state.running_started_at = Some(Instant::now() - Duration::from_secs(12));
    state.tick = 0;
    state.push_message(ChatMessage::ToolCall {
        id: "call-1".into(),
        name: "bash".into(),
        target: Some("cargo test -p orca-tui".into()),
        status: "running".into(),
        output: None,
        diff: None,
        kind: None,
        memory_heading: None,
        expanded: false,
    });
    let text = activity_line(&state, &Theme::named(ThemeName::Dark)).expect("activity");
    assert_eq!(
        text,
        " ⠋ Running 12s · bash cargo test -p orca-tui · Esc interrupt"
    );
}

#[test]
fn running_child_activity_line_after_live_turn_start_does_not_offer_interrupt() {
    let mut state = test_state();
    state.update(crate::protocol::TuiEvent::ChildFocusChanged {
        task_id: Some("child".into()),
    });
    state.update(crate::protocol::TuiEvent::SideParentStatusChanged(
        crate::types::SideParentStatus::Running,
    ));
    state.update(crate::protocol::TuiEvent::TurnStarted {
        turn: 1,
        task: None,
        started_at_ms: None,
    });
    assert_running_child_escape_hints(&state);
}

#[test]
fn running_child_activity_line_after_projection_rebuild_does_not_offer_interrupt() {
    use crate::protocol::TuiEvent;
    use crate::surface_projection::{SurfaceProjectionState, TuiSurfaceProjection};

    crate::hosted_child::tests::with_streaming_main(|_, snapshot| {
        let mut state = test_state();
        let projection = SurfaceProjectionState::from_surface_snapshot(&snapshot);
        assert!(projection.foreground_operation_id.is_some());
        state.update(TuiEvent::ChildProjectionReset {
            task_id: "child".into(),
            main_status: Some(crate::types::SideParentStatus::Running),
            input_context: None,
            projection: Box::new(projection),
        });
        for event in
            TuiSurfaceProjection::for_conversation(&snapshot, None).hydrate_open_streams()
        {
            state.update(event);
        }
        assert_running_child_escape_hints(&state);
    });
}

fn assert_running_child_escape_hints(state: &AppState) {
    let theme = Theme::named(ThemeName::Dark);
    assert_eq!(state.conversation_target().task_id(), Some("child"));
    assert_eq!(state.status, AppStatus::Running);
    assert_eq!(
        main_behind_child_line(state, &theme).unwrap().to_string(),
        " ● Main is running · Esc return"
    );
    let row = activity_line(state, &theme).expect("running child activity row");
    assert!(row.contains("Running ") && !row.contains("Esc"), "{row}");
    assert!(row.ends_with(" · /stop"), "{row}");
}

#[test]
fn running_activity_line_for_computer_names_the_app() {
    let mut state = test_state();
    state.status = AppStatus::Running;
    state.running_started_at = Some(Instant::now() - Duration::from_secs(3));
    state.tick = 0;
    state.push_message(ChatMessage::ToolCall {
        id: "call-1".into(),
        name: "computer".into(),
        target: Some("com.apple.Safari".into()),
        status: "running".into(),
        output: None,
        diff: None,
        kind: None,
        memory_heading: None,
        expanded: false,
    });
    assert_eq!(
        activity_line(&state, &Theme::named(ThemeName::Dark)).as_deref(),
        Some(" ⠋ Running 3s · computer com.apple.Safari · Esc interrupt")
    );
}

#[test]
fn running_activity_line_without_a_tool_reports_the_stream_phase() {
    let mut state = test_state();
    state.status = AppStatus::Running;
    state.running_started_at = Some(Instant::now() - Duration::from_secs(3));
    state.push_message(ChatMessage::Reasoning {
        text: "hmm".into(),
        expanded: false,
    });
    let text = activity_line(&state, &Theme::named(ThemeName::Dark)).expect("activity");
    assert_eq!(text, " ⠋ Running 3s · thinking · Esc interrupt");
}

#[test]
fn the_status_line_says_connecting_while_servers_start() {
    use crate::surface_projection::{McpCatalogView, McpServerStatusView, McpServerView};
    let theme = Theme::named(ThemeName::Dark);
    let mut state = test_state();
    state.status = AppStatus::Running;
    state.running_started_at = Some(Instant::now() - Duration::from_secs(3));
    let catalog = |status| McpCatalogView {
        servers: vec![
            McpServerView {
                name: "docs".to_string(),
                status: McpServerStatusView::Connected,
                prompts_error: None,
            },
            McpServerView {
                name: "slow".to_string(),
                status,
                prompts_error: None,
            },
        ],
        ..McpCatalogView::default()
    };
    state.push_message(ChatMessage::User("hello".to_string()));
    state.mcp_catalog = catalog(McpServerStatusView::Starting);

    // The turn waits for the server before its first model request.
    assert_eq!(
        activity_line(&state, &theme).as_deref(),
        Some(" ⠋ Running 3s · connecting MCP servers · Esc interrupt")
    );
    // A notice in between is no model output.
    state.push_message(ChatMessage::System {
        text: "running MCP prompt /mcp__docs__review_pr…".to_string(),
        expanded: false,
    });
    assert_eq!(
        activity_line(&state, &theme).as_deref(),
        Some(" ⠋ Running 3s · connecting MCP servers · Esc interrupt")
    );

    // Once the model has answered, the turn is past that wait.
    state.push_message(ChatMessage::Reasoning {
        text: "hmm".into(),
        expanded: false,
    });
    assert_eq!(
        activity_line(&state, &theme).as_deref(),
        Some(" ⠋ Running 3s · thinking · Esc interrupt")
    );
    state.push_message(ChatMessage::ToolCall {
        id: "call-1".to_string(),
        name: "mcp__docs__search".to_string(),
        target: None,
        status: "done".to_string(),
        output: Some("found".to_string()),
        diff: None,
        kind: None,
        memory_heading: None,
        expanded: false,
    });
    assert_eq!(
        activity_line(&state, &theme).as_deref(),
        Some(" ⠋ Running 3s · working · Esc interrupt")
    );

    // With every server connected, it is just working.
    let mut state = test_state();
    state.status = AppStatus::Running;
    state.running_started_at = Some(Instant::now() - Duration::from_secs(3));
    state.push_message(ChatMessage::User("hello".to_string()));
    state.mcp_catalog = catalog(McpServerStatusView::Connected);
    assert_eq!(
        activity_line(&state, &theme).as_deref(),
        Some(" ⠋ Running 3s · working · Esc interrupt")
    );
}

#[test]
fn running_activity_line_shows_elapsed_time() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    state.status = AppStatus::Running;
    state.running_started_at = Some(Instant::now() - Duration::from_secs(65));

    let text = activity_line(&state, &theme).expect("running shows an activity line");
    assert_eq!(text, " ⠋ Running 1m 05s · working · Esc interrupt");
}

#[test]
fn active_goal_activity_line_adds_persisted_and_live_elapsed_time() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    state.status = AppStatus::Running;
    state.replace_current_goal_for_test(Some(goal_with_elapsed(
        ThreadGoalStatus::Active,
        13 * 60,
    )));
    state.running_started_at = Some(Instant::now() - Duration::from_secs(10));

    let text = activity_line(&state, &theme).expect("running shows an activity line");

    assert_eq!(text, " ⠋ Running 13m 10s · working · Esc interrupt");
}

#[test]
fn active_goal_activity_line_never_decreases_across_continuations() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    state.status = AppStatus::Running;
    state.replace_current_goal_for_test(Some(goal_with_elapsed(
        ThreadGoalStatus::Active,
        13 * 60,
    )));
    state.running_started_at = Some(Instant::now() - Duration::from_secs(10));
    let first = activity_line(&state, &theme).unwrap();

    state.update(TuiEvent::SessionCompleted {
        status: "success".to_string(),
    });
    state.replace_current_goal_for_test(Some(goal_with_elapsed(
        ThreadGoalStatus::Active,
        13 * 60 + 20,
    )));
    state.update(TuiEvent::TurnStarted {
        started_at_ms: None,
        turn: 2,
        task: None,
    });
    state.running_started_at = Some(Instant::now() - Duration::from_secs(5));
    let second = activity_line(&state, &theme).unwrap();

    assert_eq!(first, " ⠋ Running 13m 10s · working · Esc interrupt");
    assert_eq!(second, " ⠋ Running 13m 25s · working · Esc interrupt");
}

#[test]
fn inactive_goal_does_not_change_the_current_turn_timer() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    for status in [
        ThreadGoalStatus::Paused,
        ThreadGoalStatus::Blocked,
        ThreadGoalStatus::UsageLimited,
        ThreadGoalStatus::BudgetLimited,
        ThreadGoalStatus::Complete,
    ] {
        let mut state = test_state();
        state.status = AppStatus::Running;
        state.replace_current_goal_for_test(Some(goal_with_elapsed(status, 13 * 60)));
        state.running_started_at = Some(Instant::now() - Duration::from_secs(10));

        assert_eq!(
            activity_line(&state, &theme).unwrap(),
            " ⠋ Running 10s · working · Esc interrupt"
        );
    }
}

#[test]
fn active_goal_activity_line_clamps_negative_persisted_time() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    state.status = AppStatus::Running;
    state.replace_current_goal_for_test(Some(goal_with_elapsed(ThreadGoalStatus::Active, -20)));
    state.running_started_at = Some(Instant::now() - Duration::from_secs(10));

    assert_eq!(
        activity_line(&state, &theme).unwrap(),
        " ⠋ Running 10s · working · Esc interrupt"
    );
}

#[test]
fn compacting_activity_line_shows_context_status() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    state.status = AppStatus::Compacting;

    let text = activity_line(&state, &theme).expect("compacting shows an activity line");

    assert_eq!(text, " ⠋ Compacting context…");
}

#[test]
fn idle_has_no_activity_line() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    state.status = AppStatus::Idle;

    assert!(
        activity_line(&state, &theme).is_none(),
        "idle sessions must not render an activity line above the composer"
    );
}

#[test]
fn compact_agent_labels_collapse_multiline_activity_before_clamping() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    for (activity, expected) in [
        ("line1\nline2".to_string(), "line1 line2"),
        (
            format!("bash: cat <<'EOF'\r\n{}hello\r\nEOF", "\t ".repeat(40)),
            "bash: cat <<'EOF' hello EOF",
        ),
    ] {
        let mut task = workflow_task_for_agent_dashboard(
            "child",
            "agent",
            orca_core::workflow_types::WorkflowAgentStatus::Running,
        );
        task.task_type = TaskType::Subagent;
        task.workflow_agents.clear();
        task.subagent_current_activity = Some(activity.clone());
        task.subagent_activity_history = vec![orca_core::task_types::SubagentActivityEntry {
            occurred_at_ms: 1,
            activity: activity.clone(),
            turn: None,
        }];
        let row = AgentWorkspaceRow::Subagent {
            task: &task,
            parent: None,
        };
        let list = format!("{:?}", agent_workspace_list_item(row, &theme, 80, 0));
        let focus = agent_workspace_focus_lines(row, &theme, 160, 0);
        let mut state = test_state();
        state.replace_workflow_tasks_for_test(vec![task]);
        let dock = format!("{:?}", activity_lines(&state, &theme, 120));

        assert!(
            focus[2].spans[0]
                .content
                .ends_with(&format!("now {activity}")),
            "{focus:?}"
        );
        assert!(
            focus[3].spans[0]
                .content
                .ends_with(&format!("history {activity}")),
            "{focus:?}"
        );
        assert!(
            list.contains(expected) && dock.contains(expected),
            "{list}\n{dock}"
        );
    }
}

#[test]
fn surface_agent_dock_renders_main_and_child_activity() {
    let mut state = test_state();
    let mut task = workflow_task_for_agent_dashboard(
        "backend analysis",
        "agent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.task_type = TaskType::Subagent;
    task.workflow_agents.clear();
    task.subagent_current_activity = Some("bash: cargo test".to_string());
    task.subagent_turn = Some(1);
    state.replace_workflow_tasks_for_test(vec![task]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let rendered = activity_lines(&state, &theme, 120)
        .into_iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(rendered.contains("Main [default]"));
    assert!(rendered.contains("backend analysis"));
    assert!(rendered.contains("bash: cargo test"));
}

#[test]
fn idle_foreground_keeps_active_background_tasks_visible() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut task = workflow_task_for_agent_dashboard(
        "audit",
        "agent-1",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.status = TaskStatus::Running;
    state.enter_running();
    state.replace_workflow_tasks_for_test(vec![task]);
    state.update(crate::protocol::TuiEvent::SessionCompleted {
        status: "success".to_string(),
    });

    let text = activity_line(&state, &theme).expect("active background task remains visible");

    assert_eq!(state.status, AppStatus::Idle);
    assert_eq!(text, " ● 1 background task running");
}

#[test]
fn idle_foreground_prioritizes_background_tasks_needing_attention() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut running = workflow_task_for_agent_dashboard(
        "audit",
        "agent-1",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    running.status = TaskStatus::Running;
    let mut approval = workflow_task_for_agent_dashboard(
        "deploy",
        "agent-2",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    approval.status = TaskStatus::ApprovalRequired;
    state.status = AppStatus::Idle;
    state.replace_workflow_tasks_for_test(vec![running, approval]);

    let text = activity_line(&state, &theme).expect("task attention remains visible");

    assert_eq!(text, " ● 1 background task running · 1 needs approval");
}

#[test]
fn a_finished_agent_shows_no_current_activity() {
    // The last activity an agent reported stayed on screen after it
    // finished: "reviewer · completed · subagent · phase: Thinking" and
    // "● now phase: Thinking".
    let mut state = test_state();
    state.status = AppStatus::Idle;
    let mut done = workflow_task_for_agent_dashboard(
        "reviewer",
        "rev",
        orca_core::workflow_types::WorkflowAgentStatus::Completed,
    );
    done.task_type = TaskType::Subagent;
    done.status = TaskStatus::Completed;
    done.workflow_agents.clear();
    done.subagent_current_activity = Some("bash: cargo test".to_string());
    let mut running = done.clone();
    running.id = "task-running".to_string();
    running.name = Some("builder".to_string());
    running.status = TaskStatus::Running;
    running.subagent_current_activity = Some("read: build.rs".to_string());
    state.replace_workflow_tasks_for_test(vec![done, running]);
    state.panel_mode = PanelMode::Agents;

    let screen = frame_string(&mut state, 100, 24);
    assert!(!screen.contains("cargo test"), "{screen}");
    assert!(screen.contains("read: build.rs"), "{screen}");
    assert!(!screen.contains("waiting for activity"), "{screen}");
    let progress = subagent_progress_label(&state.workflow_tasks()[0]);
    assert!(!progress.contains("cargo test"), "{progress}");
}

#[test]
fn idle_default_view_renders_each_active_subagent_activity() {
    let mut state = test_state();
    state.status = AppStatus::Idle;
    let mut auth = workflow_task_for_agent_dashboard(
        "auth audit",
        "auth",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    auth.task_type = TaskType::Subagent;
    auth.workflow_agents.clear();
    auth.subagent_turn = Some(2);
    auth.subagent_current_activity = Some("bash: cargo test auth".to_string());
    auth.last_activity_at_ms = Some(2_000);

    let mut sandbox = workflow_task_for_agent_dashboard(
        "sandbox review",
        "sandbox",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    sandbox.task_type = TaskType::Subagent;
    sandbox.workflow_agents.clear();
    sandbox.subagent_turn = Some(3);
    sandbox.subagent_current_activity = Some("read: sandbox_policy.rs".to_string());
    sandbox.last_activity_at_ms = Some(3_000);
    state.replace_workflow_tasks_for_test(vec![auth, sandbox]);

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 18))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("auth audit"));
    assert!(rendered.contains("bash: cargo test auth"));
    assert!(rendered.contains("sandbox review"));
    assert!(rendered.contains("read: sandbox_policy.rs"));
}

#[test]
fn default_agent_dock_is_stable_and_reports_overflow() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let tasks = (1..=5)
        .map(|index| {
            let mut task = workflow_task_for_agent_dashboard(
                &format!("agent {index}"),
                &format!("agent-{index}"),
                orca_core::workflow_types::WorkflowAgentStatus::Running,
            );
            task.task_type = TaskType::Subagent;
            task.workflow_agents.clear();
            task.created_at_ms = index * 1_000;
            task.last_activity_at_ms = Some(index * 1_000);
            task
        })
        .collect::<Vec<_>>();

    let lines: Vec<String> =
        background_task_activity_lines(&tasks, &theme, 0, None, false, 100)
            .into_iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();

    assert_eq!(lines.len(), 11);
    assert_eq!(lines[0], " ● Agents 5 active · /agents view");
    assert!(lines[1].contains("Main [default]"));
    assert!(lines[2].contains("agent 1"));
    assert!(lines[3].starts_with("    "));
    assert!(lines[8].contains("agent 4"));
    assert!(lines[9].starts_with("    "));
    assert_eq!(lines[10], "   +1 more · /tasks manage");
    assert!(lines.iter().all(|line| !line.contains("agent 5")));
}

/// A kept agent whose row ended with its parent's turn is drawn as ended:
/// it leaves the dock, and the Agents panel counts it as not active and
/// draws it with no spinner, no stale activity and no stop.
#[test]
fn an_agent_stopped_with_its_parent_turn_leaves_the_dock_and_offers_no_stop() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let kept = |status| {
        let mut task = workflow_task_for_agent_dashboard(
            "kept agent",
            "kept",
            orca_core::workflow_types::WorkflowAgentStatus::Running,
        );
        task.task_type = TaskType::Subagent;
        task.workflow_agents.clear();
        task.workflow_run_id = None;
        task.status = status;
        task.subagent_child_thread_id = Some("thread-kept".to_string());
        task.subagent_current_activity = Some("thinking".to_string());
        task.publication_revision = Some(5);
        if status != TaskStatus::Running {
            task.completed_at_ms = Some(4_000);
            // What the parent's surface gives the row after an interrupt.
            task.error = Some("agent cancelled".to_string());
        }
        task
    };
    let dock = |tasks: &[BackgroundTaskSummary]| -> Vec<String> {
        background_task_activity_lines(tasks, &theme, 0, None, false, 100)
            .into_iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    };
    assert_eq!(
        dock(&[kept(TaskStatus::Running)])
            .first()
            .map(String::as_str),
        Some(" ● Agents 1 active · /agents view")
    );
    let ended = dock(&[kept(TaskStatus::Cancelled)]);
    assert!(
        ended
            .iter()
            .all(|line| !line.contains("Agents") && !line.contains("kept agent")),
        "{ended:?}"
    );

    let panel = |task: BackgroundTaskSummary| -> String {
        let mut state = test_state();
        state.panel_mode = PanelMode::Agents;
        state.replace_workflow_tasks_for_test(vec![task]);
        let textarea = TextArea::default();
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24))
            .expect("test backend");
        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .expect("draw");
        format!("{:?}", terminal.backend().buffer())
    };
    let spinning = |rendered: &str| {
        ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
            .iter()
            .any(|frame| rendered.contains(frame))
    };
    // Control: the same agent while it runs has all three.
    let running_panel = panel(kept(TaskStatus::Running));
    assert!(running_panel.contains("1 task · 1 active"));
    assert!(running_panel.contains("thinking"));
    assert!(running_panel.contains("s stop"));
    assert!(spinning(&running_panel), "a running agent has a spinner");

    let ended_panel = panel(kept(TaskStatus::Cancelled));
    assert_eq!(
        task_status_color(TaskStatus::Cancelled, &theme),
        theme.muted
    );
    assert!(!ended_panel.contains("agent cancelled"), "{ended_panel}");
    let failed = kept(TaskStatus::Failed);
    let cancelled = kept(TaskStatus::Cancelled);
    assert!(
        workflow_surface_detail(&failed)
            .iter()
            .any(|row| row.to_string().contains("error agent cancelled"))
    );
    assert!(
        !workflow_surface_detail(&cancelled)
            .iter()
            .any(|row| row.to_string().contains("agent cancelled"))
    );
    assert_eq!(
        workflow_surface_detail(&failed).len(),
        workflow_surface_detail(&cancelled).len() + 1
    );
    assert!(ended_panel.contains("1 task · 0 active"));
    assert!(ended_panel.contains("kept agent · cancelled"));
    assert!(!ended_panel.contains("thinking"));
    assert!(!ended_panel.contains("s stop"));
    assert!(!spinning(&ended_panel), "an ended agent has no spinner");
}

#[test]
fn expanded_dock_raises_the_subagent_cap_and_appends_the_close_hint() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let tasks = (1..=7)
        .map(|index| {
            let mut task = workflow_task_for_agent_dashboard(
                &format!("agent {index}"),
                &format!("agent-{index}"),
                orca_core::workflow_types::WorkflowAgentStatus::Running,
            );
            task.task_type = TaskType::Subagent;
            task.workflow_agents.clear();
            task.created_at_ms = index * 1_000;
            task.last_activity_at_ms = Some(index * 1_000);
            task
        })
        .collect::<Vec<_>>();

    let lines: Vec<String> = background_task_activity_lines(&tasks, &theme, 0, None, true, 100)
        .into_iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();

    assert_eq!(lines[0], " ◆ Tasks · 7 active · 0 need approval");
    assert!(lines.iter().any(|line| line.contains("agent 6")));
    assert!(
        !lines.iter().any(|line| line.contains("agent 7")),
        "cap is 6, not the full 7: {lines:?}"
    );
    assert!(lines.iter().any(|line| line.contains("+1 more")));
    assert_eq!(lines.last().unwrap(), " Shift+↑↓ select · Esc close");
}

#[test]
fn the_tasks_dock_hint_lists_only_keys_that_do_something() {
    let theme = Theme::named(ThemeName::Dark);
    let mut agent = workflow_task_for_agent_dashboard(
        "review",
        "agent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    agent.id = "agent".to_string();
    agent.task_type = TaskType::Subagent;
    agent.status = TaskStatus::Running;
    let mut approval = workflow_task_for_agent_dashboard(
        "deploy",
        "agent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    approval.id = "deploy".to_string();
    approval.task_type = TaskType::MainSession;
    approval.status = TaskStatus::ApprovalRequired;
    approval.is_backgrounded = true;
    approval.pending_tool_call = Some(orca_core::task_types::PendingToolCallSummary {
        id: "deploy-call".to_string(),
        name: "edit".to_string(),
        action: orca_core::approval_types::ActionKind::Write,
        target: None,
        arguments: "{}".to_string(),
        mcp_definition_changed: false,
        mcp_definition_change: None,
        mcp_definition_digest: None,
    });
    let hint = |tasks: &[BackgroundTaskSummary], selected: Option<&str>| {
        lines_text(&background_task_activity_lines(
            tasks, &theme, 0, selected, true, 100,
        ))
        .pop()
        .unwrap()
    };

    assert_eq!(hint(&[], None), " Esc close");
    assert_eq!(
        hint(&[approval.clone()], None),
        " Enter approve · Esc close"
    );
    assert_eq!(hint(&[agent.clone()], None), " Shift+↑↓ select · Esc close");
    assert_eq!(
        hint(&[agent.clone()], Some("agent")),
        " Shift+↑↓ select · Enter open · Esc close"
    );
    assert_eq!(
        hint(&[agent, approval.clone()], None),
        " Shift+↑↓ select · Enter approve · Esc close"
    );
    // During a running turn Enter leaves the approval for later.
    let running = background_task_activity_rows(
        &[approval],
        &theme,
        0,
        Default::default(),
        true,
        false,
        100,
    )
    .into_iter()
    .map(|(line, _)| line)
    .collect::<Vec<_>>();
    assert_eq!(lines_text(&running).pop().unwrap(), " Esc close");
}

#[test]
fn slash_tasks_expands_the_dock_without_replacing_the_transcript() {
    let mut state = test_state();
    state.push_message(ChatMessage::User("并行做三件事".into()));
    state.tasks_dock_expanded = true;
    let frame = frame_string(&mut state, 100, 30);
    // Wide CJK glyphs leave their trailing cell untouched in the test
    // backend buffer, which `frame_string` reads back as a plain space
    // (see the established pattern at `" ›  跑 一 下 测 试"` above).
    assert!(
        frame.contains(" ›  并 行 做 三 件 事"),
        "transcript stays visible: {frame}"
    );
    assert_eq!(
        state.panel_mode,
        PanelMode::Conversation,
        "the panel must not swap"
    );
    assert!(frame.contains("◆ Tasks"), "{frame}");
    assert!(
        frame.contains("Esc"),
        "the dock advertises how to close: {frame}"
    );
}

/// End-to-end proof for the automatic reveal: a backgrounded MainSession
/// task going into ApprovalRequired must become visible on its own,
/// through the same path `apply_workflow_tasks_update` drives in
/// production (not by setting `tasks_dock_expanded` directly), and the
/// transcript already on screen must stay put.
#[test]
fn background_approval_reveal_renders_visibly_without_replacing_the_transcript() {
    let mut state = test_state();
    state.push_message(ChatMessage::User("kick off the deploy".into()));

    let mut approval = workflow_task_for_agent_dashboard(
        "deploy",
        "agent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    approval.task_type = TaskType::MainSession;
    approval.status = TaskStatus::ApprovalRequired;
    approval.is_backgrounded = true;
    approval.pending_tool_call = Some(orca_core::task_types::PendingToolCallSummary {
        id: "approval-1".to_string(),
        name: "bash".to_string(),
        action: orca_core::approval_types::ActionKind::Read,
        target: None,
        arguments: "{}".to_string(),
        mcp_definition_changed: false,
        mcp_definition_change: None,
        mcp_definition_digest: None,
    });

    state.apply_workflow_tasks_for_test(vec![approval]);
    assert!(
        state.tasks_dock_expanded,
        "the approval must expand the dock automatically"
    );
    assert_eq!(state.panel_mode, PanelMode::Conversation);

    let frame = frame_string(&mut state, 100, 30);
    assert!(
        frame.contains(" ›  kick off the deploy"),
        "the transcript is still visible: {frame}"
    );
    assert!(
        frame.contains("◆ Tasks · 0 active · 1 needs approval"),
        "the pending approval is visible in the dock header: {frame}"
    );
}

#[test]
fn workflow_progress_label_summarizes_agents_and_phases() {
    let mut task = BackgroundTaskSummary {
        id: "task-1".to_string(),
        parent_task_id: None,
        task_type: TaskType::Workflow,
        status: TaskStatus::Running,
        is_backgrounded: false,
        lifetime: TaskLifetime::Task,
        description: "Audit".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: None,
        command: None,
        agent_type: None,
        server: None,
        tool: None,
        pending_tool_call: None,
        name: Some("audit".to_string()),
        workflow_run_id: Some("workflow-run-1".to_string()),
        phase_count: Some(3),
        workflow_progress: Some(orca_core::task_types::WorkflowTaskProgress {
            total_agents: 5,
            running_agents: 2,
            completed_agents: 2,
            failed_agents: 1,
            completed_phases: 1,
            running_phases: 1,
            failed_phases: 0,
        }),
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: None,
        continuation: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    };

    assert_eq!(
        workflow_progress_label(&task),
        "agents 2/5, running 2, failed 1, phases 1/3"
    );
    task.workflow_progress = None;
    task.phase_count = Some(1);
    assert_eq!(workflow_progress_label(&task), "1 phase");
}

#[test]
fn workflows_panel_renders_async_subagent_tasks() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    state.replace_workflow_tasks_for_test(vec![BackgroundTaskSummary {
        id: "task-subagent".to_string(),
        parent_task_id: None,
        task_type: TaskType::Subagent,
        status: TaskStatus::Running,
        is_backgrounded: false,
        lifetime: TaskLifetime::Task,
        description: "inspect auth".to_string(),
        command: None,
        agent_type: Some("general".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: Some(
            "/repo/.orca/workflow-sessions/s1/workflow-runs/run-1/script.js".to_string(),
        ),
        workflow_launch_input: Some(orca_core::workflow_types::WorkflowInput {
            name: Some("audit".to_string()),
            args: Some(serde_json::json!({ "target": "src" })),
            ..Default::default()
        }),
        workflow_final_summary: Some("completed with fallback review".to_string()),
        workflow_failure_count: 1,
        usage: Some(orca_core::cost_types::UsageTotals {
            input_tokens: 120,
            output_tokens: 30,
            cache_tokens: 10,
            estimated_cost_usd: 0.0000252,
            service: Default::default(),
        }),
        subagent_current_activity: Some("bash: cargo test".to_string()),
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: Some(2),
        last_activity_at_ms: Some(1_500),
        continuation: Some(orca_core::task_types::TaskContinuationSummary {
            continuation_id: "01a01d98-e26a-7550-8844-2773e6caf5ea".to_string(),
            attempt_id: "01a01d98-e26a-7550-8844-2787b2ee2e07".to_string(),
            checkpoint_id: Some("01a01d98-e26a-7550-8844-2796abf430d1".to_string()),
            revision: 4,
            resumable: true,
            indeterminate: false,
        }),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 16))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("inspect auth"));
    assert!(rendered.contains("subagent"));
    assert!(rendered.contains("turn 2"));
    assert!(rendered.contains("150 tok"));
    assert!(rendered.contains("bash: cargo test"));
    assert!(rendered.contains("resumable"));
}

#[test]
fn workflows_panel_renders_selected_workflow_agent_rows() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    state.replace_workflow_tasks_for_test(vec![BackgroundTaskSummary {
        id: "task-workflow".to_string(),
        parent_task_id: None,
        task_type: TaskType::Workflow,
        status: TaskStatus::Completed,
        is_backgrounded: false,
        lifetime: TaskLifetime::Task,
        description: "Audit".to_string(),
        command: None,
        agent_type: None,
        server: None,
        tool: None,
        pending_tool_call: None,
        name: Some("audit".to_string()),
        workflow_run_id: Some("workflow-run-1".to_string()),
        phase_count: Some(1),
        workflow_progress: None,
        workflow_phases: vec![orca_core::task_types::WorkflowPhaseTaskSummary {
            name: "scan".to_string(),
            status: orca_core::workflow_types::WorkflowRunStatus::Failed,
            agent_count: 1,
            error: Some("scan failed".to_string()),
            fallback: Some("value".to_string()),
        }],
        workflow_agents: vec![orca_core::task_types::WorkflowAgentTaskSummary {
            call_id: "agent-1".to_string(),
            call_path: "root:1".to_string(),
            team: Some("backend".to_string()),
            status: orca_core::workflow_types::WorkflowAgentStatus::Completed,
            attempt: 2,
            max_attempts: 2,
            previous_errors: vec!["first attempt failed".to_string()],
            error: None,
            transcript_path: Some("/tmp/agent-1.json".to_string()),
            started_at_ms: Some(1_000),
            completed_at_ms: Some(3_500),
            usage: Some(orca_core::cost_types::UsageTotals {
                input_tokens: 120,
                output_tokens: 30,
                cache_tokens: 10,
                estimated_cost_usd: 0.0000252,
                service: Default::default(),
            }),
            continuation: None,
        }],
        workflow_script_path: Some(
            "/repo/.orca/workflow-sessions/s1/workflow-runs/run-1/script.js".to_string(),
        ),
        workflow_launch_input: Some(orca_core::workflow_types::WorkflowInput {
            name: Some("audit".to_string()),
            args: Some(serde_json::json!({ "target": "src" })),
            ..Default::default()
        }),
        workflow_final_summary: Some("completed with fallback review".to_string()),
        workflow_failure_count: 1,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: None,
        continuation: None,
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: Some(2_000),
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(180, 30))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("root:1"));
    assert!(rendered.contains("team backend"));
    assert!(rendered.contains("scan"));
    assert!(rendered.contains("fallback value"));
    assert!(rendered.contains("scan failed"));
    assert!(rendered.contains("completed"));
    assert!(rendered.contains("attempt 2/2"));
    assert!(rendered.contains("retry errors 1"));
    assert!(rendered.contains("elapsed 2s"));
    assert!(rendered.contains("150 tok"));
    assert!(rendered.contains("$0.000025"));
    assert!(!rendered.contains("/tmp/agent-1.json"));
    assert!(rendered.contains("run workflow-run-1"));
    assert!(
        rendered
            .contains("script /repo/.orca/workflow-sessions/s1/workflow-runs/run-1/script.js")
    );
    assert!(rendered.contains("launch name=audit args={\"target\":\"src\"}"));
    assert!(rendered.contains("failures 1"));
    assert!(rendered.contains("final completed with fallback review"));
}

#[test]
fn agents_panel_renders_all_workflow_agent_rows() {
    let mut state = test_state();
    state.panel_mode = PanelMode::Agents;
    state.replace_workflow_tasks_for_test(vec![
        workflow_task_for_agent_dashboard(
            "audit",
            "scan",
            orca_core::workflow_types::WorkflowAgentStatus::Running,
        ),
        workflow_task_for_agent_dashboard(
            "review",
            "review",
            orca_core::workflow_types::WorkflowAgentStatus::Completed,
        ),
    ]);
    state.select_next_agent();
    state.select_next_agent();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Tasks Workspace"));
    assert!(rendered.contains("audit"));
    assert!(rendered.contains("review"));
    assert!(rendered.contains("scan"));
    assert!(rendered.contains("team scan"));
    assert!(rendered.contains("team review"));
    assert!(rendered.contains("root:scan"));
    assert!(rendered.contains("root:review"));
    assert!(rendered.contains("running"));
    assert!(rendered.contains("completed"));
    assert!(rendered.contains("150 tok"));
}

#[test]
fn agent_switcher_keeps_ordinary_subagent_in_bottom_dock() {
    let mut state = test_state();
    state.panel_mode = PanelMode::Agents;
    let mut task = workflow_task_for_agent_dashboard(
        "inspect permission relay",
        "ordinary",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.task_type = TaskType::Subagent;
    task.workflow_agents.clear();
    task.subagent_turn = Some(4);
    task.subagent_current_activity = Some("bash: cargo test child_permission".to_string());
    state.replace_workflow_tasks_for_test(vec![task]);

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 18))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("inspect permission relay"));
    assert!(rendered.contains("Main [default]"));
    assert!(rendered.contains("turn 4"));
    assert!(rendered.contains("bash: cargo test child_permission"));
}

#[test]
fn agent_workspace_renders_summary_focus_and_truthful_actions() {
    let mut state = test_state();
    state.panel_mode = PanelMode::Agents;
    let mut parent = workflow_task_for_agent_dashboard(
        "main audit",
        "parent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    parent.task_type = TaskType::MainSession;
    parent.workflow_agents.clear();
    parent.id = "parent".to_string();
    parent.created_at_ms = 500;

    let mut running = workflow_task_for_agent_dashboard(
        "auth review",
        "auth",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    running.task_type = TaskType::Subagent;
    running.workflow_agents.clear();
    running.id = "auth-child".to_string();
    running.parent_task_id = Some("parent".to_string());
    running.created_at_ms = 1_000;
    running.started_at_ms = Some(current_time_ms().saturating_sub(8_000));
    running.subagent_turn = Some(4);
    running.subagent_current_activity = Some("bash: cargo test child_permission".to_string());
    running.subagent_activity_history = vec![
        orca_core::task_types::SubagentActivityEntry {
            occurred_at_ms: 1_001,
            activity: "read: src/auth.rs".to_string(),
            turn: Some(3),
        },
        orca_core::task_types::SubagentActivityEntry {
            occurred_at_ms: 1_002,
            activity: "bash: cargo test child_permission".to_string(),
            turn: Some(4),
        },
    ];
    running.usage = Some(orca_core::cost_types::UsageTotals {
        input_tokens: 120,
        output_tokens: 30,
        cache_tokens: 10,
        estimated_cost_usd: 0.0000252,
        service: Default::default(),
    });
    running.publication_revision = Some(9);
    running.continuation = Some(orca_core::task_types::TaskContinuationSummary {
        continuation_id: "continuation-auth".to_string(),
        attempt_id: "attempt-auth".to_string(),
        checkpoint_id: Some("checkpoint-auth".to_string()),
        revision: 3,
        resumable: true,
        indeterminate: false,
    });

    let mut approval = workflow_task_for_agent_dashboard(
        "sandbox review",
        "sandbox",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    approval.task_type = TaskType::Subagent;
    approval.workflow_agents.clear();
    approval.id = "sandbox-child".to_string();
    approval.created_at_ms = 2_000;
    approval.status = TaskStatus::ApprovalRequired;
    approval.subagent_current_activity = Some("permission: write /tmp/report".to_string());
    approval.publication_revision = Some(10);
    state.replace_workflow_tasks_for_test(vec![approval, running, parent]);

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Tasks Workspace"));
    assert!(rendered.contains("2 tasks"));
    assert!(rendered.contains("1 active"));
    assert!(rendered.contains("1 needs approval"));
    assert!(rendered.contains("auth review"));
    assert!(rendered.contains("sandbox review"));
    assert!(rendered.contains("Focus auth review"));
    assert!(rendered.contains("parent main audit"));
    assert!(rendered.contains("turn 4"));
    assert!(rendered.contains("150 tok"));
    assert!(rendered.contains("bash: cargo test child_permission"));
    assert!(rendered.contains("history read: src/auth.rs"));
    assert!(rendered.contains("resumable continuation-auth"));
    assert!(rendered.contains("Enter transcript"));
    assert!(rendered.contains("s stop"));
    assert!(rendered.contains("Esc close"));
}

#[test]
fn workflow_owned_agent_focus_does_not_advertise_unsupported_controls() {
    let mut state = test_state();
    state.panel_mode = PanelMode::Agents;
    state.replace_workflow_tasks_for_test(vec![workflow_task_for_agent_dashboard(
        "security audit",
        "scan",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    )]);
    state.select_next_agent();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 18))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("workflow-owned · read only"));
    assert!(!rendered.contains("Enter transcript"));
    assert!(!rendered.contains("s stop"));
    assert!(rendered.contains("Esc close"));
}

#[test]
fn agent_workspace_keeps_status_and_composer_visible_in_a_narrow_terminal() {
    let mut state = test_state();
    state.panel_mode = PanelMode::Agents;
    let mut task = workflow_task_for_agent_dashboard(
        "permission-boundary-review-with-a-very-long-name",
        "narrow",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.task_type = TaskType::Subagent;
    task.workflow_agents.clear();
    task.subagent_current_activity =
        Some("bash: cargo test an_extremely_long_test_target_without_spaces".to_string());
    task.publication_revision = Some(3);
    state.replace_workflow_tasks_for_test(vec![task]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    // Height 14, not 12: the composer is now always 3 rows (top rule,
    // prompt, bottom rule) regardless of the textarea's own block, so the
    // workspace panel needs the same two extra rows it always effectively
    // rendered under to keep every hint line visible.
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(52, 14))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Tasks Workspace"));
    assert!(rendered.contains("auto-edit"));
    assert!(rendered.contains("Esc close"));
}

#[test]
fn agent_workspace_renders_the_typed_safe_transcript_checkpoint() {
    use orca_runtime::surface::{
        DisplayText, NonEmptyText, SurfaceHistoryId, SurfaceTaskId, TaskRevision,
        TaskTranscriptItem, TaskTranscriptSnapshot, TaskTranscriptToolStatus,
    };

    let mut state = test_state();
    state.panel_mode = PanelMode::Agents;
    let mut task = workflow_task_for_agent_dashboard(
        "auth review",
        "auth",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.id = "auth-child".to_string();
    task.task_type = TaskType::Subagent;
    task.workflow_agents.clear();
    task.publication_revision = Some(9);
    state.replace_workflow_tasks_for_test(vec![task]);
    let request = crate::protocol::TaskTranscriptRequest {
        task_id: "auth-child".to_string(),
        expected_revision: 9,
    };
    state.begin_task_transcript_request(request.clone());
    state.update(TuiEvent::TaskTranscriptResult {
        request,
        result: crate::protocol::TaskTranscriptResult::Found(TaskTranscriptSnapshot {
            task_id: SurfaceTaskId::try_new("auth-child").unwrap(),
            task_revision: TaskRevision::try_new(9).unwrap(),
            checkpoint_revision: 12,
            turn: 4,
            usage: orca_core::budget::BudgetUsage {
                turns: 4,
                tool_calls: 1,
                cost_usd_micros: 25,
                wall_time_ms: 8_000,
            },
            complete: false,
            items: vec![
                TaskTranscriptItem::User {
                    content: DisplayText::new("Review the permission boundary"),
                },
                TaskTranscriptItem::Assistant {
                    content: DisplayText::new("I found the actor-owned check"),
                },
                TaskTranscriptItem::ToolCall {
                    id: SurfaceHistoryId::try_new("tool-1").unwrap(),
                    name: NonEmptyText::try_new("bash").unwrap(),
                },
                TaskTranscriptItem::ToolResult {
                    id: SurfaceHistoryId::try_new("tool-1").unwrap(),
                    content: DisplayText::new("17 tests passed"),
                    status: TaskTranscriptToolStatus::Completed,
                },
            ],
        }),
    });
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Agent Transcript"));
    assert!(rendered.contains("auth review"));
    assert!(rendered.contains("checkpoint 12"));
    assert!(rendered.contains("turn 4"));
    assert!(rendered.contains("live"));
    assert!(rendered.contains("Review the permission boundary"));
    assert!(rendered.contains("I found the actor-owned check"));
    assert!(rendered.contains("bash"));
    assert!(rendered.contains("17 tests passed"));
    assert!(rendered.contains("Esc back"));
}

#[test]
fn a_child_running_on_this_process_shows_live_activity_not_a_promised_checkpoint() {
    let mut state = test_state();
    state.panel_mode = PanelMode::Agents;
    let mut task = workflow_task_for_agent_dashboard(
        "auth review",
        "auth",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.id = "auth-child".to_string();
    task.task_type = TaskType::Subagent;
    task.status = TaskStatus::Running;
    task.subagent_child_thread_id = Some("child-thread".to_string());
    task.workflow_agents.clear();
    task.publication_revision = Some(9);
    state.replace_workflow_tasks_for_test(vec![task]);
    let request = crate::protocol::TaskTranscriptRequest {
        task_id: "auth-child".to_string(),
        expected_revision: 9,
    };
    state.begin_task_transcript_request(request.clone());
    state.update(TuiEvent::TaskTranscriptResult {
        request,
        result: crate::protocol::TaskTranscriptResult::unavailable("no checkpoint"),
    });

    let frame = frame_string(&mut state, 100, 20);
    assert!(frame.contains("Live activity"), "{frame}");
    assert!(!frame.contains("checkpoint"), "{frame}");
}

#[test]
fn the_agents_panel_offers_a_conversation_only_when_one_would_open() {
    let theme = Theme::named(ThemeName::Dark);
    let mut child = workflow_task_for_agent_dashboard(
        "child",
        "agent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    child.task_type = TaskType::Subagent;
    child.status = TaskStatus::Running;
    child.publication_revision = Some(3);
    child.subagent_child_thread_id = Some("child-thread".to_string());
    let hint = |task: &BackgroundTaskSummary, idle: bool| {
        let mut state = test_state();
        state.status = if idle {
            AppStatus::Idle
        } else {
            AppStatus::Running
        };
        let row = AgentWorkspaceRow::Subagent { task, parent: None };
        agent_workspace_action_hint(row, &theme, &state).to_string()
    };

    assert!(hint(&child, true).contains("Enter open conversation"));
    assert!(hint(&child, false).contains("Enter open conversation"));
    let mut finished = child.clone();
    finished.status = TaskStatus::Completed;
    assert!(hint(&finished, true).contains("Enter open conversation"));
    assert!(hint(&finished, false).contains("Enter open conversation"));
    finished.subagent_child_thread_id = None;
    assert!(hint(&finished, true).contains("Enter transcript"));
}

#[test]
fn workflow_panel_labels_main_session_tasks() {
    let task = BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::Completed,
        is_backgrounded: false,
        lifetime: TaskLifetime::Task,
        description: "Summarize architecture".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: Some(4_000),
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    };

    assert_eq!(task_type_label(&task), "session");
    assert_eq!(task_detail_label(&task), "elapsed 3s");
}

#[test]
fn workflow_panel_labels_backgrounded_main_session_tasks() {
    let task = BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::Running,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Summarize architecture".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: None,
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    };

    assert!(task_detail_label(&task).starts_with("backgrounded • elapsed "));
}

#[test]
fn workflow_panel_labels_backgrounded_approval_tool() {
    let task = BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::ApprovalRequired,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Summarize architecture".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: Some(4_000),
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: Some("task_list".to_string()),
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    };

    assert_eq!(
        task_detail_label(&task),
        "waiting on task_list • backgrounded • elapsed 3s"
    );
}

#[test]
fn workflows_panel_renders_selected_task_error_detail() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    state.replace_workflow_tasks_for_test(vec![BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::Failed,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Summarize architecture".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: Some(4_000),
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: None,
        error: Some("model timed out".to_string()),
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 12))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("error"));
    assert!(rendered.contains("model timed out"));
}

#[test]
fn workflows_panel_renders_selected_task_multiline_error_detail() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    state.replace_workflow_tasks_for_test(vec![BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::Failed,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Summarize architecture".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: Some(4_000),
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: None,
        error: Some("first failure\nsecond failure\nthird failure\nfourth failure".to_string()),
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 14))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("error"));
    assert!(rendered.contains("first failure"));
    assert!(rendered.contains("second failure"));
    assert!(rendered.contains("third failure"));
    assert!(!rendered.contains("fourth failure"));
}

#[test]
fn workflow_metadata_bounds_task_detail_rows() {
    let task = BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::Completed,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Summarize architecture".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: Some(4_000),
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: Some("line one\nline two\nline three\nline four".to_string()),
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    };

    assert_eq!(
        task_detail_text_rows("result", task.result.as_deref().unwrap()).len(),
        3
    );
}

#[test]
fn workflows_panel_renders_selected_task_result_detail() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    state.replace_workflow_tasks_for_test(vec![BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::Completed,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Summarize architecture".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: Some(4_000),
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: Some("summary ready".to_string()),
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 12))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("result"));
    assert!(rendered.contains("summary ready"));
}

#[test]
fn workflows_panel_renders_expanded_child_tasks_with_tree_indentation() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    let mut parent = workflow_task_for_agent_dashboard(
        "parent",
        "parent-agent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    parent.name = Some("Parent task".to_string());
    parent.workflow_agents.clear();
    let mut child = workflow_task_for_agent_dashboard(
        "child",
        "child-agent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    child.task_type = TaskType::Subagent;
    child.parent_task_id = Some(parent.id.clone());
    child.name = Some("Child task".to_string());
    child.workflow_agents.clear();
    state.replace_workflow_tasks_for_test(vec![parent, child]);

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw collapsed tree");
    let collapsed = format!("{:?}", terminal.backend().buffer());
    assert!(collapsed.contains("Parent task"));
    let view = crate::surfaces::view(&state, state.command_surface.as_ref().unwrap(), 120);
    assert!(
        !view
            .items
            .iter()
            .any(|item| item.title.contains("Child task"))
    );

    let tx = state.event_tx.clone();
    crate::command_surface_actions::handle_command_surface_key(
        &mut state,
        crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('x'),
            crossterm::event::KeyModifiers::CONTROL,
        ),
        &tx,
    );
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw expanded tree");
    let expanded = format!("{:?}", terminal.backend().buffer());
    assert!(expanded.contains("▾ Parent task"));
    assert!(expanded.contains("Child task"));
}

#[test]
fn workflows_panel_renders_contextual_action_hints_for_selected_task() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    state.replace_workflow_tasks_for_test(vec![BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::Running,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Summarize architecture".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: None,
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 12))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Tab to switch tabs"));
    assert!(rendered.contains("Ctrl+S to stop the run"));
    assert!(rendered.contains("Esc to close"));

    let mut completed_task = state.workflow_tasks()[0].clone();
    completed_task.status = TaskStatus::Completed;
    state.replace_workflow_tasks_for_test(vec![completed_task]);
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw terminal task");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Tab to switch tabs"));
    assert!(!rendered.contains("Ctrl+S to stop the run"));
    assert!(rendered.contains("Esc to close"));
}

#[test]
fn workflows_surface_shows_transcript_hint_only_for_a_revisioned_child() {
    let mut state = test_state();
    let mut child = workflow_task_for_agent_dashboard(
        "child",
        "child-agent",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    child.task_type = TaskType::Subagent;
    state.replace_workflow_tasks_for_test(vec![child.clone()]);
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    assert!(!frame_string(&mut state, 120, 34).contains("Ctrl+R to read the transcript"));
    child.publication_revision = Some(7);
    state.replace_workflow_tasks_for_test(vec![child]);
    assert!(frame_string(&mut state, 120, 34).contains("Ctrl+R to read the transcript"));
}

#[test]
fn workflows_panel_renders_foreground_action_hint_for_backgrounded_main_session() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    state.replace_workflow_tasks_for_test(vec![BackgroundTaskSummary {
        id: "task-main".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::Running,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Long answer".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: None,
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: None,
        pending_tool_call: None,
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(4_000),
        continuation: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 12))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Ctrl+F to bring the run to the foreground"));
}

#[test]
fn workflows_panel_renders_approval_action_hint_for_selected_background_approval() {
    let mut state = test_state();
    crate::surfaces::goals_workflows::open_workflows_for_test(&mut state);
    state.replace_workflow_tasks_for_test(vec![BackgroundTaskSummary {
        id: "task-approval".to_string(),
        parent_task_id: None,
        task_type: TaskType::MainSession,
        status: TaskStatus::ApprovalRequired,
        is_backgrounded: true,
        lifetime: TaskLifetime::Task,
        description: "Needs approval".to_string(),
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: None,
        command: None,
        agent_type: Some("main-session".to_string()),
        server: None,
        tool: Some("bash".to_string()),
        pending_tool_call: Some(orca_core::task_types::PendingToolCallSummary {
            id: "mock-tool-1".to_string(),
            name: "bash".to_string(),
            action: orca_core::approval_types::ActionKind::Write,
            target: Some("cargo test".to_string()),
            arguments: "{}".to_string(),
            mcp_definition_changed: false,
            mcp_definition_change: None,
            mcp_definition_digest: None,
        }),
        name: None,
        workflow_run_id: None,
        phase_count: None,
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: Vec::new(),
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: Some(1_000),
        continuation: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }]);
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 12))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("Ctrl+A to review approval"));
    assert!(rendered.contains("Ctrl+S to stop the run"));
}

fn dock_agent(id: &str, status: TaskStatus) -> BackgroundTaskSummary {
    let mut task = workflow_task_for_agent_dashboard(
        id,
        id,
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.id = id.to_string();
    task.task_type = TaskType::Subagent;
    task.status = status;
    task
}

fn dock_ids(rows: &[&BackgroundTaskSummary]) -> Vec<String> {
    rows.iter().map(|task| task.id.clone()).collect()
}

#[test]
fn the_dock_keeps_an_agent_that_needs_approval_past_the_cap() {
    let cap = 4;
    let mut tasks: Vec<_> = (0..cap + 2)
        .map(|i| dock_agent(&format!("a{i}"), TaskStatus::Running))
        .collect();
    tasks[cap + 1].status = TaskStatus::ApprovalRequired;
    let visible: Vec<_> = tasks.iter().collect();
    let rows = super::dock_rows(&visible, Default::default(), cap);
    assert_eq!(rows.len(), cap);
    assert_eq!(dock_ids(&rows), ["a0", "a1", "a2", "a5"]);
}

#[test]
fn the_dock_keeps_the_selected_agent_past_the_cap() {
    let cap = 4;
    let tasks: Vec<_> = (0..cap + 2)
        .map(|i| dock_agent(&format!("a{i}"), TaskStatus::Running))
        .collect();
    let visible: Vec<_> = tasks.iter().collect();
    let rows = super::dock_rows(
        &visible,
        crate::workflow_panel::AgentDockFocus {
            selected: Some("a5"),
            ..Default::default()
        },
        cap,
    );
    assert_eq!(rows.len(), cap);
    assert_eq!(dock_ids(&rows), ["a0", "a1", "a2", "a5"]);
}

#[test]
fn the_dock_draws_every_agent_in_start_order_under_the_cap() {
    let cap = 4;
    let mut tasks: Vec<_> = (0..cap)
        .map(|i| dock_agent(&format!("a{i}"), TaskStatus::Running))
        .collect();
    tasks[cap - 1].status = TaskStatus::ApprovalRequired;
    let visible: Vec<_> = tasks.iter().collect();
    let rows = super::dock_rows(
        &visible,
        crate::workflow_panel::AgentDockFocus {
            selected: Some("a1"),
            ..Default::default()
        },
        cap,
    );
    assert_eq!(dock_ids(&rows), ["a0", "a1", "a2", "a3"]);
}

fn workflow_task_for_agent_dashboard(
    workflow_name: &str,
    call_suffix: &str,
    status: orca_core::workflow_types::WorkflowAgentStatus,
) -> BackgroundTaskSummary {
    BackgroundTaskSummary {
        id: format!("task-{workflow_name}"),
        parent_task_id: None,
        task_type: TaskType::Workflow,
        status: TaskStatus::Running,
        is_backgrounded: false,
        lifetime: TaskLifetime::Task,
        description: workflow_name.to_string(),
        command: None,
        agent_type: None,
        server: None,
        tool: None,
        pending_tool_call: None,
        name: Some(workflow_name.to_string()),
        workflow_run_id: Some(format!("run-{workflow_name}")),
        phase_count: Some(1),
        workflow_progress: None,
        workflow_phases: Vec::new(),
        workflow_agents: vec![orca_core::task_types::WorkflowAgentTaskSummary {
            call_id: format!("agent-{call_suffix}"),
            call_path: format!("root:{call_suffix}"),
            team: Some(call_suffix.to_string()),
            status,
            attempt: 1,
            max_attempts: 2,
            previous_errors: Vec::new(),
            error: None,
            transcript_path: None,
            started_at_ms: Some(1_000),
            completed_at_ms: Some(4_000),
            usage: Some(orca_core::cost_types::UsageTotals {
                input_tokens: 120,
                output_tokens: 30,
                cache_tokens: 10,
                estimated_cost_usd: 0.0000252,
                service: Default::default(),
            }),
            continuation: None,
        }],
        workflow_script_path: None,
        workflow_launch_input: None,
        workflow_final_summary: None,
        workflow_failure_count: 0,
        usage: None,
        subagent_current_activity: None,
        subagent_activity_history: Vec::new(),
        subagent_child_thread_id: None,
        subagent_batch_id: None,
        subagent_batch_size: None,
        subagent_turn: None,
        last_activity_at_ms: None,
        continuation: None,
        created_at_ms: 1_000,
        sequence: 0,
        started_at_ms: Some(1_000),
        completed_at_ms: None,
        result: None,
        error: None,
        retry_count: 0,
        output_truncated: false,
        publication_revision: None,
    }
}

#[test]
fn workflow_panel_labels_retry_and_truncated_output() {
    let mut task = workflow_task_for_agent_dashboard(
        "audit",
        "agent-1",
        orca_core::workflow_types::WorkflowAgentStatus::Running,
    );
    task.retry_count = 2;
    task.output_truncated = true;

    let detail = task_detail_label(&task);
    assert!(detail.contains("retried 2"));
    assert!(detail.contains("output truncated"));
}

#[test]
fn composer_layout_counts_soft_wrapped_visual_lines() {
    let textarea = TextArea::from(vec!["alpha bravo charlie".to_string()]);
    let theme = Theme::named(ThemeName::Dark);

    let layout = composer_visual_layout(12, &textarea, &theme);
    assert_eq!(composer_input_height(&layout), 5);
}

#[test]
fn composer_renders_two_rules_and_a_prompt_without_side_borders() {
    let mut state = test_state();
    let theme = Theme::named(ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 12))
        .expect("test backend");
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let input = state.viewport.input_area.expect("composer area");
    assert_eq!(input.height, 3);
    let row = |y: u16| -> String {
        (0..input.width)
            .map(|x| buffer[(input.x + x, y)].symbol().to_string())
            .collect()
    };
    assert_eq!(row(input.y), "─".repeat(60));
    assert_eq!(row(input.y + 2), "─".repeat(60));
    assert!(row(input.y + 1).starts_with(" › "));
    assert!(!row(input.y + 1).contains('│'));
    assert!(!format!("{:?}", buffer).contains("Input"));
}

#[test]
fn composer_click_target_accounts_for_prompt_and_top_rule() {
    let textarea = TextArea::from(["hello world"]);
    let area = Rect::new(0, 20, 60, 3);
    assert_eq!(composer_click_target(&textarea, area, 3, 21), Some((0, 0)));
    assert_eq!(composer_click_target(&textarea, area, 9, 21), Some((0, 6)));
    assert_eq!(composer_click_target(&textarea, area, 9, 20), None);
    assert_eq!(composer_click_target(&textarea, area, 1, 21), None);
}

#[test]
fn composer_cursor_layout_tracks_ascii_and_cjk_display_columns() {
    let mut textarea = TextArea::from(["ab界c"]);
    textarea.move_cursor(ratatui_textarea::CursorMove::Jump(0, 3));

    let layout = textarea_visual_layout(&textarea, 20);

    assert_eq!(layout.cursor_visual_row, 0);
    assert_eq!(layout.cursor_display_col, 4);
    assert_eq!(layout.lines[0].to_string(), "ab界c");
}

#[test]
fn composer_cursor_layout_tracks_combining_and_emoji_widths() {
    let mut textarea = TextArea::from(["e\u{301}🙂x"]);
    textarea.move_cursor(ratatui_textarea::CursorMove::Jump(0, 3));

    let layout = textarea_visual_layout(&textarea, 20);

    assert_eq!(
        layout.cursor_display_col,
        UnicodeWidthStr::width("e\u{301}🙂")
    );
}

#[test]
fn composer_grapheme_layout_tracks_extended_emoji_widths() {
    for grapheme in ["👍🏽", "👨‍👩‍👧‍👦", "1️⃣"] {
        let text = format!("a{grapheme}b");
        let mut textarea = TextArea::from([text.as_str()]);
        textarea.move_cursor(ratatui_textarea::CursorMove::Jump(
            0,
            (1 + grapheme.chars().count()) as u16,
        ));

        let layout = textarea_visual_layout(&textarea, 20);

        assert_eq!(layout.cursor_visual_row, 0, "{grapheme:?}");
        assert_eq!(
            layout.cursor_display_col,
            1 + UnicodeWidthStr::width(grapheme),
            "{grapheme:?}"
        );
        assert_eq!(layout.lines[0].to_string(), text, "{grapheme:?}");
    }
}

#[test]
fn composer_internal_grapheme_cursor_uses_rendered_lead_column() {
    for grapheme in ["e\u{301}", "👍🏽", "1️⃣"] {
        let mut textarea = TextArea::from([grapheme]);
        textarea.move_cursor(ratatui_textarea::CursorMove::Forward);

        let layout = textarea_visual_layout(&textarea, 20);

        assert_eq!(textarea.cursor(), (0, 1), "{grapheme:?}");
        assert_eq!(layout.cursor_visual_row, 0, "{grapheme:?}");
        assert_eq!(layout.cursor_display_col, 0, "{grapheme:?}");
    }
}

#[test]
fn composer_internal_grapheme_keeps_intact_width_and_cursor_cell() {
    for (text, width, cursor_grapheme) in [("e\u{301}x", 2, "e\u{301}"), ("👍🏽x", 3, "👍🏽")]
    {
        let mut textarea = TextArea::from([text]);
        textarea.move_cursor(ratatui_textarea::CursorMove::Forward);

        let layout = textarea_visual_layout(&textarea, width);
        let area = Rect::new(0, 0, width as u16, 1);
        let mut buffer = ratatui::buffer::Buffer::empty(area);
        ratatui::widgets::Widget::render(
            Paragraph::new(layout.lines.clone()),
            area,
            &mut buffer,
        );

        assert_eq!(layout.lines.len(), 1, "{text:?}");
        assert_eq!(layout.lines[0].to_string(), text, "{text:?}");
        assert_eq!(layout.lines[0].width(), width, "{text:?}");
        assert_eq!(layout.cursor_display_col, 0, "{text:?}");
        assert_eq!(buffer[(0, 0)].symbol(), cursor_grapheme, "{text:?}");
        assert!(
            buffer[(0, 0)]
                .style()
                .add_modifier
                .contains(Modifier::REVERSED),
            "{text:?}"
        );
    }
}

#[test]
fn composer_internal_grapheme_exact_width_uses_rendered_lead_cell() {
    for (grapheme, width) in [("e\u{301}", 1), ("👍🏽", 2), ("1️⃣", 2)] {
        let mut textarea = TextArea::from([grapheme]);
        textarea.move_cursor(ratatui_textarea::CursorMove::Forward);

        let layout = textarea_visual_layout(&textarea, width);
        let inner = Rect::new(7, 9, width as u16, 1);

        assert_eq!(layout.lines.len(), 1, "{grapheme:?}");
        assert_eq!(layout.lines[0].to_string(), grapheme, "{grapheme:?}");
        assert_eq!(layout.lines[0].width(), width, "{grapheme:?}");
        assert_eq!(layout.lines[0].spans.len(), 1, "{grapheme:?}");
        assert_eq!(layout.lines[0].spans[0].content.as_ref(), grapheme);
        assert_eq!(layout.lines[0].spans[0].style, textarea.cursor_style());
        assert_eq!(layout.cursor_visual_row, 0, "{grapheme:?}");
        assert_eq!(layout.cursor_display_col, 0, "{grapheme:?}");
        assert_eq!(
            visible_textarea_cursor(&layout, inner),
            Some(Position::new(inner.x, inner.y)),
            "{grapheme:?}"
        );
    }
}

#[test]
fn composer_click_on_internal_grapheme_cursor_cell_preserves_logical_index() {
    for grapheme in ["e\u{301}", "👍🏽", "1️⃣"] {
        let width = 4;
        let mut textarea = TextArea::from([grapheme]);
        textarea.move_cursor(ratatui_textarea::CursorMove::Forward);
        let layout = textarea_visual_layout(&textarea, width);
        // `composer_click_target` always carves the prompt/rule chrome out of
        // `area`; pad the outer rect so the resulting inner rect keeps the
        // same width x 1 shape this test exercises, then click its origin.
        let area = Rect::new(10, 5, width as u16 + 3, 1 + 2);
        let inner = composer_inner(area);

        assert_eq!(layout.cursor_display_col, 0, "{grapheme:?}");
        assert_eq!(
            composer_click_target(&textarea, area, inner.x, inner.y),
            Some((0, 1)),
            "{grapheme:?}"
        );
    }
}

#[test]
fn composer_grapheme_wrap_keeps_extended_emoji_clusters_intact() {
    for grapheme in ["👍🏽", "👨‍👩‍👧‍👦", "1️⃣"] {
        let text = grapheme.repeat(2);
        let mut textarea = TextArea::from([text.as_str()]);
        textarea.move_cursor(ratatui_textarea::CursorMove::Jump(
            0,
            grapheme.chars().count() as u16,
        ));

        let layout = textarea_visual_layout(&textarea, 2);

        assert_eq!(
            rendered_text(&layout.lines),
            [grapheme, grapheme],
            "{grapheme:?}"
        );
        assert_eq!(layout.cursor_visual_row, 1, "{grapheme:?}");
        assert_eq!(layout.cursor_display_col, 0, "{grapheme:?}");
    }
}

#[test]
fn composer_grapheme_exact_width_end_uses_styled_synthetic_row() {
    for grapheme in ["👍🏽", "👨‍👩‍👧‍👦", "1️⃣"] {
        let mut textarea = TextArea::from([grapheme]);
        textarea.move_cursor(ratatui_textarea::CursorMove::End);

        let layout = textarea_visual_layout(&textarea, UnicodeWidthStr::width(grapheme));

        assert_eq!(layout.lines.len(), 2, "{grapheme:?}");
        assert_eq!(layout.lines[0].to_string(), grapheme, "{grapheme:?}");
        assert_eq!(layout.cursor_visual_row, 1, "{grapheme:?}");
        assert_eq!(layout.cursor_display_col, 0, "{grapheme:?}");
        assert_eq!(layout.lines[1].to_string(), " ", "{grapheme:?}");
        assert_eq!(
            layout.lines[1].spans[0].style,
            textarea.cursor_style(),
            "{grapheme:?}"
        );
    }
}

#[test]
fn composer_combining_only_grapheme_keeps_cursor_and_click_target() {
    let text = "\u{301}";
    let mut textarea = TextArea::from([text]);
    textarea.move_cursor(ratatui_textarea::CursorMove::End);

    let layout = textarea_visual_layout(&textarea, 4);

    assert_eq!(textarea.cursor(), (0, 1));
    assert_eq!(layout.lines[0].to_string(), format!(" {text}"));
    assert_eq!(layout.cursor_visual_row, 0);
    assert_eq!(layout.cursor_display_col, 0);
    assert_eq!(
        layout.lines[0].spans.last().unwrap().style,
        textarea.cursor_style()
    );
    let area = Rect::new(0, 0, 4 + 3, 1 + 2);
    let inner = composer_inner(area);
    assert_eq!(
        composer_click_target(&textarea, area, inner.x, inner.y),
        Some((0, 1))
    );
}

#[test]
fn composer_combining_only_grapheme_survives_buffer_render_with_cursor() {
    let text = "\u{301}";
    let mut textarea = TextArea::from([text]);
    textarea.move_cursor(ratatui_textarea::CursorMove::End);
    let layout = textarea_visual_layout(&textarea, 4);
    let area = Rect::new(0, 0, 4, 1);
    let mut buffer = ratatui::buffer::Buffer::empty(area);

    ratatui::widgets::Widget::render(Paragraph::new(layout.lines), area, &mut buffer);

    assert_eq!(buffer[(0, 0)].symbol(), format!(" {text}"));
    assert!(
        buffer[(0, 0)]
            .style()
            .add_modifier
            .contains(Modifier::REVERSED)
    );
}

#[test]
fn composer_leading_combining_mark_attaches_without_losing_logical_start() {
    let text = "\u{301}a";
    let mut textarea = TextArea::from([text]);

    let start_layout = textarea_visual_layout(&textarea, 4);
    textarea.move_cursor(ratatui_textarea::CursorMove::Forward);
    let after_mark_layout = textarea_visual_layout(&textarea, 4);

    assert_eq!(start_layout.lines[0].to_string(), text);
    assert_eq!(start_layout.cursor_display_col, 0);
    assert_eq!(after_mark_layout.cursor_display_col, 0);
    let click_area = Rect::new(0, 0, 4 + 3, 1 + 2);
    let click_inner = composer_inner(click_area);
    assert_eq!(
        composer_click_target(&textarea, click_area, click_inner.x, click_inner.y),
        Some((0, 1))
    );
    let area = Rect::new(0, 0, 4, 1);
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    ratatui::widgets::Widget::render(Paragraph::new(start_layout.lines), area, &mut buffer);
    assert_eq!(buffer[(0, 0)].symbol(), "a");
}

#[test]
fn composer_zero_width_controls_preserve_source_order() {
    for text in [
        "a\u{200f}b",
        "a\u{200e}b",
        "a\u{200b}b",
        "a\u{2060}b",
        "\u{301}a",
    ] {
        let textarea = TextArea::from([text]);

        let layout = textarea_visual_layout(&textarea, 10);

        assert_eq!(layout.lines[0].to_string(), text, "{text:?}");
    }
}

#[test]
fn composer_layout_tokenizes_each_logical_line_once() {
    let textarea = TextArea::from(["x".repeat(50_000)]);
    reset_textarea_grapheme_tokenization_count();

    let layout = textarea_visual_layout(&textarea, 10);

    assert!(layout.lines.len() > 1_000);
    assert_eq!(textarea_grapheme_tokenization_count(), 1);
}

#[test]
fn composer_frame_reuses_the_height_layout_for_rendering() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::from(["x".repeat(500)]);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();
    reset_textarea_grapheme_tokenization_count();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    assert_eq!(textarea_grapheme_tokenization_count(), 1);
}

#[test]
fn hardware_cursor_matches_idle_composer_software_cursor() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    textarea.insert_str("ab界");
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    terminal
        .backend_mut()
        .assert_cursor_position(Position::new(7, 7));
    assert!(
        terminal.backend().buffer()[(7, 7)]
            .modifier
            .contains(Modifier::REVERSED)
    );
}

#[test]
fn hardware_cursor_matches_wrapped_cjk_composer_software_cursor() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    textarea.insert_str("界界界界");
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(8, 10)).unwrap();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    terminal
        .backend_mut()
        .assert_cursor_position(Position::new(7, 7));
    assert!(
        terminal.backend().buffer()[(7, 7)]
            .modifier
            .contains(Modifier::REVERSED)
    );
}

#[test]
fn main_composer_internal_grapheme_cursor_uses_rendered_lead_cell() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    for grapheme in ["1️⃣", "👍🏽", "e\u{301}"] {
        let mut state = test_state();
        let mut textarea =
            crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
        textarea.insert_str(grapheme);
        textarea.move_cursor(ratatui_textarea::CursorMove::Head);
        textarea.move_cursor(ratatui_textarea::CursorMove::Forward);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();

        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .unwrap();

        let cursor = Position::new(3, 7);
        assert_eq!(textarea.cursor(), (0, 1), "{grapheme:?}");
        assert_eq!(textarea.lines(), &[grapheme.to_string()], "{grapheme:?}");
        terminal.backend_mut().assert_cursor_position(cursor);
        let buffer = terminal.backend().buffer();
        assert!(
            buffer[cursor].modifier.contains(Modifier::REVERSED),
            "{grapheme:?}: {:?}",
            buffer[cursor]
        );
        assert!(
            buffer
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains(grapheme),
            "{grapheme:?}"
        );
    }
}

#[test]
fn unrenderable_wide_cursor_grapheme_hides_hardware_cursor() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let visible = TextArea::from(["a"]);
    let unrenderable = TextArea::from(["界"]);
    let (backend, events) = RecordingBackend::new(1, 1);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();

    terminal
        .draw(|frame| {
            render_textarea_surface(frame, frame.area(), &visible, None, &theme, true);
        })
        .unwrap();
    assert_eq!(
        take_cursor_events(&events),
        [CursorEvent::Show, CursorEvent::Move(Position::new(0, 0))]
    );

    terminal
        .draw(|frame| {
            render_textarea_surface(frame, frame.area(), &unrenderable, None, &theme, true);
        })
        .unwrap();

    let cursor_events = take_cursor_events(&events);
    assert_eq!(cursor_events, [CursorEvent::Hide]);
    assert!(
        terminal
            .backend()
            .inner
            .buffer()
            .content()
            .iter()
            .all(|cell| !cell.modifier.contains(Modifier::REVERSED))
    );
}

#[test]
fn exact_width_synthetic_row_completed_draw_uses_next_row_first_cell() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut textarea = TextArea::from(["界"]);
    textarea.move_cursor(ratatui_textarea::CursorMove::End);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(2, 2)).unwrap();

    terminal
        .draw(|frame| {
            render_textarea_surface(frame, frame.area(), &textarea, None, &theme, true);
        })
        .unwrap();

    let cursor = Position::new(0, 1);
    terminal.backend_mut().assert_cursor_position(cursor);
    let cursor_cell = &terminal.backend().buffer()[cursor];
    assert_eq!(cursor_cell.symbol(), " ");
    assert!(cursor_cell.modifier.contains(Modifier::REVERSED));
}

#[test]
fn editable_conversation_states_expose_the_hardware_cursor() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);

    for status in [
        AppStatus::Idle,
        AppStatus::Running,
        AppStatus::Compacting,
        AppStatus::WaitingUserInput,
    ] {
        let mut state = test_state();
        state.status = status.clone();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();

        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .unwrap();

        terminal
            .backend_mut()
            .assert_cursor_position(Position::new(3, 7));
        assert!(
            terminal.backend().buffer()[(3, 7)]
                .modifier
                .contains(Modifier::REVERSED),
            "{status:?}"
        );
    }
}

#[test]
fn composer_popups_keep_the_hardware_cursor() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);

    for popup in ["slash", "mention"] {
        let mut state = test_state();
        match popup {
            "slash" => {
                state.slash_menu = Some(SlashMenu {
                    items: vec![SlashMenuItem {
                        command: "/help".to_string(),
                        description: "show help".to_string(),
                    }],
                    selected: 0,
                });
            }
            "mention" => {
                state.mention.phase = Some(SearchPhase::Scanning);
            }
            _ => unreachable!(),
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();

        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .unwrap();

        terminal
            .backend_mut()
            .assert_cursor_position(Position::new(3, 7));
    }
}

#[test]
fn compact_tall_slash_menu_keeps_cursor_on_reversed_composer_cell() {
    let mut state = test_state();
    state.slash_menu = Some(SlashMenu {
        items: (0..12)
            .map(|index| SlashMenuItem {
                command: format!("/command-{index:02}"),
                description: format!("command {index}"),
            })
            .collect(),
        selected: 11,
    });
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 16)).unwrap();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    let cursor = Position::new(3, 13);
    terminal.backend_mut().assert_cursor_position(cursor);
    let cursor_cell = &terminal.backend().buffer()[cursor];
    assert_eq!(cursor_cell.symbol(), " ");
    assert!(cursor_cell.modifier.contains(Modifier::REVERSED));
    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("Commands"));
    assert!(rendered.contains("/command-10"));
    assert!(rendered.contains("› /command-11"));
    assert!(!rendered.contains("/command-09"));
    assert!(rendered.contains("Enter to run · Tab to complete"));
}

#[test]
fn compact_tall_mention_menu_keeps_cursor_on_reversed_composer_cell() {
    let mut state = test_state();
    state.mention.candidates = (0..12)
        .map(|index| {
            orca_runtime::mentions::MentionCandidate::from_file_match(
                &orca_file_search::SearchMatch {
                    root: std::path::PathBuf::from("/workspace"),
                    path: format!("file-{index:02}.rs"),
                    kind: orca_file_search::MatchKind::File,
                    score: 1,
                    indices: Vec::new(),
                },
            )
        })
        .collect();
    state.mention.selected = 11;
    state.mention.phase = Some(SearchPhase::Scanning);
    state.mention.progress.scanned_paths = 42;
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 16)).unwrap();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    let cursor = Position::new(3, 13);
    terminal.backend_mut().assert_cursor_position(cursor);
    let cursor_cell = &terminal.backend().buffer()[cursor];
    assert_eq!(cursor_cell.symbol(), " ");
    assert!(cursor_cell.modifier.contains(Modifier::REVERSED));
    let rendered = format!("{:?}", terminal.backend().buffer());
    assert!(rendered.contains("Mentions"));
    assert!(rendered.contains("file-10.rs"));
    assert!(rendered.contains("› file-11.rs"));
    assert!(!rendered.contains("file-09.rs"));
    assert!(rendered.contains("Scanning… 42 paths"));
}

#[test]
fn vim_modes_keep_the_hardware_cursor_on_the_software_cursor() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);

    for (mode, cursor_color) in [
        (crate::vim::VimMode::Insert, theme.border),
        (crate::vim::VimMode::Normal, theme.warning),
        (crate::vim::VimMode::Visual, theme.approval),
    ] {
        let mut state = test_state();
        let mut vim = crate::vim::VimState::new(true);
        vim.mode = mode;
        let textarea = crate::composer_textarea::make_textarea(&vim, &theme);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();

        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .unwrap();

        terminal
            .backend_mut()
            .assert_cursor_position(Position::new(3, 7));
        let cursor_cell = &terminal.backend().buffer()[(3, 7)];
        let cursor_style = cursor_cell.style();
        assert_eq!(cursor_style.fg, Some(cursor_color), "{mode:?}");
        assert_eq!(cursor_style.bg, Some(Color::Reset), "{mode:?}");
        assert_eq!(cursor_style.underline_color, Some(Color::Reset), "{mode:?}");
        assert_eq!(cursor_style.add_modifier, Modifier::REVERSED, "{mode:?}");
        assert_eq!(cursor_style.sub_modifier, Modifier::empty(), "{mode:?}");
    }
}

fn assert_hidden_frame_does_not_move_composer_cursor(mut configure: impl FnMut(&mut AppState)) {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let (backend, events) = RecordingBackend::new(40, 10);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let mut state = test_state();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();
    let editable_events = take_cursor_events(&events);
    assert!(editable_events.contains(&CursorEvent::Show));
    assert!(
        editable_events
            .iter()
            .any(|event| matches!(event, CursorEvent::Move(_))),
        "{editable_events:?}"
    );

    configure(&mut state);
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();
    let hidden_events = take_cursor_events(&events);

    assert!(
        hidden_events.contains(&CursorEvent::Hide),
        "{hidden_events:?}"
    );
    assert!(
        !hidden_events
            .iter()
            .any(|event| matches!(event, CursorEvent::Move(_))),
        "{hidden_events:?}"
    );
}

#[test]
fn waiting_approval_frame_hides_the_hardware_cursor_without_moving_it() {
    assert_hidden_frame_does_not_move_composer_cursor(|state| {
        state.update(TuiEvent::ApprovalNeeded {
            key: interaction_key(TuiInteractionKind::Approval, "approval-1"),
            tool: "web_search".to_string(),
            target: Some("query".to_string()),
            preview: None,
            mcp_definition_changed: false,
        });
    });
}

#[test]
fn the_api_key_field_has_the_rounded_border_every_panel_has() {
    let mut state = test_state();
    state.status = AppStatus::Setup;
    state.setup_step = 1;
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = crate::composer_textarea::make_setup_textarea(&theme);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 20)).unwrap();
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();
    let rendered = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();

    assert!(rendered.contains("API Key"), "{rendered}");
    for corner in ["┌", "┐", "└", "┘"] {
        assert!(!rendered.contains(corner), "square corner {corner}");
    }
}

#[test]
fn setup_cursor_uses_masked_api_key_cell() {
    let mut state = test_state();
    state.status = AppStatus::Setup;
    state.setup_step = 1;
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut textarea = crate::composer_textarea::make_setup_textarea(&theme);
    textarea.insert_str("密钥abc");
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 20)).unwrap();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();

    // x=13: one border cell plus one padding cell in from the popup's
    // left edge (`panel_block`'s interior padding, I2), then the
    // textarea's own inset up to the masked cursor cell.
    let cursor = Position::new(13, 13);
    terminal.backend_mut().assert_cursor_position(cursor);
    let buffer = terminal.backend().buffer();
    let rendered = buffer
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(!rendered.contains("密钥abc"));
    assert!(!rendered.contains("密钥"));
    assert!(!rendered.contains('密'));
    assert!(!rendered.contains('钥'));
    assert!(!rendered.contains("abc"));
    assert!(rendered.contains("*****"));
    assert_eq!(buffer[cursor].symbol(), " ");
    assert!(buffer[cursor].modifier.contains(Modifier::REVERSED));
}

#[test]
fn setup_cursor_events_match_the_active_setup_step() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut textarea = crate::composer_textarea::make_setup_textarea(&theme);
    textarea.insert_str("密钥abc");

    for setup_step in [0, 1, 2] {
        let mut state = test_state();
        state.status = AppStatus::Setup;
        state.setup_step = setup_step;
        let (backend, events) = RecordingBackend::new(70, 20);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .unwrap();

        let cursor_events = take_cursor_events(&events);
        let moves = cursor_events
            .iter()
            .filter(|event| matches!(event, CursorEvent::Move(_)))
            .copied()
            .collect::<Vec<_>>();
        if setup_step == 1 {
            assert_eq!(
                cursor_events
                    .iter()
                    .filter(|event| **event == CursorEvent::Show)
                    .count(),
                1,
                "{cursor_events:?}"
            );
            assert_eq!(
                cursor_events
                    .iter()
                    .filter(|event| **event == CursorEvent::Hide)
                    .count(),
                0,
                "{cursor_events:?}"
            );
            // x=13: `panel_block`'s border-plus-padding inset (I2); see
            // `setup_cursor_uses_masked_api_key_cell`.
            assert_eq!(
                moves,
                [CursorEvent::Move(Position::new(13, 13))],
                "{cursor_events:?}"
            );
            let rendered = terminal
                .backend()
                .inner
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(!rendered.contains("密钥abc"));
            assert!(!rendered.contains("密钥"));
            assert!(!rendered.contains('密'));
            assert!(!rendered.contains('钥'));
            assert!(!rendered.contains("abc"));
            assert!(rendered.contains("*****"));
        } else {
            assert_eq!(
                cursor_events
                    .iter()
                    .filter(|event| **event == CursorEvent::Hide)
                    .count(),
                1,
                "{cursor_events:?}"
            );
            assert_eq!(
                cursor_events
                    .iter()
                    .filter(|event| **event == CursorEvent::Show)
                    .count(),
                0,
                "{cursor_events:?}"
            );
            assert!(moves.is_empty(), "{cursor_events:?}");
        }
    }
}

#[test]
fn welcome_step_renders_three_selectable_actions_with_focus_marker() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let mut state = test_state();
    state.status = AppStatus::Setup;
    state.setup_step = 0;
    state.setup_selection = crate::setup_actions::SETUP_EXIT_SELECTION;

    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 24)).expect("backend");
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");

    let rendered = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();

    // All three actions are visible as selectable rows.
    assert!(rendered.contains("Trust workspace"), "{rendered}");
    assert!(rendered.contains("Continue untrusted"), "{rendered}");
    assert!(rendered.contains("E  Exit"), "{rendered}");
    // The focus caret marks the currently selected row (Exit here).
    assert!(rendered.contains("› E  Exit"), "{rendered}");
}

#[test]
fn composer_cursor_hides_and_restores_across_consecutive_frames() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let (backend, events) = RecordingBackend::new(40, 10);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let mut state = test_state();

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();
    let first_idle_events = take_cursor_events(&events);
    assert_eq!(
        first_idle_events
            .iter()
            .filter(|event| **event == CursorEvent::Show)
            .count(),
        1,
        "{first_idle_events:?}"
    );
    assert_eq!(
        first_idle_events
            .iter()
            .filter(|event| **event == CursorEvent::Hide)
            .count(),
        0,
        "{first_idle_events:?}"
    );
    assert_eq!(
        first_idle_events
            .iter()
            .filter(|event| matches!(event, CursorEvent::Move(_)))
            .copied()
            .collect::<Vec<_>>(),
        [CursorEvent::Move(Position::new(3, 7))],
        "{first_idle_events:?}"
    );

    state.status = AppStatus::WaitingApproval;
    // `input_region` routes into the inline `Approval` slot only when a
    // dialog backs the status (matching `Interaction`'s
    // `user_input_dialog.is_some()` gate); without one it now falls
    // through to `Composer`, which would show the hardware cursor again
    // and defeat this test's purpose.
    state.approval_dialog = Some(ApprovalDialog {
        id: "1".into(),
        interaction: None,
        tool: "bash".into(),
        target: None,
        permission_kind: None,
        background_task_id: None,
        shown_mcp_definition_digest: None,
        selected: 0,
        options: ApprovalDialog::options_for("bash", None),
        diff: None,
        diff_scroll: 0,
    });
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();
    let waiting_events = take_cursor_events(&events);
    assert_eq!(
        waiting_events
            .iter()
            .filter(|event| **event == CursorEvent::Hide)
            .count(),
        1,
        "{waiting_events:?}"
    );
    assert_eq!(
        waiting_events
            .iter()
            .filter(|event| **event == CursorEvent::Show)
            .count(),
        0,
        "{waiting_events:?}"
    );
    assert!(
        !waiting_events
            .iter()
            .any(|event| matches!(event, CursorEvent::Move(_))),
        "{waiting_events:?}"
    );

    state.status = AppStatus::Idle;
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .unwrap();
    let second_idle_events = take_cursor_events(&events);
    assert_eq!(
        second_idle_events
            .iter()
            .filter(|event| **event == CursorEvent::Show)
            .count(),
        1,
        "{second_idle_events:?}"
    );
    assert_eq!(
        second_idle_events
            .iter()
            .filter(|event| **event == CursorEvent::Hide)
            .count(),
        0,
        "{second_idle_events:?}"
    );
    assert_eq!(
        second_idle_events
            .iter()
            .filter(|event| matches!(event, CursorEvent::Move(_)))
            .copied()
            .collect::<Vec<_>>(),
        [CursorEvent::Move(Position::new(3, 7))],
        "{second_idle_events:?}"
    );
}

#[test]
fn composer_combining_trailing_mark_keeps_cursor_and_click_target() {
    let text = "a \u{301}";
    let mut textarea = TextArea::from([text]);
    textarea.move_cursor(ratatui_textarea::CursorMove::End);

    let layout = textarea_visual_layout(&textarea, 10);

    assert_eq!(textarea.cursor(), (0, 3));
    assert_eq!(layout.lines[0].to_string(), format!("{text} "));
    assert_eq!(layout.cursor_visual_row, 0);
    assert_eq!(layout.cursor_display_col, UnicodeWidthStr::width(text));
    assert_eq!(
        layout.lines[0].spans.last().unwrap().style,
        textarea.cursor_style()
    );
    let click_area = Rect::new(0, 0, 10 + 3, 1 + 2);
    let click_inner = composer_inner(click_area);
    assert_eq!(
        composer_click_target(&textarea, click_area, click_inner.x + 2, click_inner.y),
        Some((0, 3))
    );
    let area = Rect::new(0, 0, 10, 1);
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    ratatui::widgets::Widget::render(Paragraph::new(layout.lines), area, &mut buffer);
    assert_eq!(buffer[(1, 0)].symbol(), " \u{301}");
    assert_eq!(buffer[(2, 0)].symbol(), " ");
}

#[test]
fn empty_composer_cursor_starts_at_origin_before_placeholder() {
    let mut textarea = TextArea::default();
    textarea.set_placeholder_text("hint");

    let layout = textarea_visual_layout(&textarea, 20);

    assert_eq!(layout.cursor_visual_row, 0);
    assert_eq!(layout.cursor_display_col, 0);
    assert_eq!(layout.lines.len(), 1);
    assert_eq!(layout.lines[0].spans[0].content.as_ref(), " ");
    assert_eq!(layout.lines[0].spans[0].style, textarea.cursor_style());
    assert_eq!(layout.lines[0].to_string(), " hint");
}

#[test]
fn composer_cursor_at_word_wrap_boundary_uses_next_visual_row() {
    let mut textarea = TextArea::from(["alpha bravo"]);
    textarea.move_cursor(ratatui_textarea::CursorMove::Jump(0, 6));

    let layout = textarea_visual_layout(&textarea, 6);

    assert_eq!(layout.cursor_visual_row, 1);
    assert_eq!(layout.cursor_display_col, 0);
}

#[test]
fn exact_width_line_end_creates_a_synthetic_cursor_row() {
    let mut textarea = TextArea::from(["abcdef"]);
    textarea.move_cursor(ratatui_textarea::CursorMove::End);

    let layout = textarea_visual_layout(&textarea, 6);

    assert_eq!(layout.lines.len(), 2);
    assert_eq!(layout.cursor_visual_row, 1);
    assert_eq!(layout.cursor_display_col, 0);
    assert_eq!(layout.lines[0].to_string(), "abcdef");
    assert_eq!(layout.lines[1].to_string(), " ");
    assert_eq!(layout.lines[1].spans[0].style, textarea.cursor_style());
}

#[test]
fn zero_width_layout_does_not_create_a_synthetic_cursor_row() {
    let mut textarea = TextArea::from(["abcdef"]);
    textarea.move_cursor(ratatui_textarea::CursorMove::End);

    let layout = textarea_visual_layout(&textarea, 0);

    assert_eq!(layout.lines.len(), 1);
}

#[test]
fn hard_wrapped_token_cursor_uses_display_width_within_chunk() {
    let mut textarea = TextArea::from(["界界界"]);
    textarea.move_cursor(ratatui_textarea::CursorMove::Jump(0, 2));

    let layout = textarea_visual_layout(&textarea, 4);

    assert_eq!(layout.cursor_visual_row, 1);
    assert_eq!(layout.cursor_display_col, 0);
}

#[test]
fn visible_composer_cursor_includes_origin_border_and_scroll() {
    let mut textarea = TextArea::from(["one", "two", "three", "four"]);
    textarea.set_block(Block::default().borders(Borders::ALL));
    textarea.move_cursor(ratatui_textarea::CursorMove::Bottom);
    textarea.move_cursor(ratatui_textarea::CursorMove::End);
    let area = Rect::new(10, 5, 12, 4);
    let inner = textarea.block().unwrap().inner(area);
    let layout = textarea_visual_layout(&textarea, inner.width as usize);

    assert_eq!(
        visible_textarea_cursor(&layout, inner),
        Some(ratatui::layout::Position::new(inner.x + 4, inner.y + 1))
    );
}

#[test]
fn masked_setup_layout_uses_mask_width_and_never_renders_secret() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut textarea = crate::composer_textarea::make_setup_textarea(&theme);
    textarea.insert_str("密钥abc");

    let layout = textarea_visual_layout(&textarea, 20);
    let rendered = layout.lines.iter().map(Line::to_string).collect::<String>();

    assert!(!rendered.contains("密钥abc"));
    assert!(rendered.contains("*****"));
    assert_eq!(layout.cursor_display_col, 5);
}

#[test]
fn masked_narrow_layout_wraps_by_mask_and_preserves_logical_selection() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let secret = "密钥abc";
    let mut textarea = crate::composer_textarea::make_setup_textarea(&theme);
    textarea.insert_str(secret);
    textarea.move_cursor(ratatui_textarea::CursorMove::Jump(0, 1));
    textarea.start_selection();
    textarea.move_cursor(ratatui_textarea::CursorMove::End);

    let layout = textarea_visual_layout(&textarea, 2);

    assert_eq!(rendered_text(&layout.lines), ["**", "**", "* "]);
    assert_eq!(layout.cursor_visual_row, 2);
    assert_eq!(layout.cursor_display_col, 1);
    assert_eq!(
        layout.lines[2].spans.last().unwrap().style,
        textarea.cursor_style()
    );
    let selection_style = theme.selection_style();
    let selected_chars = layout
        .lines
        .iter()
        .flat_map(|line| &line.spans)
        .filter(|span| span.style == selection_style)
        .map(|span| span.content.chars().filter(|ch| *ch == '*').count())
        .sum::<usize>();
    assert_eq!(selected_chars, 4);
    for span in layout.lines.iter().flat_map(|line| &line.spans) {
        assert!(
            span.content.chars().all(|ch| ch == '*' || ch == ' '),
            "secret fragment leaked in span {:?}",
            span.content
        );
    }
}

#[test]
fn monochrome_composer_selection_reverses_completed_buffer_cells() {
    let theme = monochrome_theme();
    let mut textarea = TextArea::from(["abc"]);
    textarea.set_cursor_style(Style::default());
    textarea.move_cursor(ratatui_textarea::CursorMove::Jump(0, 0));
    textarea.start_selection();
    textarea.move_cursor(ratatui_textarea::CursorMove::Jump(0, 2));
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(6, 1)).expect("test backend");

    terminal
        .draw(|frame| {
            render_textarea_surface(frame, frame.area(), &textarea, None, &theme, false);
        })
        .expect("draw");

    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(0, 0)].symbol(), "a");
    assert!(buffer[(0, 0)].modifier.contains(Modifier::REVERSED));
    assert!(buffer[(1, 0)].modifier.contains(Modifier::REVERSED));
    assert!(!buffer[(2, 0)].modifier.contains(Modifier::REVERSED));
}

#[test]
fn composer_click_maps_masked_and_cjk_display_cells() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut masked = crate::composer_textarea::make_setup_textarea(&theme);
    masked.insert_str("密钥abc");
    // `composer_click_target` now derives its hit-test rect from
    // `composer_inner` alone, independent of the textarea's own (setup-only)
    // block; the old ALL-borders block turned a 4x5 outer area into a 2x3
    // inner one, so pad a fresh outer area to make `composer_inner` yield
    // that same 2x3 shape the masked field wrapped into before.
    let area = Rect::new(10, 5, 2 + 3, 3 + 2);
    let inner = composer_inner(area);
    assert_eq!(
        composer_click_target(&masked, area, inner.x + 1, inner.y + 1),
        Some((0, 3))
    );

    let cjk = TextArea::from(["界a"]);
    let area = Rect::new(0, 0, 6 + 3, 1 + 2);
    let inner = composer_inner(area);
    assert_eq!(
        composer_click_target(&cjk, area, inner.x + 1, inner.y),
        Some((0, 0))
    );
    assert_eq!(
        composer_click_target(&cjk, area, inner.x + 2, inner.y),
        Some((0, 1))
    );
}

#[test]
fn composer_click_maps_extended_grapheme_cells_and_wrapped_boundaries() {
    for grapheme in ["👍🏽", "👨‍👩‍👧‍👦", "1️⃣"] {
        let text = format!("{grapheme}x");
        let textarea = TextArea::from([text.as_str()]);
        let area = Rect::new(0, 0, 6 + 3, 1 + 2);
        let inner = composer_inner(area);
        assert_eq!(
            composer_click_target(&textarea, area, inner.x + 1, inner.y),
            Some((0, 0)),
            "{grapheme:?}"
        );
        assert_eq!(
            composer_click_target(&textarea, area, inner.x + 2, inner.y),
            Some((0, grapheme.chars().count() as u16)),
            "{grapheme:?}"
        );

        let wrapped_text = grapheme.repeat(2);
        let wrapped = TextArea::from([wrapped_text.as_str()]);
        let wrapped_area = Rect::new(0, 0, 2 + 3, 2 + 2);
        let wrapped_inner = composer_inner(wrapped_area);
        assert_eq!(
            composer_click_target(&wrapped, wrapped_area, wrapped_inner.x, wrapped_inner.y + 1),
            Some((0, grapheme.chars().count() as u16)),
            "{grapheme:?}"
        );
    }
}

#[test]
fn composer_click_maps_word_wrap_and_synthetic_cursor_rows() {
    let area = Rect::new(0, 0, 6 + 3, 2 + 2);
    let inner = composer_inner(area);

    let wrapped = TextArea::from(["alpha bravo"]);
    assert_eq!(
        composer_click_target(&wrapped, area, inner.x, inner.y + 1),
        Some((0, 6))
    );

    let mut exact = TextArea::from(["abcdef"]);
    exact.move_cursor(ratatui_textarea::CursorMove::End);
    assert_eq!(
        composer_click_target(&exact, area, inner.x, inner.y + 1),
        Some((0, 6))
    );
}

#[test]
fn hardware_cursor_rejects_empty_and_non_left_aligned_surfaces() {
    let textarea = TextArea::default();
    let layout = textarea_visual_layout(&textarea, 10);
    assert_eq!(visible_textarea_cursor(&layout, Rect::ZERO), None);

    let mut centered = TextArea::default();
    centered.set_alignment(ratatui::layout::HorizontalAlignment::Center);
    let layout = textarea_visual_layout(&centered, 10);
    assert_eq!(
        visible_textarea_cursor(&layout, Rect::new(3, 4, 10, 1)),
        None
    );

    let mut layout = textarea_visual_layout(&TextArea::from(["abc"]), 10);
    layout.cursor_display_col = 10;
    assert_eq!(
        visible_textarea_cursor(&layout, Rect::new(3, 4, 10, 1)),
        None
    );

    layout.cursor_display_col = 2;
    assert_eq!(
        visible_textarea_cursor(&layout, Rect::new(u16::MAX - 1, 4, 10, 1)),
        None
    );

    layout.cursor_visual_row = layout.lines.len();
    assert_eq!(
        visible_textarea_cursor(&layout, Rect::new(3, 4, 10, 1)),
        None
    );
}

#[test]
fn hardware_cursor_includes_nonzero_origin_without_block() {
    let mut textarea = TextArea::from(["abc"]);
    textarea.move_cursor(ratatui_textarea::CursorMove::End);
    let layout = textarea_visual_layout(&textarea, 10);

    assert_eq!(layout.lines[0].to_string(), "abc ");
    assert_eq!(
        visible_textarea_cursor(&layout, Rect::new(7, 9, 10, 1)),
        Some(ratatui::layout::Position::new(10, 9))
    );
}

#[test]
fn composer_render_soft_wraps_long_pasted_lines() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::from(vec!["alpha bravo charlie".to_string()]);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(12, 8))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(rendered.contains("alpha"));
    assert!(rendered.contains("bravo"));
    assert!(rendered.contains("charlie"));
}

#[test]
fn composer_cursor_at_wrap_boundary_belongs_to_next_visual_line() {
    let mut textarea = TextArea::default();
    for ch in "alpha bravo".chars() {
        textarea.insert_char(ch);
    }
    for _ in 0.."bravo".chars().count() {
        textarea.move_cursor(ratatui_textarea::CursorMove::Back);
    }

    let layout = textarea_visual_layout(&textarea, 6);

    assert_eq!(layout.cursor_visual_row, 1);
}

/// Wrapped height the scroll math sees for `text` at `width` — the same
/// `Paragraph::line_count` call `render_live_messages` uses.
fn measured_rows(text: &str, width: u16) -> usize {
    Paragraph::new(Line::from(text))
        .wrap(Wrap { trim: false })
        .line_count(width)
}

#[test]
fn line_count_matches_ratatui_word_wrap() {
    assert_eq!(measured_rows("alpha bravo charlie", 10), 3);
}

#[test]
fn line_count_hard_wraps_long_tokens() {
    assert_eq!(measured_rows("abcdefghijkl", 5), 3);
}

#[test]
fn line_count_keeps_hyphenated_tokens_whole() {
    // ratatui breaks only on whitespace, so "bb-cc-dd" is one 8-wide token that
    // wraps as a unit after "aa": "aa" / "bb-cc-" / "dd" = 3 rows. A measure that
    // also broke on '-' would pack tighter and undercount to 2, under-scrolling the
    // newest content out of view.
    assert_eq!(measured_rows("aa bb-cc-dd", 6), 3);
}

#[test]
fn complete_assistant_line_advances_only_the_tail_message_revision() {
    let mut state = test_state();
    state.push_message(ChatMessage::User("prompt".to_string()));
    state.update(TuiEvent::MessageDelta("alpha bravo charlie\n".to_string()));
    let before = state.transcript.message_revisions.clone();

    state.update(TuiEvent::MessageDelta(" delta".to_string()));

    assert_eq!(state.transcript.message_revisions[0], before[0]);
    assert_eq!(state.transcript.message_revisions[1], before[1]);

    state.update(TuiEvent::MessageDelta("\n".to_string()));

    assert_eq!(state.transcript.message_revisions[0], before[0]);
    assert_ne!(state.transcript.message_revisions[1], before[1]);
}

#[test]
fn delivery_frames_show_labels_and_markdown() {
    use orca_runtime::schedules::delivery::DeliveryKind;

    for (label, body, kind, width, expected) in [
        (
            "Daily report",
            Some("First **finding**.\n\nSecond paragraph."),
            DeliveryKind::Report,
            80,
            vec![
                "Daily report",
                "      First finding.",
                "      Second paragraph.",
            ],
        ),
        (
            "Daily failed",
            Some("Provider timed out."),
            DeliveryKind::Report,
            80,
            vec!["Daily failed", "      Provider timed out."],
        ),
        (
            "Daily failed. Task paused after 3 failed runs.",
            Some("Provider timed out."),
            DeliveryKind::Report,
            80,
            vec![
                "Task paused after 3 failed runs.",
                "      Provider timed out.",
            ],
        ),
        (
            "Alarm due: check CI",
            None,
            DeliveryKind::Alarm,
            80,
            vec!["Alarm due: check CI"],
        ),
        (
            "A long report label that must wrap without losing words",
            None,
            DeliveryKind::Report,
            32,
            vec!["A long report label", "without losing", "      words"],
        ),
    ] {
        let mut state = test_state();
        let theme = Theme::named(orca_core::config::ThemeName::Dark);
        let mut delivery = crate::test_support::delivery("one", label, body);
        delivery.kind = kind;
        state.update(TuiEvent::Delivery(delivery));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 22)).unwrap();
        terminal
            .draw(|frame| render(frame, &mut state, &TextArea::default(), &theme))
            .unwrap();
        let drawn = format!("{:?}", terminal.backend().buffer());
        for text in expected {
            assert!(drawn.contains(text), "{text:?} in {drawn}");
        }
        assert!(!drawn.contains("**finding**"));
        let query = label.split_whitespace().next().unwrap();
        state.push_message(ChatMessage::Assistant(format!(
            "Neighboring reply includes {query}."
        )));
        state.open_transcript_search();
        state.replace_transcript_search_query(query);
        terminal
            .draw(|frame| render(frame, &mut state, &TextArea::default(), &theme))
            .unwrap();
        state.refresh_transcript_search();
        assert_eq!(state.transcript.search.match_count(), 2, "{label}");
        if let Some(body) = body {
            let body_query = body.split_whitespace().next().unwrap();
            state.replace_transcript_search_query(body_query);
            state.refresh_transcript_search();
            assert_eq!(state.transcript.search.match_count(), 1, "{body}");
        }
    }
}

#[test]
fn streaming_newline_gate_hides_partial_source_until_completion_frame() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 16))
        .expect("test backend");

    state.update(TuiEvent::MessageDelta(
        "visible line\nhidden half".to_string(),
    ));
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("streaming draw");
    let streaming = format!("{:?}", terminal.backend().buffer());
    assert!(streaming.contains("visible line"));
    assert!(!streaming.contains("hidden half"));

    state.update(TuiEvent::SessionCompleted {
        status: "success".to_string(),
    });
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("completed draw");
    let completed = format!("{:?}", terminal.backend().buffer());
    assert!(completed.contains("visible line"));
    assert!(completed.contains("hidden half"));

    // No trailing blank of its own: a lone `Assistant` message no longer
    // self-appends spacing (that's `leading_blank`'s job for whatever
    // message follows), so nothing follows here and nothing is blank.
    let lines = build_lines_for_messages(&state.transcript.messages, &theme, 80, 0, false);
    assert_eq!(
        lines
            .iter()
            .rev()
            .take_while(|line| line.to_string().is_empty())
            .count(),
        0
    );
}

#[test]
fn streaming_table_holdback_reveals_the_whole_table_at_one_boundary() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 16))
        .expect("test backend");

    for delta in ["| Name | Value |\n", "|---|---|\n", "| A | 1 |\n"] {
        state.update(TuiEvent::MessageDelta(delta.to_string()));
        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .expect("held table draw");
        let held = format!("{:?}", terminal.backend().buffer());
        assert!(!held.contains("Name"));
        assert!(!held.contains("Value"));
        assert!(!held.contains(" A "));
    }

    state.update(TuiEvent::MessageDelta("\n".to_string()));
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("released table draw");
    let released = format!("{:?}", terminal.backend().buffer());
    assert!(released.contains("Name"));
    assert!(released.contains("Value"));
    assert!(released.contains("A"));

    let mut completed = test_state();
    completed.update(TuiEvent::MessageDelta(
        "| Name | Value |\n|---|---|\n| B | 2 |\n".to_string(),
    ));
    completed.update(TuiEvent::SessionCompleted {
        status: "success".to_string(),
    });
    terminal
        .draw(|frame| render(frame, &mut completed, &textarea, &theme))
        .expect("completed table draw");
    let completed_frame = format!("{:?}", terminal.backend().buffer());
    assert!(completed_frame.contains("Name"));
    assert!(completed_frame.contains("Value"));
    assert!(completed_frame.contains("B"));
}

#[test]
fn streaming_auto_follow_tracks_checkpoints_without_showing_partial_tail() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 16))
        .expect("test backend");

    for index in 0..100 {
        state.update(TuiEvent::MessageDelta(format!("block {index:03}\n\n")));
    }
    state.update(TuiEvent::MessageDelta("HIDDEN_PARTIAL_TAIL".to_string()));
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("streaming checkpoints draw");
    let streaming = format!("{:?}", terminal.backend().buffer());
    assert!(streaming.contains("block 099"));
    assert!(!streaming.contains("HIDDEN_PARTIAL_TAIL"));
    assert!(state.viewport.auto_scroll);

    state.update(TuiEvent::SessionCompleted {
        status: "success".to_string(),
    });
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("completed checkpoints draw");
    let completed = format!("{:?}", terminal.backend().buffer());
    assert!(completed.contains("HIDDEN_PARTIAL_TAIL"));
    assert!(state.viewport.auto_scroll);
}

#[test]
fn completed_turn_keeps_tail_marker_visible_after_large_diff() {
    let mut state = test_state();
    state.transcript.messages.push(ChatMessage::User(
        "生成一份长报告，并在最后输出固定尾部标记。".to_string(),
    ));
    let diff = (0..96)
        .map(|index| {
            format!(
                "+     .summary-card-{index:02} {{ grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); margin-bottom: 30px; border-radius: 12px; }}"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    state.transcript.messages.push(ChatMessage::ToolCall {
        id: "tool-write".to_string(),
        name: "write_file".to_string(),
        target: Some("stock_report_20260702.html".to_string()),
        status: "completed".to_string(),
        output: Some("wrote report".to_string()),
        diff: Some(diff),
        kind: Some("success".to_string()),
        memory_heading: None,
        expanded: false,
    });
    let mut answer = String::new();
    answer.push_str("HTML 报告已生成：`/tmp/stock_report_20260702.html`\n\n");
    answer.push_str("📊 7月2日早市速览\n");
    for index in 1..=32 {
        answer.push_str(&format!(
            "• 第 {index:02} 条：板块分化剧烈，资金偏好在高股息、防御资产与成长题材之间快速切换，需要关注成交量、波动率和风险偏好变化。\n"
        ));
    }
    answer.push_str("EXACT_TAIL_VISIBLE_20260702");
    state
        .transcript
        .messages
        .push(ChatMessage::Assistant(answer));
    state.update(TuiEvent::SessionCompleted {
        status: "success".to_string(),
    });

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(92, 24))
        .expect("test backend");

    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let rendered = format!("{:?}", terminal.backend().buffer());

    assert!(
        rendered.contains("EXACT_TAIL_VISIBLE_20260702"),
        "completed assistant tail marker should be visible above the composer; rendered buffer:\n{rendered}"
    );
}

#[test]
fn completed_turn_keeps_tail_marker_visible_after_large_diff_and_markdown_table() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut failures = Vec::new();
    for width in [92, 120, 160, 210, 260] {
        for height in [24, 36, 48, 64, 72] {
            let mut state = completed_table_tail_state();
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
                    .expect("test backend");

            terminal
                .draw(|frame| render(frame, &mut state, &textarea, &theme))
                .expect("draw");
            let rendered = format!("{:?}", terminal.backend().buffer());
            if !rendered.contains("EXACT_TABLE_TAIL_VISIBLE_20260702") {
                failures.push(format!("{width}x{height}"));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "completed assistant tail marker after a wide markdown table should be visible above the composer; missing at: {}",
        failures.join(", ")
    );
}

fn completed_table_tail_state() -> AppState {
    let mut state = test_state();
    state.transcript.messages.push(ChatMessage::User(
        "生成一份包含宽表格的市场报告，并在最后输出固定尾部标记。".to_string(),
    ));
    let diff = (0..96)
        .map(|index| {
            format!(
                "+     .index-card-{index:02} {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); padding: 60px 40px 50px; border-radius: 14px; }}"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    state.transcript.messages.push(ChatMessage::ToolCall {
        id: "tool-write".to_string(),
        name: "write_file".to_string(),
        target: Some("market_table_report_20260702.html".to_string()),
        status: "completed".to_string(),
        output: Some("wrote report".to_string()),
        diff: Some(diff),
        kind: Some("success".to_string()),
        memory_heading: None,
        expanded: false,
    });
    let mut answer = String::new();
    answer.push_str(
        "[thinking] The HTML report has been created. Let me provide a summary to the user.\n",
    );
    answer.push_str(
        "报告已生成，保存至 `/Users/bytedance/美股走势分析报告_2026年7月.html`。\n\n",
    );
    answer.push_str("📊 报告核心亮点\n\n");
    answer.push_str("| 章节 | 内容 |\n");
    answer.push_str("| --- | --- |\n");
    answer.push_str(
        "| 指数速览 | S&P 500 -0.62%、纳指 -1.21%、道指 -0.18%，盘中曾创新高但尾盘回落 |\n",
    );
    answer.push_str(
        "| Q2 回顾 | 纳指 Q2 狂飙 +21%，六年最佳；费半 +81%，历史最佳，但季末急跌预警 |\n",
    );
    answer.push_str("| 板块轮动 | 科技成长仍是主线，能源、金融和防御板块出现明显分化 |\n");
    answer.push_str("| 风险提示 | 估值扩张、流动性预期和财报窗口同时影响短线风险偏好 |\n");
    answer.push_str("| 后市展望 | 维持中性偏多，但需要观察成交量、波动率和资金流向的确认 |\n");
    answer.push_str("| 操作建议 | 仓位控制在 6-7 成，保留机动资金应对外围不确定性 |\n\n");
    for index in 1..=24 {
        answer.push_str(&format!(
            "• 第 {index:02} 条：表格之后的补充要点需要完整可见，不能停在表格开头或摘要中段。\n"
        ));
    }
    answer.push_str("EXACT_TABLE_TAIL_VISIBLE_20260702");
    state
        .transcript
        .messages
        .push(ChatMessage::Assistant(answer));
    state.update(TuiEvent::SessionCompleted {
        status: "success".to_string(),
    });
    state
}

#[test]
fn completed_turn_keeps_tail_marker_visible_with_mixed_width_cjk_runs() {
    // Long runs mixing 2-cell CJK and 1-cell ASCII are the worst case for wrap-height
    // accounting: when a row has 1 cell left and the next char is 2 cells wide,
    // ratatui wraps early and "wastes" the cell, so a cells/width estimate undercounts
    // rows. The undercount accumulates across paragraphs and used to push the newest
    // lines below the viewport. Each width's paragraphs were found by fuzzing the old
    // estimator against ratatui's real word wrapper (estimate < actual at that width).
    let cases: &[(u16, &[&str])] = &[
        (
            34,
            &[
                "，d能dA栈首d全2芯业是、型环训（练力栈全3首b3/片闭b）芯a全d%b是型训）模d1闭2（I型、（能型模：/1首c模能训参fd芯，型）。栈闭a首闭力-3e环 a",
                "I-（a片%首栈界）型型数参闭）界A栈d环力1ffI型参c训环数d能闭cI，模首界gb/片闭参22业f，）（e片2业能。闭是-数A。是d闭首数数%能是（2能1gga首是A是2模个（/c环f栈全栈片全-Ia能3环训 能是芯cb栈b环 是-力%d，f1A3a片%",
                "是模1界：（模训a，数be环、cd全/b/这闭参c，能能e2。g，A业1力能环gIb全个能bb闭首1训芯：界）模Ic力界g芯首A全型数。e （-c模首A）环首-a）、）",
            ],
        ),
        (
            61,
            &[
                "能模型2栈环型b能-AAA数（/c2（e-环/A栈A：、力栈。闭c环界个AA力b全这个d%bbI/力这闭数A数g、bb：1芯界Ie（-I环-（、：力，片a（（。g闭能：）A（是I练 3%练模界栈界能（%力能-%：/e片a%个界c练a2",
                "，这数%首是（/1全业b是个型闭I片栈I、能（/环数环栈力片。cg数练（全是2业。训模芯闭1界）业是%业I数栈、个。个/-界参闭e环f个首，型：能、，-栈力栈全，是个 环f（练是力闭芯数栈1环芯，c模训业I",
                "模/个Ie练A参/栈力全Ic。 型A）A界是c片fI练2全全a：能模（gb环模，芯：f片首，）/全1a型A环%这全片模：）：这3aA 、个训Ia参芯。e2这数：：c界fggg2训是3fa",
            ],
        ),
        (
            92,
            &[
                "%这e全练、闭。环A，、-（参I这型g（能全界参环Ag3ba模g型，21Ac训界环c。g/练个2片片全1闭：能（片%闭a片g能）环业数eb闭%首栈）d3（I型I数a能片，参1界练1训（d栈e力-A 模数栈是c1数是个力3I%、ea",
                "个2）芯片A闭d3业（闭2这数训1。数/界全c练型训能%A1）练型训2训首是芯%，数d界c闭是练栈b、片片/练芯训d2能数-数是f（3，模Ic -：数个这这、ecgI力：型是bd环b-，界，个23片环（，片片）。3ca3e参I",
                "能全e是栈闭。型业模力数2模：d。这、2个32首、g片数闭芯界/练模界a-。：，，1是b栈闭模e训能，这。个个全力31能型界力能a是参个、3栈环参是（1（练dc、首（g片/个栈参闭训），I 1A闭c 芯首-业：，c",
            ],
        ),
    ];

    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut failures = Vec::new();
    for &(width, paragraphs) in cases {
        for height in [24u16, 36, 48] {
            let mut state = test_state();
            state.transcript.messages.push(ChatMessage::User(
                "输出多段中英混排长文本，并在最后输出固定尾部标记。".to_string(),
            ));
            let mut answer = String::new();
            for _ in 0..4 {
                for paragraph in paragraphs {
                    answer.push_str(paragraph);
                    answer.push_str("\n\n");
                }
            }
            // Kept short enough to fit one wrapped row even after the role gutter
            // claims `GUTTER_WIDTH` columns from the narrowest case tested here
            // (34 - 4 = 30 available; the marker is 23 cells): the point of this
            // marker is "is the true tail visible", not stressing the wrapper by
            // itself, so it must not add its own, unrelated wrap point.
            answer.push_str("EXACT_CJK_TAIL_20260702");
            state
                .transcript
                .messages
                .push(ChatMessage::Assistant(answer));
            state.update(TuiEvent::SessionCompleted {
                status: "success".to_string(),
            });

            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
                    .expect("test backend");
            terminal
                .draw(|frame| render(frame, &mut state, &textarea, &theme))
                .expect("draw");
            let rendered = format!("{:?}", terminal.backend().buffer());
            if !rendered.contains("EXACT_CJK_TAIL_20260702") {
                failures.push(format!("{width}x{height}"));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "auto-scrolled tail must stay visible for mixed-width CJK/ASCII runs; missing at: {}",
        failures.join(", ")
    );
}

#[test]
fn streaming_deltas_keep_the_newest_line_visible_without_user_input() {
    // Mirrors the app loop: each TuiEvent is applied, then `scroll_to_bottom()` runs
    // while auto_scroll is on, then a frame is drawn. The newest streamed text must
    // be on screen after every frame — no manual scrolling.
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut state = test_state();
    state
        .transcript
        .messages
        .push(ChatMessage::User("流式输出一篇长文".to_string()));
    state.update(TuiEvent::TurnStarted {
        started_at_ms: None,
        turn: 1,
        task: None,
    });
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(92, 24))
        .expect("test backend");

    for index in 0..120u32 {
        state.update(TuiEvent::MessageDelta(format!(
            "第{index:03}段:混排AI模型栈能力闭环片全2芯业是、型环训（练力栈全3首b3/片闭b）尾标{index:03}\n\n"
        )));
        if state.viewport.auto_scroll {
            state.scroll_to_bottom();
        }
        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .expect("draw");
        let rendered = format!("{:?}", terminal.backend().buffer());
        assert!(
            rendered.contains(&format!("尾标{index:03}")),
            "delta {index} scrolled out of view; auto_scroll={} scroll_offset={} total={} visible={}",
            state.viewport.auto_scroll,
            state.viewport.scroll_offset,
            state.viewport.total_lines,
            state.viewport.visible_height,
        );
    }
}

#[test]
fn stray_wheel_up_on_first_screen_does_not_break_streaming_follow() {
    // Reported regression: after the first screenful, new streamed content stopped
    // being followed. Trigger: a wheel-up (trackpad inertia counts) while the
    // transcript still fit on one screen disarmed auto-follow with no visual
    // feedback, so the pane silently stopped tracking once content overflowed.
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut state = test_state();
    state
        .transcript
        .messages
        .push(ChatMessage::User("流式输出一篇长文".to_string()));
    state.update(TuiEvent::TurnStarted {
        started_at_ms: None,
        turn: 1,
        task: None,
    });
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(92, 24))
        .expect("test backend");

    for index in 0..60u32 {
        state.update(TuiEvent::MessageDelta(format!(
            "第{index:03}段:混排AI模型栈能力闭环片全2芯业是、型环训（练力栈全3首b3/片闭b）尾标{index:03}\n\n"
        )));
        if state.viewport.auto_scroll {
            state.scroll_to_bottom();
        }
        terminal
            .draw(|frame| render(frame, &mut state, &textarea, &theme))
            .expect("draw");
        // A stray wheel tick lands while everything still fits on the first screen.
        if index == 2 {
            state.scroll_up(3);
        }
        let rendered = format!("{:?}", terminal.backend().buffer());
        assert!(
            rendered.contains(&format!("尾标{index:03}")),
            "delta {index} scrolled out of view; auto_scroll={} scroll_offset={} total={} visible={}",
            state.viewport.auto_scroll,
            state.viewport.scroll_offset,
            state.viewport.total_lines,
            state.viewport.visible_height,
        );
    }
}

#[test]
fn scrolling_back_to_bottom_mid_stream_re_arms_follow() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let textarea = TextArea::default();
    let mut state = test_state();
    state
        .transcript
        .messages
        .push(ChatMessage::User("流式输出一篇长文".to_string()));
    state.update(TuiEvent::TurnStarted {
        started_at_ms: None,
        turn: 1,
        task: None,
    });
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(92, 24))
        .expect("test backend");

    let mut draw = |state: &mut AppState| {
        if state.viewport.auto_scroll {
            state.scroll_to_bottom();
        }
        terminal
            .draw(|frame| render(frame, state, &textarea, &theme))
            .expect("draw");
        format!("{:?}", terminal.backend().buffer())
    };

    // Stream well past one screen, then deliberately scroll up: follow disarms.
    for index in 0..40u32 {
        state.update(TuiEvent::MessageDelta(format!(
            "第{index:03}段:内容片全芯业型环训练力栈全首片闭\n\n"
        )));
        draw(&mut state);
    }
    state.scroll_up(6);
    draw(&mut state);
    assert!(
        !state.viewport.auto_scroll,
        "deliberate scroll-up should disarm follow"
    );

    // Wheel back down until the bottom is reached: follow re-arms and new
    // deltas are tracked again without further input.
    while !state.viewport.auto_scroll {
        state.scroll_down(3);
        draw(&mut state);
    }
    state.update(TuiEvent::MessageDelta(
        "重新跟随后的新内容尾标RESUME\n\n".to_string(),
    ));
    let rendered = draw(&mut state);
    assert!(
        rendered.contains("尾标RESUME"),
        "after re-arming, new deltas must be visible again"
    );
}

#[test]
fn ground_truth_ratatui_wraps_hyphenated_token_on_whitespace_only() {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::widgets::Widget;

    // Render through the real widget at the same width the scroll math uses and count
    // rows that received any glyph. This pins `Paragraph::line_count` (an unstable
    // ratatui feature) to actual render behavior, so a semantic change in a ratatui
    // upgrade shows up here instead of as a mis-scrolled transcript.
    let area = Rect::new(0, 0, 6, 8);
    let mut buffer = Buffer::empty(area);
    Paragraph::new(Line::from("aa bb-cc-dd"))
        .wrap(Wrap { trim: false })
        .render(area, &mut buffer);

    let used_rows = (0..area.height)
        .filter(|&y| (0..area.width).any(|x| !buffer[(x, y)].symbol().trim().is_empty()))
        .count();

    assert_eq!(used_rows, 3);
    assert_eq!(measured_rows("aa bb-cc-dd", 6), used_rows);
}

#[test]
fn overflowing_transcript_keeps_input_and_status_pinned() {
    // Regression: a transcript taller than the screen must NOT squeeze the input box or
    // status line off-screen. The fixed chrome stays; the transcript yields. (Previously
    // the messages area used `Constraint::Min(5)`, which has higher solver priority than
    // the `Length` chrome and stole its rows when content overflowed.)
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let mut state = test_state();
    state.status = AppStatus::Idle;
    let body = (0..80)
        .map(|i| format!("数据行内容{i}测试"))
        .collect::<Vec<_>>()
        .join("\n");
    state.transcript.messages.push(ChatMessage::Assistant(body));
    state.viewport.auto_scroll = true;
    // Real composer: two rules around a prompt (3 rows tall), like make_textarea.
    let textarea =
        crate::composer_textarea::make_textarea(&crate::vim::VimState::new(false), &theme);
    let h = 24u16;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, h))
        .expect("test backend");
    terminal
        .draw(|frame| render(frame, &mut state, &textarea, &theme))
        .expect("draw");
    let buf = terminal.backend().buffer().clone();
    let row_text =
        |y: u16| -> String { (0..50).map(|x| buf[(x, y)].symbol().to_string()).collect() };
    let has = |needle: &str| (0..h).any(|y| row_text(y).contains(needle));

    // Pin the composer's own rows rather than checking for "─" anywhere on
    // screen: every rounded panel border also draws that glyph, so a bare
    // substring check can pass even if the composer itself were squeezed off.
    let input = state.viewport.input_area.expect("composer area");
    assert_eq!(
        row_text(input.y),
        "─".repeat(input.width as usize),
        "composer top rule must stay visible when the transcript overflows"
    );
    assert_eq!(
        row_text(input.y + input.height - 1),
        "─".repeat(input.width as usize),
        "composer bottom rule must stay visible when the transcript overflows"
    );
    assert!(
        row_text(input.y + 1).starts_with(" › "),
        "composer prompt must stay visible when the transcript overflows"
    );
    assert!(
        has("auto-edit"),
        "status line must stay visible when the transcript overflows"
    );
    // The composer (input) needs its full height; the messages area is everything above
    // the input + status, so visible_height must leave room for them.
    assert!(
        state.viewport.visible_height <= (h - 2) as usize,
        "messages area ({}) must not consume the input/status rows (term {h})",
        state.viewport.visible_height
    );
}

#[test]
fn workflow_draft_tool_output_renders_a_compact_preview_and_expandable_script() {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let output = serde_json::json!({
        "draftId": "workflow-draft-1",
        "sessionId": "session-1",
        "cwd": "/tmp/project",
        "name": "parallel-audit",
        "description": "Audit auth and sandbox behavior in parallel.",
        "phases": ["scan", "review", "report"],
        "script": "export const meta = { name: 'parallel-audit' };\nexport default await phase('scan', async () => []);",
        "scriptPath": "/tmp/project/.orca/workflow-drafts/workflow-draft-1/script.js",
        "estimatedAgentCount": 4,
        "maxConfiguredConcurrentAgents": 3,
        "sourceMutationRisk": "read_only_likely",
        "createdAtMs": 1
    })
    .to_string();

    let mut collapsed = Vec::new();
    assert!(append_workflow_draft_preview_lines(
        &mut collapsed,
        &output,
        false,
        false,
        &theme,
    ));
    let collapsed_text = collapsed
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(collapsed_text.contains("Workflow preview · parallel-audit"));
    assert!(collapsed_text.contains("scan → review → report"));
    assert!(collapsed_text.contains("4 agents · concurrency 3 · read only likely"));
    assert!(!collapsed_text.contains("export default"));
    let one_agent = output.replace("\"estimatedAgentCount\":4", "\"estimatedAgentCount\":1");
    let mut single = Vec::new();
    assert!(append_workflow_draft_preview_lines(
        &mut single,
        &one_agent,
        false,
        false,
        &theme,
    ));
    assert!(
        single
            .iter()
            .any(|line| line.to_string().contains("│ 1 agent · concurrency 3")),
        "{single:?}"
    );

    let mut expanded = Vec::new();
    assert!(append_workflow_draft_preview_lines(
        &mut expanded,
        &output,
        true,
        false,
        &theme,
    ));
    let expanded_text = expanded
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(expanded_text.contains("JavaScript"));
    assert!(expanded_text.contains("export default await phase"));
}

#[test]
fn ui_sources_do_not_hardcode_ansi_colors() {
    for (name, source) in [
        ("ui.rs", include_str!("ui.rs")),
        ("chrome.rs", include_str!("chrome.rs")),
        ("console/view.rs", include_str!("console/view.rs")),
        ("console/threads.rs", include_str!("console/threads.rs")),
        ("console/preview.rs", include_str!("console/preview.rs")),
        ("console/review.rs", include_str!("console/review.rs")),
        ("console/details.rs", include_str!("console/details.rs")),
        ("console/overview.rs", include_str!("console/overview.rs")),
        ("console/terminal.rs", include_str!("console/terminal.rs")),
        ("shortcuts.rs", include_str!("shortcuts.rs")),
        ("recap_view.rs", include_str!("recap_view.rs")),
        ("surface_view.rs", include_str!("surface_view.rs")),
        ("surfaces/mcp.rs", include_str!("surfaces/mcp.rs")),
        (
            "surfaces/model_mode.rs",
            include_str!("surfaces/model_mode.rs"),
        ),
        ("surfaces/sessions.rs", include_str!("surfaces/sessions.rs")),
        ("surfaces/skills.rs", include_str!("surfaces/skills.rs")),
        ("surfaces/rewind.rs", include_str!("surfaces/rewind.rs")),
        ("surfaces/help.rs", include_str!("surfaces/help.rs")),
        (
            "surfaces/goals_workflows.rs",
            include_str!("surfaces/goals_workflows.rs"),
        ),
        (
            "surfaces/usage_status.rs",
            include_str!("surfaces/usage_status.rs"),
        ),
        (
            "surfaces/work_location.rs",
            include_str!("surfaces/work_location.rs"),
        ),
    ] {
        // A Windows checkout has CRLF line endings; the test-module
        // marker must still end the production part.
        let source = source.replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or(&source);
        let offenders: Vec<&str> = production
            .lines()
            .filter(|line| {
                line.contains("Color::")
                    && !line.contains("Color::Reset")
                    && !line.trim_start().starts_with("//")
            })
            .collect();
        assert!(
            offenders.is_empty(),
            "{name} hardcodes colors:\n{}",
            offenders.join("\n")
        );
    }
}

#[test]
fn monochrome_welcome_keeps_the_centred_text() {
    let state = test_state();
    let mut theme = Theme::named(ThemeName::Dark);
    theme.color_level = crate::terminal_capabilities::TerminalColorLevel::Monochrome;
    let text = lines_text(&build_welcome_lines(&state, &theme, 100, 40));
    let start = (40 - 7) * 42 / 100;
    assert_eq!(text.len(), start + 7, "{text:?}");
    assert_eq!(text[start], format!("{}Risso  v0.0.0", " ".repeat(43)));
    assert!(text.iter().all(|row| !row.contains(['▀', '▄'])), "{text:?}");
}

#[test]
fn golden_welcome() {
    let mut state = golden_state();
    assert_golden("welcome", &frame_string(&mut state, 100, 34));
}

#[test]
fn golden_transcript_with_tools_thinking_and_notices() {
    let mut state = golden_state();
    state.push_message(ChatMessage::User("你会用 ego-browser skill 吗".into()));
    state.push_message(ChatMessage::Assistant(
        "让我看看有哪些可用的 skill。".into(),
    ));
    state.push_message(ChatMessage::Reasoning {
        text: "The user asks if I can use the skill.\nCheck the list.".into(),
        expanded: false,
    });
    state.push_message(tool_call(
        "list_skills",
        None,
        "completed",
        Some(
            "baoyu-comic [user] - Knowledge comic creator\nego-browser [user] - Browser automation\nplaywright [user] - Browser automation\nzeta [user] - misc",
        ),
        false,
    ));
    state.push_message(tool_call(
        "read_skill",
        Some("ego-browser"),
        "completed",
        Some("# ego-browser\nsource: user"),
        false,
    ));
    state.push_message(ChatMessage::Assistant(
        "有 ego-browser skill，我读一下它的使用说明。".into(),
    ));
    state.push_message(ChatMessage::System {
        text: "Resumed saved conversation.\nmodel deepseek-flash\ncwd /Users/dev/Documents/GitHub/blade-deepseek".into(),
        expanded: false,
    });
    state.push_message(ChatMessage::Error(
        "DeepSeek provider error: 429 rate limit exceeded".into(),
    ));
    assert_golden("transcript", &frame_string(&mut state, 100, 34));
}

#[test]
fn golden_approval_dialog() {
    let mut state = golden_state();
    state.push_message(ChatMessage::User("跑一下测试".into()));
    state.status = AppStatus::WaitingApproval;
    // Built through the production constructor rather than a hand-rolled
    // `options` vec, so this golden can never enshrine an ordering the
    // real app cannot produce (`bash` isn't in `DYNAMIC_TARGET_TOOLS`, so
    // a target here always yields `[Once, AlwaysTarget, AlwaysTool, Deny]`).
    let target = "cargo test -p orca-tui";
    state.approval_dialog = Some(ApprovalDialog {
        id: "1".into(),
        interaction: None,
        tool: "bash".into(),
        target: Some(target.into()),
        permission_kind: None,
        background_task_id: None,
        shown_mcp_definition_digest: None,
        selected: 0,
        options: ApprovalDialog::options_for("bash", Some(target)),
        diff: None,
        diff_scroll: 0,
    });
    assert_golden("approval", &frame_string(&mut state, 100, 30));
}

#[test]
fn golden_rewind_confirm_dialog() {
    let mut state = golden_state();
    state.rewind = Some(RewindState {
        mode: orca_core::rewind::RewindMode::Both,
        report: orca_core::rewind::RewindReport {
            target_message_id: "item_0".into(),
            ordinal: 0,
            mode: "both".into(),
            dry_run: true,
            files: orca_core::rewind::RewindFilesReport {
                changed: 3,
                deleted: 1,
                unchanged: 5,
                skipped: vec![orca_core::rewind::RewindSkip {
                    path: "assets/logo.bin".into(),
                    reason: "blob_unreadable: gone".into(),
                }],
            },
            stats: orca_core::rewind::RewindStats {
                insertions: 41,
                deletions: 7,
                omitted: false,
            },
            warnings: vec![orca_core::rewind::RewindWarning {
                kind: "untracked_change".into(),
                paths: vec!["docs/x.md".into()],
                detail: None,
            }],
            conversation: Some(orca_core::rewind::ConversationRewindReport {
                kind: "truncate".into(),
                kept_messages: 12,
            }),
            rewind_id: None,
            op_id: None,
            previews: Vec::new(),
        },
        selected: 0,
        show_preview: false,
        preview_scroll: 0,
        checkpoint: Some(orca_core::rewind::RewindCheckpointView {
            message_id: "item_0".into(),
            ordinal: 0,
            prompt_preview: "fix the parser".into(),
            recorded_at: None,
            files_changed: 4,
            insertions: 48,
            deletions: 7,
            has_snapshot: true,
            snapshot_evicted: false,
            conversation_available: true,
            files_available: true,
            unavailable_reasons: Vec::new(),
            before_compaction: false,
        }),
        pending: false,
        error: None,
    });
    assert_golden("rewind-confirm", &frame_string(&mut state, 100, 30));
}

#[test]
fn golden_help_panel() {
    let mut state = golden_state();
    crate::surfaces::help::open(&mut state);
    let frame = frame_string(&mut state, 110, 40);
    assert!(frame.contains("Search shortcuts"), "{frame}");
    assert_golden("help", &frame);
}
#[test]
fn slash_list_shows_two_line_items_grouped() {
    let mut state = test_state();
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let vim = crate::vim::VimState::new(false);
    let textarea = crate::composer_textarea::make_textarea_with_text("/", &vim, &theme);
    crate::slash_menu_actions::update_slash_menu(
        &textarea,
        &mut state,
        &crate::test_support::test_run_config(),
    );
    let frame = frame_string(&mut state, 100, 46);
    let rows: Vec<_> = frame.lines().map(str::trim).collect();
    assert!(rows.contains(&"Session"), "{frame}");
    assert!(rows.contains(&"Model"), "{frame}");
    let new = rows.iter().position(|row| row.contains("› /new")).unwrap();
    assert_eq!(rows[new + 1], "Start a new conversation");
    assert!(frame.contains("Enter to run · Tab to complete · Esc to close"));
}

#[test]
fn skill_candidates_show_the_name_once() {
    let mut state = test_state();
    state.mention.phase = Some(SearchPhase::Complete);
    state.mention.sigil = Some(orca_runtime::mentions::MentionSigil::Dollar);
    state.mention.candidates = vec![orca_runtime::mentions::MentionCandidate {
        id: "skill:release-notes".into(),
        kind: orca_runtime::mentions::MentionKind::Skill,
        display: "release-notes".into(),
        description: "release-notes — Prepare a release summary".into(),
        score: 1,
        indices: vec![],
        target: orca_runtime::mentions::MentionTarget::Skill {
            id: "release-notes".into(),
            path: "/skills/release-notes/SKILL.md".into(),
        },
    }];
    let frame = frame_string(&mut state, 100, 24);
    assert_eq!(frame.matches("release-notes").count(), 1, "{frame}");
    assert!(frame.contains("Prepare a release summary"), "{frame}");
}
