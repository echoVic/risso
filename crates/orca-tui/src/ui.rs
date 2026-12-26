use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::Frame;
use ratatui::layout::{Constraint, HorizontalAlignment, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap,
};
use ratatui_textarea::{DataCursor, TextArea};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use orca_core::approval_types::ApprovalMode;
use orca_core::task_types::{
    BackgroundTaskSummary, TaskActivitySummary, TaskStatus, TaskType, WorkflowAgentTaskSummary,
};
use orca_core::workflow_types::{
    WorkflowAgentStatus, WorkflowDraft, WorkflowRunStatus, WorkflowSourceMutationRisk,
};
use orca_file_search::SearchPhase;
use orca_runtime::surface::{TaskTranscriptItem, TaskTranscriptToolStatus};
use orca_runtime::{AlarmHold, AlarmsView, MAX_UNATTENDED_ALARM_WAKES};

use crate::agent_workspace::{AgentHitArea, AgentHitTarget, AgentWorkspaceRow};
use crate::chrome::{GUTTER_CONTINUATION, GUTTER_WIDTH, TAIL_ROW};
use crate::diagnostics::{DiagnosticContext, DiagnosticLevel, TuiDiagnostic};
use crate::display_text::{compact_long_text, path_for_display, truncate_to_display_width};
use crate::protocol::TaskTranscriptResult;
use crate::queued_input::QueuedPreviewSnapshot;
use crate::recap_view;
use crate::selection::{TranscriptSelection, apply_style_to_line_range};
use crate::surface_view;
use crate::syntax_highlight::highlight_code;
use crate::terminal_capabilities::TerminalColorLevel;
use crate::theme::Theme;
use crate::transcript_search::TranscriptSearchState;
use crate::transcript_state::ChatMessage;
use crate::transcript_view::{TranscriptRenderContext, viewport_paragraph};
use crate::types::{AppState, AppStatus, ApprovalDialog, ApprovalOption, BlockingLayer, PanelMode};
use crate::user_input_dialog::{UserInputDialog, UserInputDialogMode};
use crate::welcome_art::WelcomeArt;
use crate::workspace_status::{GitIdentity, compact_cwd};

/// What the user sees for the model: an unset/auto selection shows the model
/// it routes to by default, so the welcome screen and status bar never read "auto".
pub(crate) fn displayed_model_name(model_name: &str) -> &str {
    if model_name == orca_core::model::AUTO_MODEL {
        orca_core::model::FLASH_MODEL
    } else {
        model_name
    }
}

pub fn render(frame: &mut Frame, state: &mut AppState, textarea: &TextArea, theme: &Theme) {
    if state.viewport.frame_area.is_some() {
        state.set_frame_area(frame.area());
    } else {
        state.viewport.frame_area = Some(frame.area());
    }
    state.clear_painted_hit_targets();
    state.begin_image_render_frame();
    if state.status == AppStatus::Setup {
        render_setup(frame, state, textarea, theme);
        return;
    }

    if state.available_console_layout() != crate::console::ConsoleLayout::Off
        && let Some(surface) = state.command_surface.as_mut()
        && let Some(notice) = surface.notice.as_mut()
        && let Some(operation) = notice.strip_suffix(crate::console::CONSOLE_TOO_SMALL)
    {
        surface.notice = operation
            .strip_suffix(crate::chrome::HINT_SEPARATOR)
            .map(str::to_owned);
    }
    let layout = state.console_layout();
    if layout == crate::console::ConsoleLayout::Off {
        render_conversation_stack(
            frame,
            frame.area(),
            state,
            textarea,
            theme,
            StackOptions {
                status_line: true,
                option_row: false,
            },
        );
    } else {
        crate::console::view::render_console(frame, layout, state, textarea, theme);
    }

    if state.status == AppStatus::Idle && state.plan_approval_dialog.is_some() {
        render_plan_approval_dialog(frame, state, theme);
    }

    if state.status == AppStatus::Idle && state.recovery_prompt_visible {
        render_recovery_prompt(frame, state, theme);
    }

    if state.full_access_confirmation.is_some() {
        render_full_access_confirmation(frame, state, theme);
    }

    if state.blocking_layer() == Some(BlockingLayer::Confirm) {
        if state.rewind.is_some() {
            state.confirm_visible = crate::rewind_panel::render_rewind_dialog(frame, state, theme);
        } else if let Some(confirm) = &state.confirm {
            state.confirm_visible =
                surface_view::render_confirm(frame, confirm, state.confirm_body_scroll, theme);
        }
    }
    if let Some(viewer) = state.image_viewer.clone() {
        crate::image_preview::render_viewer(frame, &viewer, &mut state.image_renderer, theme);
    }
}

pub(crate) struct StackOptions {
    pub status_line: bool,
    pub option_row: bool,
}

pub(crate) fn render_conversation_stack(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    textarea: &TextArea,
    theme: &Theme,
    options: StackOptions,
) {
    state.viewport.stack_area = Some(area);
    let footer_height = u16::from(options.status_line) + u16::from(options.option_row);
    let min_visible_height = 1 + footer_height;
    let previewing = options.option_row
        && state
            .console
            .as_ref()
            .is_some_and(|console| console.preview.active.is_some());
    let search_height = u16::from(!previewing && search_visible(state));
    let input_region =
        if crate::console::preview::saved_agent_open(state) && state.blocking_layer().is_none() {
            InputRegion::Hidden
        } else {
            input_region(state)
        };
    let show_composer_hardware_cursor =
        main_composer_hardware_cursor_visible(state) && search_height == 0;
    let composer_layout = (input_region == InputRegion::Composer)
        .then(|| composer_visual_layout(area.width, textarea, theme));
    let surface_view = (input_region == InputRegion::Surface).then(|| {
        let surface = state.command_surface.as_ref().expect("surface is open");
        crate::surfaces::view_with_theme(state, surface, area.width, Some(theme))
    });
    let mut input_height = match input_region {
        InputRegion::Hidden => 0,
        InputRegion::Surface => surface_view::surface_height(
            area.height,
            surface_view.as_ref().expect("surface view is ready"),
            state.command_surface.as_ref().expect("surface is open"),
            area.width,
        ),
        InputRegion::Composer => composer_layout
            .as_ref()
            .map(composer_input_height)
            .unwrap_or(0),
        InputRegion::Interaction => state
            .user_input_dialog
            .as_ref()
            .map(|dialog| user_input_region_height(area.width, dialog))
            .unwrap_or(0),
        InputRegion::Approval => state
            .approval_dialog
            .as_ref()
            .map(|dialog| approval_region_height(area, dialog))
            .unwrap_or(0),
    }
    .min(area.height.saturating_sub(min_visible_height + 1));

    let goal_height: u16 = if !previewing && state.current_goal().is_some() {
        3
    } else {
        0
    };
    let plan_height = if previewing {
        0
    } else if input_region == InputRegion::Surface {
        plan_panel_height(state).min(
            area.height
                .saturating_sub(goal_height + input_height + min_visible_height),
        )
    } else {
        plan_panel_height(state)
    };
    let (activity_lines, activity_targets): (Vec<_>, Vec<_>) = if previewing {
        (vec![], vec![])
    } else {
        activity_rows(state, theme, area.width).into_iter().unzip()
    };
    let queue_preview_lines = if previewing {
        vec![]
    } else {
        queued_preview_lines(state, area.width, theme)
    };
    let queue_preview_height = queue_preview_lines.len().min(3) as u16;
    if input_region == InputRegion::Surface {
        let surface = state.command_surface.as_ref().expect("surface is open");
        let view = surface_view.as_ref().expect("surface view is ready");
        let budget = area
            .height
            .saturating_sub(goal_height)
            .saturating_sub(plan_height)
            .saturating_sub(queue_preview_height)
            .saturating_sub(search_height)
            .saturating_sub(min_visible_height);
        input_height = surface_view::surface_height(
            budget.saturating_add(min_visible_height),
            view,
            surface,
            area.width,
        );
    }
    let available_activity_height = area
        .height
        .saturating_sub(goal_height)
        .saturating_sub(plan_height)
        .saturating_sub(search_height)
        .saturating_sub(input_height)
        .saturating_sub(queue_preview_height)
        .saturating_sub(min_visible_height);
    // The recap only gets the rows the activity rows leave over (after the
    // spacer), so a short terminal drops it before any activity row.
    let recap_lines = if state.panel_mode == PanelMode::Conversation {
        recap_view::strip_lines(
            state.visible_recap(),
            area.width,
            usize::from(available_activity_height.saturating_sub(1))
                .saturating_sub(activity_lines.len()),
            theme,
        )
    } else {
        Vec::new()
    };
    let desired_activity_height = 1_u16
        .saturating_add(activity_lines.len() as u16)
        .saturating_add(recap_lines.len() as u16);
    let activity_height: u16 =
        if activity_lines.is_empty() && recap_lines.is_empty() || available_activity_height < 2 {
            0
        } else {
            desired_activity_height.min(available_activity_height)
        };
    let chunks = main_layout(
        area,
        [
            goal_height,
            plan_height,
            activity_height,
            queue_preview_height,
            search_height,
            input_height,
            footer_height,
        ],
    );

    if goal_height > 0 {
        render_goal_banner(frame, chunks[0], state, theme);
    }
    if previewing {
        crate::console::preview::render(frame, chunks[1], state, theme);
    } else {
        match state.panel_mode {
            PanelMode::Conversation => render_live_messages(frame, chunks[1], state, theme),
            PanelMode::Agents => render_agents_panel(frame, chunks[1], state, theme),
        }
    }
    if plan_height > 0 {
        render_plan_panel(frame, chunks[2], state, theme);
    }
    if activity_height > 0 {
        let area = chunks[3];
        // `render_activity` leaves the area's first row blank as a spacer;
        // the recap rows follow the activity rows. Both the drawing and the
        // click targets below come from these two counts.
        let visible_rows = usize::from(area.height.saturating_sub(1));
        let activity_count = activity_lines.len().min(visible_rows);
        let recap_count = recap_lines.len().min(visible_rows - activity_count);
        let mut lines = activity_lines;
        lines.truncate(activity_count);
        lines.extend(recap_lines.into_iter().take(recap_count));
        render_activity(frame, area, &lines);
        state.agent_hit_areas.extend(
            activity_targets
                .into_iter()
                .take(activity_count)
                .enumerate()
                .filter_map(|(row, target)| {
                    Some(AgentHitArea {
                        rect: Rect::new(area.x, area.y + 1 + row as u16, area.width, 1),
                        target: target?,
                    })
                }),
        );
        if recap_count > 0 {
            state.viewport.recap_strip_area = Some(Rect::new(
                area.x,
                area.y + 1 + activity_count as u16,
                area.width,
                recap_count as u16,
            ));
        }
    }
    if queue_preview_height > 0 {
        frame.render_widget(Paragraph::new(queue_preview_lines), chunks[4]);
    }
    if search_height > 0 {
        state.viewport.search_area = Some(chunks[5]);
        render_search_bar(frame, chunks[5], state, theme);
    }
    match input_region {
        InputRegion::Hidden => {}
        InputRegion::Surface => {
            paint_command_surface(
                frame,
                chunks[6],
                None,
                state,
                surface_view.as_ref().expect("surface view is ready"),
                theme,
                false,
            );
        }
        InputRegion::Composer => {
            state.viewport.input_area = Some(chunks[6]);
            render_composer(
                frame,
                chunks[6],
                textarea,
                composer_layout.as_ref().expect("visible composer layout"),
                state,
                theme,
                show_composer_hardware_cursor,
            );
        }
        InputRegion::Interaction => {
            state.viewport.input_area = Some(chunks[6]);
            render_user_input_dialog(
                frame,
                chunks[6],
                state.user_input_dialog.as_ref().expect("dialog checked"),
                theme,
            );
        }
        InputRegion::Approval => {
            state.viewport.input_area = Some(chunks[6]);
            render_approval_panel(
                frame,
                chunks[6],
                state.approval_dialog.as_ref().expect("dialog checked"),
                theme,
            );
        }
    }
    if state.panel_mode == PanelMode::Conversation {
        render_jump_to_bottom_pill(frame, state, theme);
    }
    let footer = chunks[7];
    if options.status_line && !footer.is_empty() {
        render_status(
            frame,
            Rect::new(footer.x, footer.y, footer.width, 1),
            state,
            theme,
        );
    }
    if options.option_row && !footer.is_empty() {
        let row = Rect::new(footer.x, footer.bottom() - 1, footer.width, 1);
        state.viewport.option_row_area = Some(row);
        crate::console::view::render_option_row(frame, row, state, theme);
    }

    if state.blocking_layer().is_none()
        && !state.transcript.search.open
        && state.slash_menu.is_some()
    {
        render_slash_menu(frame, area, chunks[6], state, theme);
    }

    if state.blocking_layer().is_none()
        && !state.transcript.search.open
        && state.mention.phase.is_some()
        && state.slash_menu.is_none()
    {
        render_mention_candidates(frame, area, chunks[6], state, theme);
    }

    if composer_visible(state)
        && state.panel_mode == PanelMode::Conversation
        && state.blocking_layer().is_none()
        && state.slash_menu.is_none()
        && state.mention.phase.is_none()
        && let Some(image) = state.composer_images.preview_at_cursor(
            &crate::composer_textarea::textarea_text(textarea),
            crate::composer_textarea::textarea_cursor_byte_index(textarea),
        )
    {
        crate::image_preview::render_composer_preview(
            frame,
            chunks[1],
            &image,
            &mut state.image_renderer,
            theme,
        );
    }
}

fn render_recovery_prompt(frame: &mut Frame, state: &AppState, theme: &Theme) {
    let area = frame.area();
    let width = 72u16.min(area.width.saturating_sub(4));
    let inner_width = usize::from(width.saturating_sub(4));

    let labels = ["Continue", "Cancel operation"];
    let label_width = labels
        .iter()
        .map(|label| UnicodeWidthStr::width(*label))
        .max()
        .unwrap_or(0);
    // Pre-wrap instead of relying on `Paragraph::wrap`: the popup is sized from
    // `content.len()` below, so the row count has to be known before the popup
    // (and therefore the `Paragraph`) exists.
    let mut content: Vec<Line<'static>> = wrap_text(
        "A suspended operation can continue from its last checkpoint.",
        inner_width,
    )
    .into_iter()
    .map(|line| Line::from(Span::styled(line, Style::default().fg(theme.text))))
    .collect();
    content.push(Line::from(""));
    content.push(crate::chrome::option_line(
        theme,
        state.recovery_prompt_selected == 0,
        "1",
        labels[0],
        label_width,
        "",
        inner_width,
    ));
    content.push(crate::chrome::option_line(
        theme,
        state.recovery_prompt_selected == 1,
        "2",
        labels[1],
        label_width,
        "",
        inner_width,
    ));
    content.push(Line::from(""));
    content.push(crate::chrome::hint_line(
        theme,
        inner_width,
        &[("↑↓", "move"), ("Enter", "confirm"), ("Esc", "cancel")],
    ));

    let popup = crate::chrome::dialog_rect(area, width, content.len() as u16, 14);
    frame.render_widget(Clear, popup);
    let block = crate::chrome::panel_block(theme, "Recover operation", theme.border);
    frame.render_widget(Paragraph::new(content).block(block), popup);
}

