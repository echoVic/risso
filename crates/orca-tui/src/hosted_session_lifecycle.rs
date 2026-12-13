//! Hosted session start, replacement, Goal recovery, preflight, and reaping ownership.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel as mpsc;
use orca_core::config::{HistoryMode, RunConfig};
use orca_runtime::history;
use orca_runtime::runtime_host::{
    HostedOperationKind, RuntimeHostHandle, RuntimeThreadHandle, RuntimeThreadStartRequest,
    ScheduleControl,
};
use orca_runtime::surface::RuntimeSurfaceHostHandle;

use crate::attachment_routing::{AttachmentRouting, rotate_attached_event_sender};
use crate::background_tasks::notify_recovered_background_approvals_for_tui;
use crate::bridge;
use crate::exit_policy::{leaving_alarm_pause_notice, pending_alarm_count};
use crate::hosted_goal::{goal_continuation_prompt, send_goal_history_error};
use crate::hosted_runtime::emit_hosted_operation_error;
use crate::hosted_session::{announce_runtime_ready, emit_typed_history_snapshot};
use crate::operation_controller::TuiSurfaceTaskControl;
use crate::prestart_mcp::offer_prestarted_mcp;
use crate::protocol::SessionAttachmentId;
use crate::protocol::TuiEvent;
use crate::surface_actions::{TuiHostActions, TuiSurfaceActions};
use crate::surface_projection::{SessionProjectionPresentation, SurfaceProjectionState};

fn report_workspace_folder(config: &Mutex<RunConfig>, event_tx: &mpsc::Sender<TuiEvent>) {
    let path = crate::workspace_config::syntax_workspace_root(&config.lock().unwrap());
    let _ = event_tx.send(TuiEvent::WorkspaceFolder { path });
}

fn missing_conversation_folder(path: &Path) -> String {
    format!(
        "This conversation's folder no longer exists: {}",
        crate::display_text::path_for_display(path)
    )
}

fn config_for_saved_folder(
    config: &RunConfig,
    cwd: &str,
    control: &TuiSurfaceTaskControl,
) -> Result<RunConfig, String> {
    let folder = Path::new(cwd);
    let launch_project = control.launch_project();
    let launch_folder = control.launch_folder();
    let saved_folder = match folder.canonicalize() {
        Ok(path) => (crate::worktrees::project_folder_of(&path) == launch_project).then_some(path),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            let candidate_project = crate::worktrees::project_folder_of(folder);
            let candidate_project = candidate_project
                .canonicalize()
                .unwrap_or(candidate_project);
            if candidate_project == launch_project {
                return Err(missing_conversation_folder(folder));
            }
            None
        }
        Err(error) => {
            return Err(format!(
                "Could not open this conversation's folder: {} ({error})",
                crate::display_text::path_for_display(folder)
            ));
        }
    };
    let target = saved_folder.as_deref().unwrap_or(launch_folder);
    let caller = crate::workspace_config::syntax_workspace_root(config);
    if caller.canonicalize().ok().as_deref() == Some(target) {
        return Ok(config.clone());
    }
    if saved_folder.is_none() {
        return Ok(orca_runtime::config_for_folder(config, launch_folder)
            .unwrap_or_else(|_| config.clone()));
    }
    orca_runtime::config_for_folder(config, folder).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
            missing_conversation_folder(folder)
        }
        _ => format!(
            "Could not open this conversation's folder: {} ({error})",
            crate::display_text::path_for_display(folder)
        ),
    })
}

fn saved_session_title(mode: &HistoryMode, saved_title: &str, caller_title: &str) -> String {
    match mode {
        HistoryMode::Resume(_) | HistoryMode::ResumeAt { .. } => saved_title.to_string(),
        HistoryMode::Fork(_) | HistoryMode::Record | HistoryMode::Disabled => {
            caller_title.to_string()
        }
    }
}

pub(crate) fn config_for_attachment(
    config: &Mutex<RunConfig>,
    control: &TuiSurfaceTaskControl,
) -> RunConfig {
    let mut next = config.lock().unwrap().clone();
    if let Some(dir) = control.user_config_dir() {
        let mut last_valid = control.last_valid_mcp.lock().unwrap();
        if let Ok(saved) = orca_core::config::user_edit::list_user_mcp_servers_in(dir)
            && saved.invalid.is_empty()
        {
            next.mcp_servers = saved.servers;
            *last_valid = Some(crate::protocol::McpAttachmentConfigs(
                next.mcp_servers.clone(),
            ));
        } else if let Some(saved) = last_valid.as_ref() {
            next.mcp_servers.clone_from(&saved.0);
        }
    }
    next
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ensure_hosted_thread(
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    _preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    title: &str,
    event_tx: &mpsc::Sender<TuiEvent>,
    control: &TuiSurfaceTaskControl,
) -> Result<(), String> {
    if thread.is_none() {
        let mut next_config = config_for_attachment(config, control);
        #[cfg(test)]
        let preloaded = _preloaded.lock().unwrap().clone();
        #[cfg(not(test))]
        let preloaded = None;
        let (title, preloaded) = match &next_config.history_mode {
            HistoryMode::Resume(selector)
            | HistoryMode::ResumeAt { selector, .. }
            | HistoryMode::Fork(selector) => {
                let transcript =
                    match preloaded {
                        Some(transcript) => transcript,
                        None => RuntimeSurfaceHostHandle::load_saved_session(selector).map_err(
                            |error| format!("failed to initialize conversation history: {error}"),
                        )?,
                    };
                next_config = config_for_saved_folder(&next_config, &transcript.meta.cwd, control)?;
                (
                    saved_session_title(&next_config.history_mode, &transcript.meta.title, title),
                    Some(transcript),
                )
            }
            _ => (title.to_owned(), preloaded),
        };
        let mut request = RuntimeThreadStartRequest::new(next_config.clone(), title);
        if let Some(transcript) = preloaded {
            request = request.with_preloaded(transcript);
        }
        let request = offer_prestarted_mcp(request, control, &next_config.mcp_servers);
        let started = host
            .start_thread_with_request(request)
            .map_err(|error| format!("failed to initialize conversation history: {error}"))?;
        // Read the runtime without holding the config or installation locks.
        // Legacy unrecorded threads do not expose a typed settings snapshot.
        if started.session_id().is_some() {
            let snapshot = match TuiSurfaceActions::new(started.typed_surface()).read_snapshot() {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    reap_hosted_thread(started);
                    return Err(format!("failed to read initial runtime settings: {error}"));
                }
            };
            if let Err(error) = orca_runtime::runtime_host::hydrate_run_config_from_surface_settings(
                &mut next_config,
                &snapshot.settings.effective,
            ) {
                reap_hosted_thread(started);
                return Err(format!(
                    "failed to apply initial runtime settings: {error:?}"
                ));
            }
        }
        next_config.startup_approval_mode = None;
        notify_recovered_background_approvals_for_tui(
            &TuiSurfaceActions::new(started.typed_surface()),
            event_tx,
        );
        // It has the MCP servers that started with the TUI, lent, until it
        // is announced as the conversation's (`announce_runtime_ready`).
        control.with_hosted_session_install(&started.clone(), || {
            *config.lock().unwrap() = next_config;
            #[cfg(test)]
            {
                *_preloaded.lock().unwrap() = None;
            }
            *thread = Some(started);
        });
        report_workspace_folder(config, event_tx);
    }
    Ok(())
}