fn main_layout(area: Rect, heights: [u16; 7]) -> [Rect; 8] {
    let [
        goal_height,
        plan_height,
        activity_height,
        queue_preview_height,
        search_height,
        input_height,
        footer_height,
    ] = heights;
    // The fixed chrome (goal banner, plan, activity line, input box, status line) MUST keep
    // its height so the input box stays pinned at the bottom; the message transcript takes
    // whatever is left. In ratatui 0.29 `Min` has the HIGHEST solver priority and `Fill` the
    // LOWEST, so giving the transcript `Min(5)` made it steal rows from the `Length` chrome
    // when the transcript overflowed — the input box got squeezed off-screen and the
    // auto-scrolled tail landed behind it. `Fill(1)` makes the transcript yield instead.
    let fixed_without_queue = goal_height
        .saturating_add(plan_height)
        .saturating_add(activity_height)
        .saturating_add(search_height)
        .saturating_add(input_height)
        .saturating_add(footer_height);
    let queue_preview_height =
        queue_preview_height.min(area.height.saturating_sub(fixed_without_queue));
    Layout::vertical([
        Constraint::Length(goal_height),
        Constraint::Fill(1),
        Constraint::Length(plan_height),
        Constraint::Length(activity_height),
        Constraint::Length(queue_preview_height),
        Constraint::Length(search_height),
        Constraint::Length(input_height),
        Constraint::Length(footer_height),
    ])
    .areas(area)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InputRegion {
    Hidden,
    Composer,
    Interaction,
    Approval,
    Surface,
}

fn input_region(state: &AppState) -> InputRegion {
    if state.plan_approval_dialog.is_some() {
        InputRegion::Hidden
    } else if matches!(state.status, AppStatus::WaitingApproval) && state.approval_dialog.is_some()
    {
        InputRegion::Approval
    } else if state.user_input_dialog.is_some() {
        InputRegion::Interaction
    } else if state.command_surface.is_some()
        && matches!(
            state.blocking_layer(),
            Some(BlockingLayer::CommandSurface | BlockingLayer::Confirm)
        )
    {
        InputRegion::Surface
    } else {
        InputRegion::Composer
    }
}

pub(crate) fn command_surface_visible(state: &AppState) -> bool {
    input_region(state) == InputRegion::Surface
}

pub(crate) fn paint_command_surface(
    frame: &mut Frame,
    area: Rect,
    detail_area: Option<Rect>,
    state: &mut AppState,
    view: &crate::command_surface::SurfaceView,
    theme: &Theme,
    page: bool,
) {
    let focused = state.confirm.is_none();
    let surface = state.command_surface.as_mut().expect("surface is open");
    surface.painted_width = area.width;
    surface.painted_page = page;
    let geometry = surface_view::render_command_surface(
        frame,
        area,
        detail_area,
        view,
        surface,
        theme,
        focused,
    );
    surface.scroll = geometry.first_item;
    state.painted_surface_area = Some(geometry.area);
    state.surface_geometry = Some(geometry);
}

fn composer_visible(state: &AppState) -> bool {
    input_region(state) == InputRegion::Composer
}

fn main_composer_hardware_cursor_visible(state: &AppState) -> bool {
    composer_visible(state)
        && !crate::console::actions::side_has_focus(state)
        && state.blocking_layer().is_none()
}

fn search_visible(state: &AppState) -> bool {
    state.transcript.search.open
        && state.blocking_layer().is_none()
        && state.panel_mode == PanelMode::Conversation
        && matches!(
            state.status,
            AppStatus::Idle | AppStatus::Running | AppStatus::WaitingUserInput
        )
}

fn user_input_region_height(area_width: u16, dialog: &UserInputDialog) -> u16 {
    let inner_width = area_width.saturating_sub(4).max(1) as usize;
    let question_rows = wrap_text(dialog.question(), inner_width).len().max(1) as u16;
    let header_rows = u16::from(dialog.question_count() == 1);
    let navigation_rows = u16::from(dialog.question_count() > 1) * 2;
    let content_rows = match dialog.mode() {
        UserInputDialogMode::Choices => {
            let stacked_preview = if area_width < 72 {
                dialog
                    .selected_preview()
                    .map_or(0, |preview| preview.lines().count().clamp(1, 4) as u16 + 1)
            } else {
                0
            };
            dialog.choices().len() as u16 + 1 + stacked_preview
        }
        UserInputDialogMode::CustomAnswer { value } | UserInputDialogMode::Chat { value } => {
            wrap_text(value, inner_width.saturating_sub(4)).len().max(1) as u16 + 1
        }
        UserInputDialogMode::ConfirmUnanswered { .. } => 4,
    };
    (2 + header_rows + navigation_rows + question_rows + 1 + content_rows + 2).clamp(8, 18)
}

fn render_user_input_dialog(
    frame: &mut Frame,
    area: Rect,
    dialog: &UserInputDialog,
    theme: &Theme,
) {
    if area.is_empty() {
        return;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }

    let mut y = inner.y;
    if dialog.question_count() == 1 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!(" ◆ {} · 1/1", dialog.header()),
                Style::default()
                    .fg(theme.border)
                    .add_modifier(Modifier::BOLD),
            )),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y = y.saturating_add(1);
    } else {
        let mut tabs = Vec::new();
        let question_tabs = dialog.question_tabs().collect::<Vec<_>>();
        let position = format!(
            " {}/{} ",
            dialog.active_index() + 1,
            dialog.question_count()
        );
        let expanded_width = question_tabs
            .iter()
            .map(|(header, _)| UnicodeWidthStr::width(*header) + 4)
            .sum::<usize>()
            + UnicodeWidthStr::width(" ⏎ Submit ")
            + UnicodeWidthStr::width(position.as_str());
        if expanded_width > inner.width as usize {
            let answered = question_tabs
                .iter()
                .filter(|(_, answered)| *answered)
                .count();
            tabs.push(Span::styled(
                format!(
                    " ▸ {} · {}/{} ",
                    dialog.header(),
                    dialog.active_index() + 1,
                    dialog.question_count()
                ),
                Style::default()
                    .fg(theme.border)
                    .add_modifier(Modifier::BOLD),
            ));
            tabs.push(Span::styled(
                format!(" {answered}/{} answered ", dialog.question_count()),
                Style::default().fg(theme.muted),
            ));
        } else {
            for (index, (header, answered)) in question_tabs.into_iter().enumerate() {
                let marker = if index == dialog.active_index() {
                    "▸"
                } else if answered {
                    "✓"
                } else {
                    "○"
                };
                let style = if index == dialog.active_index() {
                    Style::default()
                        .fg(theme.border)
                        .add_modifier(Modifier::BOLD)
                } else if answered {
                    Style::default().fg(theme.success)
                } else {
                    Style::default().fg(theme.muted)
                };
                tabs.push(Span::styled(format!(" {marker} {header} "), style));
            }
        }
        tabs.push(Span::styled(
            if dialog.all_answered() {
                " ⏎ Submit "
            } else {
                " ○ Submit "
            },
            Style::default().fg(if dialog.all_answered() {
                theme.success
            } else {
                theme.muted
            }),
        ));
        if expanded_width <= inner.width as usize {
            tabs.push(Span::styled(position, Style::default().fg(theme.muted)));
        }
        frame.render_widget(
            Paragraph::new(Line::from(tabs)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y = y.saturating_add(1);
        frame.render_widget(
            Paragraph::new(Span::styled(
                "─".repeat(inner.width as usize),
                Style::default().fg(theme.muted),
            )),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y = y.saturating_add(1);
    }

    let available_above_footer = inner.bottom().saturating_sub(y).saturating_sub(1);
    let question_lines = wrap_text(dialog.question(), inner.width.saturating_sub(2) as usize);
    let question_height = (question_lines.len() as u16).min(available_above_footer);
    if question_height > 0 {
        frame.render_widget(
            Paragraph::new(
                question_lines
                    .into_iter()
                    .map(|line| Line::from(Span::styled(line, Style::default().fg(theme.text))))
                    .collect::<Vec<_>>(),
            ),
            Rect::new(
                inner.x + 1,
                y,
                inner.width.saturating_sub(2),
                question_height,
            ),
        );
        y = y.saturating_add(question_height).saturating_add(1);
    }

    let footer_y = inner.bottom().saturating_sub(1);
    let content_height = footer_y.saturating_sub(y);
    let content = Rect::new(
        inner.x + 1,
        y,
        inner.width.saturating_sub(2),
        content_height,
    );
    match dialog.mode() {
        UserInputDialogMode::Choices => render_user_input_choices(frame, content, dialog, theme),
        UserInputDialogMode::CustomAnswer { value } => {
            render_user_input_text_mode(frame, content, "Custom answer", value, theme)
        }
        UserInputDialogMode::Chat { value } => {
            render_user_input_text_mode(frame, content, "Chat about this", value, theme)
        }
        UserInputDialogMode::ConfirmUnanswered { .. } => {
            render_user_input_unanswered_confirmation(frame, content, dialog, theme)
        }
    }

    let footer = match dialog.mode() {
        UserInputDialogMode::Choices if dialog.multi_select() => {
            "↑↓ select · Space toggle · ←/→ questions · Enter confirm · Ctrl+T chat".to_string()
        }
        UserInputDialogMode::Choices if dialog.choices().is_empty() => {
            "Type a custom answer · Ctrl+T chat · Esc cancel".to_string()
        }
        UserInputDialogMode::Choices => format!(
            "↑↓ select · 1-{} pick · ←/→ questions · Enter next · Ctrl+T chat",
            dialog.choices().len()
        ),
        UserInputDialogMode::CustomAnswer { .. } => "Enter save answer · Esc choices".to_string(),
        UserInputDialogMode::Chat { .. } => "Enter send to agent · Esc choices".to_string(),
        UserInputDialogMode::ConfirmUnanswered { .. } => {
            "↑↓ select · Enter confirm · Esc back".to_string()
        }
    };
    frame.render_widget(
        Paragraph::new(Span::styled(footer, Style::default().fg(theme.muted))),
        Rect::new(inner.x + 1, footer_y, inner.width.saturating_sub(2), 1),
    );
}

fn render_user_input_choices(
    frame: &mut Frame,
    area: Rect,
    dialog: &UserInputDialog,
    theme: &Theme,
) {
    let preview = dialog.selected_preview();
    let show_preview = preview.is_some() && !dialog.multi_select() && area.width >= 72;
    let (choices_area, preview_area) = if show_preview {
        let split = Layout::horizontal([Constraint::Percentage(54), Constraint::Percentage(46)])
            .split(area);
        (split[0], Some(split[1]))
    } else {
        (area, None)
    };
    let option_prefix_width = if dialog.multi_select() { 8 } else { 6 };
    let max_label_width = dialog
        .choices()
        .iter()
        .map(|choice| UnicodeWidthStr::width(choice.label()))
        .max()
        .unwrap_or(0);
    let label_column_width = max_label_width
        .min((choices_area.width as usize / 2).saturating_sub(option_prefix_width + 2));
    let mut lines = Vec::new();
    for (index, choice) in dialog.choices().iter().enumerate() {
        let focused = dialog.selected() == index;
        let marker = if dialog.multi_select() {
            if dialog.is_checked(index) {
                "[x]"
            } else {
                "[ ]"
            }
        } else if focused {
            "›"
        } else {
            " "
        };
        let style = if focused {
            Style::default()
                .fg(theme.border)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let choice_label = truncate_to_display_width(choice.label(), label_column_width);
        let label_padding =
            label_column_width.saturating_sub(UnicodeWidthStr::width(choice_label.as_str()));
        let label = format!(
            " {marker} {}  {choice_label}{}",
            index + 1,
            " ".repeat(label_padding)
        );
        let label_width = UnicodeWidthStr::width(label.as_str());
        let detail = truncate_to_display_width(
            choice.description(),
            choices_area.width.saturating_sub(label_width as u16 + 2) as usize,
        );
        lines.push(Line::from(vec![
            Span::styled(label, style),
            Span::styled(format!("  {detail}"), Style::default().fg(theme.muted)),
        ]));
    }
    let custom_focused = dialog.selected() == dialog.choices().len();
    lines.push(Line::from(Span::styled(
        if custom_focused {
            " › z  Type a custom answer"
        } else {
            "   z  Type a custom answer"
        },
        if custom_focused {
            Style::default()
                .fg(theme.border)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        },
    )));
    frame.render_widget(Paragraph::new(lines), choices_area);

    if let (Some(preview), Some(preview_area)) = (preview, preview_area) {
        frame.render_widget(
            Paragraph::new(
                preview
                    .lines()
                    .map(|line| Line::from(Span::styled(line, Style::default().fg(theme.muted))))
                    .collect::<Vec<_>>(),
            )
            .block(
                Block::default()
                    .borders(Borders::LEFT)
                    .title(" preview ")
                    .border_style(Style::default().fg(theme.muted)),
            )
            .wrap(Wrap { trim: false }),
            preview_area,
        );
    } else if let Some(preview) = preview {
        let preview_y = choices_area
            .y
            .saturating_add(dialog.choices().len() as u16 + 1);
        if preview_y < choices_area.bottom() {
            let preview_height = choices_area.bottom().saturating_sub(preview_y);
            frame.render_widget(
                Paragraph::new(
                    std::iter::once(Line::from(Span::styled(
                        "preview",
                        Style::default().fg(theme.muted),
                    )))
                    .chain(preview.lines().take(4).map(|line| {
                        Line::from(Span::styled(
                            line.to_string(),
                            Style::default().fg(theme.muted),
                        ))
                    }))
                    .collect::<Vec<_>>(),
                )
                .wrap(Wrap { trim: false }),
                Rect::new(
                    choices_area.x,
                    preview_y,
                    choices_area.width,
                    preview_height,
                ),
            );
        }
    }
}

fn render_user_input_text_mode(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    value: &str,
    theme: &Theme,
) {
    let mut text = value.to_string();
    text.push('▍');
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(label, Style::default().fg(theme.muted))),
            Line::from(Span::styled(text, Style::default().fg(theme.text))),
        ])
        .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_user_input_unanswered_confirmation(
    frame: &mut Frame,
    area: Rect,
    dialog: &UserInputDialog,
    theme: &Theme,
) {
    let selected = dialog.confirmation_selected().unwrap_or(0);
    let lines = vec![
        Line::from(Span::styled(
            "Some questions are unanswered.",
            Style::default().fg(theme.warning),
        )),
        Line::from(""),
        Line::from(Span::styled(
            if selected == 0 {
                " › Go back and answer"
            } else {
                "   Go back and answer"
            },
            Style::default().fg(if selected == 0 {
                theme.border
            } else {
                theme.text
            }),
        )),
        Line::from(Span::styled(
            if selected == 1 {
                " › Submit answered questions"
            } else {
                "   Submit answered questions"
            },
            Style::default().fg(if selected == 1 {
                theme.border
            } else {
                theme.text
            }),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_full_access_confirmation(frame: &mut Frame, state: &AppState, theme: &Theme) {
    let Some(confirmation) = state.full_access_confirmation.as_ref() else {
        return;
    };
    let area = frame.area();
    let width = 72u16.min(area.width.saturating_sub(4));
    let inner_width = usize::from(width.saturating_sub(4));

    let labels = ["Continue with Full Access", "Cancel"];
    let label_width = labels
        .iter()
        .map(|label| UnicodeWidthStr::width(*label))
        .max()
        .unwrap_or(0);
    // Pre-wrap instead of relying on `Paragraph::wrap`: the popup below is
    // sized from `lines.len()`, so the row count has to be known first. This
    // is security-consent text, so it must never silently clip.
    let notices = [
        (
            "Full Access removes command approvals and OS sandbox restrictions.",
            Style::default().fg(theme.warning),
        ),
        (
            "Commands may modify any file and access the network.",
            Style::default().fg(theme.text),
        ),
        (
            "The active task will use this authority from its next tool call.",
            Style::default().fg(theme.text),
        ),
        (
            "Tools already running keep the policy they started with.",
            Style::default().fg(theme.text),
        ),
    ];
    let notice: Vec<Line<'static>> = notices
        .into_iter()
        .flat_map(|(text, style)| {
            wrap_text(text, inner_width)
                .into_iter()
                .map(move |row| Line::from(Span::styled(row, style)))
        })
        .collect();
    let choices = [0, 1].map(|index| {
        crate::chrome::option_line(
            theme,
            confirmation.selected == index,
            "",
            labels[index],
            label_width,
            "",
            inner_width,
        )
    });
    let hint = crate::chrome::hint_line(
        theme,
        inner_width,
        &[("↑↓", "move"), ("Enter", "confirm"), ("Esc", "cancel")],
    );

    // The choices and their keys always show. A window too short for all of
    // it loses the blank rows first, then the end of the notice, marked `…`.
    // Rows inside the borders of a dialog with a free row above and below:
    let room = usize::from(area.height.saturating_sub(4));
    let spaced = notice.len() + choices.len() + 3 <= room;
    let notice_room = room.saturating_sub(choices.len() + 1);
    let mut lines: Vec<Line<'static>> = if notice.len() <= notice_room {
        notice
    } else {
        let mut shown: Vec<_> = notice
            .into_iter()
            .take(notice_room.saturating_sub(1))
            .collect();
        shown.push(Line::from(Span::styled("…", theme.muted_style())));
        shown
    };
    if spaced {
        lines.push(Line::from(""));
    }
    lines.extend(choices);
    if spaced {
        lines.push(Line::from(""));
    }
    lines.push(hint);

    let popup = crate::chrome::dialog_rect(area, width, lines.len() as u16, area.height);
    frame.render_widget(Clear, popup);
    let block = crate::chrome::panel_block(theme, "Enable Full Access?", theme.error);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

fn queued_preview_lines(state: &AppState, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    if state.panel_mode != PanelMode::Conversation || width == 0 {
        return Vec::new();
    }
    let width = width as usize;
    // What is held back for the conversation to start is not in the runtime's
    // queue yet, and is listed on its own until it is, whatever runs before
    // the conversation starts: a command typed before the history (a
    // `/compact`), or an approval or a question, whose panel takes the
    // composer's place. The strip has no keys of its own, and `main_layout`
    // gives it only the rows that panel leaves.
    if let Some(held) = state.held_submissions_preview() {
        let header = format!(" Held until the conversation starts · {}", held.len);
        return preview_strip(header, theme.muted, held, width, theme);
    }
    // The runtime's queue is listed with keys that act from the composer.
    if !matches!(state.status, AppStatus::Idle | AppStatus::Running) {
        return Vec::new();
    }
    let Some(view) = state.queued_submission_view() else {
        return Vec::new();
    };
    let snapshot = view.preview;
    let header = view.error.as_ref().map_or_else(
        || {
            format!(
                " Queued {} · Ctrl+Enter send now · Alt+Up edit latest",
                snapshot.len
            )
        },
        |error| format!(" Queue error · {error}"),
    );
    let header_color = if view.error.is_some() {
        theme.error
    } else {
        theme.muted
    };
    preview_strip(header, header_color, snapshot, width, theme)
}

/// The rows above the composer that list queued messages: `header`, then the
/// first and the second, or the first and the latest, of `snapshot`.
fn preview_strip(
    header: String,
    header_color: Color,
    snapshot: QueuedPreviewSnapshot,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(Span::styled(
        truncate_to_display_width(&header, width),
        Style::default().fg(header_color),
    ))];
    let item_style = Style::default()
        .fg(theme.muted)
        .add_modifier(Modifier::ITALIC);
    lines.push(Line::from(Span::styled(
        truncate_to_display_width(&format!(" ↳ {}", snapshot.first), width),
        item_style,
    )));
    if let Some(second) = snapshot.second {
        lines.push(Line::from(Span::styled(
            truncate_to_display_width(&format!(" ↳ {second}"), width),
            item_style,
        )));
    } else if let Some(latest) = snapshot.latest {
        lines.push(Line::from(Span::styled(
            truncate_to_display_width(
                &format!(
                    " … {} more · latest: {latest}",
                    snapshot.len.saturating_sub(1)
                ),
                width,
            ),
            item_style,
        )));
    }
    lines.truncate(3);
    lines
}

fn render_goal_banner(frame: &mut Frame, area: Rect, state: &AppState, theme: &Theme) {
    use orca_core::goal_types::{
        ThreadGoalStatus, format_goal_elapsed_seconds, format_tokens_compact, goal_status_label,
    };

    let Some(goal) = state.current_goal() else {
        return;
    };

    let status_color = match goal.status {
        ThreadGoalStatus::Active => theme.success,
        ThreadGoalStatus::Paused => theme.warning,
        ThreadGoalStatus::Blocked => theme.error,
        ThreadGoalStatus::UsageLimited
        | ThreadGoalStatus::BudgetLimited
        | ThreadGoalStatus::Stalled => theme.warning,
        ThreadGoalStatus::Complete => theme.success,
    };

    let block = crate::chrome::panel_block(theme, "Goal", theme.border);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut metadata_spans = vec![Span::styled(
        format!("● {}", goal_status_label(goal.status)),
        Style::default().fg(status_color),
    )];
    if goal.time_used_seconds > 0 {
        metadata_spans.push(Span::styled(
            format!(
                "  · {}",
                format_goal_elapsed_seconds(goal.time_used_seconds)
            ),
            Style::default().fg(theme.muted),
        ));
    }
    if goal.tokens_used > 0 {
        metadata_spans.push(Span::styled(
            format!("  · {} tok", format_tokens_compact(goal.tokens_used)),
            Style::default().fg(theme.muted),
        ));
    }
    if goal.status.should_continue() {
        metadata_spans.push(Span::styled(
            "  · auto-continue",
            Style::default().fg(theme.muted),
        ));
    }

    let metadata_width = metadata_spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum::<usize>();
    let separator_width = 2usize;
    let objective_width = (inner.width as usize)
        .saturating_sub(metadata_width)
        .saturating_sub(separator_width);
    let objective = goal
        .objective
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let objective = truncate_to_display_width(&objective, objective_width);
    let has_objective = !objective.is_empty();

    let mut spans = vec![Span::styled(
        objective,
        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
    )];
    if has_objective {
        spans.push(Span::raw("  "));
    }
    spans.append(&mut metadata_spans);

    let paragraph = Paragraph::new(Line::from(spans));
    frame.render_widget(paragraph, inner);
}

fn apply_transcript_overlays(
    mut lines: Vec<ratatui::text::Line<'static>>,
    search: &TranscriptSearchState,
    selection: Option<TranscriptSelection>,
    base_row: usize,
    theme: &Theme,
) -> Vec<ratatui::text::Line<'static>> {
    let end_row = base_row.saturating_add(lines.len());
    for (index, found) in search.visible_matches(base_row, end_row) {
        let style = if search.active_index() == Some(index) {
            theme.search_match_active_style()
        } else {
            theme.search_match_style()
        };
        for absolute_row in found.start.row..=found.last_covered_row() {
            let Some(line) = lines.get_mut(absolute_row.saturating_sub(base_row)) else {
                continue;
            };
            let Some((col_start, col_end)) = found.cols_on_row(absolute_row) else {
                continue;
            };
            let current = std::mem::take(line);
            *line = apply_style_to_line_range(current, col_start, col_end, style);
        }
    }

    let Some(selection) = selection else {
        return lines;
    };
    lines
        .into_iter()
        .enumerate()
        .map(
            |(index, line)| match selection.cols_on_row(base_row + index) {
                Some((col_start, col_end)) => {
                    apply_style_to_line_range(line, col_start, col_end, theme.selection_style())
                }
                None => line,
            },
        )
        .collect()
}

pub(crate) fn render_live_messages(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    theme: &Theme,
) {
    let width = area.width.max(1) as usize;
    let visible_height = area.height as usize;
    state.reconcile_message_tracking();
    state.viewport.transcript_area = Some(area);
    // Cleared unconditionally so a frame that takes the empty-transcript
    // branch below never leaves a stale hit area pointing at a message
    // index that no longer exists; the non-empty path further down
    // overwrites this with the real rebuild.
    state.collapsible_hit_areas = Vec::new();

    if state.welcome_visible() {
        state
            .transcript
            .search
            .clear_matches(state.transcript.render_cache.content_generation());
        // The welcome screen renders through its own cache so its text is
        // selectable and copyable exactly like transcript content.
        let lines = build_welcome_lines(state, theme, width, visible_height);
        let welcome_message = [ChatMessage::System {
            text: String::new(),
            expanded: false,
        }];
        // Invalidating only makes the cache look at the entry again; it
        // rebuilds it when the revision or the width differs. So the revision
        // is the content itself: the mode, the model, and the layout (which
        // follows the height) change at any width.
        let welcome_revisions = [{
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            lines.hash(&mut hasher);
            hasher.finish()
        }];
        state.transcript.welcome_render_cache.invalidate(0);
        state.transcript.welcome_render_cache.prepare(
            &welcome_message,
            &welcome_revisions,
            TranscriptRenderContext::new(theme, width, state.tick, false),
            |_, _, _, _, _, _| lines.clone(),
        );
        // Keep the title in view if notices overflow the welcome. The user can
        // still scroll to the later notices.
        let viewport = state.transcript.welcome_render_cache.viewport(
            0,
            state.viewport.scroll_offset,
            visible_height,
        );
        state.viewport.total_lines = viewport.total_height;
        state.viewport.visible_height = visible_height;
        state.viewport.scroll_offset = viewport.scroll_offset;
        state.viewport.viewport_base_row = viewport.base_row;
        let lines = apply_transcript_overlays(
            viewport.lines,
            &state.transcript.search,
            state.viewport.selection,
            viewport.base_row,
            theme,
        );
        frame.render_widget(viewport_paragraph(lines), area);
        return;
    }

    let mut requested_scroll = if state.viewport.auto_scroll {
        usize::MAX
    } else {
        state.viewport.scroll_offset
    };
    let live_start = state
        .transcript
        .flushed_count
        .min(state.transcript.messages.len());
    let messages = &state.transcript.messages;
    let revisions = &state.transcript.message_revisions;
    let highlights = state.edit_highlights.applied();
    {
        let cache = &mut state.transcript.render_cache;
        let outcome = cache.prepare(
            messages,
            revisions,
            TranscriptRenderContext::new(theme, width, state.tick, false).with_reflow_window(
                live_start,
                requested_scroll,
                visible_height,
            ),
            |index, message, theme, width, tick, force_expand| {
                let refined = AppState::refined_diff_styles_for_message(
                    revisions, highlights, index, message,
                );
                let previous = index.checked_sub(1).and_then(|i| messages.get(i));
                build_lines_for_message_after(
                    previous,
                    message,
                    theme,
                    width,
                    tick,
                    force_expand,
                    refined,
                )
            },
        );
        requested_scroll = outcome.adjusted_scroll.unwrap_or(requested_scroll);
        if let Some(anchor) = state.viewport.background_reply_anchor.take()
            && !state.viewport.auto_scroll
            && let Some(first) = cache.message_row_range(anchor.message)
            && let Some(last) = cache.message_row_range(anchor.message + anchor.messages - 1)
            && let Some(base) = cache.message_row_range(live_start)
        {
            let fallback = first
                .start
                .saturating_add(anchor.line.min((last.end - first.start).saturating_sub(1)));
            let row = anchor.text.as_deref().and_then(|text| {
                (first.start..last.end)
                    .filter(|&row| {
                        cache
                            .row_text_at(row)
                            .is_some_and(|line| line.trim_start_matches(['●', ' ']) == text)
                    })
                    .min_by_key(|row| row.abs_diff(fallback))
            });
            requested_scroll = row.unwrap_or(fallback).saturating_sub(base.start);
        }
    }
    state.refresh_transcript_search();
    let viewport =
        state
            .transcript
            .render_cache
            .viewport(live_start, requested_scroll, visible_height);
    state.viewport.total_lines = viewport.total_height;
    state.viewport.visible_height = visible_height;
    state.viewport.scroll_offset = viewport.scroll_offset;
    state.viewport.viewport_base_row = viewport.base_row;

    // Overlay the mouse selection on the materialized rows; the render cache
    // itself stays selection-agnostic so highlighting never invalidates it.
    let lines = apply_transcript_overlays(
        viewport.lines,
        &state.transcript.search,
        state.viewport.selection,
        viewport.base_row,
        theme,
    );

    let visible_start = viewport.base_row;
    let visible_end = visible_start.saturating_add(visible_height);
    state.image_hit_areas = state
        .transcript
        .messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            let ChatMessage::Image(image) = message else {
                return None;
            };
            let range = state.transcript.render_cache.message_row_range(index)?;
            let start = range.start.max(visible_start);
            let end = range.end.min(visible_end);
            let preview_start = range.start.saturating_add(1);
            let preview_end = preview_start.saturating_add(usize::from(
                crate::image_preview::thumbnail_preview_rows(image, width),
            ));
            let preview_rect = (preview_start < preview_end
                && preview_start >= visible_start
                && preview_end <= visible_end
                && area.width > 4)
                .then(|| {
                    Rect::new(
                        area.x.saturating_add(2),
                        area.y + preview_start.saturating_sub(visible_start) as u16,
                        area.width.saturating_sub(4).min(40),
                        preview_end.saturating_sub(preview_start) as u16,
                    )
                });
            (start < end).then(|| crate::image_preview::ImageHitArea {
                rect: Rect::new(
                    area.x,
                    area.y + start.saturating_sub(visible_start) as u16,
                    area.width,
                    end.saturating_sub(start) as u16,
                ),
                preview_rect,
                target: crate::image_preview::ImageHitTarget::Image(image.clone()),
            })
        })
        .collect();

    for (index, message) in state.transcript.messages.iter().enumerate() {
        let ChatMessage::ToolCall {
            id,
            output: Some(output),
            ..
        } = message
        else {
            continue;
        };
        let Some(range) = state.transcript.render_cache.message_row_range(index) else {
            continue;
        };
        let start = range.start.max(visible_start);
        let end = range.end.min(visible_end);
        if start >= end {
            continue;
        }
        let markers = output
            .lines()
            .filter(|line| is_tool_image_marker(line.trim()))
            .collect::<Vec<_>>();
        if markers.is_empty() {
            continue;
        }
        for row in start..end {
            if state
                .transcript
                .render_cache
                .row_text_at(row)
                .is_some_and(|text| {
                    markers.iter().any(|marker| {
                        text.trim().strip_prefix("│").unwrap_or(text.trim()).trim() == marker.trim()
                    })
                })
            {
                state
                    .image_hit_areas
                    .push(crate::image_preview::ImageHitArea {
                        rect: Rect::new(
                            area.x,
                            area.y + row.saturating_sub(visible_start) as u16,
                            area.width,
                            1,
                        ),
                        preview_rect: None,
                        target: crate::image_preview::ImageHitTarget::ToolResult {
                            call_id: id.clone(),
                        },
                    });
            }
        }
    }

    state.collapsible_hit_areas = crate::transcript_hit::collapsible_hit_areas(
        &state.transcript.messages,
        |index| state.transcript.render_cache.message_row_range(index),
        |row| state.transcript.render_cache.row_text_at(row),
        visible_start,
        visible_height,
        area,
    );

    frame.render_widget(viewport_paragraph(lines), area);
    let native_previews = state
        .image_hit_areas
        .iter()
        .filter_map(|hit| match &hit.target {
            crate::image_preview::ImageHitTarget::Image(image) => {
                hit.preview_rect.map(|rect| (rect, image.clone()))
            }
            crate::image_preview::ImageHitTarget::ToolResult { .. } => None,
        })
        .collect::<Vec<_>>();
    for (rect, image) in native_previews {
        state.image_renderer.paint_native(
            frame,
            &image,
            rect,
            crate::image_preview::ImageRenderSurface::Transcript,
            100,
            0,
            0,
        );
    }
}

/// Floating "jump to bottom" pill, shown while the user has scrolled away
/// from the tail (auto-follow disarmed). While detached it doubles as an
/// unread indicator: messages landing below bump `unseen_messages`. Clicking
/// it re-arms follow and clears the count.
///
/// Drawn from `render()` after both the transcript and the input row are on
/// screen, so it can sit on top of whichever is showing: right-aligned on
/// the composer's (or another input widget's) top rule, or — only when the
/// input row is hidden entirely (approval / plan-approval dialogs) — centered
/// on the transcript's last row, same as before. A live copy notice on the
/// composer rule wins over the pill for that frame rather than sharing cells.
fn render_jump_to_bottom_pill(frame: &mut Frame, state: &mut AppState, theme: &Theme) {
    let detached =
        !state.viewport.auto_scroll && state.viewport.total_lines > state.viewport.visible_height;
    if !detached || state.copy_notice_at(std::time::Instant::now()).is_some() {
        return;
    }
    let label = match state.viewport.unseen_messages {
        0 => " Jump to bottom (click) ↓ ".to_string(),
        1 => " 1 new message (click) ↓ ".to_string(),
        count => format!(" {count} new messages (click) ↓ "),
    };
    let pill_width = UnicodeWidthStr::width(label.as_str()) as u16;
    let pill = if let Some(input_area) = state.viewport.input_area {
        (input_area.height >= 3 && pill_width + 2 < input_area.width).then(|| Rect {
            x: input_area.x + input_area.width - pill_width - 2,
            y: input_area.y,
            width: pill_width,
            height: 1,
        })
    } else {
        state.viewport.transcript_area.and_then(|area| {
            (area.height > 0 && area.width >= pill_width).then(|| Rect {
                x: area.x + (area.width - pill_width) / 2,
                y: area.y + area.height - 1,
                width: pill_width,
                height: 1,
            })
        })
    };
    let Some(pill) = pill else {
        return;
    };
    frame.render_widget(Clear, pill);
    frame.render_widget(
        Paragraph::new(Span::styled(label, theme.selection_style().fg(theme.text))),
        pill,
    );
    state.viewport.jump_to_bottom_area = Some(pill);
}

/// A short, centered notice shown instead of a full-height panel when there
/// is nothing to list yet, so an empty view doesn't pad a whole screen of
/// blank space under a single sentence.
fn render_empty_tasks_notice(frame: &mut Frame, area: Rect, theme: &Theme, title: &str) {
    let width = 64u16.min(area.width.saturating_sub(4));
    let inner_width = usize::from(width.saturating_sub(4));
    let mut content = vec![Line::from("")];
    content.extend(
        wrap_text(
            "No tasks yet · they appear here when background work starts",
            inner_width,
        )
        .into_iter()
        .map(|row| Line::from(Span::styled(row, theme.muted_style()))),
    );
    content.push(Line::from(Span::styled("Esc back", theme.muted_style())));

    let popup = crate::chrome::dialog_rect(area, width, content.len() as u16, 9);
    frame.render_widget(Clear, popup);
    let block = crate::chrome::panel_block(theme, title, theme.border);
    frame.render_widget(
        Paragraph::new(content)
            .alignment(HorizontalAlignment::Center)
            .block(block),
        popup,
    );
}

fn is_stoppable_task(task: &BackgroundTaskSummary) -> bool {
    !matches!(
        task.status,
        TaskStatus::Completed
            | TaskStatus::Failed
            | TaskStatus::Blocked
            | TaskStatus::Cancelled
            | TaskStatus::Stopped
    )
}

fn render_agents_panel(frame: &mut Frame, area: Rect, state: &mut AppState, theme: &Theme) {
    let showing_transcript = state.task_transcript().is_some();
    let title = if showing_transcript {
        "Agent Transcript"
    } else {
        "Tasks Workspace"
    };

    if !showing_transcript && state.agent_rows().is_empty() {
        render_empty_tasks_notice(frame, area, theme, title);
        return;
    }

    let block = crate::chrome::panel_block(theme, title, theme.border);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if showing_transcript {
        render_agent_transcript(frame, inner, state, theme);
        return;
    }

    let rows = state.agent_rows();

    if inner.height < 3 || inner.width == 0 {
        return;
    }

    let selected_index = state.agent_selected_index().min(rows.len() - 1);
    let selected = rows[selected_index];
    let summary = agent_workspace_summary_line(&rows, theme);
    let hint = agent_workspace_action_hint(selected, theme, state);
    let focus_lines =
        agent_workspace_focus_lines(selected, theme, inner.width as usize, state.tick);
    let fixed_height = 2_u16;
    let max_focus_height = inner.height.saturating_sub(fixed_height + 1);
    let focus_height = (focus_lines.len() as u16).min(max_focus_height);
    let list_height = inner
        .height
        .saturating_sub(fixed_height)
        .saturating_sub(focus_height);
    let areas = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(list_height),
        Constraint::Length(focus_height),
    ])
    .split(inner);

    frame.render_widget(Paragraph::new(summary), areas[0]);
    frame.render_widget(Paragraph::new(hint), areas[1]);

    if list_height > 0 {
        let item_width = inner.width.saturating_sub(3) as usize;
        let items = rows
            .iter()
            .copied()
            .map(|row| agent_workspace_list_item(row, theme, item_width, state.tick))
            .collect::<Vec<_>>();
        let list = List::new(items).highlight_symbol("› ").highlight_style(
            theme
                .selection_style()
                .fg(theme.text)
                .add_modifier(Modifier::BOLD),
        );
        let mut list_state = ListState::default();
        list_state.select(Some(selected_index));
        frame.render_stateful_widget(list, areas[2], &mut list_state);
        let list_area = areas[2];
        state.agent_hit_areas.extend(
            (list_state.offset()..rows.len())
                .take(usize::from(list_area.height))
                .enumerate()
                .map(|(row, index)| AgentHitArea {
                    rect: Rect::new(list_area.x, list_area.y + row as u16, list_area.width, 1),
                    target: AgentHitTarget::WorkspaceRow(index),
                }),
        );
    }

    if focus_height > 0 {
        frame.render_widget(
            Paragraph::new(
                focus_lines
                    .into_iter()
                    .take(focus_height as usize)
                    .collect::<Vec<_>>(),
            ),
            areas[3],
        );
    }
}

fn render_agent_transcript(frame: &mut Frame, area: Rect, state: &AppState, theme: &Theme) {
    let Some(view) = state.task_transcript() else {
        return;
    };
    let task = state
        .workflow_tasks()
        .iter()
        .find(|task| task.id == view.request.task_id);
    let task_name = task
        .map(|task| task.name.as_deref().unwrap_or(task.description.as_str()))
        .unwrap_or(view.request.task_id.as_str());
    let mut lines = Vec::new();
    match view.result.as_ref() {
        None => {
            lines.push(Line::from(Span::styled(
                format!(" Esc back · {task_name}"),
                Style::default().fg(theme.muted),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                " Loading safe transcript checkpoint...",
                Style::default().fg(theme.warning),
            )));
        }
        Some(TaskTranscriptResult::Found(snapshot)) => {
            let lifecycle = if snapshot.complete {
                "complete"
            } else {
                "live"
            };
            lines.push(Line::from(vec![
                Span::styled(" Esc back", Style::default().fg(theme.muted)),
                Span::styled(
                    format!(" · {task_name}"),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        " · checkpoint {} · turn {} · {lifecycle}",
                        snapshot.checkpoint_revision, snapshot.turn
                    ),
                    Style::default().fg(theme.muted),
                ),
            ]));
            lines.push(Line::from(Span::styled(
                format!(
                    " {} tool calls · {}",
                    snapshot.usage.tool_calls,
                    format_elapsed_compact(snapshot.usage.wall_time_ms / 1_000)
                ),
                Style::default().fg(theme.muted),
            )));
            lines.push(Line::from(""));
            for item in &snapshot.items {
                match item {
                    TaskTranscriptItem::User { content } => push_agent_transcript_text(
                        &mut lines,
                        "you › ",
                        content.as_str(),
                        theme.text,
                    ),
                    TaskTranscriptItem::Assistant { content } => push_agent_transcript_text(
                        &mut lines,
                        "agent › ",
                        content.as_str(),
                        theme.text,
                    ),
                    TaskTranscriptItem::ToolCall { name, .. } => lines.push(Line::from(vec![
                        Span::styled("tool ↗ ", Style::default().fg(theme.warning)),
                        Span::styled(name.as_str().to_string(), Style::default().fg(theme.text)),
                    ])),
                    TaskTranscriptItem::ToolResult {
                        content, status, ..
                    } => {
                        let (prefix, color) = match status {
                            TaskTranscriptToolStatus::Completed => ("tool ✓ ", theme.success),
                            TaskTranscriptToolStatus::Failed => ("tool × ", theme.error),
                            TaskTranscriptToolStatus::Denied => ("tool denied ", theme.approval),
                            TaskTranscriptToolStatus::NotImplemented => {
                                ("tool unsupported ", theme.warning)
                            }
                            TaskTranscriptToolStatus::Cancelled => ("tool cancelled ", theme.muted),
                            TaskTranscriptToolStatus::Indeterminate => {
                                ("tool indeterminate ", theme.warning)
                            }
                        };
                        let terminal =
                            crate::terminal_output::terminal_output_display(content.as_str());
                        let text = terminal
                            .as_ref()
                            .map_or(content.as_str(), |terminal| terminal.output.as_str());
                        push_agent_transcript_text(&mut lines, prefix, text, color);
                    }
                }
            }
        }
        // A running agent has no checkpoint until its first step settles;
        // until then its live activity is all there is to show. A child on a
        // thread of this process keeps no checkpoints at all.
        Some(TaskTranscriptResult::Unavailable(_))
            if task.is_some_and(|task| task.status.is_active()) =>
        {
            lines.push(Line::from(Span::styled(
                format!(" Esc back · {task_name}"),
                Style::default().fg(theme.muted),
            )));
            lines.push(Line::from(""));
            let heading = if task.is_some_and(|task| task.subagent_child_thread_id.is_some()) {
                " Live activity"
            } else {
                " No transcript checkpoint yet · one appears after the agent's first step"
            };
            lines.push(Line::from(Span::styled(
                heading,
                Style::default().fg(theme.warning),
            )));
            lines.push(Line::from(""));
            let history = task
                .map(|task| task.subagent_activity_history.as_slice())
                .unwrap_or_default();
            for entry in history.iter().rev().take(12).rev() {
                let turn = entry
                    .turn
                    .map(|turn| format!(" · turn {turn}"))
                    .unwrap_or_default();
                lines.push(Line::from(Span::styled(
                    format!(" {}{turn}", entry.activity),
                    Style::default().fg(theme.text),
                )));
            }
        }
        Some(TaskTranscriptResult::NotFound(error))
        | Some(TaskTranscriptResult::Invalid(error))
        | Some(TaskTranscriptResult::Stale(error))
        | Some(TaskTranscriptResult::Unavailable(error)) => {
            lines.push(Line::from(Span::styled(
                format!(" Esc back · {task_name}"),
                Style::default().fg(theme.muted),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!(" Transcript unavailable · {}", error.message),
                Style::default().fg(theme.error),
            )));
            if let Some(current_revision) = error.current_revision {
                lines.push(Line::from(Span::styled(
                    format!(" Current task revision: {current_revision}"),
                    Style::default().fg(theme.muted),
                )));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((state.task_transcript_scroll(), 0)),
        area,
    );
}

fn push_agent_transcript_text<'a>(
    lines: &mut Vec<Line<'a>>,
    prefix: &str,
    content: &str,
    color: Color,
) {
    let content = crate::terminal_output::printable_output(content);
    let mut content_lines = content.lines();
    if let Some(first) = content_lines.next() {
        lines.push(Line::from(vec![
            Span::styled(prefix.to_string(), Style::default().fg(color)),
            Span::styled(first.to_string(), Style::default().fg(color)),
        ]));
    }
    let indent = " ".repeat(prefix.chars().count());
    lines.extend(content_lines.map(|line| {
        Line::from(vec![
            Span::raw(indent.clone()),
            Span::styled(line.to_string(), Style::default().fg(color)),
        ])
    }));
}

fn agent_workspace_summary_line<'a>(rows: &[AgentWorkspaceRow<'_>], theme: &Theme) -> Line<'a> {
    let active = rows.iter().filter(|row| row.is_active()).count();
    let attention = rows.iter().filter(|row| row.requires_attention()).count();
    let noun = if rows.len() == 1 { "task" } else { "tasks" };
    let mut spans = vec![
        Span::styled(
            format!(" {} {noun}", rows.len()),
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" · {active} active"),
            Style::default().fg(theme.muted),
        ),
    ];
    if attention > 0 {
        spans.push(Span::styled(
            format!(" · {} approval", counted(attention, "needs", "need")),
            Style::default().fg(theme.approval),
        ));
    }
    Line::from(spans)
}

fn agent_workspace_action_hint<'a>(
    row: AgentWorkspaceRow<'_>,
    theme: &Theme,
    state: &AppState,
) -> Line<'a> {
    let mut text = " Esc close · ↑↓ select".to_string();
    match row {
        AgentWorkspaceRow::Subagent { task, .. } => {
            if task.publication_revision.is_some() {
                if crate::agent_workspace_actions::agent_open_target(state, task)
                    != crate::agent_workspace_actions::AgentOpenTarget::Panel
                {
                    text.push_str(" · Enter open conversation");
                } else {
                    text.push_str(" · Enter transcript");
                }
            }
            if is_stoppable_task(task) {
                text.push_str(" · s stop");
            }
            if task
                .continuation
                .as_ref()
                .is_some_and(|continuation| continuation.resumable && !continuation.indeterminate)
            {
                text.push_str(" · r resume · R retry · /task-follow-up");
            }
        }
        AgentWorkspaceRow::BackgroundTask { task, .. } => {
            if task.task_type == TaskType::Workflow {
                text.push_str(" · workflow controls in /workflows");
            } else if is_stoppable_task(task) {
                text.push_str(" · s stop");
            }
        }
        AgentWorkspaceRow::WorkflowAgent { .. } => {
            text.push_str(" · workflow-owned · read only");
        }
    }
    Line::from(Span::styled(text, Style::default().fg(theme.muted)))
}

fn agent_workspace_list_item<'a>(
    row: AgentWorkspaceRow<'_>,
    theme: &Theme,
    width: usize,
    tick: u64,
) -> ListItem<'a> {
    let (name, status, detail, color, running) = match row {
        AgentWorkspaceRow::Subagent { task, .. } => {
            let name = task.name.as_deref().unwrap_or(task.description.as_str());
            let detail = match live_activity(task) {
                Some(activity) => format!("subagent · {activity}"),
                None if is_live(task) => "subagent · waiting for activity".to_string(),
                None => "subagent".to_string(),
            };
            (
                name.to_string(),
                task_status_label(task.status).to_string(),
                detail,
                task_status_color(task.status, theme),
                task.status == TaskStatus::Running,
            )
        }
        AgentWorkspaceRow::BackgroundTask { task, .. } => {
            let name = task.name.as_deref().unwrap_or(task.description.as_str());
            let kind = task_type_label(task);
            let detail = match live_activity(task).or(task.tool.as_deref()) {
                Some(activity) if is_live(task) => format!("{kind} · {activity}"),
                _ if is_live(task) => format!("{kind} · waiting for activity"),
                _ => kind.to_string(),
            };
            (
                name.to_string(),
                task_status_label(task.status).to_string(),
                detail,
                task_status_color(task.status, theme),
                task.status == TaskStatus::Running,
            )
        }
        AgentWorkspaceRow::WorkflowAgent { workflow, agent } => {
            let workflow_name = workflow
                .name
                .as_deref()
                .unwrap_or(workflow.description.as_str());
            let team = agent
                .team
                .as_deref()
                .map(|team| format!("team {team} · "))
                .unwrap_or_default();
            (
                format!("{workflow_name} / {}", agent.call_path),
                workflow_agent_status_label(agent.status).to_string(),
                format!("{team}attempt {}/{}", agent.attempt, agent.max_attempts),
                workflow_agent_status_color(agent.status, theme),
                agent.status == WorkflowAgentStatus::Running,
            )
        }
    };
    let icon = if running { spinner_frame(tick) } else { "●" };
    let text = truncate_to_display_width(
        &one_line_label(&format!("{icon} {name} · {status} · {detail}")),
        width,
    );
    ListItem::new(Line::from(Span::styled(text, Style::default().fg(color))))
}

fn agent_workspace_focus_lines<'a>(
    row: AgentWorkspaceRow<'_>,
    theme: &Theme,
    width: usize,
    tick: u64,
) -> Vec<Line<'a>> {
    let line = |text: String, color: Color| {
        Line::from(Span::styled(
            truncate_to_display_width(&text, width),
            Style::default().fg(color),
        ))
    };
    match row {
        AgentWorkspaceRow::Subagent { task, parent } => {
            let name = task.name.as_deref().unwrap_or(task.description.as_str());
            let parent = parent
                .map(|parent| {
                    parent
                        .name
                        .as_deref()
                        .unwrap_or(parent.description.as_str())
                })
                .unwrap_or("session");
            let mut metadata = vec![format!("parent {parent}")];
            metadata.push(format!(
                "subagent {}",
                task.agent_type.as_deref().unwrap_or("general")
            ));
            if let Some(turn) = task.subagent_turn {
                metadata.push(format!("turn {turn}"));
            }
            if let Some(usage) = task.usage {
                metadata.push(format!("{} tok", usage.total_tokens()));
            }
            metadata.push(elapsed_label(task));

            let mut lines = vec![
                line(format!(" Focus {name}"), theme.text),
                line(format!(" {}", metadata.join(" · ")), theme.muted),
            ];
            if let Some(activity) = live_activity(task) {
                let marker = if task.status == TaskStatus::Running {
                    spinner_frame(tick)
                } else {
                    "●"
                };
                lines.push(line(format!(" {marker} now {activity}"), theme.warning));
            }
            for entry in task
                .subagent_activity_history
                .iter()
                .rev()
                .take(orca_core::task_types::MAX_SUBAGENT_ACTIVITY_HISTORY)
                .rev()
            {
                let turn = entry
                    .turn
                    .map(|turn| format!(" · turn {turn}"))
                    .unwrap_or_default();
                lines.push(line(
                    format!(" · history {}{turn}", entry.activity),
                    theme.muted,
                ));
            }
            if let Some(continuation) = task.continuation.as_ref() {
                let recovery = if continuation.indeterminate {
                    format!(
                        " recovery indeterminate · revision {}",
                        continuation.revision
                    )
                } else if continuation.resumable {
                    format!(
                        " recovery resumable {} · revision {}",
                        continuation.continuation_id, continuation.revision
                    )
                } else {
                    format!(" recovery active · revision {}", continuation.revision)
                };
                lines.push(line(recovery, theme.muted));
            }
            if matches!(task.status, TaskStatus::Failed | TaskStatus::Blocked)
                && let Some(error) = visible_task_error(task)
            {
                lines.extend(
                    task_detail_text_rows(" error", error)
                        .into_iter()
                        .map(|detail| line(detail.to_string(), theme.error)),
                );
            }
            lines
        }
        AgentWorkspaceRow::BackgroundTask { task, parent } => {
            let name = task.name.as_deref().unwrap_or(task.description.as_str());
            let parent = parent
                .map(|parent| {
                    parent
                        .name
                        .as_deref()
                        .unwrap_or(parent.description.as_str())
                })
                .unwrap_or("session");
            let mut metadata = vec![
                format!("parent {parent}"),
                task_type_label(task).to_string(),
            ];
            if let Some(usage) = task.usage {
                metadata.push(format!("{} tok", usage.total_tokens()));
            }
            metadata.push(elapsed_label(task));
            let mut lines = vec![
                line(format!(" Focus {name}"), theme.text),
                line(format!(" {}", metadata.join(" · ")), theme.muted),
            ];
            if let Some(activity) = live_activity(task) {
                lines.push(line(format!(" now {activity}"), theme.warning));
            }
            lines
        }
        AgentWorkspaceRow::WorkflowAgent { workflow, agent } => {
            let workflow_name = workflow
                .name
                .as_deref()
                .unwrap_or(workflow.description.as_str());
            let mut metadata = vec![
                format!("parent {workflow_name}"),
                "workflow agent".to_string(),
            ];
            if let Some(team) = agent.team.as_deref() {
                metadata.push(format!("team {team}"));
            }
            metadata.push(format!("attempt {}/{}", agent.attempt, agent.max_attempts));
            if let Some(usage) = agent.usage {
                metadata.push(format!("{} tok", usage.total_tokens()));
            }
            if let Some(elapsed) = agent_elapsed_label(agent) {
                metadata.push(elapsed);
            }
            vec![
                line(format!(" Focus {}", agent.call_path), theme.text),
                line(format!(" {}", metadata.join(" · ")), theme.muted),
                line(" workflow-owned · read only".to_string(), theme.muted),
            ]
        }
    }
}

fn workflow_phase_detail_rows(
    task: &BackgroundTaskSummary,
) -> Vec<&orca_core::task_types::WorkflowPhaseTaskSummary> {
    task.workflow_phases
        .iter()
        .filter(|phase| {
            phase.error.is_some()
                || phase.fallback.is_some()
                || matches!(
                    phase.status,
                    WorkflowRunStatus::Failed
                        | WorkflowRunStatus::Cancelled
                        | WorkflowRunStatus::Stopped
                )
        })
        .collect()
}

const TASK_DETAIL_MAX_LINES: usize = 3;
const TASK_DETAIL_MAX_CHARS: usize = 120;

pub(crate) fn workflow_surface_detail(task: &BackgroundTaskSummary) -> Vec<Line<'static>> {
    let mut rows = vec![Line::from(task_detail_label(task))];
    for (label, value) in [
        ("run", task.workflow_run_id.clone()),
        ("script", task.workflow_script_path.clone()),
        (
            "launch",
            task.workflow_launch_input
                .as_ref()
                .map(workflow_launch_input_label),
        ),
        (
            "failures",
            (task.workflow_failure_count > 0).then(|| task.workflow_failure_count.to_string()),
        ),
        ("final", task.workflow_final_summary.clone()),
    ] {
        if let Some(value) = value {
            rows.push(Line::from(format!("{label} {value}")));
        }
    }
    for (label, text) in [
        ("result", task.result.as_deref()),
        ("error", visible_task_error(task)),
    ] {
        if let Some(text) = text {
            rows.extend(task_detail_text_rows(label, text));
        }
    }
    rows.extend(
        workflow_phase_detail_rows(task)
            .into_iter()
            .map(workflow_phase_row_label),
    );
    rows.extend(task.workflow_agents.iter().map(agent_row_label));
    rows
}

fn visible_task_error(task: &BackgroundTaskSummary) -> Option<&str> {
    task.error
        .as_deref()
        .filter(|_| task.task_type != TaskType::Subagent || task.status != TaskStatus::Cancelled)
}

fn task_detail_text_rows(label: &str, text: &str) -> Vec<Line<'static>> {
    let mut lines = text.lines().peekable();
    let prefix = format!("{label} ");
    let indent = " ".repeat(prefix.len());
    (0..TASK_DETAIL_MAX_LINES)
        .map_while(|index| {
            let mut detail = clamp_label(lines.next()?, TASK_DETAIL_MAX_CHARS);
            if index + 1 == TASK_DETAIL_MAX_LINES
                && lines.peek().is_some()
                && !detail.ends_with('…')
            {
                detail.push('…');
            }
            let lead = if index == 0 { &prefix } else { &indent };
            Some(Line::from(format!("{lead}{detail}")))
        })
        .collect()
}

fn workflow_launch_input_label(input: &orca_core::workflow_types::WorkflowInput) -> String {
    let mut parts = Vec::new();
    if let Some(draft_id) = input.draft_id.as_deref() {
        parts.push(format!("draftId={draft_id}"));
    }
    if let Some(name) = input.name.as_deref() {
        parts.push(format!("name={name}"));
    }
    if let Some(script_path) = input.script_path.as_deref() {
        parts.push(format!("scriptPath={script_path}"));
    }
    if let Some(resume_from) = input.resume_from_run_id.as_deref() {
        parts.push(format!("resumeFrom={resume_from}"));
    }
    if let Some(args) = &input.args {
        parts.push(format!("args={args}"));
    }
    if parts.is_empty() {
        "inline script".to_string()
    } else {
        parts.join(" ")
    }
}

pub(crate) fn task_type_label(task: &BackgroundTaskSummary) -> &'static str {
    match task.task_type {
        TaskType::MainSession => "session",
        TaskType::Workflow => "workflow",
        TaskType::Subagent => "subagent",
        TaskType::Shell => "shell",
        TaskType::Monitor => "monitor",
    }
}

pub(crate) fn task_detail_label(task: &BackgroundTaskSummary) -> String {
    let detail = match task.task_type {
        TaskType::Workflow => workflow_progress_label(task),
        TaskType::Subagent => subagent_progress_label(task),
        TaskType::MainSession
            if task.is_backgrounded && task.status == TaskStatus::ApprovalRequired =>
        {
            if let Some(tool) = task.tool.as_deref() {
                return format!("waiting on {tool} • backgrounded • {}", elapsed_label(task));
            }
            format!("backgrounded • {}", elapsed_label(task))
        }
        TaskType::MainSession if task.is_backgrounded => {
            format!("backgrounded • {}", elapsed_label(task))
        }
        TaskType::MainSession | TaskType::Shell | TaskType::Monitor => elapsed_label(task),
    };

    let mut visibility = Vec::new();
    if task.retry_count > 0 {
        visibility.push(format!("retried {}", task.retry_count));
    }
    if task.output_truncated {
        visibility.push("output truncated".to_string());
    }
    if visibility.is_empty() {
        detail
    } else {
        format!("{detail} • {}", visibility.join(" • "))
    }
}

fn workflow_progress_label(task: &BackgroundTaskSummary) -> String {
    let total_phases = task.phase_count.unwrap_or_default();
    let Some(progress) = task.workflow_progress else {
        return match task.phase_count {
            Some(count) => counted(count, "phase", "phases"),
            None => "phases -".to_string(),
        };
    };

    let mut parts = vec![format!(
        "agents {}/{}",
        progress.completed_agents, progress.total_agents
    )];
    if progress.running_agents > 0 {
        parts.push(format!("running {}", progress.running_agents));
    }
    if progress.failed_agents > 0 {
        parts.push(format!("failed {}", progress.failed_agents));
    }

    let phase_total = if total_phases == 0 {
        progress
            .completed_phases
            .saturating_add(progress.running_phases)
            .saturating_add(progress.failed_phases)
    } else {
        total_phases
    };
    parts.push(format!(
        "phases {}/{}",
        progress.completed_phases, phase_total
    ));
    parts.join(", ")
}

fn agent_row_label(agent: &WorkflowAgentTaskSummary) -> Line<'static> {
    let status = workflow_agent_status_label(agent.status);
    let attempt = format!("attempt {}/{}", agent.attempt, agent.max_attempts);
    let retry = if agent.previous_errors.is_empty() {
        "retry errors 0".to_string()
    } else {
        format!("retry errors {}", agent.previous_errors.len())
    };
    let team = agent
        .team
        .as_deref()
        .map(|team| format!("  team {team}"))
        .unwrap_or_default();
    let elapsed = agent_elapsed_label(agent)
        .map(|elapsed| format!("  {elapsed}"))
        .unwrap_or_default();
    let usage = agent
        .usage
        .map(|usage| {
            format!(
                "  {} tok ${:.6}",
                usage.total_tokens(),
                usage.estimated_cost_usd
            )
        })
        .unwrap_or_default();
    let error = agent
        .error
        .as_deref()
        .or_else(|| agent.previous_errors.last().map(String::as_str));
    let detail = error.map(|error| format!("  {error}")).unwrap_or_default();

    Line::from(format!(
        "{}  {status}{team}  {attempt}  {retry}{elapsed}{usage}{detail}",
        agent.call_path
    ))
}

fn workflow_phase_row_label(
    phase: &orca_core::task_types::WorkflowPhaseTaskSummary,
) -> Line<'static> {
    let status = workflow_run_status_label(phase.status);
    let fallback = phase
        .fallback
        .as_deref()
        .map(|fallback| format!("  fallback {fallback}"))
        .unwrap_or_default();
    let error = phase
        .error
        .as_deref()
        .map(|error| format!("  {error}"))
        .unwrap_or_default();
    Line::from(format!(
        "phase {}  {status}  agents {}{fallback}{error}",
        phase.name, phase.agent_count
    ))
}

fn workflow_run_status_label(status: WorkflowRunStatus) -> &'static str {
    match status {
        WorkflowRunStatus::Queued => "queued",
        WorkflowRunStatus::Running => "running",
        WorkflowRunStatus::AsyncLaunched => "async",
        WorkflowRunStatus::Paused => "paused",
        WorkflowRunStatus::Stopping => "stopping",
        WorkflowRunStatus::Stopped => "stopped",
        WorkflowRunStatus::Completed => "completed",
        WorkflowRunStatus::Failed => "failed",
        WorkflowRunStatus::Cancelled => "cancelled",
    }
}

fn workflow_agent_status_label(status: WorkflowAgentStatus) -> &'static str {
    match status {
        WorkflowAgentStatus::Pending => "pending",
        WorkflowAgentStatus::Running => "running",
        WorkflowAgentStatus::Cached => "cached",
        WorkflowAgentStatus::Completed => "completed",
        WorkflowAgentStatus::Failed => "failed",
        WorkflowAgentStatus::Cancelled => "cancelled",
    }
}

fn workflow_agent_status_color(status: WorkflowAgentStatus, theme: &Theme) -> Color {
    match status {
        WorkflowAgentStatus::Completed | WorkflowAgentStatus::Cached => theme.success,
        WorkflowAgentStatus::Failed | WorkflowAgentStatus::Cancelled => theme.error,
        WorkflowAgentStatus::Running => theme.warning,
        WorkflowAgentStatus::Pending => theme.muted,
    }
}

/// Whether a task can still be doing something: running, queued, paused,
/// stopping, or waiting on an approval.
fn is_live(task: &BackgroundTaskSummary) -> bool {
    task.status.is_active() || task.status.requires_attention()
}

/// What an agent is doing now. A finished one is doing nothing, whatever it
/// last reported.
fn live_activity(task: &BackgroundTaskSummary) -> Option<&str> {
    is_live(task)
        .then_some(task.subagent_current_activity.as_deref())
        .flatten()
}

fn subagent_progress_label(task: &BackgroundTaskSummary) -> String {
    subagent_progress_label_with_activity_limit(task, Some(32))
}

fn subagent_progress_label_with_activity_limit(
    task: &BackgroundTaskSummary,
    activity_limit: Option<usize>,
) -> String {
    let mut parts = Vec::new();
    if let Some(activity) = live_activity(task) {
        let activity = one_line_label(activity);
        parts.push(
            activity_limit
                .map(|limit| clamp_label(&activity, limit))
                .unwrap_or(activity),
        );
    }
    if let Some(agent_type) = task.agent_type.as_deref() {
        parts.push(agent_type.to_string());
    }
    if let Some(turn) = task.subagent_turn {
        parts.push(format!("turn {turn}"));
    }
    parts.push(elapsed_label(task));
    if let Some(usage) = task.usage {
        parts.push(format!(
            "{} tok ${:.6}",
            usage.total_tokens(),
            usage.estimated_cost_usd
        ));
    }
    if let Some(continuation) = task.continuation.as_ref() {
        if continuation.indeterminate {
            parts.push("continuation indeterminate".to_string());
        } else if continuation.resumable {
            parts.push(format!(
                "resumable {}",
                clamp_label(&continuation.continuation_id, 12)
            ));
        } else {
            parts.push("continuation active".to_string());
        }
    }
    parts.join(", ")
}

fn one_line_label(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clamp_label(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let clamped: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{clamped}…")
}

fn elapsed_label(task: &BackgroundTaskSummary) -> String {
    let Some(started_at_ms) = task.started_at_ms else {
        return "not started".to_string();
    };
    let end_ms = task.completed_at_ms.unwrap_or_else(current_time_ms);
    let elapsed_ms = end_ms.saturating_sub(started_at_ms);
    format!(
        "elapsed {}",
        format_elapsed_compact((elapsed_ms / 1000) as u64)
    )
}

fn agent_elapsed_label(agent: &WorkflowAgentTaskSummary) -> Option<String> {
    let started_at_ms = agent.started_at_ms?;
    let end_ms = agent.completed_at_ms.unwrap_or_else(current_time_ms);
    let elapsed_ms = end_ms.saturating_sub(started_at_ms);
    Some(format!(
        "elapsed {}",
        format_elapsed_compact((elapsed_ms / 1000) as u64)
    ))
}

fn current_time_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// At or below this width the welcome shows only text.
const WELCOME_TEXT_ONLY_MAX_WIDTH: usize = 44;
const WELCOME_INDENT: usize = 2;

fn welcome_text_rows(state: &AppState, theme: &Theme, width: usize) -> Vec<Vec<Span<'static>>> {
    let accent = theme.accent_style();
    let muted = theme.muted_style();
    let text = Style::default().fg(theme.text);
    let branch = state
        .workspace_git
        .as_ref()
        .map(|git| format!(" · {}", git.label()))
        .unwrap_or_default();
    let cwd_width = 48.min(width.saturating_sub(WELCOME_INDENT + branch.width()));
    let (tip, description) = if state
        .first_run
        .as_ref()
        .is_some_and(|first_run| !first_run.workspace_trusted)
    {
        ("/trust", " to let Risso read and edit this directory")
    } else {
        ("/resume", " to continue a saved conversation")
    };
    let mut keys = Vec::new();
    for (key, label) in [
        ("?", " keys"),
        ("/", " commands"),
        ("@", " files"),
        ("$", " skills"),
    ] {
        if !keys.is_empty() {
            keys.push(Span::raw("   "));
        }
        keys.extend([Span::styled(key, accent), Span::styled(label, muted)]);
    }
    if state.advertise_console() {
        keys.extend([
            Span::raw("   "),
            Span::styled("Ctrl+T", accent),
            Span::styled(" console", muted),
        ]);
    }

    vec![
        vec![
            Span::styled("Risso", accent.add_modifier(Modifier::BOLD)),
            Span::styled(format!("  v{}", state.app_version), muted),
        ],
        vec![],
        vec![
            Span::styled(displayed_model_name(&state.model_name).to_string(), text),
            Span::styled(format!(" · {} · ", state.reasoning_effort.as_str()), muted),
            Span::styled(
                state.approval_mode.as_str().to_string(),
                Style::default().fg(approval_mode_color(state.approval_mode, theme)),
            ),
        ],
        vec![
            Span::styled(compact_cwd(&state.cwd, cwd_width), text),
            Span::styled(branch, muted),
        ],
        vec![],
        vec![Span::styled(tip, accent), Span::styled(description, muted)],
        keys,
    ]
}

fn build_welcome_lines(
    state: &AppState,
    theme: &Theme,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let mut text = welcome_text_rows(state, theme, width);
    let mut notices = Vec::new();
    for message in &state.transcript.messages {
        if let ChatMessage::System { text, .. } = message {
            notices.extend(system_notice_lines(text, theme.muted_style(), false));
        }
    }
    let notice_height = notices.len() + usize::from(!notices.is_empty());
    let art = if width > WELCOME_TEXT_ONLY_MAX_WIDTH
        && theme.color_level != TerminalColorLevel::Monochrome
    {
        [WelcomeArt::Large, WelcomeArt::Head]
            .into_iter()
            .find(|art| {
                width >= art.columns() + 4
                    && height >= art.rows() + 1 + text.len() + notice_height + 2
            })
    } else {
        None
    };

    if height < text.len() + notice_height + 1 {
        text.truncate(1);
    }
    let block_height = text.len() + notice_height + art.map_or(0, |art| art.rows() + 1);
    let top = (height.saturating_sub(block_height) * 42 / 100).max(usize::from(height > 1));
    let mut lines = vec![Line::default(); top];
    if let Some(art) = art {
        let indent = (width - art.columns()) / 2 - art.left_centre_correction();
        let padding = Span::raw(" ".repeat(indent));
        for row in art.lines(state.welcome_art.frame()) {
            let mut spans = vec![padding.clone()];
            spans.extend(row);
            lines.push(Line::from(spans));
        }
        lines.push(Line::default());
    }
    lines.extend(text.into_iter().map(|row| centre_welcome_row(row, width)));
    if !notices.is_empty() {
        lines.push(Line::default());
        lines.extend(
            notices
                .into_iter()
                .map(|line| centre_welcome_row(line.spans, width)),
        );
    }
    lines
}

fn centre_welcome_row(mut spans: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let row_width: usize = spans.iter().map(Span::width).sum();
    if row_width == 0 {
        return Line::default();
    }
    let indent = if row_width <= width {
        (width - row_width) / 2
    } else {
        let indent = WELCOME_INDENT.min(width.saturating_sub(1));
        spans = fit_welcome_row(spans, width - indent);
        indent
    };
    let mut centred = vec![Span::raw(" ".repeat(indent))];
    centred.extend(spans);
    Line::from(centred)
}

/// Reserve one cell for the ellipsis while keeping the styles of each span.
fn fit_welcome_row(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut remaining = width.saturating_sub(1);
    for span in spans {
        let span_width = span.width();
        if span_width <= remaining {
            remaining -= span_width;
            out.push(span);
        } else {
            let content = truncate_to_display_width(&format!("{}…", span.content), remaining + 1);
            out.push(Span::styled(content, span.style));
            break;
        }
    }
    out
}

/// Render the lines for a contiguous slice of messages. Used both to flush a settled
/// prefix into the terminal scrollback and to draw the live bottom pane, so the two
/// surfaces stay pixel-identical.
///
/// `force_expand` overrides each tool/subagent's collapsed view and renders its full
/// output. The flush path sets this so a completed tool's output is committed to the
/// immutable scrollback in full — once flushed it can never be re-expanded, so we must
/// not freeze a truncated view. The live pane passes `false` and honours the per-message
/// `expanded` flag that `e` toggles.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_lines_for_messages(
    messages: &[ChatMessage],
    theme: &Theme,
    width: usize,
    tick: u64,
    force_expand: bool,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut previous: Option<&ChatMessage> = None;
    for msg in messages {
        lines.extend(build_lines_for_message_after(
            previous,
            msg,
            theme,
            width,
            tick,
            force_expand,
            None,
        ));
        previous = Some(msg);
    }
    lines
}