/// What `/new` names a conversation until its first prompt names it.
pub(crate) const NEW_CONVERSATION_TITLE: &str = "New conversation";

pub(crate) fn start_new_hosted_session(
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    pending_workflow_notifications: &bridge::PendingWorkflowNotifications,
    control: &TuiSurfaceTaskControl,
) -> Result<(SurfaceProjectionState, usize), String> {
    ensure_current_session_switchable(thread.as_ref())?;
    let next_config = config_for_attachment(config, control);
    start_new_hosted_session_with_config(
        thread,
        host,
        config,
        next_config,
        preloaded,
        pending_workflow_notifications,
        control,
    )
}

pub(crate) fn start_new_hosted_session_in(
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    pending_workflow_notifications: &bridge::PendingWorkflowNotifications,
    control: &TuiSurfaceTaskControl,
    cwd: &Path,
) -> Result<(SurfaceProjectionState, usize), String> {
    ensure_current_session_switchable(thread.as_ref())?;
    let next_config = orca_runtime::config_for_folder(&config_for_attachment(config, control), cwd)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                missing_conversation_folder(cwd)
            }
            _ => format!(
                "Could not open this conversation's folder: {} ({error})",
                crate::display_text::path_for_display(cwd)
            ),
        })?;
    start_new_hosted_session_with_config(
        thread,
        host,
        config,
        next_config,
        preloaded,
        pending_workflow_notifications,
        control,
    )
}

fn start_new_hosted_session_with_config(
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    mut next_config: RunConfig,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    pending_workflow_notifications: &bridge::PendingWorkflowNotifications,
    control: &TuiSurfaceTaskControl,
) -> Result<(SurfaceProjectionState, usize), String> {
    next_config.history_mode = HistoryMode::Record;
    next_config.prompt.clear();
    next_config.show_session_picker = false;
    let request = offer_prestarted_mcp(
        RuntimeThreadStartRequest::new(next_config.clone(), NEW_CONVERSATION_TITLE),
        control,
        &next_config.mcp_servers,
    );
    let started = host
        .start_thread_with_request(request)
        .map_err(|error| format!("failed to start a new conversation: {error}"))?;
    let (started, projection) = preflight_started_session(started, "start a new conversation")?;

    let stopped_runs = install_hosted_session(
        thread,
        started,
        next_config,
        config,
        preloaded,
        pending_workflow_notifications,
        control,
    )?;
    Ok((projection, stopped_runs))
}

fn ensure_current_session_switchable(current: Option<&RuntimeThreadHandle>) -> Result<(), String> {
    let Some(current) = current else {
        return Ok(());
    };
    let snapshot = TuiSurfaceActions::new(current.typed_surface())
        .read_snapshot()
        .map_err(|error| format!("failed to inspect the current conversation: {error}"))?;
    let has_non_terminal_task = snapshot.tasks.iter().any(|task| {
        !matches!(
            task.status,
            orca_runtime::surface::SurfaceTaskStatus::Stopped
                | orca_runtime::surface::SurfaceTaskStatus::Completed
                | orca_runtime::surface::SurfaceTaskStatus::Failed
                | orca_runtime::surface::SurfaceTaskStatus::Blocked
                | orca_runtime::surface::SurfaceTaskStatus::Cancelled
        )
    });
    let has_non_terminal_workflow = snapshot.workflows.iter().any(|workflow| {
        !matches!(
            workflow.status,
            orca_runtime::surface::SurfaceWorkflowStatus::Stopped
                | orca_runtime::surface::SurfaceWorkflowStatus::Completed
                | orca_runtime::surface::SurfaceWorkflowStatus::Failed
                | orca_runtime::surface::SurfaceWorkflowStatus::Cancelled
        )
    });
    let has_active_goal = snapshot
        .goal
        .as_ref()
        .is_some_and(|goal| matches!(goal.state, orca_runtime::surface::SurfaceGoalState::Active));
    if snapshot.foreground_operation.is_some()
        || !snapshot.queued_operations.is_empty()
        || !snapshot.background_operations.is_empty()
        || has_non_terminal_task
        || has_non_terminal_workflow
        || has_active_goal
    {
        return Err("current conversation has active work".to_string());
    }
    Ok(())
}

pub(crate) fn reap_hosted_thread(thread: RuntimeThreadHandle) {
    let fallback = thread.clone();
    let result = std::thread::Builder::new()
        .name("orca-tui-session-reaper".to_string())
        .spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut delay = Duration::from_millis(10);
            loop {
                if thread.shutdown().is_ok() {
                    return;
                }
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    eprintln!(
                        "risso: runtime session reaper exhausted its 5-second shutdown budget"
                    );
                    return;
                }
                std::thread::sleep(delay.min(remaining));
                delay = delay.saturating_mul(2).min(Duration::from_millis(250));
            }
        });
    if result.is_err() {
        eprintln!("risso: failed to start runtime session reaper; shutting down inline");
        let _ = fallback.shutdown();
    }
}