/// `build_lines_for_message_after` with no preceding message: no leading
/// blank row, and a streamed `AssistantChunk` is always treated as the first
/// chunk of its turn.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_lines_for_message(
    message: &ChatMessage,
    theme: &Theme,
    width: usize,
    tick: u64,
    force_expand: bool,
    refined_diff: Option<&crate::diff_highlight::RefinedDiffStyles>,
) -> Vec<Line<'static>> {
    build_lines_for_message_after(
        None,
        message,
        theme,
        width,
        tick,
        force_expand,
        refined_diff,
    )
}

/// Whether `message` starts with a blank separator row. Decided from the
/// previous message's kind only. A message's predecessor can change when an
/// earlier message is removed (a turn collapsing tool calls, a discarded
/// attempt); `TranscriptRenderCache::retain` marks a survivor dirty whenever
/// its predecessor was dropped, so this may assume `previous` is always the
/// message immediately before `message` in the *current* transcript.
pub(crate) fn leading_blank(previous: Option<&ChatMessage>, message: &ChatMessage) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    let previous_ends_blank = matches!(
        previous,
        ChatMessage::AssistantChunk {
            trailing_blank: true,
            ..
        }
    );
    if previous_ends_blank {
        return false;
    }
    match message {
        ChatMessage::User(_)
        | ChatMessage::Diagnostic(_)
        | ChatMessage::Error(_)
        | ChatMessage::System { .. }
        | ChatMessage::Delivery(_)
        | ChatMessage::ProposedPlan(_)
        | ChatMessage::PlanUpdate { .. } => true,
        ChatMessage::Assistant(_) | ChatMessage::AssistantChunk { .. } => matches!(
            previous,
            ChatMessage::ToolCall { .. }
                | ChatMessage::Diagnostic(_)
                | ChatMessage::Error(_)
                | ChatMessage::System { .. }
                | ChatMessage::Delivery(_)
                | ChatMessage::User(_)
                | ChatMessage::Image(_)
        ),
        ChatMessage::ToolCall { .. } => matches!(
            previous,
            ChatMessage::Assistant(_)
                | ChatMessage::AssistantChunk { .. }
                | ChatMessage::Reasoning { .. }
                | ChatMessage::User(_)
        ),
        ChatMessage::Reasoning { .. }
        | ChatMessage::Image(_)
        | ChatMessage::AssistantCutShort(_) => false,
    }
}

/// Whether `e` has something to show or hide on `message` at `width`: a tool
/// still running (its output is on the way), or a collapsible message whose
/// collapsed and expanded renderings differ. It asks the renderer, which is
/// what decides what a collapsed message hides.
pub(crate) fn expanding_changes_view(message: &ChatMessage, width: usize) -> bool {
    let mut flipped = message.clone();
    match &mut flipped {
        ChatMessage::ToolCall {
            status, expanded, ..
        } => {
            if matches!(status.as_str(), "running" | "receiving") {
                return true;
            }
            *expanded = !*expanded;
        }
        ChatMessage::Reasoning { expanded, .. } | ChatMessage::System { expanded, .. } => {
            *expanded = !*expanded;
        }
        _ => return false,
    }
    // Only the text is compared, so any theme will do.
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    let rows = |message: &ChatMessage| {
        build_lines_for_message_after(None, message, &theme, width, 0, false, None)
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
    };
    rows(message) != rows(&flipped)
}

/// Render the lines for one message, given the message immediately before it
/// in the transcript (`None` when it opens the slice being rendered).
pub(crate) fn build_lines_for_message_after(
    previous: Option<&ChatMessage>,
    message: &ChatMessage,
    theme: &Theme,
    width: usize,
    tick: u64,
    force_expand: bool,
    refined_diff: Option<&crate::diff_highlight::RefinedDiffStyles>,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if leading_blank(previous, message) {
        lines.push(Line::from(""));
    }
    append_message_lines(
        &mut lines,
        previous,
        message,
        theme,
        width,
        tick,
        force_expand,
        refined_diff,
    );
    lines
}

/// Append the rendered lines for a single chat message. Pure with respect to global
/// state: the only dynamic input is `tick`, which drives the running-tool spinner.
#[allow(clippy::too_many_arguments)]
fn append_message_lines(
    lines: &mut Vec<Line<'static>>,
    previous: Option<&ChatMessage>,
    msg: &ChatMessage,
    theme: &Theme,
    width: usize,
    tick: u64,
    force_expand: bool,
    refined_diff: Option<&crate::diff_highlight::RefinedDiffStyles>,
) {
    match msg {
        ChatMessage::User(text) => {
            let text = compact_long_text(text, width.saturating_sub(GUTTER_WIDTH).max(1), 3);
            let mut rows = text.lines();
            let first = rows.next().unwrap_or_default().to_string();
            lines.push(Line::from(vec![
                crate::chrome::gutter(theme, "›", theme.user)
                    .patch_style(Style::default().add_modifier(Modifier::BOLD)),
                Span::styled(first, Style::default().fg(theme.user)),
            ]));
            for row in rows {
                lines.push(Line::from(vec![
                    Span::raw(GUTTER_CONTINUATION),
                    Span::styled(row.to_string(), Style::default().fg(theme.user)),
                ]));
            }
        }
        ChatMessage::Image(image) => {
            lines.extend(crate::image_preview::thumbnail_lines(image, width, theme));
        }
        ChatMessage::Reasoning { text, expanded } => {
            append_reasoning_lines(lines, text, *expanded, force_expand, width, theme);
        }
        ChatMessage::Assistant(text) => {
            // A streamed reply freezes its finished blocks into chunks and
            // keeps the still-growing tail as `Assistant`; the chunk already
            // drew the reply's bullet, so the tail only continues it.
            let first_of_turn = !matches!(previous, Some(ChatMessage::AssistantChunk { .. }));
            append_assistant_markdown(lines, text, width, theme, false, first_of_turn);
        }
        ChatMessage::AssistantChunk {
            text,
            trailing_blank,
        } => {
            let first_of_turn = !matches!(previous, Some(ChatMessage::AssistantChunk { .. }));
            append_assistant_markdown(lines, text, width, theme, *trailing_blank, first_of_turn);
        }
        ChatMessage::ProposedPlan(text) => {
            append_proposed_plan_lines(lines, text, width, theme);
        }
        ChatMessage::ToolCall {
            name,
            target,
            memory_heading,
            status,
            output,
            diff,
            kind,
            expanded,
            ..
        } => {
            let neutral_completed =
                status == "completed" && matches!(kind.as_deref(), Some("empty" | "no_matches"));
            let is_edit =
                diff.is_some() || matches!(name.as_str(), "edit" | "write_file" | "apply_patch");
            let icon = match status.as_str() {
                "completed" if is_edit => "✎",
                "completed" => "✓",
                "running" | "receiving" => spinner_frame(tick),
                "denied" | "failed" => "✗",
                "cancelled" => "×",
                "indeterminate" => "?",
                _ => "·",
            };
            let color = match status.as_str() {
                "completed" if neutral_completed => theme.muted,
                "completed" if is_edit => theme.warning,
                "completed" => theme.success,
                "running" | "receiving" => theme.warning,
                "denied" | "failed" => theme.error,
                "cancelled" | "indeterminate" => theme.warning,
                _ => theme.muted,
            };
            let status_suffix = match status.as_str() {
                "completed" | "running" | "receiving" => None,
                "cancelled" => Some("interrupted"),
                "indeterminate" => Some("state unknown"),
                other => Some(other),
            };
            let memory_heading = memory_heading.as_deref().filter(|_| {
                name == "memory_read" || (name == "memory_write" && status == "completed")
            });
            let label = if let Some(heading) = memory_heading {
                let suffix_width = status_suffix.map_or(0, |suffix| 3 + suffix.width());
                let width = width.saturating_sub(GUTTER_WIDTH + icon.width() + 1 + suffix_width);
                fit_memory_heading(name, heading, width)
            } else {
                crate::terminal_output::printable_output(tool_display_name(name)).into_owned()
            };
            let label_width = label.width();
            // A shell result is the runtime's JSON envelope around the
            // command's output; show the output, and the envelope only where
            // it changes what the output means.
            let terminal = output
                .as_deref()
                .and_then(crate::terminal_output::terminal_output_display);
            let mut spans = vec![
                Span::raw(GUTTER_CONTINUATION),
                Span::styled(format!("{icon} "), Style::default().fg(color)),
                Span::styled(
                    label,
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
            ];
            if let Some(target) = target.as_ref().filter(|_| memory_heading.is_none()) {
                let used = GUTTER_WIDTH + 2 + label_width;
                let budget = width.saturating_sub(used + 2 + 24).max(8);
                let target = crate::terminal_output::printable_output(target);
                spans.push(Span::styled(
                    format!("  {}", truncate_to_display_width(&target, budget)),
                    theme.muted_style(),
                ));
            }
            if let Some(diff) = diff {
                let (added, removed) = diff_summary(diff);
                spans.push(Span::styled(
                    format!("  +{added} "),
                    Style::default().fg(theme.diff_add),
                ));
                spans.push(Span::styled(
                    format!("−{removed}"),
                    Style::default().fg(theme.diff_remove),
                ));
            }
            if let Some(suffix) = status_suffix {
                spans.push(Span::styled(
                    format!(" · {suffix}"),
                    Style::default().fg(color),
                ));
            }
            if let Some(note) = terminal
                .as_ref()
                .and_then(|terminal| terminal.note.as_ref())
            {
                spans.push(Span::styled(
                    format!(" · {note}"),
                    Style::default().fg(theme.warning),
                ));
            }
            lines.push(Line::from(spans));
            if name == "memory_write" && memory_heading.is_some() {
                return;
            }
            if let Some(terminal) = terminal.as_ref() {
                append_tool_output_lines(
                    lines,
                    &terminal.output,
                    *expanded,
                    force_expand,
                    width,
                    theme,
                );
            } else if let Some(out) = output {
                // While its arguments arrive, a script's row is any tool's:
                // its output says how much has come.
                if name == crate::script_run::SCRIPT_TOOL && status != "receiving" {
                    append_script_run_lines(lines, out, *expanded, force_expand, theme);
                } else if !is_workflow_draft_tool(name)
                    || !append_workflow_draft_preview_lines(
                        lines,
                        out,
                        *expanded,
                        force_expand,
                        theme,
                    )
                {
                    append_tool_output_lines(lines, out, *expanded, force_expand, width, theme);
                }
            }
            if let Some(diff) = diff {
                append_diff_lines(lines, diff, theme, refined_diff);
            }
        }
        ChatMessage::PlanUpdate { explanation, plan } => {
            append_archived_plan_lines(lines, explanation.as_deref(), plan, width, theme);
        }
        ChatMessage::Error(text) => {
            append_diagnostic_lines(
                lines,
                &TuiDiagnostic::from_message(DiagnosticContext::Runtime, text),
                theme,
            );
        }
        ChatMessage::AssistantCutShort(reason) => {
            let marker = match reason {
                orca_core::conversation::CutShort::Interrupted => "(interrupted)",
                orca_core::conversation::CutShort::OutputLimit => "(stopped at the output limit)",
            };
            lines.push(Line::from(vec![
                Span::raw(GUTTER_CONTINUATION),
                Span::styled(marker, theme.dim_style()),
            ]));
        }
        ChatMessage::Diagnostic(diagnostic) => {
            append_diagnostic_lines(lines, diagnostic, theme);
        }
        ChatMessage::Delivery(delivery) => {
            lines.extend(system_notice_lines(
                &delivery.label,
                theme.muted_style(),
                true,
            ));
            if let Some(body) = &delivery.body {
                for mut line in render_markdown(body, width.saturating_sub(6), theme) {
                    line.spans.insert(0, Span::raw("      "));
                    lines.push(line);
                }
            }
        }
        ChatMessage::System { text, expanded } => {
            append_system_lines(lines, text, *expanded, force_expand, width, theme);
        }
    }
}

fn append_diagnostic_lines(
    lines: &mut Vec<Line<'static>>,
    diagnostic: &TuiDiagnostic,
    theme: &Theme,
) {
    let (icon, accent) = match diagnostic.level() {
        DiagnosticLevel::Error => ("✗", theme.error),
        DiagnosticLevel::Warning => ("⚠", theme.warning),
        DiagnosticLevel::Info => ("ℹ", theme.muted),
    };
    lines.push(Line::from(vec![
        Span::raw(GUTTER_CONTINUATION),
        Span::styled(format!("{icon} "), Style::default().fg(accent)),
        Span::styled(
            diagnostic.title().to_string(),
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  [{}]", diagnostic.code()), theme.dim_style()),
    ]));
    append_labeled_diagnostic_text(lines, "cause", diagnostic.detail(), theme);
    if let Some(action) = diagnostic.action() {
        append_labeled_diagnostic_text(lines, "next", action, theme);
    }
}

fn append_labeled_diagnostic_text(
    lines: &mut Vec<Line<'static>>,
    label: &str,
    text: &str,
    theme: &Theme,
) {
    for (index, line) in text.lines().enumerate() {
        let label = if index == 0 {
            format!("      {label:<5}  ")
        } else {
            "             ".to_string()
        };
        lines.push(Line::from(vec![
            Span::styled(label, theme.dim_style()),
            Span::styled(line.to_string(), theme.muted_style()),
        ]));
    }
}

/// Render assistant markdown with the role gutter: the first non-empty line
/// gets the `●` glyph (only when `first_of_turn`; a mid-turn streamed chunk
/// gets the plain continuation indent instead), every later non-empty line
/// gets the continuation indent, and blank paragraph-break rows stay empty.
fn append_assistant_markdown(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    width: usize,
    theme: &Theme,
    trailing_blank: bool,
    first_of_turn: bool,
) {
    let mut placed_first = false;
    for mut line in render_markdown(text, width.saturating_sub(GUTTER_WIDTH), theme) {
        if line.to_string().is_empty() {
            lines.push(line);
            continue;
        }
        let prefix = if !placed_first && first_of_turn {
            crate::chrome::gutter(theme, "●", theme.border)
        } else {
            Span::raw(GUTTER_CONTINUATION)
        };
        placed_first = true;
        line.spans.insert(0, prefix);
        lines.push(line);
    }
    if trailing_blank {
        lines.push(Line::from(""));
    }
}

/// Render a collapsed (or expanded) reasoning block: `⋯ thinking · <first line>`
/// when collapsed, the full text (still line-capped unless `force_expand`)
/// when expanded. `force_expand` is set only when flushing to the immutable
/// scrollback, where a truncated view could never be re-expanded.
fn append_reasoning_lines(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    expanded: bool,
    force_expand: bool,
    width: usize,
    theme: &Theme,
) {
    let style = theme.muted_style().add_modifier(Modifier::ITALIC);
    let mut rows = text.lines().filter(|row| !row.trim().is_empty());
    let first = rows.next().unwrap_or_default();
    let prefix = "    ⋯ thinking · ";
    if !(expanded || force_expand) {
        let budget = width.saturating_sub(UnicodeWidthStr::width(prefix)).max(1);
        lines.push(Line::from(vec![
            Span::styled(prefix.to_string(), style),
            Span::styled(truncate_to_display_width(first, budget), style),
        ]));
        return;
    }
    lines.push(Line::from(vec![
        Span::styled(prefix.to_string(), style),
        Span::styled(first.to_string(), style),
    ]));
    let limit = if force_expand { usize::MAX } else { 11 };
    for row in rows.take(limit) {
        lines.push(Line::from(Span::styled(format!("      {row}"), style)));
    }
}

/// A system notice collapses to its first row plus a tail row, matching
/// `append_tool_output_lines`'s `└ ` convention, once it takes more than two
/// rows at `width` — counted after wrapping, so a single long line such as the
/// sandbox warning folds too — unless `expanded` or `force_expand` (the
/// scrollback flush path, which must commit every line) says otherwise. A
/// notice of one or two rows has no affordance: `transcript_hit::is_collapsible`
/// asks `system_notice_rows` the same question, so the two never disagree
/// about whether a notice is worth a hit area.
fn append_system_lines(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    expanded: bool,
    force_expand: bool,
    width: usize,
    theme: &Theme,
) {
    if let Some(prompt) = text
        .strip_prefix("── Reply to “")
        .and_then(|text| text.strip_suffix("” ──"))
    {
        let available = width.saturating_sub(GUTTER_WIDTH);
        let prompt = truncate_to_display_width(
            prompt,
            available.saturating_sub("── Reply to “” ──".chars().count()),
        );
        let rule = truncate_to_display_width(&format!("── Reply to “{prompt}” ──"), available);
        lines.push(Line::from(vec![
            Span::raw(GUTTER_CONTINUATION),
            Span::styled(rule, theme.dim_style()),
        ]));
        return;
    }
    if text == "── Reply of a background turn ──" {
        let rule = truncate_to_display_width(text, width.saturating_sub(GUTTER_WIDTH));
        lines.push(Line::from(vec![
            Span::raw(GUTTER_CONTINUATION),
            Span::styled(rule, theme.dim_style()),
        ]));
        return;
    }
    let notice = system_notice_lines(text, theme.muted_style(), true);
    let rows = notice_rows(&notice, width);
    if (rows <= 2 && !text.starts_with(recap_view::TRANSCRIPT_HEADER)) || expanded || force_expand {
        lines.extend(notice);
        return;
    }
    let first = text.lines().next().unwrap_or_default();
    // `    ℹ ` takes six columns; the rest of the row holds the first line, cut
    // so the collapsed row never wraps into a second one.
    let budget = width.saturating_sub(GUTTER_WIDTH + 2);
    lines.push(Line::from(vec![
        Span::raw(GUTTER_CONTINUATION),
        Span::styled(
            format!("ℹ {}", truncate_to_display_width(first, budget)),
            theme.muted_style(),
        ),
    ]));
    let hidden = rows.saturating_sub(1);
    lines.push(Line::from(vec![
        Span::styled(TAIL_ROW.to_string(), theme.dim_style()),
        Span::styled(
            format!("+{} · click or ctrl+o to expand", line_count(hidden)),
            theme.muted_style(),
        ),
    ]));
}

/// Every line of a notice as drawn in full: `ℹ` opens the first, the rest
/// hang six columns in, under its text.
fn system_notice_lines(text: &str, style: Style, gutter: bool) -> Vec<Line<'static>> {
    let mut rows = text.lines();
    let first = rows.next().unwrap_or_default();
    let mut spans = Vec::new();
    spans.extend(gutter.then(|| Span::raw(GUTTER_CONTINUATION)));
    spans.push(Span::styled(format!("ℹ {first}"), style));
    let mut lines = vec![Line::from(spans)];
    let hanging = if gutter { "      " } else { "" };
    lines.extend(rows.map(|row| Line::from(Span::styled(format!("{hanging}{row}"), style))));
    lines
}

fn notice_rows(lines: &[Line<'_>], width: usize) -> usize {
    lines
        .iter()
        .map(|line| crate::transcript_view::wrapped_row_count(line, width))
        .sum()
}

/// Rows a notice takes in full once the transcript wraps it at `width`: what
/// decides whether it collapses, for the renderer and the hit test alike.
pub(crate) fn system_notice_rows(text: &str, width: usize) -> usize {
    if text.starts_with("── Reply to “") || text == "── Reply of a background turn ──"
    {
        return 1;
    }
    notice_rows(&system_notice_lines(text, Style::default(), true), width)
}

fn plan_panel_height(state: &AppState) -> u16 {
    match state.current_plan() {
        Some((_, plan)) => {
            let items = plan.len() as u16;
            // 2 for border, 1 for title = items + 2, capped at 10
            (items + 2).min(10)
        }
        None => 0,
    }
}

fn render_plan_panel(frame: &mut Frame, area: Rect, state: &AppState, theme: &Theme) {
    let Some((_, plan)) = state.current_plan() else {
        return;
    };

    let (title, accent) = if state.plan_update_failed() {
        ("Plan · last update failed", theme.warning)
    } else {
        ("Plan", theme.border)
    };
    let block = crate::chrome::panel_block(theme, title, accent);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    frame.render_widget(
        Paragraph::new(plan_lines(None, plan, false, theme, inner.width)),
        inner,
    );
}

pub(crate) fn plan_lines(
    explanation: Option<&str>,
    plan: &[orca_core::plan_types::PlanItem],
    failed: bool,
    theme: &Theme,
    width: u16,
) -> Vec<Line<'static>> {
    use orca_core::plan_types::PlanStatus;

    let mut lines = Vec::new();
    let step_width = usize::from(width).saturating_sub(3);
    if failed {
        lines.push(Line::styled(
            "Last plan update failed",
            Style::default().fg(theme.warning),
        ));
    }
    if let Some(explanation) = explanation {
        lines.extend(
            crate::display_text::wrap_to_display_width(explanation, usize::from(width))
                .into_iter()
                .map(|line| Line::styled(line, theme.muted_style())),
        );
    }
    for item in plan {
        let (icon, color) = match item.status {
            PlanStatus::Completed => ("✓", theme.success),
            PlanStatus::InProgress => ("→", theme.warning),
            PlanStatus::Pending => ("•", theme.muted),
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {icon} "), Style::default().fg(color)),
            Span::styled(
                truncate_to_display_width(&item.step.replace('\n', " "), step_width),
                Style::default().fg(color),
            ),
        ]));
    }

    lines
}

/// Render a finished plan as an inline checklist in the scrollback. Completed steps are dimmed and
/// struck through; the in-progress/pending steps keep their live-panel styling so the archived view
/// matches what the user saw in the bottom panel.
fn append_archived_plan_lines(
    lines: &mut Vec<Line<'static>>,
    explanation: Option<&str>,
    plan: &[orca_core::plan_types::PlanItem],
    width: usize,
    theme: &Theme,
) {
    use orca_core::plan_types::PlanStatus;

    lines.push(Line::from(Span::styled(
        "  Task Plan",
        Style::default()
            .fg(theme.muted)
            .add_modifier(Modifier::BOLD),
    )));

    if let Some(note) = explanation.map(str::trim).filter(|n| !n.is_empty()) {
        lines.push(Line::from(Span::styled(
            format!("  {note}"),
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::ITALIC),
        )));
    }

    for item in plan {
        let (icon, text_style) = match item.status {
            PlanStatus::Completed => (
                "✓",
                Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::CROSSED_OUT),
            ),
            PlanStatus::InProgress => ("→", Style::default().fg(theme.warning)),
            PlanStatus::Pending => ("•", Style::default().fg(theme.muted)),
        };
        let icon_style = match item.status {
            PlanStatus::Completed => Style::default().fg(theme.success),
            PlanStatus::InProgress => Style::default().fg(theme.warning),
            PlanStatus::Pending => Style::default().fg(theme.muted),
        };
        lines.push(Line::from(vec![
            Span::styled(format!("  {icon} "), icon_style),
            Span::styled(
                truncate_to_display_width(&item.step.replace('\n', " "), width.saturating_sub(4)),
                text_style,
            ),
        ]));
    }

    lines.push(Line::from(""));
}

fn append_proposed_plan_lines(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    width: usize,
    theme: &Theme,
) {
    lines.push(Line::from(vec![Span::styled(
        "  Proposed Plan",
        Style::default()
            .fg(theme.approval)
            .add_modifier(Modifier::BOLD),
    )]));
    for mut line in render_markdown(text, width.saturating_sub(2), theme) {
        line.spans
            .insert(0, Span::styled("  ", Style::default().fg(theme.muted)));
        lines.push(line);
    }
    lines.push(Line::from(""));
}

/// "1 line", "3 lines".
fn line_count(count: usize) -> String {
    counted(count, "line", "lines")
}

/// `count` and the word that agrees with it: "1 line", "2 lines",
/// "1 needs", "2 need".
fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Fit the description first, keeping the complete write verb and name together
/// whenever they fit. Read arguments can use all the space after their label.
fn fit_memory_heading(tool: &str, heading: &str, width: usize) -> String {
    use crate::chrome::HINT_SEPARATOR;

    let heading = crate::terminal_output::printable_output(heading).replace('\n', " ");
    let (title, description) = if tool == "memory_write" {
        heading.split_once(HINT_SEPARATOR).unwrap_or((&heading, ""))
    } else {
        (heading.as_str(), "")
    };
    if title.width() > width {
        let (verb, rest) = title.split_once(' ').unwrap_or((title, ""));
        let rest = truncate_to_display_width(rest, width.saturating_sub(verb.width() + 1));
        return if rest.is_empty() {
            verb.to_owned()
        } else {
            format!("{verb} {rest}")
        };
    }
    let budget = width.saturating_sub(title.width() + HINT_SEPARATOR.width());
    let shown = truncate_to_display_width(description, budget);
    if shown.is_empty() || (shown == "…" && shown != description) {
        title.to_owned()
    } else {
        format!("{title}{HINT_SEPARATOR}{shown}")
    }
}

/// Short, human tool names for transcript rows. Unknown names pass through;
/// `tool:<id>` placeholders (history without a recorded name) become "tool".
pub(crate) fn tool_display_name(name: &str) -> &str {
    if name.starts_with("tool:") {
        return "tool";
    }
    match name {
        "read_file" => "read",
        "write_file" => "write",
        "list_files" => "ls",
        "git_status" => "git status",
        "ask_user_question" => "ask",
        "update_plan" => "plan",
        "web_search" => "search",
        "task_read_output" => "task output",
        "task_send_input" => "task input",
        "task_wait" => "task wait",
        "task_stop" => "task stop",
        "task_list" => "tasks",
        "subagent_message" => "agent message",
        "WorkflowDraft" | "workflow_draft" => "workflow draft",
        "WorkflowDraftAction" => "workflow action",
        "Workflow" => "workflow",
        other => other,
    }
}

fn diff_summary(diff: &str) -> (usize, usize) {
    diff.lines().fold((0, 0), |(added, removed), line| {
        if line.starts_with("+++") || line.starts_with("---") {
            (added, removed)
        } else if line.starts_with('+') {
            (added + 1, removed)
        } else if line.starts_with('-') {
            (added, removed + 1)
        } else {
            (added, removed)
        }
    })
}

fn append_diff_lines(
    lines: &mut Vec<Line<'static>>,
    diff: &str,
    theme: &Theme,
    refined: Option<&crate::diff_highlight::RefinedDiffStyles>,
) {
    let rail = Span::styled("    │ ".to_string(), theme.dim_style());
    for mut line in crate::diff_highlight::render_unified_diff(diff, theme, refined) {
        line.spans.insert(0, rail.clone());
        lines.push(line);
    }
}

fn is_tool_image_marker(line: &str) -> bool {
    #[cfg(test)]
    tests::TOOL_IMAGE_MARKER_CHECKS.with(|checks| checks.set(checks.get() + 1));
    if line == "[1 image attached]" {
        return true;
    }
    line.strip_prefix('[')
        .and_then(|line| line.strip_suffix(" images attached]"))
        .is_some_and(|count| {
            !count.is_empty()
                && count.bytes().all(|byte| byte.is_ascii_digit())
                && count.parse::<usize>().is_ok_and(|count| count > 0)
        })
}

/// How many rows of an expanded script run the live pane shows. A run is
/// opened to be read through, so far more than a tool's output gets.
const SCRIPT_RUN_LIVE_ROWS: usize = 200;

/// A script run under its first line: nothing but a way to open it when
/// collapsed; the script, the calls and what went back when expanded.
fn append_script_run_lines(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    expanded: bool,
    force_expand: bool,
    theme: &Theme,
) {
    let body = crate::terminal_output::printable_output(body);
    let total = body.lines().count();
    if total == 0 {
        return;
    }
    if !(expanded || force_expand) {
        lines.push(Line::from(vec![
            Span::styled(TAIL_ROW.to_string(), theme.dim_style()),
            Span::styled(
                format!("+{} · click or ctrl+o to expand", line_count(total)),
                theme.muted_style(),
            ),
        ]));
        return;
    }
    let shown = if force_expand {
        usize::MAX
    } else {
        SCRIPT_RUN_LIVE_ROWS
    };
    let rail = Span::styled("    │ ".to_string(), theme.dim_style());
    for line in body.lines().take(shown) {
        let style = if crate::script_run::is_section_title(line) {
            Style::default().fg(theme.text)
        } else {
            theme.muted_style()
        };
        lines.push(Line::from(vec![
            rail.clone(),
            Span::styled(line.to_string(), style),
        ]));
    }
    if force_expand {
        return;
    }
    let tail = if total > shown {
        format!("{shown} of {total} lines shown · ctrl+o to collapse")
    } else {
        format!("{} · ctrl+o to collapse", line_count(total))
    };
    lines.push(Line::from(vec![
        Span::styled(TAIL_ROW.to_string(), theme.dim_style()),
        Span::styled(tail, theme.muted_style()),
    ]));
}

fn append_tool_output_lines(
    lines: &mut Vec<Line<'static>>,
    output: &str,
    expanded: bool,
    force_expand: bool,
    width: usize,
    theme: &Theme,
) {
    // Flushing to the immutable scrollback (`force_expand`) commits the entire output so
    // nothing is hidden behind a stub that Ctrl+O can no longer reveal. The live pane caps
    // the expanded view at 40 rows and the collapsed view at 2.
    let output = crate::terminal_output::printable_output(output);
    let total = output.lines().count();
    let shown = if force_expand {
        usize::MAX
    } else if expanded {
        40
    } else {
        2
    };
    // The collapsed view keeps each line to a single row: one long line (a
    // minified payload, a log line) would otherwise wrap into dozens of rows.
    let row_budget = (!expanded && !force_expand).then(|| width.saturating_sub(6).max(8));
    let mut clipped = false;
    let rail = Span::styled("    │ ".to_string(), theme.dim_style());
    for line in output.lines().take(shown) {
        let line = match row_budget {
            Some(budget) if UnicodeWidthStr::width(line) > budget => {
                clipped = true;
                truncate_to_display_width(line, budget)
            }
            _ => line.to_string(),
        };
        lines.push(Line::from(vec![
            rail.clone(),
            Span::styled(line, theme.muted_style()),
        ]));
    }
    if force_expand {
        return;
    }
    // Attachment rows stay reachable even when the surrounding output is folded.
    let mut attachment_rows = 0;
    for marker in output
        .lines()
        .skip(shown)
        .filter(|line| is_tool_image_marker(line.trim()))
    {
        lines.push(Line::from(vec![
            rail.clone(),
            Span::styled(marker.to_string(), theme.muted_style()),
        ]));
        attachment_rows += 1;
    }
    let hidden = total.saturating_sub(shown).saturating_sub(attachment_rows);
    let visible = shown.min(total) + attachment_rows;
    let tail = if expanded && hidden > 0 {
        format!("{visible} of {total} lines shown · ctrl+o to collapse")
    } else if hidden > 0 {
        format!("+{} · ctrl+o to expand", line_count(hidden))
    } else if clipped {
        "ctrl+o to expand".to_string()
    } else if expanded && total > 2 {
        format!("{total} lines · ctrl+o to collapse")
    } else {
        return;
    };
    lines.push(Line::from(vec![
        Span::styled(TAIL_ROW.to_string(), theme.dim_style()),
        Span::styled(tail, theme.muted_style()),
    ]));
}

fn is_workflow_draft_tool(name: &str) -> bool {
    matches!(name, "WorkflowDraft" | "workflow_draft")
}

fn append_workflow_draft_preview_lines(
    lines: &mut Vec<Line<'static>>,
    output: &str,
    expanded: bool,
    force_expand: bool,
    theme: &Theme,
) -> bool {
    let Ok(draft) = serde_json::from_str::<WorkflowDraft>(output) else {
        return false;
    };
    let risk = match draft.source_mutation_risk {
        WorkflowSourceMutationRisk::ReadOnlyLikely => "read only likely",
        WorkflowSourceMutationRisk::SourceMutationPossible => "source mutation possible",
    };
    let agents = draft
        .estimated_agent_count
        .map(|count| counted(count as usize, "agent", "agents"))
        .unwrap_or_else(|| "dynamic agent count".to_string());
    lines.push(Line::from(vec![
        Span::styled(
            "    │ Workflow preview · ",
            Style::default()
                .fg(theme.approval)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            draft.name.clone(),
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        format!("    │ {}", draft.description),
        Style::default().fg(theme.text),
    )));
    lines.push(Line::from(vec![
        Span::styled("    │ phases · ", Style::default().fg(theme.muted)),
        Span::styled(draft.phases.join(" → "), Style::default().fg(theme.border)),
    ]));
    lines.push(Line::from(Span::styled(
        format!(
            "    │ {agents} · concurrency {} · {risk}",
            draft.max_configured_concurrent_agents
        ),
        Style::default().fg(match draft.source_mutation_risk {
            WorkflowSourceMutationRisk::ReadOnlyLikely => theme.muted,
            WorkflowSourceMutationRisk::SourceMutationPossible => theme.warning,
        }),
    )));
    lines.push(Line::from(Span::styled(
        format!("    │ draft · {}", draft.draft_id),
        Style::default().fg(theme.muted),
    )));

    if expanded || force_expand {
        lines.push(Line::from(Span::styled(
            "    │ JavaScript",
            Style::default()
                .fg(theme.approval)
                .add_modifier(Modifier::BOLD),
        )));
        let max_lines = if force_expand { usize::MAX } else { 40 };
        let mut script_lines = draft.script.lines();
        for script_line in script_lines.by_ref().take(max_lines) {
            lines.push(Line::from(Span::styled(
                format!("      {script_line}"),
                Style::default().fg(theme.muted),
            )));
        }
        let hidden = script_lines.count();
        if hidden > 0 {
            lines.push(Line::from(Span::styled(
                format!("      [+{hidden} lines]"),
                Style::default().fg(theme.muted),
            )));
        }
    }
    true
}

fn spinner_frame(tick: u64) -> &'static str {
    const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    SPINNER_FRAMES[((tick / 2) as usize) % SPINNER_FRAMES.len()]
}

pub(crate) fn task_status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Queued => "queued",
        TaskStatus::Running => "running",
        TaskStatus::Paused => "paused",
        TaskStatus::Stopping => "stopping",
        TaskStatus::Stopped => "stopped",
        TaskStatus::Completed => "completed",
        TaskStatus::Blocked => "blocked",
        TaskStatus::Failed => "failed",
        TaskStatus::ApprovalRequired => "approval required",
        TaskStatus::Cancelled => "cancelled",
    }
}

fn task_status_color(status: TaskStatus, theme: &Theme) -> Color {
    match status {
        TaskStatus::Running | TaskStatus::Stopping => theme.warning,
        TaskStatus::Completed => theme.success,
        TaskStatus::Failed | TaskStatus::Blocked => theme.error,
        TaskStatus::ApprovalRequired => theme.warning,
        TaskStatus::Queued | TaskStatus::Paused | TaskStatus::Stopped | TaskStatus::Cancelled => {
            theme.muted
        }
    }
}

impl Theme {
    pub(crate) fn task_status_style(&self, status: TaskStatus) -> Style {
        Style::default().fg(task_status_color(status, self))
    }
}

/// `" › "`: three columns, replacing the composer's left border.
pub(crate) const COMPOSER_PROMPT: &str = " › ";
const COMPOSER_PROMPT_WIDTH: u16 = 3;

/// The editable cells of the composer: below the top rule, right of the prompt,
/// above the bottom rule.
pub(crate) fn composer_inner(area: Rect) -> Rect {
    Rect {
        x: area.x.saturating_add(COMPOSER_PROMPT_WIDTH),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(COMPOSER_PROMPT_WIDTH),
        height: area.height.saturating_sub(2),
    }
}

/// The composer owns the keyboard (and so draws its accent rule) whenever no
/// other surface is modal over it.
fn composer_focused(state: &AppState) -> bool {
    state.blocking_layer().is_none()
        && !state.transcript.search.open
        && !crate::console::actions::side_has_focus(state)
}

/// Draws the composer as two horizontal rules around a `›` prompt and the
/// textarea content, replacing the old bordered " Input " block.
fn render_composer(
    frame: &mut Frame,
    area: Rect,
    textarea: &TextArea,
    layout: &TextareaVisualLayout,
    state: &AppState,
    theme: &Theme,
    show_hardware_cursor: bool,
) {
    if area.height < 3 || area.width <= COMPOSER_PROMPT_WIDTH {
        return;
    }
    let focused = composer_focused(state);
    let rule = crate::chrome::rule_line(theme, area.width, focused);
    frame.render_widget(
        Paragraph::new(rule.clone()),
        Rect::new(area.x, area.y, area.width, 1),
    );
    frame.render_widget(
        Paragraph::new(rule),
        Rect::new(area.x, area.y + area.height - 1, area.width, 1),
    );
    let prompt_style = if focused {
        theme.accent_style()
    } else {
        theme.dim_style()
    };
    frame.render_widget(
        Paragraph::new(Span::styled(COMPOSER_PROMPT, prompt_style)),
        Rect::new(area.x, area.y + 1, COMPOSER_PROMPT_WIDTH, 1),
    );
    // Transient "copied N chars" feedback sits on the right end of the top rule.
    if let Some(notice) = state.copy_notice_at(std::time::Instant::now()) {
        let text = if notice.local_only {
            format!(
                " copied {} (local clipboard only) ",
                counted(notice.chars, "char", "chars")
            )
        } else {
            format!(
                " copied {} to clipboard ",
                counted(notice.chars, "char", "chars")
            )
        };
        let text_width = UnicodeWidthStr::width(text.as_str()) as u16;
        if text_width + 2 < area.width {
            frame.render_widget(
                Paragraph::new(Span::styled(text, Style::default().fg(theme.approval))),
                Rect::new(area.x + area.width - text_width - 2, area.y, text_width, 1),
            );
        }
    }
    render_textarea_surface(
        frame,
        composer_inner(area),
        textarea,
        Some(layout),
        theme,
        show_hardware_cursor,
    );
}

fn render_search_bar(frame: &mut Frame, area: Rect, state: &AppState, theme: &Theme) {
    if area.is_empty() {
        return;
    }
    let count = format!(
        " {}/{} ",
        state.transcript.search.active_ordinal().unwrap_or(0),
        state.transcript.search.match_count()
    );
    let count_width = UnicodeWidthStr::width(count.as_str()).min(area.width as usize) as u16;
    let prefix = if area.width.saturating_sub(count_width) >= 7 {
        " Find: "
    } else {
        "F:"
    };
    let prefix_width = UnicodeWidthStr::width(prefix).min(area.width as usize) as u16;
    let query_width = area.width.saturating_sub(prefix_width + count_width);

    if prefix_width > 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(prefix, Style::default().fg(theme.muted))),
            Rect::new(area.x, area.y, prefix_width, 1),
        );
    }
    if count_width > 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(count, Style::default().fg(theme.muted))),
            Rect::new(area.right() - count_width, area.y, count_width, 1),
        );
    }
    if query_width == 0 {
        return;
    }

    let mut textarea = TextArea::from([state.transcript.search.query()]);
    textarea.set_cursor_line_style(Style::default());
    textarea.set_cursor_style(
        Style::default()
            .fg(theme.border)
            .add_modifier(Modifier::REVERSED),
    );
    let cursor_column = state.transcript.search.query()[..state.transcript.search.cursor()]
        .chars()
        .count()
        .min(u16::MAX as usize) as u16;
    textarea.move_cursor(ratatui_textarea::CursorMove::Jump(0, cursor_column));
    render_textarea_surface(
        frame,
        Rect::new(area.x + prefix_width, area.y, query_width, 1),
        &textarea,
        None,
        theme,
        state.blocking_layer().is_none(),
    );
}

fn render_textarea_surface(
    frame: &mut Frame,
    area: Rect,
    textarea: &TextArea,
    precomputed_layout: Option<&TextareaVisualLayout>,
    theme: &Theme,
    show_hardware_cursor: bool,
) {
    let inner = render_textarea_block(frame, area, textarea);
    if inner.is_empty() {
        return;
    }

    let computed_layout;
    let layout = if let Some(layout) = precomputed_layout {
        layout
    } else {
        computed_layout = textarea_visual_layout_with_selection(
            textarea,
            inner.width as usize,
            theme.selection_style(),
        );
        &computed_layout
    };
    let visible_height = inner.height as usize;
    let start = textarea_visible_start(layout, visible_height);
    let end = (start + visible_height).min(layout.lines.len());
    let visible = layout.lines[start..end].to_vec();
    let paragraph = Paragraph::new(visible)
        .style(textarea.style())
        .alignment(layout.alignment);
    frame.render_widget(paragraph, inner);

    if show_hardware_cursor && let Some(position) = visible_textarea_cursor(layout, inner) {
        frame.set_cursor_position(position);
    }
}

/// Renders the textarea's own block (search bar and setup screens still use a
/// bordered `Block`; the composer no longer does) and returns its inner rect,
/// or `area` unchanged when the textarea carries no block. The transient copy
/// notice is composer-only chrome now; see `render_composer`.
fn render_textarea_block(frame: &mut Frame, area: Rect, textarea: &TextArea) -> Rect {
    if let Some(block) = textarea.block() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    } else {
        area
    }
}

/// Total composer height: the visible textarea lines plus the top and bottom
/// rules.
fn composer_input_height(layout: &TextareaVisualLayout) -> u16 {
    (layout.lines.len().max(1) as u16).saturating_add(2)
}

fn composer_visual_layout(
    area_width: u16,
    textarea: &TextArea,
    theme: &Theme,
) -> TextareaVisualLayout {
    let inner_width = usize::from(area_width.saturating_sub(COMPOSER_PROMPT_WIDTH)).max(1);
    textarea_visual_layout_with_selection(textarea, inner_width, theme.selection_style())
}

struct TextareaVisualLayout {
    lines: Vec<Line<'static>>,
    cursor_visual_row: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    cursor_display_col: usize,
    cursor_cell_width: usize,
    alignment: HorizontalAlignment,
    rows: Vec<TextareaVisualRow>,
}

struct TextareaVisualRow {
    logical_row: usize,
    logical_range: Range<usize>,
    graphemes: Vec<TextareaHitGrapheme>,
}

struct TextareaHitGrapheme {
    logical_range: Range<usize>,
    width: usize,
}

#[derive(Clone, Copy)]
enum TextareaCursorCell {
    Occupied { display_col: usize, width: usize },
    Space,
}

impl TextareaCursorCell {
    fn display_col(self, raw_display_col: usize) -> usize {
        match self {
            Self::Occupied { display_col, .. } => display_col,
            Self::Space => raw_display_col,
        }
    }

    fn width(self) -> usize {
        match self {
            Self::Occupied { width, .. } => width,
            Self::Space => 1,
        }
    }
}

/// Layout without an explicit selection style: the production caller
/// (`composer_click_target`) only reads cursor/row geometry and never paints
/// `.lines()`, so the exact selection color is moot there; tests that do
/// inspect styled spans need a real, theme-adapted style to tell selected
/// text apart from plain text, so this falls back to the dark theme's own
/// `selection_style()` instead of an arbitrary literal color.
fn textarea_visual_layout(textarea: &TextArea, width: usize) -> TextareaVisualLayout {
    let theme = Theme::named(orca_core::config::ThemeName::Dark);
    textarea_visual_layout_with_selection(textarea, width, theme.selection_style())
}

fn textarea_visual_layout_with_selection(
    textarea: &TextArea,
    width: usize,
    selection_style: Style,
) -> TextareaVisualLayout {
    if textarea.is_empty() {
        let mut spans = vec![Span::styled(" ", textarea.cursor_style())];
        if let Some(style) = textarea.placeholder_style() {
            spans.push(Span::styled(textarea.placeholder_text().to_string(), style));
        }
        return TextareaVisualLayout {
            lines: vec![Line::from(spans)],
            cursor_visual_row: 0,
            cursor_display_col: 0,
            cursor_cell_width: 1,
            alignment: textarea.alignment(),
            rows: vec![TextareaVisualRow {
                logical_row: 0,
                logical_range: 0..0,
                graphemes: Vec::new(),
            }],
        };
    }

    let DataCursor(cursor_row, cursor_col) = textarea.cursor();
    let selection = textarea.selection_range();
    let mut visual_lines = Vec::new();
    let mut visual_rows = Vec::new();
    let mut cursor_visual_line = 0usize;
    let mut cursor_display_col = 0usize;
    let mut cursor_cell_width = 0usize;

    for (row, original_line) in textarea.lines().iter().enumerate() {
        let display_line = textarea_display_line(textarea, original_line);
        let graphemes = textarea_graphemes(&display_line);
        let ranges = textarea_wrap_ranges(&graphemes, display_line.chars().count(), width);
        for (range_index, range) in ranges.iter().enumerate() {
            let range_graphemes = textarea_graphemes_in_range(&graphemes, range);
            let visual_index = visual_lines.len();
            let is_last_range = range_index + 1 == ranges.len();
            let contains_cursor = row == cursor_row
                && cursor_in_visual_range(
                    cursor_col,
                    range,
                    is_last_range,
                    original_line.chars().count(),
                );
            let raw_cursor_display_col = contains_cursor
                .then(|| textarea_display_width(&display_line, range.start, cursor_col));
            let cursor_inside_grapheme = contains_cursor
                && range_graphemes.iter().any(|grapheme| {
                    grapheme.logical_range.start < cursor_col
                        && cursor_col < grapheme.logical_range.end
                });
            let needs_synthetic_cursor = raw_cursor_display_col
                .is_some_and(|display_col| width > 0 && display_col >= width)
                && !cursor_inside_grapheme;
            let cursor_cell = raw_cursor_display_col.and_then(|raw_display_col| {
                if needs_synthetic_cursor || width == 0 {
                    None
                } else {
                    let cursor_cell =
                        textarea_cursor_cell(range_graphemes, cursor_col, raw_display_col);
                    cursor_visual_line = visual_index;
                    cursor_display_col = cursor_cell.display_col(raw_display_col);
                    cursor_cell_width = cursor_cell.width();
                    Some(cursor_cell)
                }
            });
            visual_lines.push(render_textarea_visual_line(
                original_line,
                row,
                range.clone(),
                textarea,
                selection,
                cursor_cell,
                range_graphemes,
                selection_style,
            ));
            visual_rows.push(TextareaVisualRow {
                logical_row: row,
                logical_range: range.clone(),
                graphemes: range_graphemes
                    .iter()
                    .map(|grapheme| TextareaHitGrapheme {
                        logical_range: grapheme.logical_range.clone(),
                        width: grapheme.width,
                    })
                    .collect(),
            });
            if needs_synthetic_cursor {
                cursor_visual_line = visual_lines.len();
                cursor_display_col = 0;
                cursor_cell_width = 1;
                visual_lines.push(Line::from(Span::styled(" ", textarea.cursor_style())));
                visual_rows.push(TextareaVisualRow {
                    logical_row: row,
                    logical_range: cursor_col..cursor_col,
                    graphemes: Vec::new(),
                });
            }
        }
    }

    if visual_lines.is_empty() {
        visual_lines.push(Line::from(Span::styled(" ", textarea.cursor_style())));
        visual_rows.push(TextareaVisualRow {
            logical_row: 0,
            logical_range: 0..0,
            graphemes: Vec::new(),
        });
    }

    TextareaVisualLayout {
        lines: visual_lines,
        cursor_visual_row: cursor_visual_line,
        cursor_display_col,
        cursor_cell_width,
        alignment: textarea.alignment(),
        rows: visual_rows,
    }
}

fn textarea_display_line(textarea: &TextArea, logical_line: &str) -> String {
    match textarea.mask_char() {
        Some(mask) => std::iter::repeat(mask)
            .take(logical_line.chars().count())
            .collect(),
        None => logical_line.to_string(),
    }
}

struct TextareaGrapheme<'a> {
    text: &'a str,
    logical_range: Range<usize>,
    width: usize,
}

#[cfg(test)]
thread_local! {
    static TEXTAREA_GRAPHEME_TOKENIZATIONS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn reset_textarea_grapheme_tokenization_count() {
    TEXTAREA_GRAPHEME_TOKENIZATIONS.set(0);
}

#[cfg(test)]
fn textarea_grapheme_tokenization_count() -> usize {
    TEXTAREA_GRAPHEME_TOKENIZATIONS.get()
}

fn textarea_graphemes(line: &str) -> Vec<TextareaGrapheme<'_>> {
    #[cfg(test)]
    TEXTAREA_GRAPHEME_TOKENIZATIONS.with(|count| count.set(count.get() + 1));
    let mut logical_start = 0usize;
    line.graphemes(true)
        .map(|text| {
            let logical_end = logical_start + text.chars().count();
            let grapheme = TextareaGrapheme {
                text,
                logical_range: logical_start..logical_end,
                width: UnicodeWidthStr::width(text),
            };
            logical_start = logical_end;
            grapheme
        })
        .collect()
}

fn textarea_graphemes_in_range<'a>(
    graphemes: &'a [TextareaGrapheme<'a>],
    range: &Range<usize>,
) -> &'a [TextareaGrapheme<'a>] {
    let start = graphemes.partition_point(|grapheme| grapheme.logical_range.end <= range.start);
    let end = graphemes.partition_point(|grapheme| grapheme.logical_range.start < range.end);
    &graphemes[start.min(end)..end]
}

fn cursor_in_visual_range(
    cursor_col: usize,
    range: &Range<usize>,
    is_last_range: bool,
    line_len: usize,
) -> bool {
    range.contains(&cursor_col) || (is_last_range && cursor_col == line_len)
}

fn textarea_display_width(display_line: &str, start: usize, end: usize) -> usize {
    UnicodeWidthStr::width(textarea_char_slice(display_line, start, end))
}

fn textarea_char_slice(text: &str, start: usize, end: usize) -> &str {
    let start = textarea_char_byte_index(text, start);
    let end = textarea_char_byte_index(text, end);
    &text[start.min(end)..end]
}

fn textarea_char_byte_index(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte_index, _)| byte_index)
}