pub(crate) fn preflight_started_session(
    started: RuntimeThreadHandle,
    operation: &str,
) -> Result<(RuntimeThreadHandle, SurfaceProjectionState), String> {
    let projection = TuiSurfaceActions::new(started.typed_surface())
        .read_snapshot()
        .map(|snapshot| {
            SurfaceProjectionState::from_surface_snapshot(&snapshot)
                .with_local_mcp_configs(&started.mcp_registry())
        })
        .map_err(|error| format!("failed to project conversation before {operation}: {error}"));
    match projection {
        Ok(projection) if projection.session_id.as_deref() == started.session_id() => {
            Ok((started, projection))
        }
        Ok(_) => {
            reap_hosted_thread(started);
            Err(format!(
                "failed to project conversation before {operation}: snapshot identity did not match the runtime handle"
            ))
        }
        Err(error) => {
            reap_hosted_thread(started);
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn install_hosted_session(
    thread: &mut Option<RuntimeThreadHandle>,
    started: RuntimeThreadHandle,
    mut next_config: RunConfig,
    config: &Arc<Mutex<RunConfig>>,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    pending_workflow_notifications: &bridge::PendingWorkflowNotifications,
    control: &TuiSurfaceTaskControl,
) -> Result<usize, String> {
    let snapshot = match TuiSurfaceActions::new(started.typed_surface()).read_snapshot() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            reap_hosted_thread(started);
            return Err(format!("failed to read restored runtime settings: {error}"));
        }
    };
    if let Err(error) = orca_runtime::runtime_host::hydrate_run_config_from_surface_settings(
        &mut next_config,
        &snapshot.settings.effective,
    ) {
        reap_hosted_thread(started);
        return Err(format!(
            "failed to apply restored runtime settings: {error:?}"
        ));
    }
    let stopped_runs = thread
        .as_ref()
        .and_then(|thread| thread.schedule_control(ScheduleControl::Leave).ok())
        .map_or(0, |view| view.live.len());
    let previous = control.with_hosted_session_install(&started.clone(), || {
        let previous = thread.replace(started);
        *config.lock().unwrap() = next_config;
        *preloaded.lock().unwrap() = None;
        pending_workflow_notifications.clear();
        previous
    });
    if let Some(view) = control.view()
        && let Some(runtime_thread) = thread.as_ref()
    {
        view.note_main_thread(runtime_thread);
    }
    if let Some(previous) = previous {
        reap_hosted_thread(previous);
    }
    Ok(stopped_runs)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_forked_hosted_session(
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    pending_workflow_notifications: &bridge::PendingWorkflowNotifications,
    title: Option<String>,
    control: &TuiSurfaceTaskControl,
) -> Result<(HistoryMode, SurfaceProjectionState, usize), String> {
    ensure_current_session_switchable(thread.as_ref())?;
    let source_id = thread
        .as_ref()
        .and_then(RuntimeThreadHandle::session_id)
        .ok_or_else(|| "current conversation is not resumable yet".to_string())?
        .to_string();
    let mode = HistoryMode::Fork(source_id);
    let fork_title = title.unwrap_or_else(|| "Forked conversation".to_string());
    let mut next_config = config_for_attachment(config, control);
    if let Some(cwd) = &next_config.cwd
        && !cwd.is_dir()
    {
        return Err(missing_conversation_folder(cwd));
    }
    next_config.history_mode = mode.clone();
    next_config.prompt.clear();
    next_config.show_session_picker = false;
    let request = offer_prestarted_mcp(
        RuntimeThreadStartRequest::new(next_config.clone(), fork_title.clone()),
        control,
        &next_config.mcp_servers,
    );
    let started = host
        .start_thread_with_request(request)
        .map_err(|error| format!("failed to fork conversation: {error}"))?;
    let (started, projection) = preflight_started_session(started, "fork conversation")?;

    let stopped_runs = install_hosted_session(
        thread,
        started,
        next_config,
        config,
        preloaded,
        pending_workflow_notifications,
        control,
    )?;
    Ok((mode, projection, stopped_runs))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn switch_saved_hosted_session(
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    pending_workflow_notifications: &bridge::PendingWorkflowNotifications,
    mode: HistoryMode,
    title: Option<String>,
    control: &TuiSurfaceTaskControl,
) -> Result<(HistoryMode, SurfaceProjectionState, usize), String> {
    ensure_current_session_switchable(thread.as_ref())?;
    let selector = match &mode {
        HistoryMode::Resume(selector)
        | HistoryMode::ResumeAt { selector, .. }
        | HistoryMode::Fork(selector) => selector,
        HistoryMode::Record | HistoryMode::Disabled => {
            return Err("saved-session switch requires resume or fork mode".to_string());
        }
    };
    let transcript = RuntimeSurfaceHostHandle::load_saved_session(selector)
        .map_err(|error| format!("failed to load saved conversation: {error}"))?;
    let switch_title = title.unwrap_or_else(|| match mode {
        HistoryMode::Resume(_) => transcript.meta.title.clone(),
        HistoryMode::ResumeAt { .. } => transcript.meta.title.clone(),
        HistoryMode::Fork(_) => format!("Fork of {}", transcript.meta.title),
        HistoryMode::Record | HistoryMode::Disabled => unreachable!(),
    });
    let mut next_config = config_for_saved_folder(
        &config_for_attachment(config, control),
        &transcript.meta.cwd,
        control,
    )?;
    next_config.history_mode = mode.clone();
    next_config.prompt.clear();
    next_config.show_session_picker = false;
    let request = offer_prestarted_mcp(
        RuntimeThreadStartRequest::new(next_config.clone(), switch_title)
            .with_preloaded(transcript),
        control,
        &next_config.mcp_servers,
    );
    let started = host
        .start_thread_with_request(request)
        .map_err(|error| format!("failed to switch saved conversation: {error}"))?;
    let (started, projection) = preflight_started_session(started, "switch conversation")?;

    let stopped_runs = install_hosted_session(
        thread,
        started,
        next_config,
        config,
        preloaded,
        pending_workflow_notifications,
        control,
    )?;
    Ok((mode, projection, stopped_runs))
}

pub(crate) fn refresh_saved_session_picker(event_tx: &mpsc::Sender<TuiEvent>, notice: String) {
    match RuntimeSurfaceHostHandle::list_saved_session_page(
        0,
        crate::session_picker_actions::SESSION_PICKER_PAGE_SIZE,
        None,
    ) {
        Ok(page) => {
            let _ = event_tx.send(TuiEvent::SavedSessionsUpdated {
                sessions: page.sessions,
                next_offset: page.next_offset,
                backfill_complete: page.backfill_complete,
                notice,
            });
        }
        Err(error) => {
            let _ = event_tx.send(TuiEvent::OperationRejected(format!(
                "saved conversation changed, but the list could not be refreshed: {error}"
            )));
        }
    }
}

pub(crate) enum HostedSessionAction {
    New,
    NewIn { cwd: std::path::PathBuf },
    ForkCurrent { title: Option<String> },
    RenameCurrent { title: String },
    ResumeSaved { session_id: String },
    ForkSaved { session_id: String },
    RenameSaved { session_id: String, title: String },
    ArchiveSaved { session_id: String },
    UnarchiveSaved { session_id: String },
    DeleteSaved { session_id: String },
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_hosted_session_action(
    action: HostedSessionAction,
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    pending_workflow_notifications: &bridge::PendingWorkflowNotifications,
    root_event_tx: &mpsc::Sender<TuiEvent>,
    event_tx: &mut mpsc::Sender<TuiEvent>,
    session_attachment: &mut SessionAttachmentId,
    attachment_routing: &Arc<Mutex<AttachmentRouting>>,
    control: &TuiSurfaceTaskControl,
) {
    let leaving_notice = if matches!(
        action,
        HostedSessionAction::New
            | HostedSessionAction::NewIn { .. }
            | HostedSessionAction::ForkCurrent { .. }
            | HostedSessionAction::ResumeSaved { .. }
            | HostedSessionAction::ForkSaved { .. }
    ) {
        leaving_alarm_pause_notice(pending_alarm_count(thread.as_ref()))
    } else {
        None
    };
    let announce_leaving = |event_tx: &mpsc::Sender<TuiEvent>, stopped_runs| {
        if let Some(notice) = leaving_notice {
            let _ = event_tx.send(TuiEvent::Notice(notice));
        }
        let notice = match stopped_runs {
            0 => return,
            1 => "Stopped 1 run of a recurring task.".into(),
            count => format!("Stopped {count} runs of recurring tasks."),
        };
        let _ = event_tx.send(TuiEvent::Notice(notice));
    };
    match action {
        HostedSessionAction::New | HostedSessionAction::NewIn { .. } => {
            let result = match action {
                HostedSessionAction::New => start_new_hosted_session(
                    thread,
                    host,
                    config,
                    preloaded,
                    pending_workflow_notifications,
                    control,
                ),
                HostedSessionAction::NewIn { cwd } => start_new_hosted_session_in(
                    thread,
                    host,
                    config,
                    preloaded,
                    pending_workflow_notifications,
                    control,
                    &cwd,
                ),
                _ => unreachable!(),
            };
            match result {
                Ok((projection, stopped_runs)) => {
                    rotate_attached_event_sender(
                        root_event_tx,
                        session_attachment,
                        event_tx,
                        Some(attachment_routing),
                    );
                    let _ = event_tx.send(TuiEvent::SessionProjectionReset(Box::new(projection)));
                    report_workspace_folder(config, event_tx);
                    announce_runtime_ready(
                        thread.as_ref().expect("new hosted thread"),
                        event_tx,
                        control,
                    );
                    let _ = event_tx.send(TuiEvent::NewSessionStarted);
                    announce_leaving(event_tx, stopped_runs);
                }
                Err(error) => {
                    let _ = event_tx.send(TuiEvent::OperationRejected(error));
                }
            }
        }
        HostedSessionAction::ForkCurrent { title } => match start_forked_hosted_session(
            thread,
            host,
            config,
            preloaded,
            pending_workflow_notifications,
            title,
            control,
        ) {
            Ok((mode, projection, stopped_runs)) => {
                rotate_attached_event_sender(
                    root_event_tx,
                    session_attachment,
                    event_tx,
                    Some(attachment_routing),
                );
                let _ = event_tx.send(TuiEvent::SessionProjectionReset(Box::new(projection)));
                report_workspace_folder(config, event_tx);
                if let Some(runtime_thread) = thread.as_ref() {
                    if let Err(error) = emit_typed_history_snapshot(
                        runtime_thread,
                        &mode,
                        Some(SessionProjectionPresentation::Forked),
                        event_tx,
                    ) {
                        let _ = event_tx.send(TuiEvent::OperationRejected(format!(
                            "failed to project forked conversation: {error}"
                        )));
                    } else {
                        announce_leaving(event_tx, stopped_runs);
                    }
                    announce_runtime_ready(runtime_thread, event_tx, control);
                }
            }
            Err(error) => {
                let _ = event_tx.send(TuiEvent::OperationRejected(error));
            }
        },
        HostedSessionAction::RenameCurrent { title } => {
            let Some(session_id) = thread
                .as_ref()
                .and_then(RuntimeThreadHandle::session_id)
                .map(str::to_string)
            else {
                let _ = event_tx.send(TuiEvent::OperationRejected(
                    "current conversation is not resumable yet".to_string(),
                ));
                return;
            };
            let rename_result = thread
                .as_ref()
                .map(|runtime_thread| {
                    TuiSurfaceActions::new(runtime_thread.typed_surface())
                        .rename_current_session(&session_id, &title)
                })
                .unwrap_or_else(|| {
                    Err(std::io::Error::other(
                        "current conversation surface is unavailable",
                    ))
                });
            match rename_result {
                Ok(projection) => {
                    let _ = event_tx.send(TuiEvent::SurfaceProjectionSynced(Box::new(projection)));
                }
                Err(error) => {
                    let _ = event_tx.send(TuiEvent::OperationRejected(format!(
                        "failed to rename conversation: {error}"
                    )));
                }
            }
        }
        HostedSessionAction::ResumeSaved { session_id } => {
            match switch_saved_hosted_session(
                thread,
                host,
                config,
                preloaded,
                pending_workflow_notifications,
                HistoryMode::Resume(session_id),
                None,
                control,
            ) {
                Ok((mode, projection, stopped_runs)) => {
                    rotate_attached_event_sender(
                        root_event_tx,
                        session_attachment,
                        event_tx,
                        Some(attachment_routing),
                    );
                    if let Some(runtime_thread) = thread.as_ref() {
                        let _ =
                            event_tx.send(TuiEvent::SessionProjectionReset(Box::new(projection)));
                        report_workspace_folder(config, event_tx);
                        if let Err(error) =
                            emit_typed_history_snapshot(runtime_thread, &mode, None, event_tx)
                        {
                            let _ = event_tx.send(TuiEvent::OperationRejected(format!(
                                "failed to project resumed conversation: {error}"
                            )));
                        } else {
                            announce_leaving(event_tx, stopped_runs);
                        }
                        // Binding the observer can start an overdue alarm's wake.
                        announce_runtime_ready(runtime_thread, event_tx, control);
                    }
                }
                Err(error) => {
                    let _ = event_tx.send(TuiEvent::OperationRejected(error));
                }
            }
        }
        HostedSessionAction::ForkSaved { session_id } => {
            match switch_saved_hosted_session(
                thread,
                host,
                config,
                preloaded,
                pending_workflow_notifications,
                HistoryMode::Fork(session_id),
                None,
                control,
            ) {
                Ok((mode, projection, stopped_runs)) => {
                    rotate_attached_event_sender(
                        root_event_tx,
                        session_attachment,
                        event_tx,
                        Some(attachment_routing),
                    );
                    if let Some(runtime_thread) = thread.as_ref() {
                        let _ =
                            event_tx.send(TuiEvent::SessionProjectionReset(Box::new(projection)));
                        report_workspace_folder(config, event_tx);
                        if let Err(error) = emit_typed_history_snapshot(
                            runtime_thread,
                            &mode,
                            Some(SessionProjectionPresentation::Forked),
                            event_tx,
                        ) {
                            let _ = event_tx.send(TuiEvent::OperationRejected(format!(
                                "failed to project forked conversation: {error}"
                            )));
                        } else {
                            announce_leaving(event_tx, stopped_runs);
                        }
                        announce_runtime_ready(runtime_thread, event_tx, control);
                    }
                }
                Err(error) => {
                    let _ = event_tx.send(TuiEvent::OperationRejected(error));
                }
            }
        }
        HostedSessionAction::RenameSaved { session_id, title } => {
            match TuiHostActions::rename_saved_session(&session_id, &title) {
                Ok(()) => refresh_saved_session_picker(
                    root_event_tx,
                    format!("Renamed conversation to {title}."),
                ),
                Err(error) => {
                    let _ = root_event_tx.send(TuiEvent::SavedSessionActionFailed(format!(
                        "failed to rename conversation: {error}"
                    )));
                }
            }
        }
        HostedSessionAction::ArchiveSaved { session_id } => {
            if thread
                .as_ref()
                .and_then(RuntimeThreadHandle::session_id)
                .is_some_and(|current| current == session_id)
            {
                let _ = root_event_tx.send(TuiEvent::SavedSessionActionFailed(
                    "cannot archive the current conversation".to_string(),
                ));
                return;
            }
            match TuiHostActions::archive_saved_session(&session_id) {
                Ok(()) => refresh_saved_session_picker(
                    root_event_tx,
                    "Archived saved conversation.".to_string(),
                ),
                Err(error) => {
                    let _ = root_event_tx.send(TuiEvent::SavedSessionActionFailed(format!(
                        "failed to archive conversation: {error}"
                    )));
                }
            }
        }
        HostedSessionAction::UnarchiveSaved { session_id } => {
            match RuntimeSurfaceHostHandle::unarchive_saved_session(&session_id) {
                Ok(_) => refresh_saved_session_picker(
                    root_event_tx,
                    "Unarchived saved conversation.".into(),
                ),
                Err(error) => {
                    let _ = root_event_tx.send(TuiEvent::SavedSessionActionFailed(format!(
                        "failed to unarchive conversation: {error}"
                    )));
                }
            }
        }
        HostedSessionAction::DeleteSaved { session_id } => {
            if thread
                .as_ref()
                .and_then(RuntimeThreadHandle::session_id)
                .is_some_and(|current| current == session_id)
            {
                let _ = root_event_tx.send(TuiEvent::SavedSessionActionFailed(
                    "cannot delete the current conversation".to_string(),
                ));
                return;
            }
            match TuiHostActions::delete_saved_session(&session_id) {
                Ok(()) => refresh_saved_session_picker(
                    root_event_tx,
                    "Deleted saved conversation.".to_string(),
                ),
                Err(error) => {
                    let _ = root_event_tx.send(TuiEvent::SavedSessionActionFailed(format!(
                        "failed to delete conversation: {error}"
                    )));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resume_latest_active_goal_hosted(
    thread: &mut Option<RuntimeThreadHandle>,
    host: &RuntimeHostHandle,
    config: &Arc<Mutex<RunConfig>>,
    preloaded: &Arc<Mutex<Option<history::SessionTranscript>>>,
    event_tx: &mpsc::Sender<TuiEvent>,
    control: &TuiSurfaceTaskControl,
    pending_workflow_notifications: &bridge::PendingWorkflowNotifications,
) {
    if matches!(config.lock().unwrap().history_mode, HistoryMode::Disabled) {
        send_goal_history_error(event_tx);
        return;
    }
    let goal = match RuntimeSurfaceHostHandle::latest_active_saved_goal() {
        Ok(Some(goal)) => goal,
        Ok(None) => {
            let _ = event_tx.send(TuiEvent::GoalStatus(None));
            return;
        }
        Err(error) => {
            let _ = event_tx.send(TuiEvent::Error(format!("failed to read goals: {error}")));
            return;
        }
    };
    let transcript = match RuntimeSurfaceHostHandle::load_saved_session(&goal.session_id) {
        Ok(transcript) => transcript,
        Err(error) => {
            let _ = event_tx.send(TuiEvent::Error(format!(
                "failed to load goal session {}: {error}",
                goal.session_id
            )));
            return;
        }
    };
    let mut cfg = match config_for_saved_folder(
        &config_for_attachment(config, control),
        &transcript.meta.cwd,
        control,
    ) {
        Ok(config) => config,
        Err(error) => {
            let _ = event_tx.send(TuiEvent::Error(error));
            return;
        }
    };
    cfg.history_mode = HistoryMode::Resume(goal.session_id.clone());
    let request = offer_prestarted_mcp(
        RuntimeThreadStartRequest::new(cfg.clone(), &goal.objective).with_preloaded(transcript),
        control,
        &cfg.mcp_servers,
    );
    let resumed = match host.start_thread_with_request(request) {
        Ok(thread) => thread,
        Err(error) => {
            let _ = event_tx.send(TuiEvent::Error(format!(
                "failed to initialize resumed goal session: {error}"
            )));
            return;
        }
    };
    let resumed_actions = TuiSurfaceActions::new(resumed.typed_surface());
    let active_goal = match resumed_actions.goal(&goal.session_id) {
        Ok(Some(goal)) => goal,
        Ok(None) => {
            let _ = event_tx.send(TuiEvent::Error(
                "goal disappeared while restoring its session".to_string(),
            ));
            let _ = resumed.shutdown();
            return;
        }
        Err(error) => {
            let _ = event_tx.send(TuiEvent::Error(format!(
                "failed to project goal in restored session: {error}"
            )));
            let _ = resumed.shutdown();
            return;
        }
    };
    notify_recovered_background_approvals_for_tui(
        &TuiSurfaceActions::new(resumed.typed_surface()),
        event_tx,
    );
    if let Err(error) = install_hosted_session(
        thread,
        resumed,
        cfg,
        config,
        preloaded,
        pending_workflow_notifications,
        control,
    ) {
        let _ = event_tx.send(TuiEvent::Error(error));
        return;
    }
    report_workspace_folder(config, event_tx);
    // This thread is not announced (`announce_runtime_ready`), which would
    // hand it the MCP servers that started with the TUI: it takes them here.
    control.hand_over_prestart_mcp(thread.as_ref().expect("restored goal thread"));
    if let Some(runtime_thread) = thread.as_ref() {
        let actions = TuiSurfaceActions::new(runtime_thread.typed_surface());
        if let Err(error) = actions.resume_goal_and_run_with_started(
            goal_continuation_prompt(&active_goal.objective, 1),
            control,
            event_tx,
            || {
                let _ = event_tx.send(TuiEvent::Notice(
                    "Resumed latest active goal in a restored session.".to_string(),
                ));
            },
        ) {
            emit_hosted_operation_error(event_tx, error, &HostedOperationKind::GoalRun);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crossbeam_channel as mpsc;
    use orca_core::config::HistoryMode;

    use super::*;

    #[test]
    fn a_conversation_from_another_project_resumes_where_it_did_before() {
        let launch = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(launch.path().to_path_buf());
        let control = TuiSurfaceTaskControl::for_folder_for_test(launch.path());
        let prepared = config_for_saved_folder(&config, other.path().to_str().unwrap(), &control)
            .expect("other-project resume remains allowed");
        assert_eq!(prepared.cwd, config.cwd);
    }

    #[test]
    fn a_moved_projects_conversation_still_resumes() {
        let launch = tempfile::tempdir().unwrap();
        let moved = launch.path().join("moved-project/removed");
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(launch.path().to_path_buf());
        let control = TuiSurfaceTaskControl::for_folder_for_test(launch.path());
        let prepared = config_for_saved_folder(&config, moved.to_str().unwrap(), &control)
            .expect("moved project resume remains allowed");
        assert_eq!(prepared.cwd, config.cwd);
    }

    #[test]
    fn continue_with_another_projects_latest_conversation_stays_in_the_launch_folder() {
        let launch = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(launch.path().to_path_buf());
        let control = TuiSurfaceTaskControl::for_folder_for_test(launch.path());
        let prepared = config_for_saved_folder(&config, other.path().to_str().unwrap(), &control)
            .expect("continue remains in the launch folder");
        assert_eq!(prepared.cwd, config.cwd);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn another_projects_conversation_keeps_the_callers_spelling() {
        #[cfg(unix)]
        use std::os::unix::fs::symlink;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_dir as symlink;

        let root = tempfile::tempdir().unwrap();
        let launch = root.path().join("launch");
        let alias = launch.join("alias");
        let other = root.path().join("other");
        std::fs::create_dir(&launch).unwrap();
        std::fs::create_dir(&other).unwrap();
        if let Err(error) = symlink(&launch, &alias) {
            if cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied {
                return;
            }
            panic!("could not create launch folder symlink: {error}");
        }

        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(alias);
        config.runtime_workspace_roots = Some(vec![launch.clone()]);
        let control = TuiSurfaceTaskControl::for_folder_for_test(&launch);
        let prepared = config_for_saved_folder(&config, other.to_str().unwrap(), &control).unwrap();
        assert_eq!(prepared.cwd, config.cwd);
        assert_eq!(
            prepared.runtime_workspace_roots,
            config.runtime_workspace_roots
        );
    }

    #[test]
    fn a_worktree_conversation_resumes_in_its_worktree() {
        let root = tempfile::tempdir().unwrap();
        let launch = root.path().join("project");
        let worktree = root.path().join("project/.orca/worktrees/wt-test");
        std::fs::create_dir_all(&worktree).unwrap();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(launch.clone());
        let control = TuiSurfaceTaskControl::for_folder_for_test(&launch);
        let prepared = config_for_saved_folder(&config, worktree.to_str().unwrap(), &control)
            .expect("same-project worktree resumes");
        assert_eq!(prepared.cwd, Some(worktree.canonicalize().unwrap()));
    }

    #[test]
    fn another_projects_conversation_starts_in_the_launch_folder_after_a_worktree_conversation() {
        let root = tempfile::tempdir().unwrap();
        let launch = root.path().join("project");
        let worktree = launch.join(".orca/worktrees/wt-test");
        let other = root.path().join("other");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(launch.clone());
        let control = TuiSurfaceTaskControl::for_folder_for_test(&launch);
        let worktree_config =
            config_for_saved_folder(&config, worktree.to_str().unwrap(), &control).unwrap();
        let other_config =
            config_for_saved_folder(&worktree_config, other.to_str().unwrap(), &control).unwrap();
        assert_eq!(other_config.cwd, Some(launch.canonicalize().unwrap()));
    }

    #[test]
    fn the_launch_folder_stays_put_after_the_caller_moves_into_a_worktree() {
        let root = tempfile::tempdir().unwrap();
        let launch = root.path().join("project");
        let worktree = launch.join(".orca/worktrees/wt-test");
        let other = root.path().join("other");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::create_dir(&other).unwrap();
        let control = TuiSurfaceTaskControl::for_folder_for_test(&launch);

        let mut caller = crate::test_support::test_run_config();
        caller.cwd = Some(worktree);
        let prepared = config_for_saved_folder(&caller, other.to_str().unwrap(), &control).unwrap();
        assert_eq!(prepared.cwd, Some(launch.canonicalize().unwrap()));
    }

    #[test]
    fn a_removed_worktree_conversation_is_refused_at_launch_with_the_folder_message() {
        let root = tempfile::tempdir().unwrap();
        let launch = root.path().join("project");
        std::fs::create_dir_all(&launch).unwrap();
        let missing = launch.join(".orca/worktrees/removed");
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(launch.clone());
        let control = TuiSurfaceTaskControl::for_folder_for_test(&launch);
        let error = config_for_saved_folder(&config, missing.to_str().unwrap(), &control)
            .expect_err("missing same-project worktree");
        assert_eq!(error, missing_conversation_folder(&missing));
    }

    #[test]
    fn a_launch_fork_keeps_its_own_title() {
        let launch = tempfile::tempdir().unwrap();
        let mut config = crate::test_support::test_run_config();
        config.cwd = Some(launch.path().to_path_buf());
        let transcript = history::create_meta(launch.path(), "mock", None, "source title");
        let title = saved_session_title(
            &HistoryMode::Fork(transcript.session_id),
            &transcript.title,
            "launch title",
        );
        assert_eq!(title, "launch title");
    }

    #[test]
    fn no_current_session_is_switchable() {
        assert!(super::ensure_current_session_switchable(None).is_ok());
    }

    #[test]
    fn new_session_install_waits_for_full_access_publication() {
        let _home = crate::test_support::isolate_orca_home();
        let mut run_config = crate::test_support::test_run_config();
        run_config.history_mode = HistoryMode::Record;
        let config = Arc::new(Mutex::new(run_config.clone()));
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let old = host
            .start_thread(run_config.clone(), "old session")
            .unwrap();
        let started = host
            .start_thread(run_config.clone(), "new session")
            .unwrap();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        control.bind_hosted_settings_config(config.clone());
        let (event_tx, event_rx) = mpsc::bounded(0);
        control.bind_prompt_queue_runtime(old.clone(), &event_tx);
        let first = {
            let control = control.clone();
            let old = old.clone();
            let config = config.clone();
            std::thread::spawn(move || {
                control.apply_ordered_settings(
                    Some(&old),
                    &config,
                    &event_tx,
                    vec![orca_runtime::surface::RuntimeSettingsPatch::EnableFullAccess],
                    None,
                )
            })
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while config.lock().unwrap().approval_mode
            != orca_core::approval_types::ApprovalMode::FullAuto
        {
            assert!(std::time::Instant::now() < deadline, "Full Access commit");
            std::thread::yield_now();
        }
        let (installing_tx, installing_rx) = mpsc::bounded(1);
        let install = {
            let config = config.clone();
            let control = control.clone();
            std::thread::spawn(move || {
                let mut thread = Some(old);
                installing_tx.send(()).unwrap();
                super::install_hosted_session(
                    &mut thread,
                    started,
                    run_config,
                    &config,
                    &Arc::new(Mutex::new(None)),
                    &crate::bridge::PendingWorkflowNotifications::new(),
                    &control,
                )
                .unwrap();
                thread.unwrap()
            })
        };
        installing_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(150);
        let mut installed_before_publication = false;
        while std::time::Instant::now() < deadline {
            installed_before_publication |= config.lock().unwrap().approval_mode
                != orca_core::approval_types::ApprovalMode::FullAuto;
            std::thread::yield_now();
        }
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            TuiEvent::SettingsUpdated { .. }
        ));
        assert!(first.join().unwrap());
        let new = install.join().unwrap();
        let final_mode = config.lock().unwrap().approval_mode;
        new.shutdown().unwrap();
        runtime.shutdown().unwrap();
        assert!(
            !installed_before_publication,
            "new session replaced config during old Full Access publication"
        );
        assert_eq!(final_mode, orca_core::approval_types::ApprovalMode::Suggest);
    }

    #[test]
    fn full_access_for_replaced_session_cannot_write_new_session_config() {
        let _home = crate::test_support::isolate_orca_home();
        let mut run_config = crate::test_support::test_run_config();
        run_config.history_mode = HistoryMode::Record;
        let config = Arc::new(Mutex::new(run_config.clone()));
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let old = host
            .start_thread(run_config.clone(), "old session")
            .unwrap();
        let started = host
            .start_thread(run_config.clone(), "new session")
            .unwrap();
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let (event_tx, event_rx) = mpsc::unbounded();
        control.bind_hosted_settings_config(config.clone());
        control.bind_prompt_queue_runtime(old.clone(), &event_tx);
        let mut thread = Some(old.clone());
        let preloaded = Arc::new(Mutex::new(None));
        let pending = crate::bridge::PendingWorkflowNotifications::new();

        super::install_hosted_session(
            &mut thread,
            started,
            run_config,
            &config,
            &preloaded,
            &pending,
            &control,
        )
        .unwrap();
        // This is the dispatcher's captured old target, before the new
        // attachment is announced. It must not mirror into the new config.
        let applied = control.apply_ordered_settings(
            Some(&old),
            &config,
            &event_tx,
            vec![orca_runtime::surface::RuntimeSettingsPatch::EnableFullAccess],
            None,
        );
        let mode = config.lock().unwrap().approval_mode;
        let events = event_rx.try_iter().collect::<Vec<_>>();
        let settings_events = events
            .iter()
            .filter(|event| matches!(event, TuiEvent::SettingsUpdated { .. }))
            .count();
        thread.unwrap().shutdown().unwrap();
        runtime.shutdown().unwrap();
        assert!(
            !applied,
            "old Full Access request was applied after replacement"
        );
        assert_eq!(mode, orca_core::approval_types::ApprovalMode::Suggest);
        assert_eq!(settings_events, 0);
        assert!(matches!(
            events.as_slice(),
            [TuiEvent::Error(message)] if message == "settings target is no longer in view"
        ));
    }

    #[test]
    fn latest_goal_recovery_rejects_disabled_history_without_starting_thread() {
        let mut run_config = crate::test_support::test_run_config();
        run_config.history_mode = HistoryMode::Disabled;
        let config = Arc::new(Mutex::new(run_config));
        let preloaded = Arc::new(Mutex::new(None));
        let (event_tx, event_rx) = mpsc::unbounded();
        let control = crate::operation_controller::TuiSurfaceTaskControl::isolated_for_test();
        let pending = crate::bridge::PendingWorkflowNotifications::new();
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().expect("runtime host");
        let host = runtime.handle();
        runtime.shutdown().expect("runtime host shutdown");
        let mut thread = None;

        super::resume_latest_active_goal_hosted(
            &mut thread,
            &host,
            &config,
            &preloaded,
            &event_tx,
            &control,
            &pending,
        );

        assert!(matches!(
            event_rx.try_recv(),
            Ok(TuiEvent::Error(message))
                if message == crate::hosted_goal::goal_history_error_message()
        ));
        assert!(thread.is_none());
        assert!(preloaded.lock().expect("preloaded state").is_none());
    }

    #[test]
    fn rename_current_without_thread_uses_focused_session_action_owner() {
        let mut run_config = crate::test_support::test_run_config();
        run_config.history_mode = HistoryMode::Record;
        let config = Arc::new(Mutex::new(run_config));
        let preloaded = Arc::new(Mutex::new(None));
        let pending = crate::bridge::PendingWorkflowNotifications::new();
        let (root_event_tx, event_rx) = mpsc::unbounded();
        let mut event_tx = root_event_tx.clone();
        let mut attachment = crate::protocol::SessionAttachmentId::new(1);
        let initial_attachment = attachment;
        let routing = Arc::new(Mutex::new(
            crate::attachment_routing::AttachmentRouting::new(attachment),
        ));
        let control = TuiSurfaceTaskControl::isolated_for_test();
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().expect("runtime host");
        let host = runtime.handle();
        runtime.shutdown().expect("runtime host shutdown");
        let mut thread = None;

        handle_hosted_session_action(
            HostedSessionAction::RenameCurrent {
                title: "renamed".to_string(),
            },
            &mut thread,
            &host,
            &config,
            &preloaded,
            &pending,
            &root_event_tx,
            &mut event_tx,
            &mut attachment,
            &routing,
            &control,
        );

        assert!(matches!(
            event_rx.try_recv(),
            Ok(TuiEvent::OperationRejected(message))
                if message == "current conversation is not resumable yet"
        ));
        assert!(thread.is_none());
        assert_eq!(attachment, initial_attachment);
        assert!(matches!(
            config.lock().expect("config").history_mode,
            HistoryMode::Record
        ));
        assert!(preloaded.lock().expect("preloaded state").is_none());
    }

    #[test]
    fn destructive_saved_actions_reject_the_current_recorded_session_on_root() {
        let _home = crate::test_support::isolate_orca_home();
        let mut run_config = crate::test_support::test_run_config();
        run_config.history_mode = HistoryMode::Record;
        run_config.show_session_picker = true;
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().expect("runtime host");
        let host = runtime.handle();
        let current = host
            .start_thread(run_config.clone(), "protected conversation")
            .expect("recorded runtime thread");
        let session_id = current
            .session_id()
            .expect("recorded session id")
            .to_string();
        let thread_id = current.thread_id().to_string();
        let transcript = RuntimeSurfaceHostHandle::load_saved_session(&session_id)
            .expect("current transcript is loadable before action");
        let config = Arc::new(Mutex::new(run_config));
        let preloaded = Arc::new(Mutex::new(Some(transcript)));
        let pending = crate::bridge::PendingWorkflowNotifications::new();
        let (root_event_tx, root_event_rx) = mpsc::unbounded();
        let (attached_event_tx, attached_event_rx) = mpsc::unbounded();
        let mut event_tx = attached_event_tx;
        let mut attachment = crate::protocol::SessionAttachmentId::new(7);
        let initial_attachment = attachment;
        let routing = Arc::new(Mutex::new(
            crate::attachment_routing::AttachmentRouting::new(attachment),
        ));
        let mut thread = Some(current);
        let control = TuiSurfaceTaskControl::isolated_for_test();

        for (action, expected) in [
            (
                HostedSessionAction::ArchiveSaved {
                    session_id: session_id.clone(),
                },
                "cannot archive the current conversation",
            ),
            (
                HostedSessionAction::DeleteSaved {
                    session_id: session_id.clone(),
                },
                "cannot delete the current conversation",
            ),
        ] {
            handle_hosted_session_action(
                action,
                &mut thread,
                &host,
                &config,
                &preloaded,
                &pending,
                &root_event_tx,
                &mut event_tx,
                &mut attachment,
                &routing,
                &control,
            );

            assert!(matches!(
                root_event_rx.try_recv(),
                Ok(TuiEvent::SavedSessionActionFailed(message)) if message == expected
            ));
            assert!(root_event_rx.try_recv().is_err());
            assert!(attached_event_rx.try_recv().is_err());
            assert_eq!(
                thread.as_ref().map(RuntimeThreadHandle::thread_id),
                Some(thread_id.as_str())
            );
            assert_eq!(attachment, initial_attachment);
            assert!(matches!(
                config.lock().expect("config").history_mode,
                HistoryMode::Record
            ));
            assert!(config.lock().expect("config").show_session_picker);
            assert_eq!(
                preloaded
                    .lock()
                    .expect("preloaded state")
                    .as_ref()
                    .map(|saved| saved.meta.session_id.as_str()),
                Some(session_id.as_str())
            );
            assert_eq!(
                RuntimeSurfaceHostHandle::load_saved_session(&session_id)
                    .expect("current transcript remains loadable")
                    .meta
                    .session_id,
                session_id
            );
            let saved = RuntimeSurfaceHostHandle::list_saved_sessions(100)
                .expect("saved session list remains readable")
                .into_iter()
                .find(|saved| saved.session_id == session_id)
                .expect("current session remains in the active list");
            assert!(!saved.archived);
        }

        thread
            .take()
            .expect("current thread")
            .shutdown()
            .expect("current thread shutdown");
        runtime.shutdown().expect("runtime host shutdown");
    }

    #[test]
    fn new_session_in_starts_the_thread_in_that_folder() {
        let _home = crate::test_support::isolate_orca_home();
        let root = tempfile::tempdir().unwrap();
        let launch = root.path().join("project");
        let worktree = launch.join(".risso/worktrees/wt-target");
        std::fs::create_dir_all(&worktree).unwrap();
        let mut run_config = crate::test_support::test_run_config();
        run_config.cwd = Some(launch.clone());
        run_config.history_mode = HistoryMode::Record;
        let config = Arc::new(Mutex::new(run_config));
        let preloaded = Arc::new(Mutex::new(None));
        let pending = crate::bridge::PendingWorkflowNotifications::new();
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let mut thread = None;
        let control = TuiSurfaceTaskControl::for_folder_for_test(&launch);

        let (_projection, stopped) = start_new_hosted_session_in(
            &mut thread,
            &host,
            &config,
            &preloaded,
            &pending,
            &control,
            &worktree,
        )
        .expect("start_new_hosted_session_in succeeds");
        assert_eq!(stopped, 0);

        let canonical_worktree = worktree.canonicalize().unwrap();
        let current_cfg = config.lock().unwrap().clone();
        assert_eq!(
            current_cfg.cwd.as_deref(),
            Some(canonical_worktree.as_path())
        );
        assert_eq!(
            current_cfg.tools.workspace_read_root.as_deref(),
            Some(canonical_worktree.as_path())
        );
        let active = thread.take().expect("installed thread");
        let snapshot = TuiSurfaceActions::new(active.typed_surface())
            .read_snapshot()
            .unwrap();
        assert_eq!(
            snapshot.settings.effective.cwd.as_path(),
            canonical_worktree.as_path()
        );
        active.shutdown().unwrap();
        runtime.shutdown().unwrap();
    }

    #[test]
    fn new_session_in_is_refused_while_work_is_active() {
        let _home = crate::test_support::isolate_orca_home();
        let root = tempfile::tempdir().unwrap();
        let launch = root.path().join("project");
        let other = root.path().join("other");
        std::fs::create_dir_all(&launch).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let mut run_config = crate::test_support::test_run_config();
        run_config.cwd = Some(launch.clone());
        run_config.history_mode = HistoryMode::Record;
        let config = Arc::new(Mutex::new(run_config.clone()));
        let preloaded = Arc::new(Mutex::new(None));
        let pending = crate::bridge::PendingWorkflowNotifications::new();
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let active = host
            .start_thread(run_config.clone(), "busy session")
            .unwrap();
        let thread_id = active.thread_id().to_string();
        let control = TuiSurfaceTaskControl::for_folder_for_test(&launch);
        let (event_tx, _event_rx) = mpsc::unbounded();
        let run_thread = active.typed_surface();
        let run_control = control.clone();
        let worker = std::thread::spawn(move || {
            crate::surface_client::run(
                &run_thread,
                orca_runtime::runtime_host::HostedTurnRequest::new("mock_stream_delay_ms 5000"),
                run_config,
                &run_control,
                &event_tx,
            )
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while TuiSurfaceActions::new(active.typed_surface())
            .read_snapshot()
            .expect("snapshot")
            .foreground_operation
            .is_none()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "active turn did not publish foreground_operation in time"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut thread = Some(active);

        let error = start_new_hosted_session_in(
            &mut thread,
            &host,
            &config,
            &preloaded,
            &pending,
            &control,
            &other,
        )
        .expect_err("active work must refuse NewSessionIn");
        assert_eq!(error, "current conversation has active work");
        assert_eq!(
            thread.as_ref().map(RuntimeThreadHandle::thread_id),
            Some(thread_id.as_str())
        );
        assert_eq!(
            config.lock().unwrap().cwd.as_deref(),
            Some(launch.as_path())
        );

        let _ = control.interrupt_current();
        let _ = worker.join();
        thread.take().unwrap().shutdown().unwrap();
        runtime.shutdown().unwrap();
    }

    #[test]
    fn new_session_in_a_missing_folder_is_refused() {
        let _home = crate::test_support::isolate_orca_home();
        let root = tempfile::tempdir().unwrap();
        let launch = root.path().join("project");
        let missing = root.path().join("missing-worktree");
        std::fs::create_dir_all(&launch).unwrap();
        let mut run_config = crate::test_support::test_run_config();
        run_config.cwd = Some(launch.clone());
        run_config.history_mode = HistoryMode::Record;
        let config = Arc::new(Mutex::new(run_config.clone()));
        let preloaded = Arc::new(Mutex::new(None));
        let pending = crate::bridge::PendingWorkflowNotifications::new();
        let runtime = orca_runtime::runtime_host::RuntimeHost::start().unwrap();
        let host = runtime.handle();
        let active = host.start_thread(run_config, "idle session").unwrap();
        let thread_id = active.thread_id().to_string();
        let control = TuiSurfaceTaskControl::for_folder_for_test(&launch);
        let mut thread = Some(active);

        let error = start_new_hosted_session_in(
            &mut thread,
            &host,
            &config,
            &preloaded,
            &pending,
            &control,
            &missing,
        )
        .expect_err("missing folder must refuse NewSessionIn");
        assert_eq!(error, super::missing_conversation_folder(&missing));
        assert_eq!(
            thread.as_ref().map(RuntimeThreadHandle::thread_id),
            Some(thread_id.as_str())
        );
        assert_eq!(
            config.lock().unwrap().cwd.as_deref(),
            Some(launch.as_path())
        );

        thread.take().unwrap().shutdown().unwrap();
        runtime.shutdown().unwrap();
    }
}