fn textarea_cursor_cell(
    graphemes: &[TextareaGrapheme<'_>],
    cursor_col: usize,
    raw_display_col: usize,
) -> TextareaCursorCell {
    let mut display_col = 0usize;
    let mut cursor_in_zero_width_grapheme = false;
    for grapheme in graphemes {
        let next_display_col = display_col + grapheme.width;
        if grapheme.width == 0 {
            cursor_in_zero_width_grapheme |= grapheme.logical_range.contains(&cursor_col);
        } else if grapheme.logical_range.contains(&cursor_col)
            || cursor_in_zero_width_grapheme
            || raw_display_col < next_display_col
        {
            return TextareaCursorCell::Occupied {
                display_col,
                width: grapheme.width,
            };
        }
        display_col = next_display_col;
    }
    TextareaCursorCell::Space
}

fn textarea_visible_start(layout: &TextareaVisualLayout, visible_height: usize) -> usize {
    if layout.lines.len() <= visible_height {
        0
    } else if layout.cursor_visual_row >= visible_height {
        layout.cursor_visual_row + 1 - visible_height
    } else {
        0
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn visible_textarea_cursor(layout: &TextareaVisualLayout, inner: Rect) -> Option<Position> {
    if inner.is_empty()
        || layout.alignment != HorizontalAlignment::Left
        || layout.cursor_visual_row >= layout.lines.len()
        || layout
            .cursor_display_col
            .checked_add(layout.cursor_cell_width)?
            > inner.width as usize
    {
        return None;
    }
    let start = textarea_visible_start(layout, inner.height as usize);
    let row = layout.cursor_visual_row.checked_sub(start)?;
    if row >= inner.height as usize {
        return None;
    }
    Some(Position::new(
        inner
            .x
            .checked_add(layout.cursor_display_col.try_into().ok()?)?,
        inner.y.checked_add(row.try_into().ok()?)?,
    ))
}

fn render_textarea_visual_line(
    original_line: &str,
    row: usize,
    range: Range<usize>,
    textarea: &TextArea,
    selection: Option<((usize, usize), (usize, usize))>,
    cursor_cell: Option<TextareaCursorCell>,
    graphemes: &[TextareaGrapheme<'_>],
    selection_style: Style,
) -> Line<'static> {
    let base_style = textarea.style();
    let cursor_style = textarea.cursor_style();
    let cursor_line_style = textarea.cursor_line_style();
    let mut spans = Vec::new();
    let mut pending = String::new();
    let mut pending_style = base_style;
    let mut attached_zero_width = String::new();
    let mut attached_logical_start = None;
    let mut rendered_visible_grapheme = false;
    let mut display_col = 0usize;

    for grapheme in graphemes {
        if grapheme.width == 0 {
            attached_logical_start.get_or_insert(grapheme.logical_range.start);
            attached_zero_width.push_str(grapheme.text);
            continue;
        }
        let logical_range = attached_logical_start
            .take()
            .unwrap_or(grapheme.logical_range.start)
            ..grapheme.logical_range.end;
        let next_display_col = display_col + grapheme.width;
        let style = if matches!(
            cursor_cell,
            Some(TextareaCursorCell::Occupied {
                display_col: cursor_col,
                ..
            }) if display_col == cursor_col
        ) {
            cursor_style
        } else if logical_range
            .clone()
            .any(|col| selection_contains(selection, row, col))
        {
            selection_style
        } else if row == textarea.cursor().0 {
            cursor_line_style
        } else {
            base_style
        };
        let mut rendered_grapheme = std::mem::take(&mut attached_zero_width);
        rendered_grapheme.push_str(grapheme.text);
        attached_zero_width.clear();
        push_styled_text(
            &mut spans,
            &mut pending,
            &mut pending_style,
            &rendered_grapheme,
            style,
        );
        rendered_visible_grapheme = true;
        display_col = next_display_col;
    }

    let zero_width_cursor_cell = !attached_zero_width.is_empty() && !rendered_visible_grapheme;
    if zero_width_cursor_cell {
        let logical_start = attached_logical_start.unwrap_or(range.end);
        let logical_range = logical_start..range.end;
        let style = if cursor_cell.is_some() {
            cursor_style
        } else if logical_range
            .clone()
            .any(|col| selection_contains(selection, row, col))
        {
            selection_style
        } else if row == textarea.cursor().0 {
            cursor_line_style
        } else {
            base_style
        };
        let mut cursor_cell = String::from(" ");
        cursor_cell.push_str(&attached_zero_width);
        push_styled_text(
            &mut spans,
            &mut pending,
            &mut pending_style,
            &cursor_cell,
            style,
        );
    } else if !attached_zero_width.is_empty() {
        pending.push_str(&attached_zero_width);
    }
    flush_pending_span(&mut spans, &mut pending, pending_style);

    if matches!(cursor_cell, Some(TextareaCursorCell::Space)) && !zero_width_cursor_cell {
        spans.push(Span::styled(" ", cursor_style));
    } else if selection_contains(selection, row, range.end)
        && range.end == original_line.chars().count()
    {
        spans.push(Span::styled(" ", selection_style));
    }

    Line::from(spans)
}

fn selection_contains(
    selection: Option<((usize, usize), (usize, usize))>,
    row: usize,
    col: usize,
) -> bool {
    let Some(((start_row, start_col), (end_row, end_col))) = selection else {
        return false;
    };
    (row > start_row || (row == start_row && col >= start_col))
        && (row < end_row || (row == end_row && col < end_col))
}

fn push_styled_text(
    spans: &mut Vec<Span<'static>>,
    pending: &mut String,
    pending_style: &mut Style,
    text: &str,
    style: Style,
) {
    if pending.is_empty() {
        *pending_style = style;
    } else if *pending_style != style {
        flush_pending_span(spans, pending, *pending_style);
        *pending_style = style;
    }
    pending.push_str(text);
}

fn flush_pending_span(spans: &mut Vec<Span<'static>>, pending: &mut String, pending_style: Style) {
    if !pending.is_empty() {
        spans.push(Span::styled(std::mem::take(pending), pending_style));
    }
}

fn textarea_wrap_ranges(
    graphemes: &[TextareaGrapheme<'_>],
    line_len: usize,
    width: usize,
) -> Vec<Range<usize>> {
    if graphemes.is_empty() || width == 0 {
        return vec![0..line_len];
    }

    let mut ranges = Vec::new();
    let mut current_start = None;
    let mut current_end = 0usize;
    let mut current_width = 0usize;
    let mut segment_start = 0;

    for segment_end in 1..=graphemes.len() {
        let final_grapheme = &graphemes[segment_end - 1];
        if segment_end < graphemes.len() && !textarea_grapheme_ends_segment(final_grapheme) {
            continue;
        }
        let segment = &graphemes[segment_start..segment_end];
        let segment_logical_start = segment[0].logical_range.start;
        let segment_logical_end = segment
            .last()
            .map(|grapheme| grapheme.logical_range.end)
            .unwrap_or(segment_logical_start);
        let segment_width = segment.iter().map(|grapheme| grapheme.width).sum::<usize>();

        if segment_width > width {
            if let Some(start) = current_start.take() {
                ranges.push(start..current_end);
            }
            let (start, end, display_width) =
                push_hard_wrapped_segment(&mut ranges, segment, width);
            current_start = Some(start);
            current_end = end;
            current_width = display_width;
        } else if current_start.is_none() {
            current_start = Some(segment_logical_start);
            current_end = segment_logical_end;
            current_width = segment_width;
        } else if current_width + segment_width <= width {
            current_end = segment_logical_end;
            current_width += segment_width;
        } else {
            ranges.push(current_start.unwrap_or(segment_logical_start)..current_end);
            current_start = Some(segment_logical_start);
            current_end = segment_logical_end;
            current_width = segment_width;
        }

        segment_start = segment_end;
    }

    if let Some(start) = current_start {
        ranges.push(start..current_end);
    } else if ranges.is_empty() {
        ranges.push(0..line_len);
    }
    ranges
}

fn textarea_grapheme_ends_segment(grapheme: &TextareaGrapheme<'_>) -> bool {
    grapheme
        .text
        .chars()
        .next()
        .is_some_and(|ch| ch.is_whitespace() || ch == '/' || ch == '-')
}

fn push_hard_wrapped_segment(
    ranges: &mut Vec<Range<usize>>,
    segment: &[TextareaGrapheme<'_>],
    width: usize,
) -> (usize, usize, usize) {
    let mut chunk_start = segment
        .first()
        .map(|grapheme| grapheme.logical_range.start)
        .unwrap_or(0);
    let mut current_col = chunk_start;
    let mut current_width = 0usize;

    for grapheme in segment {
        if current_width > 0 && grapheme.width > 0 && current_width + grapheme.width > width {
            ranges.push(chunk_start..current_col);
            chunk_start = grapheme.logical_range.start;
            current_width = 0;
        }
        current_col = grapheme.logical_range.end;
        current_width += grapheme.width;
    }

    (chunk_start, current_col, current_width)
}

fn render_status(frame: &mut Frame, area: Rect, state: &AppState, theme: &Theme) {
    // The live status dot + elapsed time moved to the activity line above the composer
    // (see `render_activity`); this bottom line is now purely persistent metadata.
    let line = status_line(state, theme, area.width as usize);

    let paragraph = Paragraph::new(line);
    frame.render_widget(paragraph, area);
}

fn workspace_status_spans(
    state: &AppState,
    theme: &Theme,
    available_width: usize,
) -> Vec<Span<'static>> {
    let separator = " · ";
    let separator_width = UnicodeWidthStr::width(separator);
    if available_width <= separator_width {
        return Vec::new();
    }

    let git_label = state.workspace_git.as_ref().map(GitIdentity::label);
    let git_width = git_label
        .as_deref()
        .map(|label| separator_width + UnicodeWidthStr::width(label))
        .unwrap_or(0);

    let make_spans = |cwd: String, git: Option<String>| {
        let mut spans = vec![Span::styled(cwd, Style::default().fg(theme.muted))];
        if let Some(git) = git {
            spans.push(Span::styled(
                format!("{separator}{git}"),
                Style::default().fg(theme.muted),
            ));
        }
        spans
    };

    if let Some(git) = git_label.as_ref()
        && available_width > separator_width + git_width
    {
        let cwd = compact_cwd(
            &state.cwd,
            available_width
                .saturating_sub(separator_width)
                .saturating_sub(git_width),
        );
        if !cwd.is_empty() {
            return make_spans(cwd, Some(git.clone()));
        }
    }

    let cwd = compact_cwd(&state.cwd, available_width - separator_width);
    if cwd.is_empty() {
        Vec::new()
    } else {
        make_spans(cwd, None)
    }
}

fn status_line(state: &AppState, theme: &Theme, width: usize) -> Line<'static> {
    if let Some(retry) = state
        .provider_retry
        .as_ref()
        .or_else(|| state.workflow_provider_retries.values().next_back())
    {
        let reason: String = retry
            .reason
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        let status = format!(
            " Retrying in {}s (attempt {} of {}): {reason}",
            retry.delay_ms.div_ceil(1000),
            retry.attempt,
            retry.max_attempts
        );
        return Line::from(Span::styled(
            crate::display_text::truncate_to_display_width(&status, width),
            Style::default().fg(theme.warning),
        ));
    }
    let separator = " · ";
    let shortcuts_owned = state.rewind.is_none()
        && matches!(
            state.blocking_layer(),
            Some(BlockingLayer::CommandSurface | BlockingLayer::Confirm)
        );
    // Left zone: mode chip (or side-conversation label) plus vim mode.
    let mut left: Vec<Span<'static>> = vec![Span::raw(" ")];
    if state.side_conversation_active()
        && let Some(side) = state.side_conversation.as_ref()
    {
        left.push(Span::styled(
            format!("Side · {} · Ctrl+/ back", side.parent_status.label()),
            Style::default().fg(theme.plan_mode),
        ));
    } else {
        left.push(Span::styled(
            if shortcuts_owned {
                state.approval_mode.as_str().to_owned()
            } else {
                format!("⇧Tab {}", state.approval_mode.as_str())
            },
            Style::default()
                .fg(approval_mode_color(state.approval_mode, theme))
                .add_modifier(Modifier::BOLD),
        ));
        if state.side_conversation_available() {
            left.push(Span::styled(
                "  Side · Ctrl+/".to_string(),
                Style::default().fg(theme.plan_mode),
            ));
        }
    }
    let vim_mode = state
        .vim_mode_label
        .map(|label| Span::styled(format!("  {label}"), Style::default().fg(theme.warning)));

    // Right zone, shrunk in this order: tokens · cost first, then the model ·
    // effort cell (down to an 8-cell floor), then `ctx ◔ N%`, then the
    // `? help` hint, and only then the model itself. Identity outranks the
    // hint on a 40-cell terminal: `?` is still discoverable without it.
    let mut model_text = format!(
        "{}{separator}{}",
        displayed_model_name(&state.model_name),
        state.reasoning_effort.as_str()
    );
    let context_span = (state.context_limit_tokens() > 0).then(|| context_cell(state, theme));
    let context_width = context_span
        .as_ref()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .unwrap_or(0);
    let usage = state.usage();
    let usage_span = (usage.total_tokens() > 0).then(|| {
        Span::styled(
            format!(
                "{separator}{}{separator}{}",
                format_token_count(usage.total_tokens()),
                format_cost(usage.estimated_cost_usd)
            ),
            theme.muted_style(),
        )
    });
    let usage_width = usage_span
        .as_ref()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .unwrap_or(0);
    let help_text = if shortcuts_owned {
        String::new()
    } else {
        format!("{separator}? help ")
    };
    let help_width = UnicodeWidthStr::width(help_text.as_str());

    let span_width = |spans: &[Span<'static>]| -> usize {
        spans
            .iter()
            .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
            .sum()
    };
    let left_width = span_width(&left) + vim_mode.as_ref().map_or(0, Span::width);

    // Total right-zone width for a given state of the shrinkable cells.
    let total = |model_width: usize, has_context: bool, has_usage: bool, has_help: bool| {
        left_width
            + model_width
            + if has_context { context_width } else { 0 }
            + if has_usage { usage_width } else { 0 }
            + if has_help { help_width } else { 0 }
            + 2
    };

    const MODEL_MIN_WIDTH: usize = 8;
    let mut has_context = context_span.is_some();
    let mut has_usage = usage_span.is_some();
    let mut has_help = !shortcuts_owned;
    let mut has_model = true;
    let mut model_width = UnicodeWidthStr::width(model_text.as_str());

    const CONSOLE_HINT: &str = "  Console · Ctrl+T";
    let console_hint_width = CONSOLE_HINT.width();
    let hint_fits = state.advertise_console()
        && total(model_width, has_context, has_usage, has_help) + console_hint_width <= width;

    // 1. Drop tokens/cost first.
    if has_usage && total(model_width, has_context, has_usage, has_help) > width {
        has_usage = false;
    }
    // 2. Truncate model · effort down to the 8-cell floor.
    if total(model_width, has_context, has_usage, has_help) > width {
        let reserved = left_width
            + if has_help { help_width } else { 0 }
            + 2
            + if has_context { context_width } else { 0 };
        let floor = MODEL_MIN_WIDTH.min(model_width);
        let budget = width.saturating_sub(reserved).max(floor);
        if budget < model_width {
            model_text = truncate_to_display_width(&model_text, budget);
            model_width = UnicodeWidthStr::width(model_text.as_str());
        }
    }
    // 3. Drop context entirely.
    if has_context && total(model_width, has_context, has_usage, has_help) > width {
        has_context = false;
    }
    // 4. Drop the `? help` hint before the model.
    if has_help && total(model_width, has_context, has_usage, has_help) > width {
        has_help = false;
    }
    // 5. Drop model · effort entirely — only once everything else is gone.
    if has_model && total(model_width, has_context, has_usage, has_help) > width {
        has_model = false;
    }

    let mut right: Vec<Span<'static>> = Vec::new();
    if has_model {
        right.push(Span::styled(model_text, theme.muted_style()));
    }
    if has_context {
        right.push(context_span.expect("has_context implies context_span is Some"));
    }
    if has_usage {
        right.push(usage_span.expect("has_usage implies usage_span is Some"));
    }
    if has_help {
        right.push(Span::styled(help_text, theme.muted_style()));
    }
    let right_width = span_width(&right);

    // Middle zone: cwd · branch, only when there is room for at least 12 cells.
    let mut available = width.saturating_sub(left_width + right_width);
    let middle = workspace_status_spans(state, theme, available.saturating_sub(4));
    let middle_width = span_width(&middle);
    let show_middle = middle_width > 0 && available >= middle_width + 4;
    // Keep the workspace text and right zone that would fit without the hint.
    let reserved = if show_middle { middle_width + 4 } else { 0 };
    if hint_fits && available >= reserved + console_hint_width {
        left.push(Span::styled(
            CONSOLE_HINT,
            Style::default().fg(theme.plan_mode),
        ));
        available -= console_hint_width;
    }
    left.extend(vim_mode);

    let mut spans = left;
    if show_middle {
        let gap = (available - middle_width) / 2;
        spans.push(Span::raw(" ".repeat(gap)));
        spans.extend(middle);
        spans.push(Span::raw(" ".repeat(available - middle_width - gap)));
    } else {
        spans.push(Span::raw(" ".repeat(available)));
    }
    spans.extend(right);
    Line::from(spans)
}

/// Humanize token counts for the status bar: 950 → "950", 8_664 → "8.7k",
/// 1_250_000 → "1.3M". Full precision lives in `/cost`.
pub(crate) fn format_token_count(tokens: u64) -> String {
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 1_000_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    }
}

/// Session cost with just enough precision to be meaningful: sub-cent costs
/// show four decimals, anything larger the familiar two.
pub(crate) fn format_cost(cost_usd: f64) -> String {
    if cost_usd < 0.01 {
        format!("${cost_usd:.4}")
    } else {
        format!("${cost_usd:.2}")
    }
}

fn approval_mode_color(mode: ApprovalMode, theme: &Theme) -> Color {
    match mode {
        ApprovalMode::Suggest => theme.border,
        ApprovalMode::AutoEdit => theme.approval,
        ApprovalMode::FullAuto => theme.error,
        ApprovalMode::Plan => theme.plan_mode,
    }
}

/// First activity row used by focused unit tests. Production rendering uses the full
/// bounded stack returned by `activity_lines`.
#[cfg(test)]
fn activity_line(state: &AppState, theme: &Theme) -> Option<String> {
    // Width is generous and unused by any non-hint row; focused tests here
    // never assert on the expanded dock's trailing hint line.
    activity_lines(state, theme, 120)
        .into_iter()
        .next()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
}

const MAX_DEFAULT_SUBAGENTS: usize = 4;
/// Row cap for the subagent list once the tasks dock is expanded (`/tasks`
/// or an automatic reveal). Higher than the compact default because the
/// dock now owns the activity area instead of sharing it with a panel.
const MAX_EXPANDED_SUBAGENTS: usize = 6;

#[cfg(test)]
fn activity_lines(state: &AppState, theme: &Theme, width: u16) -> Vec<Line<'static>> {
    activity_rows(state, theme, width)
        .into_iter()
        .map(|(line, _)| line)
        .collect()
}

/// The activity area's lines, each with what a click on it reaches.
fn activity_rows(
    state: &AppState,
    theme: &Theme,
    width: u16,
) -> Vec<(Line<'static>, Option<AgentHitTarget>)> {
    let mut rows = Vec::new();
    if state.composer_images.is_paste_in_flight() {
        rows.push((
            Line::from(Span::styled(
                " ● reading image...".to_string(),
                Style::default().fg(theme.warning),
            )),
            None,
        ));
    } else if let Some(line) = foreground_activity_line(state, theme) {
        rows.push((line, None));
    }
    if let Some(line) = main_behind_child_line(state, theme) {
        rows.push((line, Some(AgentHitTarget::Main)));
    }
    if state.main_alarm_view_visible() {
        let alarms = state
            .alarms
            .as_ref()
            .zip(state.alarm_now_ms.as_ref().and_then(|now| now()));
        let schedules = state
            .schedules
            .as_ref()
            .zip(state.schedule_now_ms.as_ref().and_then(|now| now()));
        if let Some(line) = schedule_activity_row(alarms, schedules, &chrono::Local, width, theme) {
            rows.push((line, None));
        }
    }

    // The console Overview lists agents and background tasks.
    if let Some(focus) = state.agent_dock_focus()
        && matches!(
            state.panel_mode,
            PanelMode::Conversation | PanelMode::Agents
        )
    {
        rows.extend(background_task_activity_rows(
            state.agent_display_tasks(),
            theme,
            state.tick,
            focus,
            state.tasks_dock_visible(),
            state.status == AppStatus::Idle,
            width,
        ));
    }
    rows
}

/// Name and target of the tool currently executing in the live pane, if any.
fn current_tool_label(state: &AppState) -> Option<String> {
    state
        .transcript
        .messages
        .iter()
        .rev()
        .find_map(|message| match message {
            ChatMessage::ToolCall {
                name,
                target,
                status,
                ..
            } if matches!(status.as_str(), "running" | "receiving") => {
                let name = tool_display_name(name);
                Some(match target {
                    Some(target) => format!("{name} {}", truncate_to_display_width(target, 48)),
                    None => name.to_string(),
                })
            }
            _ => None,
        })
}

fn stream_phase_label(state: &AppState) -> &'static str {
    match state.transcript.messages.last() {
        Some(ChatMessage::Reasoning { .. }) => "thinking",
        Some(ChatMessage::AssistantChunk { .. }) | Some(ChatMessage::Assistant(_)) => "writing",
        // Before its first model request, a turn waits for the MCP servers
        // still connecting.
        _ if !turn_has_model_output(state)
            && state.mcp_catalog.servers.iter().any(|server| {
                server.status == crate::surface_projection::McpServerStatusView::Starting
            }) =>
        {
            "connecting MCP servers"
        }
        _ => "working",
    }
}

/// Whether the model has said or done anything since the user's last
/// message: thought, written, planned, or called a tool.
fn turn_has_model_output(state: &AppState) -> bool {
    state
        .transcript
        .messages
        .iter()
        .rev()
        .take_while(|message| !matches!(message, ChatMessage::User(_)))
        .any(|message| {
            matches!(
                message,
                ChatMessage::Reasoning { .. }
                    | ChatMessage::Assistant(_)
                    | ChatMessage::AssistantChunk { .. }
                    | ChatMessage::ProposedPlan(_)
                    | ChatMessage::ToolCall { .. }
                    | ChatMessage::PlanUpdate { .. }
            )
        })
}

/// Under a child's conversation: what the main conversation is doing, when
/// that matters to what the user can do here. A click on it returns.
fn main_behind_child_line(state: &AppState, theme: &Theme) -> Option<Line<'static>> {
    state.conversation_target().task_id()?;
    let (text, color) = match state.main_behind_child? {
        crate::types::SideParentStatus::Running => ("Main is running · Esc return", theme.warning),
        crate::types::SideParentStatus::NeedsApproval => {
            ("Main needs your approval · Esc return", theme.approval)
        }
        crate::types::SideParentStatus::NeedsInput => {
            ("Main needs your answer · Esc return", theme.approval)
        }
        _ if state.finished_child => ("Main is idle · Esc return", theme.muted),
        _ => return None,
    };
    Some(Line::from(Span::styled(
        format!(" ● {text}"),
        Style::default().fg(color),
    )))
}

fn foreground_activity_line(state: &AppState, theme: &Theme) -> Option<Line<'static>> {
    let spinner = spinner_frame(state.tick);
    match &state.status {
        AppStatus::Idle | AppStatus::Setup => None,
        AppStatus::Running => {
            let live_elapsed = state
                .running_started_at
                .map(|started| started.elapsed().as_secs())
                .unwrap_or_default();
            let persisted_goal_elapsed = state
                .current_goal()
                .filter(|goal| goal.status.should_continue())
                .map(|goal| goal.time_used_seconds.max(0) as u64)
                .unwrap_or_default();
            let elapsed =
                format_elapsed_compact(persisted_goal_elapsed.saturating_add(live_elapsed));
            let detail =
                current_tool_label(state).unwrap_or_else(|| stream_phase_label(state).to_string());
            let mut spans = vec![
                Span::styled(
                    format!(" {spinner} Running {elapsed}"),
                    Style::default().fg(theme.warning),
                ),
                Span::styled(format!(" · {detail}"), theme.muted_style()),
            ];
            if state.conversation_target().task_id().is_none() {
                spans.push(Span::styled(" · Esc interrupt", theme.dim_style()));
            } else if !state.finished_child {
                spans.push(Span::styled(" · /stop", theme.dim_style()));
            }
            Some(Line::from(spans))
        }
        AppStatus::Compacting => Some(Line::from(Span::styled(
            format!(" {spinner} Compacting context…"),
            Style::default().fg(theme.warning),
        ))),
        AppStatus::WaitingApproval => Some(Line::from(Span::styled(
            " ● Waiting for your approval".to_string(),
            Style::default().fg(theme.approval),
        ))),
        AppStatus::WaitingUserInput => Some(Line::from(Span::styled(
            " ● Waiting for your answer".to_string(),
            Style::default().fg(theme.approval),
        ))),
    }
}

#[cfg(test)]
fn background_task_activity_lines(
    tasks: &[BackgroundTaskSummary],
    theme: &Theme,
    tick: u64,
    selected_task_id: Option<&str>,
    expanded: bool,
    width: u16,
) -> Vec<Line<'static>> {
    background_task_activity_rows(
        tasks,
        theme,
        tick,
        crate::workflow_panel::AgentDockFocus {
            selected: selected_task_id,
            viewed: None,
        },
        expanded,
        true,
        width,
    )
    .into_iter()
    .map(|(line, _)| line)
    .collect()
}

/// The subagent rows the dock draws when there are more than it has room for:
/// In a visit the mark stays visible; otherwise attention takes priority.
/// The rows come back in list (start) order, never priority order.
fn dock_rows<'a>(
    visible: &[&'a BackgroundTaskSummary],
    focus: crate::workflow_panel::AgentDockFocus<'_>,
    cap: usize,
) -> Vec<&'a BackgroundTaskSummary> {
    if visible.len() <= cap {
        return visible.to_vec();
    }
    let priority = |task: &BackgroundTaskSummary| -> u8 {
        if focus.viewed.is_some() && focus.selected == Some(task.id.as_str()) {
            0
        } else if task.status.requires_attention() {
            1
        } else if focus.selected == Some(task.id.as_str()) {
            2
        } else {
            3
        }
    };
    let mut picked = (0..visible.len()).collect::<Vec<_>>();
    // Stable: ties keep list order.
    picked.sort_by_key(|&index| priority(visible[index]));
    picked.truncate(cap);
    picked.sort_unstable();
    picked.into_iter().map(|index| visible[index]).collect()
}

#[cfg(test)]
fn alarm_activity_row<Tz: chrono::TimeZone>(
    view: &AlarmsView,
    now_ms: i64,
    tz: &Tz,
    width: u16,
    theme: &Theme,
) -> Option<Line<'static>>
where
    Tz::Offset: std::fmt::Display,
{
    schedule_activity_row(Some((view, now_ms)), None, tz, width, theme)
}

fn schedule_activity_row<Tz: chrono::TimeZone>(
    alarms: Option<(&AlarmsView, i64)>,
    schedules: Option<(&orca_runtime::schedules::SchedulesView, i64)>,
    tz: &Tz,
    width: u16,
    theme: &Theme,
) -> Option<Line<'static>>
where
    Tz::Offset: std::fmt::Display,
{
    use crate::chrome::truncate_renderer_width;
    use crate::surfaces::schedule::format_due_time;
    use orca_runtime::schedules::{PausedBy, TaskState};

    let alarm_count = alarms.map_or(0, |(view, _)| view.alarms.len());
    let nearest_alarm = alarms.and_then(|(view, now)| {
        view.alarms
            .first()
            .map(|alarm| (alarm.due_at_ms, now, alarm.note.as_str()))
    });
    let hold = alarms
        .filter(|_| alarm_count > 0)
        .and_then(|(view, _)| view.hold);
    let mut task_count = 0;
    let mut failure_count = 0;
    let mut nearest_task = None;
    if let Some((view, now)) = schedules {
        for task in &view.tasks {
            match task.state {
                TaskState::Active => {
                    if let Some(due) = task.next_due_at_ms {
                        task_count += 1;
                        if nearest_task.is_none_or(|(nearest, _, _)| due < nearest) {
                            nearest_task = Some((due, now, task.name.as_str()));
                        }
                    }
                }
                TaskState::Paused {
                    by: PausedBy::Failures,
                } => failure_count += 1,
                _ => {}
            }
        }
    }
    let mut prefix = " ◷ ".to_owned();
    let mut suffix = String::new();
    let label = if let Some(hold) = hold {
        let noun = if alarm_count == 1 { "alarm" } else { "alarms" };
        prefix.push_str(&match hold {
            AlarmHold::Limit => format!("{alarm_count} {noun} held after {MAX_UNATTENDED_ALARM_WAKES} wakes without you · /schedule to continue"),
            AlarmHold::Interrupted => format!("{alarm_count} {noun} waiting for your next message"),
        });
        nearest_task.map(|(due, now, name)| {
            let time = format_due_time(due, Some(now), tz);
            prefix.push_str(&format!(" · next task {time} · "));
            name
        })
    } else {
        let nearest = [nearest_alarm, nearest_task]
            .into_iter()
            .flatten()
            .min_by_key(|&(due, _, _)| due);
        nearest.map(|(due, now, name)| {
            let time = format_due_time(due, Some(now), tz);
            prefix.push_str(&format!("{time} · "));
            let others = alarm_count + task_count - 1;
            if others > 0 {
                suffix = format!(" · {others} more");
            }
            name
        })
    };
    if failure_count > 0 {
        let noun = if failure_count == 1 { "task" } else { "tasks" };
        let failed = format!("{failure_count} {noun} paused after failed runs");
        if hold.is_none() && label.is_none() {
            prefix.push_str(&format!("{failed} · /schedule"));
        } else {
            suffix.push_str(&format!(" · {failed}"));
        }
    } else if hold.is_none() && label.is_none() {
        return None;
    }
    let width = usize::from(width);
    if let Some(label) = label {
        let available = width.saturating_sub(prefix.width() + suffix.width());
        if available == 0 {
            prefix.push('…');
        } else {
            prefix.push_str(&truncate_renderer_width(&one_line_label(label), available));
        }
    }
    prefix.push_str(&suffix);
    Some(Line::styled(
        truncate_renderer_width(&prefix, width),
        Style::default().fg(theme.muted),
    ))
}

/// `idle` is whether Enter can open a background approval now: opening one
/// takes over the status line, so it waits for a running turn to end.
fn background_task_activity_rows(
    tasks: &[BackgroundTaskSummary],
    theme: &Theme,
    tick: u64,
    focus: crate::workflow_panel::AgentDockFocus<'_>,
    expanded: bool,
    idle: bool,
    width: u16,
) -> Vec<(Line<'static>, Option<AgentHitTarget>)> {
    let activity_row = |text: String, color: Color| -> Line<'static> {
        Line::from(Span::styled(format!(" {text}"), Style::default().fg(color)))
    };
    let mut lines = Vec::new();

    // Expanded is the `/tasks` dock: it always shows a header (even with
    // nothing running) so the dock has something to display and advertise
    // its close hint, and its counts span every task type -- not just
    // subagents -- so a MainSession approval is reflected even though it
    // never becomes a selectable row below.
    if expanded {
        let overall = TaskActivitySummary::from_tasks(tasks);
        lines.push((
            activity_row(
                format!(
                    "◆ Tasks · {} active · {} approval",
                    overall.active_count,
                    counted(overall.attention_count, "needs", "need")
                ),
                if overall.requires_attention() {
                    theme.approval
                } else {
                    theme.warning
                },
            ),
            Some(AgentHitTarget::Workspace),
        ));
    }

    let visible_subagents = tasks
        .iter()
        .filter(|task| focus.includes(task))
        .collect::<Vec<_>>();
    if !visible_subagents.is_empty() {
        let subagent_cap = if expanded {
            MAX_EXPANDED_SUBAGENTS
        } else {
            MAX_DEFAULT_SUBAGENTS
        };
        if !expanded {
            let active = visible_subagents
                .iter()
                .filter(|task| task.status.is_active())
                .count();
            let attention = visible_subagents
                .iter()
                .filter(|task| task.status.requires_attention())
                .count();
            let mut header = format!("● Agents {active} active");
            if attention > 0 {
                header.push_str(&format!(" · {attention} attention"));
            }
            header.push_str(" · /agents view");
            lines.push((
                activity_row(
                    header,
                    if attention > 0 {
                        theme.approval
                    } else {
                        theme.warning
                    },
                ),
                Some(AgentHitTarget::Workspace),
            ));
        }
        lines.push((
            activity_row("  ○ Main [default]".to_string(), theme.text),
            Some(AgentHitTarget::DockMain),
        ));

        for task in dock_rows(&visible_subagents, focus, subagent_cap) {
            let selected = focus.selected == Some(task.id.as_str());
            let selection = if selected { "›" } else { "○" };
            let status = task_status_label(task.status);
            let name = task.name.as_deref().unwrap_or(task.description.as_str());
            let icon = if task.status == TaskStatus::Running {
                spinner_frame(tick)
            } else {
                "●"
            };
            let color = task_status_color(task.status, theme);
            let marker = if task.status == TaskStatus::Running && !selected {
                icon
            } else {
                selection
            };
            let target = Some(AgentHitTarget::DockAgent(task.id.clone()));
            lines.push((
                activity_row(
                    format!(
                        "  {}",
                        one_line_label(&format!("{marker} {name} · {status}"))
                    ),
                    color,
                ),
                target.clone(),
            ));
            let detail = if live_activity(task).is_some() || !is_live(task) {
                subagent_progress_label_with_activity_limit(task, Some(64))
            } else {
                let mut detail = vec!["waiting for activity".to_string()];
                if let Some(agent_type) = task.agent_type.as_deref() {
                    detail.push(agent_type.to_string());
                }
                if let Some(turn) = task.subagent_turn {
                    detail.push(format!("turn {turn}"));
                }
                detail.push(elapsed_label(task));
                detail.join(", ")
            };
            lines.push((activity_row(format!("    {detail}"), theme.muted), target));
        }
        let overflow = visible_subagents.len().saturating_sub(subagent_cap);
        if overflow > 0 {
            lines.push((
                activity_row(format!("  +{overflow} more · /tasks manage"), theme.muted),
                Some(AgentHitTarget::Workspace),
            ));
        }
    }

    let pending_approval = tasks
        .iter()
        .any(crate::workflow_panel::is_pending_background_approval);
    let activity = tasks
        .iter()
        .filter(|task| task.task_type != TaskType::Subagent)
        .fold(TaskActivitySummary::default(), |mut activity, task| {
            if task.status.is_active() {
                activity.active_count += 1;
            }
            if task.status.requires_attention() {
                activity.attention_count += 1;
            }
            activity
        });
    if activity.has_active_tasks() || activity.requires_attention() {
        let mut labels = Vec::with_capacity(2);
        if activity.active_count > 0 {
            let noun = if activity.active_count == 1 {
                "task"
            } else {
                "tasks"
            };
            labels.push(format!(
                "{} background {noun} running",
                activity.active_count
            ));
        }
        if activity.attention_count > 0 {
            let verb = if activity.attention_count == 1 {
                "needs"
            } else {
                "need"
            };
            labels.push(format!("{} {verb} approval", activity.attention_count));
        }

        let color = if activity.requires_attention() {
            theme.approval
        } else {
            theme.warning
        };
        lines.push((
            activity_row(format!("● {}", labels.join(" · ")), color),
            pending_approval.then_some(AgentHitTarget::BackgroundApproval),
        ));
    }

    // Trailing hint row: leading space matches `activity_row`'s left margin
    // so the hint lines up with every other row in the dock. It lists only
    // keys that do something now: Shift+Up/Down picks an agent, and Enter
    // opens the picked agent, or else the first background approval.
    if expanded {
        let agent_selected = focus
            .selected
            .is_some_and(|selected| visible_subagents.iter().any(|task| task.id == selected));
        let mut keys = Vec::with_capacity(3);
        if !visible_subagents.is_empty() {
            keys.push(("Shift+↑↓", "select"));
        }
        if agent_selected {
            keys.push(("Enter", "open"));
        } else if pending_approval && idle {
            keys.push(("Enter", "approve"));
        }
        keys.push(("Esc", "close"));
        let hint = crate::chrome::hint_line(theme, usize::from(width).saturating_sub(1), &keys);
        let mut spans = vec![Span::raw(" ")];
        spans.extend(hint.spans);
        lines.push((Line::from(spans), None));
    }

    lines
}

fn render_activity(frame: &mut Frame, area: Rect, activity_lines: &[Line<'static>]) {
    if area.height == 0 {
        return;
    }
    // First row stays blank as a spacer between the transcript tail and the indicator.
    let mut lines = vec![Line::from("")];
    let visible_rows = usize::from(area.height.saturating_sub(1));
    lines.extend(activity_lines.iter().take(visible_rows).cloned());
    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, area);
}

pub(crate) fn format_elapsed_compact(elapsed_secs: u64) -> String {
    if elapsed_secs < 60 {
        return format!("{elapsed_secs}s");
    }
    if elapsed_secs < 3600 {
        let minutes = elapsed_secs / 60;
        let seconds = elapsed_secs % 60;
        return format!("{minutes}m {seconds:02}s");
    }
    let hours = elapsed_secs / 3600;
    let minutes = (elapsed_secs % 3600) / 60;
    let seconds = elapsed_secs % 60;
    format!("{hours}h {minutes:02}m {seconds:02}s")
}

/// Consumed share of the compaction line, as a ring glyph beside the same
/// number (0% = empty, 100% = automatic compaction is due). Fed by the
/// provider-reported prompt tokens once a turn completes. Pure local
/// observability — never sent upstream, so it cannot affect DeepSeek's prefix
/// cache. Hidden until a real budget is known.
fn context_cell(state: &AppState, theme: &Theme) -> Span<'static> {
    let used_tokens = state.context_used_tokens();
    let limit_tokens = state.context_limit_tokens();
    if limit_tokens == 0 {
        return Span::raw("");
    }
    let used = used_tokens.min(limit_tokens);
    let percent = u32::try_from((used * 100) / limit_tokens).unwrap_or(u32::MAX);
    let color = if percent < 50 {
        theme.success
    } else if percent < 80 {
        theme.warning
    } else {
        theme.error
    };
    Span::styled(
        format!(" · ctx {} {percent}%", context_ring(percent)),
        Style::default().fg(color),
    )
}

/// A quarter-step ring that fills with the number beside it, so the glyph
/// cannot be read as the opposite of the percentage: `○ 0%` is an untouched
/// window, `● 100%` is the line where compaction starts.
fn context_ring(percent: u32) -> &'static str {
    match percent {
        0..=12 => "○",
        13..=37 => "◔",
        38..=62 => "◑",
        63..=87 => "◕",
        _ => "●",
    }
}

/// The help panel's rows and how many of them fit in `area`.
struct ComposerPopup {
    title: String,
    items: Vec<crate::command_surface::SurfaceItem>,
    selected: usize,
    status: Option<String>,
    hints: &'static [&'static str],
}

impl ComposerPopup {
    fn slash(menu: &crate::types::SlashMenu) -> Self {
        Self {
            title: "Commands".into(),
            items: menu
                .items
                .iter()
                .map(|item| {
                    popup_item(
                        &item.command,
                        &item.description,
                        Some(crate::commands::command_group(&item.command)),
                    )
                })
                .collect(),
            selected: menu.selected,
            status: None,
            hints: &["Enter to run", "Tab to complete", "Esc to close"],
        }
    }

    fn mentions(state: &AppState) -> Option<Self> {
        let phase = state.mention.phase.as_ref()?;
        let candidates = &state.mention.candidates;
        let skills = state.mention.sigil == Some(orca_runtime::mentions::MentionSigil::Dollar);
        let status = if skills {
            Some(if candidates.is_empty() {
                "No matching skills.".to_string()
            } else {
                format!(
                    "{}/{}",
                    state.mention.selected.saturating_add(1),
                    candidates.len()
                )
            })
        } else {
            mention_status_text(
                phase,
                state.mention.progress.scanned_paths,
                candidates.is_empty(),
            )
        };
        Some(Self {
            title: if skills { "Skills" } else { "Mentions" }.into(),
            items: candidates
                .iter()
                .map(|candidate| {
                    use orca_runtime::mentions::MentionKind;
                    let description = candidate.description.as_str();
                    let description = if candidate.kind == MentionKind::Skill {
                        // The catalog supplies a display name followed by the skill description.
                        description.split_once(" — ").map_or_else(
                            || {
                                if description == candidate.display {
                                    ""
                                } else {
                                    description
                                }
                            },
                            |(_, detail)| detail,
                        )
                    } else {
                        description
                    };
                    let metadata = if skills {
                        description.to_owned()
                    } else if description.is_empty() {
                        candidate.kind.label().to_owned()
                    } else {
                        format!(
                            "{}{separator}{description}",
                            candidate.kind.label(),
                            separator = crate::chrome::HINT_SEPARATOR
                        )
                    };
                    popup_item(&candidate.display, &metadata, None)
                })
                .collect(),
            selected: state.mention.selected,
            status,
            hints: &["Enter to insert", "PgUp/PgDn to page", "Esc to close"],
        })
    }
}

fn popup_item(
    title: &str,
    description: &str,
    group: Option<&str>,
) -> crate::command_surface::SurfaceItem {
    crate::command_surface::SurfaceItem {
        id: String::new(),
        title: title.to_owned(),
        meta: vec![crate::chrome::MetaField {
            text: description.to_owned(),
            priority: 1,
        }],
        marker: None,
        group: group.map(str::to_owned),
    }
}

struct PopupGeometry {
    area: Rect,
    rows: Vec<surface_view::ListRow>,
    show_status: bool,
    hint_rows: usize,
}

impl PopupGeometry {
    fn hit(&self, column: u16, row: u16) -> Option<usize> {
        let relative = row.checked_sub(self.area.y + 2)?;
        if !self.area.contains(Position::new(column, row)) {
            return None;
        }
        self.rows.iter().find_map(|entry| match *entry {
            surface_view::ListRow::Item { item, row, .. }
                if (row..entry.bottom()).contains(&relative) =>
            {
                Some(item)
            }
            _ => None,
        })
    }
}

fn popup_geometry(frame: Rect, input: Rect, popup: &ComposerPopup) -> Option<PopupGeometry> {
    let left = input.x.max(frame.x);
    let width = input.right().min(frame.right()).checked_sub(left)?;
    let bottom = input.y.clamp(frame.y, frame.bottom());
    let available = bottom.saturating_sub(frame.y).checked_sub(2)?;
    if width == 0 {
        return None;
    }

    let status_space = available.saturating_sub(if popup.items.is_empty() { 0 } else { 2 });
    let show_status = popup.status.is_some() && status_space > 0;
    let hint_rows = crate::chrome::wrap_hint_sentences(width, popup.hints)
        .len()
        .min(usize::from(status_space - u16::from(show_status)));
    let list_height = available - u16::from(show_status) - hint_rows as u16;
    let (_, rows) =
        surface_view::list_window(&popup.items, popup.selected, 0, list_height, 12, false);
    let height =
        2 + rows.last().map_or(0, |row| row.bottom()) + u16::from(show_status) + hint_rows as u16;
    Some(PopupGeometry {
        area: Rect::new(left, bottom - height, width, height),
        rows,
        show_status,
        hint_rows,
    })
}

fn composer_popup_geometry(state: &AppState, popup: &ComposerPopup) -> Option<PopupGeometry> {
    if state.blocking_layer().is_some() || state.transcript.search.open {
        return None;
    }
    popup_geometry(
        state.viewport.stack_area()?,
        state.viewport.input_area?,
        popup,
    )
}

pub(crate) fn slash_menu_hit_index(state: &AppState, column: u16, row: u16) -> Option<usize> {
    let popup = ComposerPopup::slash(state.slash_menu.as_ref()?);
    composer_popup_geometry(state, &popup)?.hit(column, row)
}

pub(crate) fn mention_menu_hit_index(state: &AppState, column: u16, row: u16) -> Option<usize> {
    if state.slash_menu.is_some() {
        return None;
    }
    composer_popup_geometry(state, &ComposerPopup::mentions(state)?)?.hit(column, row)
}

pub(crate) fn mention_menu_page_size(state: &AppState) -> usize {
    let Some(popup) = ComposerPopup::mentions(state) else {
        return 1;
    };
    composer_popup_geometry(state, &popup)
        .map(|geometry| {
            geometry
                .rows
                .iter()
                .filter(|row| matches!(row, surface_view::ListRow::Item { .. }))
                .count()
                .max(1)
        })
        .unwrap_or(1)
}

pub(crate) fn composer_popup_contains(state: &AppState, column: u16, row: u16) -> bool {
    let popup = state
        .slash_menu
        .as_ref()
        .map(ComposerPopup::slash)
        .or_else(|| ComposerPopup::mentions(state));
    popup
        .and_then(|popup| composer_popup_geometry(state, &popup))
        .is_some_and(|geometry| geometry.area.contains(Position::new(column, row)))
}

fn render_slash_menu(
    frame: &mut Frame,
    bounds: Rect,
    input: Rect,
    state: &AppState,
    theme: &Theme,
) {
    if let Some(menu) = &state.slash_menu {
        render_composer_popup(
            frame,
            bounds,
            input,
            &ComposerPopup::slash(menu),
            &[],
            theme,
        );
    }
}

fn render_mention_candidates(
    frame: &mut Frame,
    bounds: Rect,
    input: Rect,
    state: &AppState,
    theme: &Theme,
) {
    if let Some(popup) = ComposerPopup::mentions(state) {
        render_composer_popup(
            frame,
            bounds,
            input,
            &popup,
            &state.mention.candidates,
            theme,
        );
    }
}

fn render_composer_popup(
    frame: &mut Frame,
    bounds: Rect,
    input: Rect,
    popup: &ComposerPopup,
    matches: &[orca_runtime::mentions::MentionCandidate],
    theme: &Theme,
) {
    let Some(geometry) = popup_geometry(bounds, input, popup) else {
        return;
    };
    let area = geometry.area;
    frame.render_widget(Clear, area);
    let mut lines = vec![
        crate::chrome::surface_rule(theme, area.width),
        crate::chrome::surface_title_line(theme, &popup.title, &[], 0, area.width),
    ];
    for entry in geometry.rows {
        match entry {
            surface_view::ListRow::Group { item, row } => {
                lines.resize(usize::from(row) + 2, Line::default());
                lines.push(crate::chrome::group_line(
                    theme,
                    popup.items[item].group.as_deref().unwrap_or_default(),
                ));
            }
            surface_view::ListRow::Item { item, row, .. } => {
                lines.resize(usize::from(row) + 2, Line::default());
                let [mut title, metadata] = surface_view::surface_item_lines(
                    theme,
                    &popup.items[item],
                    item == popup.selected,
                    area.width,
                );
                if let Some(candidate) = matches.get(item) {
                    crate::chrome::highlight_item_matches(theme, &mut title, &candidate.indices);
                }
                lines.extend([title, metadata]);
            }
        }
    }
    if geometry.show_status
        && let Some(status) = &popup.status
    {
        lines.push(Line::styled(
            truncate_to_display_width(status, usize::from(area.width)),
            theme.muted_style(),
        ));
    }
    lines.extend(
        crate::chrome::hint_sentences(theme, area.width, popup.hints)
            .into_iter()
            .take(geometry.hint_rows),
    );
    frame.render_widget(Paragraph::new(lines), area);
}

/// Text for the trailing status row in the mention popup; always rendered in
/// the popup's dim style (`render_mention_candidates`), so no color travels
/// with it.
fn mention_status_text(
    phase: &SearchPhase,
    scanned_paths: usize,
    candidates_empty: bool,
) -> Option<String> {
    match phase {
        SearchPhase::Searching => Some("⋯ Searching files…".to_string()),
        SearchPhase::Scanning => Some(format!("⋯ Scanning… {scanned_paths} paths")),
        SearchPhase::Refreshing => Some("⋯ Refreshing…".to_string()),
        SearchPhase::Complete if candidates_empty => Some("⋯ No matches".to_string()),
        SearchPhase::Complete => None,
        SearchPhase::Incomplete { .. } => Some("⋯ Search incomplete".to_string()),
        SearchPhase::Stopping => Some("⋯ Stopping search…".to_string()),
    }
}

/// Fixed (not state-dependent) notice shown above the plan-approval
/// options; how many rows it wraps to at a given width is the only thing
/// that varies, and `plan_approval_popup`/`plan_approval_option_hit_index`/
/// `render_plan_approval_dialog` all need to agree on that row count.
const PLAN_READY_NOTICE: &str = "The plan is ready. Choose whether to start implementation.";

fn plan_approval_popup(area: Rect) -> Rect {
    let width = 72u16.min(area.width.saturating_sub(4));
    let inner_width = usize::from(width.saturating_sub(4));
    let notice_rows = wrap_text(PLAN_READY_NOTICE, inner_width).len() as u16;
    // notice + blank + 2 options + blank + hint, plus the 2 border rows
    // `render_plan_approval_dialog` always draws.
    let content_rows = notice_rows + 5;
    let height = content_rows
        .saturating_add(2)
        .min(area.height.saturating_sub(2))
        .max(1)
        // Belt-and-suspenders: keeps the popup inside `area` even if a
        // future non-zero-origin viewport hits the `.max(1)` floor above at
        // `area.height <= 2`, where the bottom-anchor math below would
        // otherwise place it above `area.y`.
        .min(area.height);
    let y = area
        .bottom()
        .saturating_sub(height.saturating_add(1))
        .max(area.y);
    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        y,
        width,
        height,
    )
}

pub(crate) fn plan_approval_option_hit_index(
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    state.plan_approval_dialog.as_ref()?;
    let popup = plan_approval_popup(state.viewport.frame_area?);
    if column <= popup.x || column + 1 >= popup.right() {
        return None;
    }
    let inner_width = usize::from(popup.width.saturating_sub(4));
    let notice_rows = wrap_text(PLAN_READY_NOTICE, inner_width).len() as u16;
    let first_option_row = popup.y + 1 + notice_rows + 1;
    let index = row.checked_sub(first_option_row)? as usize;
    (index < 2).then_some(index)
}

fn render_plan_approval_dialog(frame: &mut Frame, state: &AppState, theme: &Theme) {
    let Some(dialog) = state.plan_approval_dialog.as_ref() else {
        return;
    };
    let popup = plan_approval_popup(frame.area());
    frame.render_widget(Clear, popup);
    let inner_width = usize::from(popup.width.saturating_sub(4));

    let target_mode = state.pre_plan_approval_mode.unwrap_or_default().as_str();
    let labels = ["Yes, implement this plan", "No, stay in Plan mode"];
    let details = [
        format!("Switch to {target_mode} and start coding."),
        "Continue planning with feedback.".to_string(),
    ];
    let label_width = labels
        .iter()
        .map(|label| UnicodeWidthStr::width(*label))
        .max()
        .unwrap_or(0);
    let mut lines: Vec<Line<'static>> = wrap_text(PLAN_READY_NOTICE, inner_width)
        .into_iter()
        .map(|row| Line::from(Span::styled(row, Style::default().fg(theme.text))))
        .collect();
    lines.push(Line::from(""));
    for (index, label) in labels.iter().enumerate() {
        lines.push(crate::chrome::option_line(
            theme,
            index == dialog.selected,
            &(index + 1).to_string(),
            label,
            label_width,
            &details[index],
            inner_width,
        ));
    }
    lines.push(Line::from(""));
    lines.push(crate::chrome::hint_line(
        theme,
        inner_width,
        &[
            ("↑↓", "move"),
            ("Enter", "confirm"),
            ("PgUp/PgDn", "review plan"),
            ("Esc", "stay in Plan mode"),
        ],
    ));

    let block = crate::chrome::panel_block(theme, "Plan ready", theme.plan_mode);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// Shared layout for the approval dialog, used by the renderer and the mouse
/// hit-test so option rows can never drift apart.
struct ApprovalDialogGeometry {
    popup: Rect,
    shown_diff_lines: usize,
    /// Whether a truncation row was counted into `first_option_row`. Can be
    /// `false` even when the diff itself is truncated, if the height floor
    /// leaves no room to show the row; the renderer must key off this field,
    /// not the diff's truncation state, so it never draws a row the geometry
    /// didn't budget for.
    truncation_row: bool,
    first_option_row: u16,
}

pub(crate) fn confirmation_preview_lines(diff: &str, width: usize) -> Vec<String> {
    crate::terminal_output::printable_output(diff)
        .lines()
        .flat_map(|line| {
            let (indent, text) = line
                .strip_prefix("  ")
                .map_or(("", line), |text| ("  ", text));
            let width = width.saturating_sub(indent.len()).max(1);
            let mut rows = Vec::new();
            let mut remaining = text;
            loop {
                let mut used = 0;
                let mut last_space = None;
                let mut end = remaining.len();
                for (offset, grapheme) in remaining.grapheme_indices(true) {
                    if offset > 0 && grapheme == " " {
                        last_space = Some(offset);
                    }
                    let columns = UnicodeWidthStr::width(grapheme);
                    if used > 0 && used + columns > width {
                        end = last_space.unwrap_or(offset);
                        break;
                    }
                    used += columns;
                }
                rows.push(format!("{indent}{}", &remaining[..end]));
                if end == remaining.len() {
                    break;
                }
                remaining = remaining[end..].trim_start_matches(' ');
                if remaining.is_empty() {
                    break;
                }
            }
            rows
        })
        .collect()
}

fn approval_preview_line_count(dialog: &ApprovalDialog, width: u16) -> usize {
    dialog.diff.as_deref().map_or(0, |diff| {
        if dialog.is_confirmation_card() {
            confirmation_preview_lines(diff, usize::from(width.saturating_sub(6))).len()
        } else {
            diff.lines().count()
        }
    })
}

/// Mirrors `user_input_region_height`: an upper-bound row budget for the
/// composer slot so `render()` can size `chunks[6]` before the panel exists.
/// `approval_dialog_geometry` then lays the actual content out within
/// whatever height this reserves, truncating further if it must.
fn approval_region_height(frame: Rect, dialog: &ApprovalDialog) -> u16 {
    let tool_rows = u16::from(dialog.permission_kind.is_some());
    let target_rows = u16::from(dialog.target.is_some());
    let diff_line_count = approval_preview_line_count(dialog, frame.width);
    // A diff takes up to a third of the screen; PgUp/PgDn page through the
    // rest of it.
    let diff_cap = usize::from((frame.height / 3).max(8));
    let diff_rows = diff_line_count.min(diff_cap) as u16;
    let truncation_row = u16::from(diff_line_count > diff_cap);
    let option_rows = dialog.options.len() as u16;
    (2 + tool_rows + target_rows + diff_rows + truncation_row + 1 + option_rows + 1 + 1).max(8)
}

/// How many diff lines the approval panel shows at once, as last drawn.
pub(crate) fn approval_preview_page(state: &AppState) -> usize {
    match (state.approval_dialog.as_ref(), state.viewport.input_area) {
        (Some(dialog), Some(area)) => approval_dialog_geometry(area, dialog)
            .shown_diff_lines
            .max(1),
        _ => 1,
    }
}

pub(crate) fn approval_preview_last_page(state: &AppState, page: usize) -> usize {
    state.approval_dialog.as_ref().map_or(0, |dialog| {
        let width = state.viewport.input_area.map_or(0, |area| area.width);
        approval_preview_line_count(dialog, width).saturating_sub(page)
    })
}

fn approval_dialog_geometry(area: Rect, dialog: &ApprovalDialog) -> ApprovalDialogGeometry {
    // `area` is the composer slot itself now (sized by `approval_region_height`),
    // not the whole frame, so the popup fills it exactly instead of being
    // centered and width-capped by `chrome::dialog_rect`.
    let max_height = area.height;
    // Content rows once laid out: tool (0/1, permission requests only) +
    // target (0/1) + diff + truncation row + a blank separator + one row per
    // option + a trailing blank + the hint row.
    let tool_rows = u16::from(dialog.permission_kind.is_some());
    let target_rows = u16::from(dialog.target.is_some());
    let header_rows = tool_rows + target_rows;
    let fixed_content_rows = header_rows + dialog.options.len() as u16 + 3;
    let max_content_rows = max_height.saturating_sub(2);
    let available_diff_rows = max_content_rows.saturating_sub(fixed_content_rows) as usize;
    let source_diff_lines = approval_preview_line_count(dialog, area.width);
    let diff_truncated = source_diff_lines > available_diff_rows;
    let truncation_row = usize::from(diff_truncated && available_diff_rows > 0);
    let shown_diff_lines =
        source_diff_lines.min(available_diff_rows.saturating_sub(truncation_row));
    let popup = area;
    // Border, then the tool/target header lines, then the bounded diff
    // block, then the blank separator before the first option.
    let first_option_row =
        popup.y + 1 + header_rows + shown_diff_lines as u16 + truncation_row as u16 + 1;
    ApprovalDialogGeometry {
        popup,
        shown_diff_lines,
        truncation_row: truncation_row > 0,
        first_option_row,
    }
}

/// Which approval option a click lands on, if any.
pub(crate) fn approval_option_hit_index(state: &AppState, column: u16, row: u16) -> Option<usize> {
    let dialog = state.approval_dialog.as_ref()?;
    let area = state.viewport.input_area?;
    let geometry = approval_dialog_geometry(area, dialog);
    let popup = geometry.popup;
    if popup.width < 3 || popup.height < 3 {
        return None;
    }
    if column <= popup.x || column + 1 >= popup.x + popup.width {
        return None;
    }
    if row + 1 >= popup.y + popup.height {
        return None;
    }
    let index = row.checked_sub(geometry.first_option_row)? as usize;
    (index < dialog.options.len()).then_some(index)
}

fn render_approval_panel(frame: &mut Frame, area: Rect, dialog: &ApprovalDialog, theme: &Theme) {
    if area.is_empty() {
        return;
    }
    let geometry = approval_dialog_geometry(area, dialog);
    let popup = geometry.popup;
    let inner_width = usize::from(popup.width.saturating_sub(4));
    let mut content: Vec<Line<'static>> = Vec::new();
    // A plain tool approval already names the tool in its title ("Approve ·
    // <tool>"); a permission request's title names the risk instead
    // ("Network Permission Required"), so the tool has to appear in the body.
    if dialog.permission_kind.is_some() {
        content.push(Line::from(vec![
            Span::styled("tool  ", theme.muted_style()),
            Span::styled(
                dialog.tool.clone(),
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }
    // The command or path being approved is drawn as text: an escape sequence
    // in it must not be able to redraw what the user is agreeing to.
    if let Some(target) = dialog.target.as_deref() {
        content.push(Line::from(Span::styled(
            truncate_to_display_width(
                &crate::terminal_output::printable_output(target),
                inner_width,
            ),
            Style::default().fg(theme.text),
        )));
    }
    if let Some(diff) = &dialog.diff {
        let rail = Span::styled("│ ".to_string(), theme.dim_style());
        let width = inner_width.saturating_sub(2);
        let printable = crate::terminal_output::printable_output(diff);
        let wrapped;
        let lines: Vec<&str> = if dialog.is_confirmation_card() {
            wrapped = confirmation_preview_lines(diff, width);
            wrapped.iter().map(String::as_str).collect()
        } else {
            printable.lines().collect()
        };
        let total = lines.len();
        let first = dialog
            .diff_scroll
            .min(total.saturating_sub(geometry.shown_diff_lines));
        for line in lines
            .into_iter()
            .skip(first)
            .take(geometry.shown_diff_lines)
        {
            let color = if line.starts_with('+') {
                theme.diff_add
            } else if line.starts_with('-') {
                theme.diff_remove
            } else if line.starts_with("@@") || line.starts_with('$') {
                theme.border
            } else {
                theme.muted
            };
            content.push(Line::from(vec![
                rail.clone(),
                Span::styled(
                    truncate_to_display_width(line, inner_width.saturating_sub(2)),
                    Style::default().fg(color),
                ),
            ]));
        }
        if geometry.truncation_row {
            let position = if geometry.shown_diff_lines == 0 {
                "… preview truncated".to_string()
            } else {
                format!(
                    "… lines {}–{} of {total} · PgUp/PgDn scroll",
                    first + 1,
                    first + geometry.shown_diff_lines
                )
            };
            content.push(Line::from(Span::styled(position, theme.dim_style())));
        }
    }
    content.push(Line::from(""));
    let labels: Vec<String> = dialog
        .options
        .iter()
        .map(|option| match (*option, dialog.is_confirmation_card()) {
            (ApprovalOption::Once, true) => "Confirm".to_owned(),
            (ApprovalOption::Deny, true) => "Refuse".to_owned(),
            _ => approval_option_label(*option, &dialog.tool, dialog.target.as_deref()),
        })
        .collect();
    let label_width = labels
        .iter()
        .map(|label| UnicodeWidthStr::width(label.as_str()))
        .max()
        .unwrap_or(0);
    for (index, option) in dialog.options.iter().enumerate() {
        content.push(crate::chrome::option_line(
            theme,
            index == dialog.selected,
            &option.key().to_string(),
            &labels[index],
            label_width,
            if dialog.is_confirmation_card() {
                ""
            } else {
                approval_option_detail(*option, &dialog.tool, dialog.target.as_deref())
            },
            inner_width,
        ));
    }
    content.push(Line::from(""));
    // `dialog.options` is never all four `ApprovalOption`s in numeric order
    // (see `ApprovalDialog::options_for`): a target-less call skips key 2
    // and offers 1, 3, 4. List the keys that actually exist instead of
    // advertising a `1-4` range that can pick nothing on key 2.
    let pick_keys = dialog
        .options
        .iter()
        .map(|option| option.key().to_string())
        .collect::<Vec<_>>()
        .join("/");
    content.push(crate::chrome::hint_line(
        theme,
        inner_width,
        &[
            ("↑↓", "move"),
            (pick_keys.as_str(), "pick"),
            ("Enter", "confirm"),
            (
                "Esc",
                if dialog.is_confirmation_card() {
                    "refuse"
                } else {
                    "deny"
                },
            ),
        ],
    ));
    // Permission-specific risk titles stay in `ApprovalDialog::title()`; the
    // ordinary case names the tool being approved instead of a generic label.
    let title = match dialog.permission_kind {
        None => format!("Approve · {}", dialog.tool),
        Some(_) => dialog.title().trim().to_string(),
    };
    let block = crate::chrome::panel_block(theme, &title, theme.approval);
    frame.render_widget(Paragraph::new(content).block(block), popup);
}

/// A computer approval for one of the user's existing windows.
fn is_existing_window(tool: &str, target: Option<&str>) -> bool {
    tool == "computer"
        && target.is_some_and(|target| {
            orca_core::computer_apps::ComputerTarget::parse(target)
                .window
                .is_some()
        })
}

fn approval_option_label(option: ApprovalOption, tool: &str, target: Option<&str>) -> String {
    match option {
        ApprovalOption::Once
            if tool == "computer" && target.is_some_and(|target| target.ends_with("#secure")) =>
        {
            "Allow typing this once".to_string()
        }
        ApprovalOption::Once if is_existing_window(tool, target) => {
            "Allow this window once".to_string()
        }
        ApprovalOption::Once => "Allow once".to_string(),
        ApprovalOption::AlwaysTool if tool == "computer" => {
            "Allow all apps this session".to_string()
        }
        ApprovalOption::AlwaysTool => format!("Allow {tool} this session"),
        ApprovalOption::AlwaysTarget if is_existing_window(tool, target) => {
            "Allow this window this session".to_string()
        }
        ApprovalOption::AlwaysTarget if tool == "computer" => {
            "Allow this app this session".to_string()
        }
        ApprovalOption::AlwaysTarget => "Allow this exact call".to_string(),
        ApprovalOption::AlwaysTargetSaved if tool == "computer" => {
            "Always allow this app (saved)".to_string()
        }
        ApprovalOption::AlwaysTargetSaved => "Always allow this target (saved)".to_string(),
        ApprovalOption::AlwaysToolSaved if tool == "computer" => {
            "Always allow all apps (saved)".to_string()
        }
        ApprovalOption::AlwaysToolSaved => format!("Always allow {tool} (saved)"),
        ApprovalOption::AlwaysServerSaved => match orca_core::mcp_types::mcp_tool_server(tool) {
            Some(server) => format!("Always allow the {server} server (saved)"),
            None => "Always allow this server (saved)".to_string(),
        },
        ApprovalOption::Deny => "Deny".to_string(),
    }
}

fn approval_option_detail(
    option: ApprovalOption,
    tool: &str,
    target: Option<&str>,
) -> &'static str {
    match option {
        ApprovalOption::Once => "run it now",
        ApprovalOption::AlwaysTool if tool == "computer" => {
            "skip approval for every app until you quit"
        }
        ApprovalOption::AlwaysTool => "skip approval for this tool until you quit",
        ApprovalOption::AlwaysTarget if is_existing_window(tool, target) => {
            "skip approval for this window until you quit"
        }
        ApprovalOption::AlwaysTarget if tool == "computer" => {
            "skip approval for this app until you quit"
        }
        ApprovalOption::AlwaysTarget => "remember only this exact call",
        ApprovalOption::AlwaysTargetSaved if tool == "computer" => {
            "save an allow rule for this app"
        }
        ApprovalOption::AlwaysTargetSaved => "save an allow rule for this target",
        ApprovalOption::AlwaysToolSaved if tool == "computer" => "save an allow rule for every app",
        ApprovalOption::AlwaysToolSaved => "save an allow rule so future sessions skip it too",
        ApprovalOption::AlwaysServerSaved => {
            "save an allow rule covering every tool on this server"
        }
        ApprovalOption::Deny
            if is_existing_window(tool, target)
                && !target.is_some_and(|target| target.ends_with("#secure")) =>
        {
            "keep the window to yourself; Risso opens its own"
        }
        ApprovalOption::Deny => "ask Risso for another way",
    }
}

/// Map a click inside the composer to a `(row, col)` cursor position in the
/// textarea, replicating `render_composer`'s wrap and scroll behavior.
pub(crate) fn composer_click_target(
    textarea: &TextArea,
    area: Rect,
    column: u16,
    row: u16,
) -> Option<(u16, u16)> {
    let inner = composer_inner(area);
    if inner.is_empty() || !inner.contains(ratatui::layout::Position::new(column, row)) {
        return None;
    }
    if textarea.is_empty() {
        return Some((0, 0));
    }

    let width = inner.width as usize;
    let layout = textarea_visual_layout(textarea, width);
    if layout.rows.is_empty() {
        return Some((0, 0));
    }

    // Same scroll-to-cursor behavior as render_input.
    let start = textarea_visible_start(&layout, inner.height as usize);
    let clicked = (start + (row - inner.y) as usize).min(layout.rows.len() - 1);
    let target = (column - inner.x) as usize;
    if clicked == layout.cursor_visual_row && target == layout.cursor_display_col {
        let DataCursor(cursor_row, cursor_col) = textarea.cursor();
        return Some((
            cursor_row.min(u16::MAX as usize) as u16,
            cursor_col.min(u16::MAX as usize) as u16,
        ));
    }

    let visual_row = &layout.rows[clicked];
    let logical_row = visual_row.logical_row;

    // Walk display widths to find the character cell under the pointer.
    let mut acc = 0usize;
    let mut char_col = visual_row.logical_range.start;
    let mut leading_zero_width_start = None;
    for grapheme in &visual_row.graphemes {
        if grapheme.width == 0 {
            if acc == 0 {
                leading_zero_width_start.get_or_insert(grapheme.logical_range.start);
            }
            char_col = grapheme.logical_range.end;
            continue;
        }
        if grapheme.width > 0 && target < acc + grapheme.width {
            char_col = leading_zero_width_start.unwrap_or(grapheme.logical_range.start);
            break;
        }
        leading_zero_width_start = None;
        acc += grapheme.width;
        char_col = grapheme.logical_range.end;
    }
    Some((
        logical_row.min(u16::MAX as usize) as u16,
        char_col.min(u16::MAX as usize) as u16,
    ))
}

/// One selectable action row on the first-run welcome step. The active row is
/// marked with a caret and a brighter foreground so keyboard focus is visible
/// without inverting the background.
fn setup_option_line<'a>(selected: bool, label: &str, key: &str, theme: &Theme) -> Line<'a> {
    crate::chrome::option_line(theme, selected, key, label, 20, "", 60)
}

/// Wraps an unbounded interpolated value (a filesystem path, an error
/// message) instead of letting an un-`.wrap()`ped `Paragraph` clip it, since
/// the setup popups are sized from their exact row count. Continuation rows
/// get a two-space indent so they read as part of the same entry.
fn wrap_notice_line(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    wrap_text(text, width.saturating_sub(2))
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            let row = if index == 0 { row } else { format!("  {row}") };
            Line::from(Span::styled(row, style))
        })
        .collect()
}

fn render_setup(frame: &mut Frame, state: &AppState, textarea: &TextArea, theme: &Theme) {
    let area = frame.area();

    match state.setup_step {
        0 => {
            let width = 78u16.min(area.width.saturating_sub(4));
            let inner_width = usize::from(width.saturating_sub(4));
            // Content rows the popup can actually draw: its own height cap,
            // minus the panel border, and never past the frame.
            let max_rows = usize::from(area.height.saturating_sub(4)).min(26);

            let workspace_lines = || {
                state.first_run.as_ref().map(|first_run| {
                    wrap_notice_line(
                        &format!("Workspace: {}", path_for_display(&first_run.workspace)),
                        inner_width,
                        Style::default().fg(theme.border),
                    )
                })
            };
            let trust_line = || {
                state.first_run.as_ref().map(|first_run| {
                    Line::from(Span::styled(
                        format!(
                            "Folder trust: {}",
                            if first_run.workspace_trusted {
                                "trusted"
                            } else {
                                "untrusted"
                            }
                        ),
                        Style::default().fg(if first_run.workspace_trusted {
                            theme.warning
                        } else {
                            theme.success
                        }),
                    ))
                })
            };

            let mut details: Vec<Line<'static>> = Vec::new();
            if let Some(lines) = workspace_lines() {
                details.extend(lines);
            }
            if let Some(first_run) = &state.first_run {
                details.extend(wrap_notice_line(
                    &format!("Auth file: {}", path_for_display(&first_run.auth_path)),
                    inner_width,
                    Style::default().fg(theme.muted),
                ));
            }
            if let Some(line) = trust_line() {
                details.push(line);
            }
            if let Some(first_run) = &state.first_run {
                details.extend(wrap_notice_line(
                    "Generated tools remain sandboxed and may request explicit access.",
                    inner_width,
                    Style::default().fg(theme.text),
                ));
                details.push(Line::from(Span::styled(
                    format!(
                        "Local doctor checks: {} pass, {} warn, {} fail",
                        first_run
                            .diagnostics
                            .checks
                            .iter()
                            .filter(|check| {
                                check.status == orca_runtime::diagnostics::DiagnosticStatus::Pass
                            })
                            .count(),
                        first_run
                            .diagnostics
                            .checks
                            .iter()
                            .filter(|check| {
                                check.status == orca_runtime::diagnostics::DiagnosticStatus::Warn
                            })
                            .count(),
                        first_run
                            .diagnostics
                            .checks
                            .iter()
                            .filter(|check| {
                                check.status == orca_runtime::diagnostics::DiagnosticStatus::Fail
                            })
                            .count(),
                    ),
                    Style::default().fg(theme.muted),
                )));
            } else if let Some(error) = &state.first_run_error {
                details.extend(wrap_notice_line(
                    &format!("Cannot inspect security state: {error}"),
                    inner_width,
                    Style::default().fg(theme.error),
                ));
            }

            let options = [
                setup_option_line(
                    state.setup_selection == crate::setup_actions::SETUP_TRUST_SELECTION,
                    "Trust workspace",
                    "T",
                    theme,
                ),
                setup_option_line(
                    state.setup_selection == crate::setup_actions::SETUP_UNTRUSTED_SELECTION,
                    "Continue untrusted",
                    "U",
                    theme,
                ),
                setup_option_line(
                    state.setup_selection == crate::setup_actions::SETUP_EXIT_SELECTION,
                    "Exit",
                    "E",
                    theme,
                ),
            ];
            // The actions row count adapts to the frame: on a 12-row terminal
            // there is no room for a blank row or the key hint, and dropping
            // them is always better than dropping the options themselves.
            let mut actions: Vec<Line<'static>> = Vec::new();
            if max_rows > options.len() {
                actions.push(Line::from(""));
            }
            actions.extend(options);
            let hint = crate::chrome::hint_line(
                theme,
                inner_width,
                &[("↑↓", "move"), ("Enter", "select"), ("Esc", "exit")],
            );
            if max_rows > actions.len() + 1 {
                actions.push(Line::from(""));
                actions.push(hint);
            } else if max_rows > actions.len() {
                actions.push(hint);
            }

            let mut content = wrap_notice_line(
                "Before the first run, review this workspace security boundary.",
                inner_width,
                Style::default().fg(theme.text),
            );
            content.extend(details);
            content.extend(actions.clone());
            if content.len() > max_rows {
                // Short frame: the prose and the auth/doctor rows are context,
                // the trust state and the three options are the decision. Keep
                // the decision, drop the context from the top.
                let mut compact: Vec<Line<'static>> = Vec::new();
                if let Some(lines) = workspace_lines() {
                    compact.extend(lines);
                }
                if let Some(line) = trust_line() {
                    compact.push(line);
                }
                while compact.len() + actions.len() > max_rows && !compact.is_empty() {
                    compact.remove(0);
                }
                compact.extend(actions);
                content = compact;
            }

            // Sized to the security notice's real content instead of a fixed
            // height so a trust-state-free first run doesn't pad with blank rows.
            let popup_area = crate::chrome::dialog_rect(area, width, content.len() as u16, 26);
            let block = crate::chrome::panel_block(theme, "Welcome", theme.border);
            let paragraph = Paragraph::new(content).block(block);
            frame.render_widget(paragraph, popup_area);
        }
        1 => {
            let width = 60u16.min(area.width.saturating_sub(4));
            let content = vec![
                Line::from(""),
                Line::from(Span::styled(
                    "  Step 1: API Key",
                    Style::default()
                        .fg(theme.border)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "  Risso needs a DeepSeek API key to function.",
                    Style::default().fg(theme.text),
                )),
                Line::from(Span::styled(
                    "  https://platform.deepseek.com/api_keys",
                    Style::default().fg(theme.plan_mode),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "  Paste below and press Enter:",
                    Style::default().fg(theme.muted),
                )),
            ];
            // Content rows plus the 3-row textarea surface below it.
            let textarea_rows = 3u16;
            let popup_area =
                crate::chrome::dialog_rect(area, width, content.len() as u16 + textarea_rows, 14);

            let block = crate::chrome::panel_block(theme, "Setup", theme.border);
            // Derive the textarea's rect from the block's own inset instead
            // of re-deriving the border offset by hand, so it always lines
            // up with the padded text above it (`panel_block` reserves one
            // cell of padding beyond the border on each side).
            let inner = Layout::vertical([Constraint::Min(3), Constraint::Length(textarea_rows)])
                .split(block.inner(popup_area));

            let paragraph = Paragraph::new(content).block(block);
            frame.render_widget(paragraph, popup_area);
            render_textarea_surface(frame, inner[1], textarea, None, theme, true);
        }
        2 => {
            let width = 60u16.min(area.width.saturating_sub(4));
            let inner_width = usize::from(width.saturating_sub(4));

            let auth_path = state
                .first_run
                .as_ref()
                .map(|first_run| path_for_display(&first_run.auth_path))
                .unwrap_or_else(|| "~/.risso/auth.json".to_string());
            let mut content = vec![
                Line::from(""),
                Line::from(Span::styled(
                    "  ✓ API key saved successfully!",
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            // Pre-wrap: a real support-directory path can exceed the popup
            // width, and the popup below is sized from `content.len()`.
            content.extend(wrap_notice_line(
                &format!("  Saved to: {auth_path}"),
                inner_width,
                Style::default().fg(theme.muted),
            ));
            content.extend([
                Line::from(""),
                Line::from(Span::styled(
                    "  You're all set! Risso is ready to use.",
                    Style::default().fg(theme.text),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "  Press Enter to start...",
                    Style::default().fg(theme.muted),
                )),
            ]);
            let popup_area = crate::chrome::dialog_rect(area, width, content.len() as u16, 12);

            let block = crate::chrome::panel_block(theme, "Setup Complete", theme.success);

            let paragraph = Paragraph::new(content).block(block);
            frame.render_widget(paragraph, popup_area);
        }
        _ => {}
    }
}

struct PendingCodeBlock {
    language: Option<String>,
    source: String,
}

fn append_code_block(lines: &mut Vec<Line<'static>>, pending: PendingCodeBlock, theme: &Theme) {
    let highlighted = pending.language.as_deref().and_then(|language| {
        highlight_code(
            &pending.source,
            language,
            theme.syntax_theme,
            theme.color_level,
        )
    });

    if let Some(highlighted) = highlighted {
        for mut source_line in highlighted {
            source_line.insert(0, Span::raw("  "));
            lines.push(Line::from(source_line));
        }
    } else {
        let style = Style::default().fg(theme.muted);
        for source_line in pending.source.lines() {
            lines.push(Line::from(Span::styled(format!("  {source_line}"), style)));
        }
    }
}

fn render_markdown(input: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    let parser = Parser::new_ext(input, opts);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current_spans: Vec<Span<'static>> = Vec::new();
    let mut style_stack: Vec<Style> = vec![Style::default().fg(theme.text)];
    let mut pending_code_block: Option<PendingCodeBlock> = None;
    let mut list_depth: u16 = 0;

    // Table buffering state
    let mut in_table = false;
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut current_cell = String::new();

    for event in parser {
        if let Some(pending) = pending_code_block.as_mut() {
            match event {
                Event::Text(text) => pending.source.push_str(&text),
                Event::End(TagEnd::CodeBlock) => {
                    let pending = pending_code_block
                        .take()
                        .expect("pending code block exists");
                    append_code_block(&mut lines, pending, theme);
                }
                _ => {}
            }
            continue;
        }

        // When inside a table, buffer content instead of rendering immediately
        if in_table {
            match event {
                Event::Start(Tag::TableHead) => {}
                Event::Start(Tag::TableRow) => {}
                Event::Start(Tag::TableCell) => {
                    current_cell.clear();
                }
                Event::End(TagEnd::TableCell) => {
                    current_row.push(std::mem::take(&mut current_cell));
                }
                Event::End(TagEnd::TableRow) | Event::End(TagEnd::TableHead) => {
                    table_rows.push(std::mem::take(&mut current_row));
                }
                Event::End(TagEnd::Table) => {
                    render_table(&table_rows, &mut lines, width, theme);
                    table_rows.clear();
                    in_table = false;
                }
                Event::Text(text) => {
                    current_cell.push_str(&text);
                }
                Event::Code(code) => {
                    current_cell.push('`');
                    current_cell.push_str(&code);
                    current_cell.push('`');
                }
                _ => {}
            }
            continue;
        }

        match event {
            Event::Start(Tag::Table(_alignments)) => {
                flush_line(&mut current_spans, &mut lines);
                in_table = true;
                table_rows.clear();
            }
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    let color = match level {
                        pulldown_cmark::HeadingLevel::H1 => theme.markdown_h1,
                        pulldown_cmark::HeadingLevel::H2 => theme.markdown_h2,
                        _ => theme.markdown_h3,
                    };
                    style_stack.push(Style::default().fg(color).add_modifier(Modifier::BOLD));
                }
                Tag::Strong => {
                    let base = *style_stack.last().unwrap_or(&Style::default());
                    style_stack.push(base.add_modifier(Modifier::BOLD));
                }
                Tag::Emphasis => {
                    let base = *style_stack.last().unwrap_or(&Style::default());
                    style_stack.push(base.add_modifier(Modifier::ITALIC));
                }
                Tag::CodeBlock(kind) => {
                    flush_line(&mut current_spans, &mut lines);
                    let language = match kind {
                        CodeBlockKind::Fenced(info) => Some(info.into_string()),
                        CodeBlockKind::Indented => None,
                    };
                    pending_code_block = Some(PendingCodeBlock {
                        language,
                        source: String::new(),
                    });
                }
                Tag::List(_) => {
                    list_depth += 1;
                }
                Tag::Item => {
                    let indent = "  ".repeat(list_depth.saturating_sub(1) as usize);
                    current_spans.push(Span::styled(
                        format!("{indent}• "),
                        Style::default().fg(theme.muted),
                    ));
                }
                Tag::BlockQuote(_) => {
                    current_spans.push(Span::styled("│ ", Style::default().fg(theme.muted)));
                    let base = *style_stack.last().unwrap_or(&Style::default());
                    style_stack.push(base.fg(theme.muted));
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    style_stack.pop();
                    flush_line(&mut current_spans, &mut lines);
                }
                TagEnd::Strong | TagEnd::Emphasis => {
                    style_stack.pop();
                }
                TagEnd::Paragraph => {
                    flush_line(&mut current_spans, &mut lines);
                }
                TagEnd::List(_) => {
                    list_depth = list_depth.saturating_sub(1);
                }
                TagEnd::Item => {
                    flush_line(&mut current_spans, &mut lines);
                }
                TagEnd::BlockQuote(_) => {
                    style_stack.pop();
                    flush_line(&mut current_spans, &mut lines);
                }
                _ => {}
            },
            Event::Text(text) => {
                let style = *style_stack.last().unwrap_or(&Style::default());
                current_spans.push(Span::styled(text.to_string(), style));
            }
            Event::Code(code) => {
                current_spans.push(Span::styled(
                    format!("`{code}`"),
                    Style::default().fg(theme.markdown_inline_code),
                ));
            }
            // A terminal renders no HTML; show it as the text it is.
            Event::InlineHtml(html) => {
                let style = *style_stack.last().unwrap_or(&Style::default());
                current_spans.push(Span::styled(html.to_string(), style));
            }
            Event::Html(html) => {
                let style = *style_stack.last().unwrap_or(&Style::default());
                for (index, line) in html.trim_end_matches('\n').split('\n').enumerate() {
                    if index > 0 {
                        flush_line(&mut current_spans, &mut lines);
                    }
                    current_spans.push(Span::styled(line.to_string(), style));
                }
                flush_line(&mut current_spans, &mut lines);
            }
            Event::SoftBreak | Event::HardBreak => {
                flush_line(&mut current_spans, &mut lines);
            }
            _ => {}
        }
    }

    flush_line(&mut current_spans, &mut lines);
    lines
}

fn render_table(
    rows: &[Vec<String>],
    lines: &mut Vec<Line<'static>>,
    available_width: usize,
    theme: &Theme,
) {
    if rows.is_empty() {
        return;
    }

    let num_cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if num_cols == 0 {
        return;
    }

    let ideal_widths: Vec<usize> = (0..num_cols)
        .map(|col| {
            rows.iter()
                .map(|row| {
                    row.get(col)
                        .map(|c| UnicodeWidthStr::width(c.as_str()))
                        .unwrap_or(0)
                })
                .max()
                .unwrap_or(0)
                .max(3)
        })
        .collect();

    let col_gap: usize = 2;
    let overhead = col_gap * (num_cols.saturating_sub(1));
    let ideal_total = ideal_widths.iter().sum::<usize>() + overhead;

    if ideal_total <= available_width {
        render_table_grid(rows, &ideal_widths, col_gap, lines, theme);
    } else {
        let col_widths = allocate_column_widths(&ideal_widths, available_width, col_gap);
        let max_col = col_widths.iter().copied().max().unwrap_or(0);
        if max_col < 12 && num_cols > 2 {
            render_table_as_records(rows, lines, available_width, theme);
        } else {
            render_table_grid(rows, &col_widths, col_gap, lines, theme);
        }
    }
    lines.push(Line::from(""));
}

fn allocate_column_widths(
    ideal_widths: &[usize],
    available_width: usize,
    col_gap: usize,
) -> Vec<usize> {
    let num_cols = ideal_widths.len();
    let overhead = col_gap * num_cols.saturating_sub(1);
    let usable = available_width.saturating_sub(overhead);

    let min_widths: Vec<usize> = ideal_widths.iter().map(|&w| w.min(6).max(3)).collect();
    let min_total: usize = min_widths.iter().sum();

    if usable <= min_total {
        return min_widths;
    }

    let ideal_total: usize = ideal_widths.iter().sum();
    if ideal_total <= usable {
        return ideal_widths.to_vec();
    }

    let mut widths = ideal_widths.to_vec();
    let mut excess = ideal_total - usable;

    while excess > 0 {
        let max_w = widths.iter().copied().max().unwrap_or(0);
        if max_w <= 6 {
            break;
        }
        let max_count = widths.iter().filter(|&&w| w == max_w).count();
        let second_max = widths
            .iter()
            .copied()
            .filter(|&w| w < max_w)
            .max()
            .unwrap_or(6);
        let shrink_each = (max_w - second_max).min((excess + max_count - 1) / max_count);
        for w in &mut widths {
            if *w == max_w {
                let s = shrink_each.min(excess);
                *w -= s;
                excess -= s;
                if excess == 0 {
                    break;
                }
            }
        }
    }

    for (w, &min_w) in widths.iter_mut().zip(min_widths.iter()) {
        *w = (*w).max(min_w);
    }
    widths
}

fn render_table_grid(
    rows: &[Vec<String>],
    col_widths: &[usize],
    col_gap: usize,
    lines: &mut Vec<Line<'static>>,
    theme: &Theme,
) {
    let header_style = Style::default()
        .fg(theme.markdown_h1)
        .add_modifier(Modifier::BOLD);
    let cell_style = Style::default().fg(theme.text);
    let separator_style = Style::default().fg(theme.muted);
    let gap_str: String = " ".repeat(col_gap);

    for (row_idx, row) in rows.iter().enumerate() {
        let wrapped_cells: Vec<Vec<String>> = row
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let w = col_widths.get(i).copied().unwrap_or(6);
                wrap_text(cell, w)
            })
            .collect();

        let max_lines = wrapped_cells.iter().map(|c| c.len()).max().unwrap_or(1);
        let style = if row_idx == 0 {
            header_style
        } else {
            cell_style
        };

        for line_idx in 0..max_lines {
            let mut spans: Vec<Span<'static>> = Vec::new();
            for (col_idx, wrapped) in wrapped_cells.iter().enumerate() {
                let w = col_widths.get(col_idx).copied().unwrap_or(6);
                let text = wrapped.get(line_idx).map(|s| s.as_str()).unwrap_or("");
                let display_width = UnicodeWidthStr::width(text);
                let padding = w.saturating_sub(display_width);
                spans.push(Span::styled(
                    format!("{text}{}", " ".repeat(padding)),
                    style,
                ));
                if col_idx < col_widths.len() - 1 {
                    spans.push(Span::styled(gap_str.clone(), separator_style));
                }
            }
            lines.push(Line::from(spans));
        }

        if row_idx == 0 {
            let sep: String = col_widths
                .iter()
                .enumerate()
                .map(|(i, &w)| {
                    let seg = "━".repeat(w);
                    if i < col_widths.len() - 1 {
                        format!("{seg}{}", " ".repeat(col_gap))
                    } else {
                        seg
                    }
                })
                .collect();
            lines.push(Line::from(Span::styled(sep, separator_style)));
        }
    }
}

fn render_table_as_records(
    rows: &[Vec<String>],
    lines: &mut Vec<Line<'static>>,
    available_width: usize,
    theme: &Theme,
) {
    let header_style = Style::default()
        .fg(theme.markdown_h1)
        .add_modifier(Modifier::BOLD);
    let key_style = Style::default().fg(theme.markdown_h3);
    let value_style = Style::default().fg(theme.text);
    let separator_style = Style::default().fg(theme.muted);

    let headers: Vec<&str> = rows
        .first()
        .map(|r| r.iter().map(|s| s.as_str()).collect())
        .unwrap_or_default();

    let max_key_width = headers
        .iter()
        .map(|h| UnicodeWidthStr::width(*h))
        .max()
        .unwrap_or(0);

    let value_indent = max_key_width + 3;
    let value_width = available_width.saturating_sub(value_indent).max(10);

    for (row_idx, row) in rows.iter().enumerate().skip(1) {
        let record_label = format!("─── Record {} ", row_idx);
        let fill = "─"
            .repeat(available_width.saturating_sub(UnicodeWidthStr::width(record_label.as_str())));
        lines.push(Line::from(vec![
            Span::styled(record_label, separator_style),
            Span::styled(fill, separator_style),
        ]));

        for (col_idx, cell) in row.iter().enumerate() {
            let key = headers.get(col_idx).copied().unwrap_or("?");
            let key_pad = max_key_width.saturating_sub(UnicodeWidthStr::width(key));

            let wrapped_value = wrap_text(cell, value_width);
            if let Some(first_line) = wrapped_value.first() {
                lines.push(Line::from(vec![
                    Span::styled(format!("{}{}: ", " ".repeat(key_pad), key), key_style),
                    Span::styled(first_line.clone(), value_style),
                ]));
            }
            for extra_line in wrapped_value.iter().skip(1) {
                lines.push(Line::from(vec![
                    Span::styled(" ".repeat(value_indent).to_string(), value_style),
                    Span::styled(extra_line.clone(), value_style),
                ]));
            }
        }
        lines.push(Line::from(""));
    }

    if !headers.is_empty() && rows.len() > 1 {
        let header_line = headers.join(" │ ");
        lines.insert(
            lines.len().saturating_sub(rows.len()), // insert near the top section
            Line::from(Span::styled(
                format!("Columns: {header_line}"),
                header_style,
            )),
        );
    }
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_string()];
    }
    let text_width = UnicodeWidthStr::width(text);
    if text_width <= width {
        return vec![text.to_string()];
    }

    let mut result: Vec<String> = Vec::new();
    let mut current_line = String::new();
    let mut current_width: usize = 0;

    for word in text.split_inclusive(|c: char| c.is_whitespace() || c == '/' || c == '-') {
        let word_width = UnicodeWidthStr::width(word);
        if current_width + word_width <= width || current_line.is_empty() {
            current_line.push_str(word);
            current_width += word_width;
        } else {
            result.push(current_line.trim_end().to_string());
            current_line = word.to_string();
            current_width = word_width;
        }
    }
    if !current_line.is_empty() {
        result.push(current_line.trim_end().to_string());
    }

    if result.is_empty() {
        result.push(String::new());
    }
    result
}

fn flush_line(spans: &mut Vec<Span<'static>>, lines: &mut Vec<Line<'static>>) {
    if !spans.is_empty() {
        lines.push(Line::from(std::mem::take(spans)));
    }
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
