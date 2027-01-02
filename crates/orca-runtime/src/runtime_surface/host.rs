use std::fmt;
use std::path::{Path, PathBuf};

pub use crate::memory::RememberedNote;

use crate::goal_actor::GoalRuntimeHandle;
use crate::runtime_host::{
    HostedWorkflowRequest, RuntimeHost, RuntimeHostError, RuntimeHostHandle, RuntimeThreadHandle,
    RuntimeThreadStartRequest,
};
use crate::thread_store::{
    SortDirection, StoredThreadItemPage, StoredThreadProjection, StoredThreadSearchPage,
    StoredThreadSummaryPage, StoredThreadTurnPage, ThreadListFilters, ThreadMetadataPatch,
    ThreadSortKey, TurnItemsView,
};
use orca_core::config::{HistoryMode, RunConfig};
use orca_core::goal_runtime::{GoalNextAction, GoalPauseReason, GoalRecord, GoalTurnOrigin};
use orca_core::goal_types::ThreadGoal;
use orca_core::task_types::{BackgroundTaskSummary, TaskStatus};

use super::SurfaceConnectionId;
use super::{RuntimeSurfaceHandle, RuntimeSurfaceHostHandle};

pub(crate) enum RuntimeSurfaceRecordedThreadLoadError {
    CwdMismatch,
    Runtime(RuntimeHostError),
}

/// A thread-scoped typed surface entry point.
#[derive(Clone)]
pub struct RuntimeSurfaceThreadHandle {
    runtime: RuntimeThreadHandle,
    connection_id: Option<SurfaceConnectionId>,
}

impl fmt::Debug for RuntimeSurfaceThreadHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeSurfaceThreadHandle")
            .field("thread_id", &self.thread_id())
            .finish_non_exhaustive()
    }
}

fn map_goal_error(error: crate::goal_actor::GoalActorError) -> RuntimeHostError {
    RuntimeHostError::GoalControlFailed {
        message: error.to_string(),
    }
}

#[derive(Clone, Debug)]
pub struct MemoryPageEntry {
    pub name: String,
    pub description: String,
    pub kind: &'static str,
    pub author: &'static str,
    pub updated: chrono::DateTime<chrono::FixedOffset>,
}

#[derive(Clone, Debug)]
pub struct MemoryImportFailure {
    pub source: PathBuf,
    pub reason: String,
    pub item: bool,
    /// For a note skipped because it looks like a secret, the id that
    /// [`RuntimeSurfaceHostHandle::remove_skipped_memory_note`] takes to remove
    /// it from its old file. `None` for every other failure.
    pub removable: Option<String>,
    /// For a project's old notes file, the project's id: the name of its
    /// directory under `projects`.
    pub project_id: Option<String>,
    /// For a project's old notes file, the working directory the project was
    /// last seen in, from its `project.json`, when that can be read.
    pub project_dir: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct MemoryPage {
    pub enabled: bool,
    pub entries_dir: PathBuf,
    pub this_project: Vec<MemoryPageEntry>,
    pub general: Vec<MemoryPageEntry>,
    pub other_projects: Vec<MemoryPageEntry>,
    pub broken: Vec<(String, String)>,
    pub failures: Vec<MemoryImportFailure>,
}

fn default_memory() -> Result<crate::memory::agent::AgentMemory, String> {
    crate::memory::agent::AgentMemory::open_default()
        .ok_or_else(|| crate::memory::agent::MemoryError::NoHome.to_string())
}

impl RuntimeSurfaceHostHandle {
    pub fn list_memory(cwd: &Path, enabled: bool) -> Result<MemoryPage, String> {
        use crate::memory::agent::Listed;
        let store = default_memory()?;
        let failures = store
            .import_legacy()
            .into_iter()
            .map(|failure| {
                let (project_id, project_dir) = store
                    .notes_project(&failure.source)
                    .map_or((None, None), |(id, dir)| (Some(id), dir));
                MemoryImportFailure {
                    source: failure.source,
                    item: failure.item,
                    reason: failure.reason,
                    removable: failure.removable,
                    project_id,
                    project_dir,
                }
            })
            .collect();
        let mut page = MemoryPage {
            enabled,
            entries_dir: store.entries_dir(),
            failures,
            this_project: Vec::new(),
            general: Vec::new(),
            other_projects: Vec::new(),
            broken: Vec::new(),
        };
        let project = crate::memory::project_identity(cwd);
        for item in store.list().map_err(|e| e.to_string())? {
            match item {
                Listed::Entry { entry, .. } => {
                    let group = match entry.project.as_deref() {
                        Some(id) if id == project => &mut page.this_project,
                        None => &mut page.general,
                        Some(_) => &mut page.other_projects,
                    };
                    group.push(MemoryPageEntry {
                        name: entry.name,
                        description: entry.description,
                        kind: entry.kind.as_str(),
                        author: entry.author.as_str(),
                        updated: entry.updated,
                    });
                }
                Listed::Broken { name, reason, .. } => page.broken.push((name, reason)),
            }
        }
        Ok(page)
    }

    pub fn read_memory(name: &str) -> Result<String, String> {
        use crate::memory::agent::Listed;
        use std::io::Read;
        let store = default_memory()?;
        match store.read(name).map_err(|e| e.to_string())? {
            Listed::Broken { raw, .. } => Ok(raw),
            Listed::Entry { entry, .. } => {
                // Keep hand-edited YAML fields, spelling and line endings. Open the
                // regular file without following links, including if it was replaced.
                let path = store.entries_dir().join(format!("{}.md", entry.name));
                let file = orca_platform::fs::open_nofollow_nonblocking(&path)
                    .map_err(|e| e.to_string())?;
                if !file.metadata().map_err(|e| e.to_string())?.is_file() {
                    return Ok(String::new());
                }
                let mut text = String::new();
                file.take(64 * 1024)
                    .read_to_string(&mut text)
                    .map_err(|e| e.to_string())?;
                Ok(text)
            }
        }
    }

    pub fn delete_memory(name: &str) -> Result<(), String> {
        default_memory()?
            .delete(name, None)
            .map_err(|e| e.to_string())
    }

    /// Removes a note the import skipped as a secret from its old file; the
    /// rest of the file stays as it is. Returns a notice when the note was no
    /// longer there as the page listed it. `file` is how the page names the
    /// old file; the notice and the errors name it the same way.
    pub fn remove_skipped_memory_note(
        source: &Path,
        note: &str,
        file: &str,
    ) -> Result<Option<String>, String> {
        use crate::memory::agent::SkippedNoteRemoval;
        match default_memory()?.remove_skipped_note(source, note) {
            Ok(SkippedNoteRemoval::Removed) => Ok(None),
            Ok(SkippedNoteRemoval::Gone) => Ok(Some(format!("That note is no longer in {file}."))),
            Ok(SkippedNoteRemoval::Changed) => Ok(Some(format!(
                "That note is no longer in {file} as listed, so nothing was removed. The page now lists the file's notes as they are."
            ))),
            Err(error) => Err(error.message(file)),
        }
    }

    /// Read saved thread projections without acquiring an owner lease. Opening
    /// a selected session still happens inside `RuntimeHost::start_thread`.
    pub fn list_saved_sessions(
        limit: usize,
    ) -> std::io::Result<Vec<crate::history::SessionSummary>> {
        crate::history::list_sessions(limit)
    }

    pub fn wait_for_saved_session_index() -> std::io::Result<()> {
        crate::thread_store::session_index::ensure_backfill_complete()
    }

    pub fn list_saved_session_page(
        offset: usize,
        limit: usize,
        search_term: Option<&str>,
    ) -> std::io::Result<crate::history::SessionSummaryPage> {
        crate::history::list_session_page(offset, limit, false, search_term)
    }

    pub fn list_saved_session_page_with_parent_context(
        offset: usize,
        limit: usize,
        search_term: Option<&str>,
    ) -> std::io::Result<crate::history::SessionSummaryPage> {
        crate::thread_store::session_index::list_page_with_parent_context(
            offset,
            limit,
            search_term,
        )
    }

    pub fn list_saved_session_page_with_archived(
        offset: usize,
        limit: usize,
        search_term: Option<&str>,
    ) -> std::io::Result<crate::history::SessionSummaryPage> {
        crate::history::list_session_page(offset, limit, true, search_term)
    }

    /// Like [`Self::list_saved_session_page`], counting only sessions whose
    /// working directory is exactly `cwd`.
    pub fn list_saved_session_page_in_cwd(
        offset: usize,
        limit: usize,
        cwd: &str,
    ) -> std::io::Result<crate::history::SessionSummaryPage> {
        crate::history::list_session_page_in_cwd(offset, limit, cwd)
    }

    pub fn load_saved_session(
        selector: &str,
    ) -> std::io::Result<crate::history::SessionTranscript> {
        crate::history::load_session(selector)
    }

    /// Reads a saved conversation for display. `None` means its decoded
    /// history exceeds the byte budget.
    pub fn load_saved_session_preview(
        selector: &str,
        max_decoded_bytes: u64,
    ) -> std::io::Result<Option<crate::history::SessionTranscript>> {
        crate::thread_store::load_session_preview(selector, max_decoded_bytes)
    }

    pub fn rename_saved_session(selector: &str, title: &str) -> std::io::Result<PathBuf> {
        crate::history::rename_session(selector, title)
    }

    pub fn archive_saved_session(selector: &str) -> std::io::Result<PathBuf> {
        crate::history::archive_session(selector)
    }

    pub fn unarchive_saved_session(selector: &str) -> std::io::Result<PathBuf> {
        crate::thread_store::unarchive_session(selector)
    }

    pub fn delete_saved_session(selector: &str) -> std::io::Result<PathBuf> {
        crate::history::delete_session(selector)
    }

    pub fn folder_is_trusted(path: &Path) -> bool {
        orca_core::config::folder_trust::is_trusted(path)
    }

    pub fn set_folder_trust(path: &Path, trusted: bool) -> Result<(), String> {
        let level = if trusted {
            orca_core::config::folder_trust::TrustLevel::Trusted
        } else {
            orca_core::config::folder_trust::TrustLevel::Untrusted
        };
        orca_core::config::folder_trust::set_trust(path, level)
    }

    /// What the session with `config` lets git run in outside the sandbox
    /// for `cwd` (see [`crate::server::git_trust_for_cwd`]), for git a
    /// surface runs for the person in the session's workspace.
    pub fn git_trust(config: &RunConfig, cwd: &Path) -> orca_tools::git_guard::GitTrust {
        crate::server::git_trust_for_cwd(config, cwd)
    }

    /// The folders approvals and permission profiles opened for the
    /// session's commands to write in this process so far, protected ones
    /// included: a program a surface runs outside the sandbox is not looked
    /// up in them.
    pub fn opened_folders() -> Vec<PathBuf> {
        let mut folders = crate::runtime_permission::write_opened_by_approvals();
        folders.extend(crate::runtime_permission::metadata_opened_by_approvals());
        folders
    }

    pub fn save_api_key(api_key: &str) -> Result<PathBuf, String> {
        orca_core::config::file::save_api_key_checked(api_key).map_err(|error| error.to_string())
    }

    pub fn project_saved_goal(session_id: &str) -> Result<Option<ThreadGoal>, RuntimeHostError> {
        with_saved_goal_runtime(|runtime| runtime.project_thread_goal(session_id))
    }

    pub fn latest_active_saved_goal() -> Result<Option<ThreadGoal>, RuntimeHostError> {
        with_saved_goal_runtime(GoalRuntimeHandle::latest_active)
    }

    pub fn pause_saved_goal(session_id: &str, at: i64) -> Result<GoalNextAction, RuntimeHostError> {
        with_saved_goal_runtime(|runtime| {
            runtime.pause(session_id, GoalPauseReason::User, "paused by user", at)
        })
    }

    pub fn resume_saved_goal(
        session_id: &str,
        at: i64,
    ) -> Result<GoalNextAction, RuntimeHostError> {
        with_saved_goal_runtime(|runtime| runtime.resume(session_id, GoalTurnOrigin::Resume, at))
    }

    pub fn start_thread(
        &self,
        config: RunConfig,
        title: impl Into<String>,
    ) -> Result<RuntimeSurfaceThreadHandle, RuntimeHostError> {
        self.start_thread_with_request(RuntimeThreadStartRequest::new(config, title))
    }

    pub(crate) fn load_recorded_thread(
        &self,
        mut config: RunConfig,
        title: impl Into<String>,
        selector: &str,
    ) -> Result<RuntimeSurfaceThreadHandle, RuntimeSurfaceRecordedThreadLoadError> {
        let transcript = crate::history::load_session(selector).map_err(|error| {
            RuntimeSurfaceRecordedThreadLoadError::Runtime(RuntimeHostError::ThreadStartFailed {
                message: error.to_string(),
            })
        })?;
        if config
            .cwd
            .as_ref()
            .is_none_or(|cwd| PathBuf::from(&transcript.meta.cwd) != *cwd)
        {
            return Err(RuntimeSurfaceRecordedThreadLoadError::CwdMismatch);
        }
        config.history_mode = HistoryMode::Resume(selector.to_string());
        let request = RuntimeThreadStartRequest::new(config, title)
            .with_preloaded(transcript)
            .with_resume_scope_replacement();
        self.start_thread_with_request(request)
            .map_err(RuntimeSurfaceRecordedThreadLoadError::Runtime)
    }

    pub fn start_thread_with_request(
        &self,
        request: RuntimeThreadStartRequest,
    ) -> Result<RuntimeSurfaceThreadHandle, RuntimeHostError> {
        self.runtime
            .as_ref()
            .ok_or(RuntimeHostError::HostUnavailable)?
            .start_thread_with_request(request)
            .map(|runtime| {
                RuntimeSurfaceThreadHandle::from_runtime(runtime, self.connection_id().cloned())
            })
    }

    pub(crate) fn jsonl_list_sessions(
        &self,
        cursor: Option<&str>,
        limit: usize,
        filters: ThreadListFilters,
        sort_key: ThreadSortKey,
        sort_direction: SortDirection,
        search_term: Option<&str>,
    ) -> std::io::Result<StoredThreadSummaryPage> {
        self.require_runtime()?.jsonl_list_sessions(
            cursor,
            limit,
            filters,
            sort_key,
            sort_direction,
            search_term,
        )
    }

    pub(crate) fn jsonl_search_sessions(
        &self,
        query: &str,
        cursor: Option<&str>,
        limit: usize,
        include_archived: bool,
        sort_key: ThreadSortKey,
        sort_direction: SortDirection,
    ) -> std::io::Result<StoredThreadSearchPage> {
        self.require_runtime()?.jsonl_search_sessions(
            query,
            cursor,
            limit,
            include_archived,
            sort_key,
            sort_direction,
        )
    }

    pub(crate) fn jsonl_read_session(
        &self,
        thread_id: &str,
        include_messages: bool,
        include_turns: bool,
    ) -> std::io::Result<StoredThreadProjection> {
        self.require_runtime()?
            .jsonl_read_session(thread_id, include_messages, include_turns)
    }

    pub(crate) fn jsonl_list_turns(
        &self,
        thread_id: &str,
        cursor: Option<&str>,
        limit: usize,
        sort_direction: SortDirection,
        items_view: TurnItemsView,
    ) -> std::io::Result<StoredThreadTurnPage> {
        self.require_runtime()?.jsonl_list_turns(
            thread_id,
            cursor,
            limit,
            sort_direction,
            items_view,
        )
    }

    pub(crate) fn jsonl_list_items(
        &self,
        thread_id: &str,
        turn_id: Option<&str>,
        cursor: Option<&str>,
        limit: usize,
        sort_direction: SortDirection,
    ) -> std::io::Result<StoredThreadItemPage> {
        self.require_runtime()?
            .jsonl_list_items(thread_id, turn_id, cursor, limit, sort_direction)
    }

    pub(crate) fn jsonl_update_session_metadata(
        &self,
        thread_id: &str,
        patch: ThreadMetadataPatch,
    ) -> std::io::Result<()> {
        self.require_runtime()?
            .jsonl_update_session_metadata(thread_id, patch)
    }

    fn require_runtime(&self) -> std::io::Result<&RuntimeHostHandle> {
        self.runtime
            .as_ref()
            .ok_or_else(|| std::io::Error::other("runtime surface host is unavailable"))
    }

    pub(crate) fn control_jsonl_turn(
        &self,
        client: super::RuntimeSurfaceClientHandle,
        request_id: super::SurfaceRequestId,
        expected_thread_id: Option<super::SurfaceThreadId>,
        legacy_turn_id: super::LegacyTurnId,
        action: super::JsonlTurnControlAction,
    ) -> Result<super::JsonlTurnControlResult, super::SurfaceClientCommandError> {
        if self.connection_id() != client.connection_id() {
            return Err(super::SurfaceClientCommandError::Unauthorized);
        }
        self.runtime
            .as_ref()
            .ok_or(super::SurfaceClientCommandError::RuntimeUnavailable)?
            .control_jsonl_turn(
                client,
                request_id,
                expected_thread_id,
                legacy_turn_id,
                action,
            )
    }
}

fn with_saved_goal_runtime<T>(
    run: impl FnOnce(&GoalRuntimeHandle) -> Result<T, crate::goal_actor::GoalActorError>,
) -> Result<T, RuntimeHostError> {
    let (runtime, join) = GoalRuntimeHandle::open_default().map_err(map_goal_error)?;
    let result = run(&runtime).map_err(map_goal_error);
    drop(runtime);
    if join.join().is_err() {
        return Err(RuntimeHostError::GoalControlFailed {
            message: "saved Goal actor panicked during shutdown".to_string(),
        });
    }
    result
}

impl RuntimeSurfaceThreadHandle {
    fn from_runtime(
        runtime: RuntimeThreadHandle,
        connection_id: Option<SurfaceConnectionId>,
    ) -> Self {
        Self {
            runtime,
            connection_id,
        }
    }

    pub fn thread_id(&self) -> &str {
        self.runtime.thread_id()
    }

    pub fn session_id(&self) -> Option<&str> {
        self.runtime.session_id()
    }

    pub fn is_available(&self) -> bool {
        self.runtime.is_available()
    }

    pub(crate) fn shutdown(&self) -> Result<(), RuntimeHostError> {
        self.runtime.shutdown()
    }

    pub fn surface(&self) -> RuntimeSurfaceHandle {
        self.runtime.surface()
    }

    pub fn request_recap(
        &self,
        request: crate::recap::RecapRequest,
    ) -> Result<crate::recap::RecapResult, RuntimeHostError> {
        self.runtime.request_recap(request)
    }

    pub fn cancel_recap(
        &self,
        request_id: crate::recap::RecapRequestId,
    ) -> Result<(), RuntimeHostError> {
        self.runtime.cancel_recap(request_id)
    }

    pub fn prompt_queue(
        &self,
        action: crate::prompt_queue::PromptQueueAction,
    ) -> Result<
        crate::prompt_queue::PromptQueueSnapshot,
        crate::prompt_queue::PromptQueueMutationError,
    > {
        self.runtime.prompt_queue(action)
    }

    pub fn subscribe_prompt_queue(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::prompt_queue::PromptQueueSnapshot> {
        self.runtime.subscribe_prompt_queue()
    }

    pub fn acp_surface(&self) -> Option<RuntimeSurfaceHandle> {
        self.connection_id
            .clone()
            .and_then(|connection_id| self.runtime.acp_surface_for_connection(connection_id))
    }

    pub(crate) fn jsonl_surface(&self) -> Option<RuntimeSurfaceHandle> {
        self.connection_id
            .clone()
            .and_then(|connection_id| self.runtime.jsonl_surface_for_connection(connection_id))
    }

    pub(crate) fn task_registry(&self) -> crate::tasks::TaskRegistry {
        self.runtime.task_registry()
    }

    pub(crate) fn mcp_registry(&self) -> orca_mcp::McpRegistry {
        self.runtime.mcp_registry()
    }

    pub(crate) fn jsonl_read_live_projection(
        &self,
        include_messages: bool,
        include_turns: bool,
    ) -> Result<StoredThreadProjection, RuntimeHostError> {
        self.runtime
            .jsonl_read_live_projection(include_messages, include_turns)
    }

    pub(crate) fn jsonl_list_live_turns(
        &self,
        cursor: Option<&str>,
        limit: usize,
        sort_direction: SortDirection,
        items_view: TurnItemsView,
    ) -> Result<StoredThreadTurnPage, RuntimeHostError> {
        self.runtime
            .jsonl_list_live_turns(cursor, limit, sort_direction, items_view)
    }

    pub(crate) fn jsonl_list_live_items(
        &self,
        turn_id: Option<&str>,
        cursor: Option<&str>,
        limit: usize,
        sort_direction: SortDirection,
    ) -> Result<StoredThreadItemPage, RuntimeHostError> {
        self.runtime
            .jsonl_list_live_items(turn_id, cursor, limit, sort_direction)
    }

    pub fn read_history(&self) -> Result<Vec<super::SurfaceHistoryMessage>, RuntimeHostError> {
        self.runtime.read_surface_history()
    }

    /// Expand an input's immutable mention bindings using the registry owned by
    /// the runtime thread. TUI and other clients do not receive the registry.
    pub fn expand_mentions(
        &self,
        input: &str,
        bindings: &crate::mentions::MentionBindings,
        cwd: &Path,
        workspace_roots: &[PathBuf],
    ) -> Result<String, String> {
        crate::mentions::expand_mentions(
            input,
            bindings,
            cwd,
            workspace_roots,
            &self.runtime.mcp_registry(),
        )
    }

    pub fn expand_mentions_for_model(
        &self,
        input: &str,
        bindings: &crate::mentions::MentionBindings,
        cwd: &Path,
        workspace_roots: &[PathBuf],
    ) -> Result<crate::mentions::ExpandedPrompt, String> {
        crate::mentions::expand_mentions_for_model(
            input,
            bindings,
            cwd,
            workspace_roots,
            &self.runtime.mcp_registry(),
        )
    }

    /// Discover immutable mention candidates with the runtime-owned MCP
    /// registry. Surface clients receive the result, never the registry.
    pub fn discover_mention_catalog(&self, roots: &[PathBuf]) -> crate::mentions::MentionCatalog {
        crate::mentions::MentionCatalog::discover(roots, &self.runtime.mcp_registry())
    }

    pub fn backtrack_last_user(
        &self,
    ) -> Result<Option<orca_core::conversation::RestoredPrompt>, RuntimeHostError> {
        self.runtime.backtrack_last_user()
    }

    /// Lists the rewindable user messages of the live thread with their
    /// checkpoint statistics.
    pub fn list_rewind_checkpoints(
        &self,
    ) -> Result<Vec<orca_core::rewind::RewindCheckpointView>, RuntimeHostError> {
        self.runtime.list_rewind_checkpoints()
    }

    /// Restores files and/or the conversation to the submission boundary of
    /// `target_message_id`.
    pub fn rewind_checkpoint(
        &self,
        target_message_id: &str,
        mode: orca_core::rewind::RewindMode,
        dry_run: bool,
    ) -> Result<orca_core::rewind::RewindOutcome, RuntimeHostError> {
        self.runtime
            .rewind_checkpoint(target_message_id, mode, dry_run)
    }

    fn with_goal<T>(
        &self,
        run: impl FnOnce(&GoalRuntimeHandle) -> Result<T, crate::goal_actor::GoalActorError>,
    ) -> Result<T, RuntimeHostError> {
        let runtime = self.runtime.goal_runtime()?;
        run(&runtime).map_err(map_goal_error)
    }

    pub fn project_goal(&self, session_id: &str) -> Result<Option<ThreadGoal>, RuntimeHostError> {
        self.with_goal(|runtime| runtime.project_thread_goal(session_id))
    }

    pub fn read_goal(&self, session_id: &str) -> Result<Option<GoalRecord>, RuntimeHostError> {
        self.with_goal(|runtime| runtime.read(session_id))
    }

    pub fn set_goal(
        &self,
        session_id: &str,
        objective: String,
        at: i64,
    ) -> Result<ThreadGoal, RuntimeHostError> {
        self.runtime.set_goal(session_id, objective, at)
    }

    pub fn edit_goal(
        &self,
        session_id: &str,
        objective: String,
        at: i64,
    ) -> Result<Option<ThreadGoal>, RuntimeHostError> {
        self.runtime.edit_goal(session_id, objective, at)
    }

    pub fn clear_goal(&self, session_id: &str) -> Result<(), RuntimeHostError> {
        self.runtime.clear_goal(session_id)
    }

    pub fn pause_goal(&self, session_id: &str, at: i64) -> Result<(), RuntimeHostError> {
        self.with_goal(|runtime| {
            runtime
                .pause(session_id, GoalPauseReason::User, "paused by user", at)
                .map(|_| ())
        })
    }

    pub fn resume_goal(&self, session_id: &str, at: i64) -> Result<(), RuntimeHostError> {
        self.with_goal(|runtime| {
            runtime
                .resume(session_id, GoalTurnOrigin::Resume, at)
                .map(|_| ())
        })
    }

    pub fn resume_goal_into(
        &self,
        source_session_id: &str,
        resumed_session_id: &str,
        at: i64,
    ) -> Result<Option<GoalRecord>, RuntimeHostError> {
        self.with_goal(|runtime| runtime.resume_into(source_session_id, resumed_session_id, at))
    }

    pub fn task_summaries(&self) -> Vec<BackgroundTaskSummary> {
        self.runtime.task_registry().list()
    }

    pub fn stop_task(&self, task_id: &str) -> Result<Vec<BackgroundTaskSummary>, String> {
        let registry = self.runtime.task_registry();
        let task = registry
            .get(task_id)
            .ok_or_else(|| format!("task '{task_id}' not found"))?;
        if matches!(
            task.status,
            TaskStatus::Completed
                | TaskStatus::Failed
                | TaskStatus::Blocked
                | TaskStatus::Cancelled
                | TaskStatus::Stopped
        ) {
            return Err(format!(
                "task '{task_id}' is already {}",
                task_status_label(task.status)
            ));
        }
        if task.status == TaskStatus::ApprovalRequired {
            registry.stop(task_id, "Task stopped".to_string())?;
        } else {
            registry.request_stop(task_id)?;
        }
        Ok(registry.list())
    }

    pub fn foreground_task(&self, task_id: &str) -> Result<Vec<BackgroundTaskSummary>, String> {
        let registry = self.runtime.task_registry();
        registry.mark_foregrounded(task_id)?;
        Ok(registry.list())
    }

    pub fn resolve_background_approval(
        &self,
        approval_id: &str,
        approved: bool,
    ) -> Result<(String, Vec<BackgroundTaskSummary>), String> {
        let registry = self.runtime.task_registry();
        let task_id =
            registry.submit_pending_tool_approval_response_by_request_id(approval_id, approved)?;
        if !approved {
            registry.finish_denied_pending_tool_approval(&task_id)?;
        }
        Ok((task_id, registry.list()))
    }

    pub fn launch_workflow(&self, request: HostedWorkflowRequest) -> Result<(), RuntimeHostError> {
        self.runtime.launch_workflow(request).map(|_| ())
    }

    pub fn remember_user(&self, note: &str) -> Result<RememberedNote, String> {
        crate::memory::remember_user(note)
    }

    pub fn remember_project(&self, root: &Path, note: &str) -> Result<RememberedNote, String> {
        crate::memory::remember_project(root, note)
    }
}

impl RuntimeThreadHandle {
    pub fn typed_surface(&self) -> RuntimeSurfaceThreadHandle {
        RuntimeSurfaceThreadHandle::from_runtime(self.clone(), None)
    }
}

impl RuntimeHost {
    pub fn surface_handle(&self) -> RuntimeSurfaceHostHandle {
        RuntimeSurfaceHostHandle::from_runtime(self.handle())
    }
}

impl RuntimeHostHandle {
    pub fn surface_handle(&self) -> RuntimeSurfaceHostHandle {
        RuntimeSurfaceHostHandle::from_runtime(self.clone())
    }
}

fn task_status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Queued => "queued",
        TaskStatus::Running => "running",
        TaskStatus::ApprovalRequired => "approval_required",
        TaskStatus::Paused => "paused",
        TaskStatus::Stopping => "stopping",
        TaskStatus::Completed => "completed",
        TaskStatus::Blocked => "blocked",
        TaskStatus::Failed => "failed",
        TaskStatus::Cancelled => "cancelled",
        TaskStatus::Stopped => "stopped",
    }
}

#[cfg(test)]
mod memory_page_tests {
    use super::*;
    use crate::memory::agent::AgentMemory;
    use std::fs;

    #[test]
    fn memory_page_reports_legacy_notes_too_large_for_the_rendered_entry_file() {
        let home = tempfile::tempdir().unwrap();
        let _redirect = crate::history::redirect_test_orca_home(home.path());
        let root = home.path().join("memory");
        fs::create_dir_all(&root).unwrap();
        let source = root.join("user.md");
        let oversized = "x".repeat(64 * 1024 - 1);
        let fits = "y".repeat(5 * 1024);
        fs::write(&source, format!("- {oversized}\n- {fits}\n")).unwrap();

        for _ in 0..2 {
            let page = RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
            assert!(page.broken.is_empty(), "{:?}", page.broken);
            assert_eq!(page.general.len(), 1);
            assert!(
                RuntimeSurfaceHostHandle::read_memory(&page.general[0].name)
                    .unwrap()
                    .contains(&fits)
            );
            let [failure] = page.failures.as_slice() else {
                panic!("expected one skipped note: {:?}", page.failures);
            };
            assert!(failure.item);
            assert_eq!(failure.source, source);
            assert_eq!(failure.reason, "too large for one entry (over 64 KiB)");
        }
        let checkpoint: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("agents/default/agent.json")).unwrap())
                .unwrap();
        assert_eq!(
            checkpoint["skipped"][0]["reason"],
            "too large for one entry (over 64 KiB)"
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_memory_entry_reserves_its_name_and_leaves_healthy_entries_visible() {
        use crate::memory::agent::{
            Author, EntryDraft, Listed, MemoryCategory, MemoryError, Remembered,
        };
        use std::os::unix::fs::PermissionsExt;

        let home = tempfile::tempdir().unwrap();
        let _redirect = crate::history::redirect_test_orca_home(home.path());
        let store = AgentMemory::open_default().unwrap();
        let draft = || EntryDraft {
            description: "Matching description".into(),
            kind: MemoryCategory::User,
            project: None,
            body: "Matching body".into(),
        };
        store.create("healthy", draft(), Author::Person).unwrap();
        let Remembered::Saved { name, path } = store.remember("Matching note", None).unwrap()
        else {
            panic!("expected a saved note");
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(&path).is_ok() {
            return; // Root can read the file even with mode 000.
        }
        assert_eq!(
            fs::File::open(&path).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );

        let listed = store.list().unwrap();
        assert!(
            matches!(listed.as_slice(), [Listed::Entry { entry, .. }, Listed::Broken { name: broken, reason, .. }]
            if entry.name == "healthy" && *broken == name && reason == "cannot be read: permission denied")
        );
        let index = store.index(None).unwrap().unwrap();
        assert!(index.lines.contains("healthy"));
        assert_eq!(index.listed, 1);
        let matches = store.search("matching").unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].name, "healthy");
        let page = RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
        assert_eq!(page.general[0].name, "healthy");
        assert_eq!(
            page.broken,
            [(name.clone(), "cannot be read: permission denied".into())]
        );

        assert!(matches!(
            store.create(&name, draft(), Author::Person),
            Err(MemoryError::Exists(_))
        ));
        let remembered = store.remember("Matching note", None).unwrap();
        assert!(
            matches!(remembered, Remembered::Saved { name: suffix, .. } if suffix == format!("{name}-2"))
        );
    }

    #[test]
    fn memory_page_surface_groups_entries_in_store_order_and_returns_original_text() {
        let home = tempfile::tempdir().unwrap();
        let _redirect = crate::history::redirect_test_orca_home(home.path());
        let store = AgentMemory::open_default().unwrap();
        let dir = store.entries_dir();
        fs::create_dir_all(&dir).unwrap();
        let identity = crate::memory::project_identity(home.path());
        for (name, day, project) in [
            ("z", 10, None),
            ("b", 12, None),
            ("a", 12, None),
            ("here", 11, Some(identity.as_str())),
            ("there", 14, Some("path:elsewhere")),
        ] {
            let project = project.map_or(String::new(), |p| format!("project: {p}\n"));
            let text = format!("---\nname: {name}\ndescription: Original\ntype: feedback\n{project}author: agent\ncreated: 2026-12-01T00:00:00+00:00\nupdated: 2026-12-{day}T00:00:00+00:00\nextra: hand-edited\n---\nFirst line\n\nSecond line\n").replace('\n', "\r\n");
            fs::write(dir.join(format!("{name}.md")), text).unwrap();
        }
        let page = RuntimeSurfaceHostHandle::list_memory(home.path(), false).unwrap();
        let names =
            |rows: &[MemoryPageEntry]| rows.iter().map(|row| row.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&page.this_project), ["here"]);
        assert_eq!(names(&page.general), ["a", "b", "z"]);
        assert_eq!(names(&page.other_projects), ["there"]);
        assert_eq!(page.entries_dir, dir);
        assert!(!page.enabled);
        let text = RuntimeSurfaceHostHandle::read_memory("a").unwrap();
        assert_eq!(text, fs::read_to_string(dir.join("a.md")).unwrap());
        assert!(RuntimeSurfaceHostHandle::read_memory("../a").is_err());
    }

    #[test]
    fn memory_page_surface_lists_both_import_failures_and_deletes_broken_entries() {
        let home = tempfile::tempdir().unwrap();
        let _redirect = crate::history::redirect_test_orca_home(home.path());
        let memory = home.path().join("memory");
        let dir = AgentMemory::open_default().unwrap().entries_dir();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Broken.md"), "raw note").unwrap();
        let old = memory.join("projects/legacy");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("memory.md"), "- old").unwrap();
        fs::write(old.join("project.json"), "invalid").unwrap();
        fs::write(
            memory.join("user.md"),
            format!("- {}\n", ["sk", "fixture"].join("-")),
        )
        .unwrap();
        let page = RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
        assert!(page.enabled);
        assert_eq!(
            page.broken,
            [(
                "Broken".into(),
                "the file name is not a valid memory name".into()
            )]
        );
        let [failed, skipped] = page.failures.as_slice() else {
            panic!("{:?}", page.failures)
        };
        assert_eq!(failed.source, old.join("memory.md"));
        assert!(!failed.item);
        assert_eq!(failed.removable, None);
        assert_eq!(failed.reason, "invalid project memory metadata");
        assert_eq!(skipped.source, memory.join("user.md"));
        assert!(skipped.item);
        assert!(skipped.removable.is_some());
        assert_eq!(
            skipped.reason,
            "This looks like it contains a secret; memory does not keep secrets."
        );
        assert_eq!(
            RuntimeSurfaceHostHandle::read_memory("Broken").unwrap(),
            "raw note"
        );
        RuntimeSurfaceHostHandle::delete_memory("Broken").unwrap();
        assert!(!dir.join("Broken.md").exists());
        assert_eq!(
            RuntimeSurfaceHostHandle::delete_memory("absent").unwrap_err(),
            "There is no memory named absent."
        );
    }

    #[test]
    fn memory_page_surface_removes_a_skipped_secret_from_its_old_file() {
        let home = tempfile::tempdir().unwrap();
        let _redirect = crate::history::redirect_test_orca_home(home.path());
        let memory = home.path().join("memory");
        fs::create_dir_all(&memory).unwrap();
        let user = memory.join("user.md");
        let secret = ["sk", "fixture"].join("-");
        fs::write(&user, format!("- kept\r\n- {secret}\r\n- last")).unwrap();
        let page = RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
        let [skipped] = page.failures.as_slice() else {
            panic!("{:?}", page.failures)
        };
        let note = skipped.removable.clone().unwrap();
        assert!(!note.contains(&secret));

        // The page names the file; the messages use the same name.
        let file = "~/.risso/memory/user.md";
        assert_eq!(
            RuntimeSurfaceHostHandle::remove_skipped_memory_note(&skipped.source, &note, file),
            Ok(None)
        );
        assert_eq!(fs::read_to_string(&user).unwrap(), "- kept\r\n- last");
        let page = RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
        assert!(page.failures.is_empty(), "{:?}", page.failures);
        assert_eq!(page.general.len(), 2);
        assert_eq!(
            RuntimeSurfaceHostHandle::remove_skipped_memory_note(&user, &note, file),
            Ok(Some(
                "That note is no longer in ~/.risso/memory/user.md.".into()
            ))
        );
    }

    #[test]
    fn memory_page_surface_says_when_a_note_changed_since_it_was_listed() {
        let home = tempfile::tempdir().unwrap();
        let _redirect = crate::history::redirect_test_orca_home(home.path());
        let memory = home.path().join("memory");
        fs::create_dir_all(&memory).unwrap();
        let user = memory.join("user.md");
        let secret = ["sk", "fixture"].join("-");
        fs::write(&user, format!("- {secret}\n")).unwrap();
        let page = RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
        let note = page.failures[0].removable.clone().unwrap();
        // Edited after the page listed the note.
        let edited = format!("- prefix {secret} suffix\n");
        fs::write(&user, &edited).unwrap();

        assert_eq!(
            RuntimeSurfaceHostHandle::remove_skipped_memory_note(&user, &note, "~/notes.md"),
            Ok(Some(
                "That note is no longer in ~/notes.md as listed, so nothing was removed. The page now lists the file's notes as they are.".into()
            ))
        );
        assert_eq!(fs::read_to_string(&user).unwrap(), edited);
        let page = RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
        let [skipped] = page.failures.as_slice() else {
            panic!("{:?}", page.failures)
        };
        assert!(skipped.removable.is_some());
        assert_ne!(skipped.removable, Some(note));
    }

    #[test]
    fn memory_page_surface_names_the_old_file_in_a_failed_removal() {
        let home = tempfile::tempdir().unwrap();
        let _redirect = crate::history::redirect_test_orca_home(home.path());
        let memory = home.path().join("memory");
        fs::create_dir_all(&memory).unwrap();
        let user = memory.join("user.md");
        let secret = ["sk", "fixture"].join("-");
        let (head, tail) = secret.split_at(5);
        // Taking the copy out of the second note would join its halves into
        // the note again, so nothing is removed.
        let content = format!("- {secret}\n- {head}{secret}{tail}\n");
        fs::write(&user, &content).unwrap();
        RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
        let note: String = {
            use sha2::Digest;
            sha2::Sha256::digest(secret.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        };

        let error =
            RuntimeSurfaceHostHandle::remove_skipped_memory_note(&user, &note, "~/notes.md")
                .unwrap_err();
        assert_eq!(
            error,
            "~/notes.md still holds the note. A copy of it could not be removed safely, so the file was not changed."
        );
        assert!(!error.contains(&secret));
        assert_eq!(fs::read_to_string(&user).unwrap(), content);
    }

    #[test]
    fn memory_page_surface_gives_the_project_of_old_project_notes() {
        let home = tempfile::tempdir().unwrap();
        let _redirect = crate::history::redirect_test_orca_home(home.path());
        let memory = home.path().join("memory");
        let secret = ["sk", "fixture"].join("-");
        let id = "0123456789abcdef".repeat(4);
        let known = memory.join("projects").join(&id);
        fs::create_dir_all(&known).unwrap();
        let cwd = home.path().join("code").join("app");
        fs::write(
            known.join("project.json"),
            serde_json::json!({
                "schema_version": 1,
                "project_identity": "path:/code/app",
                "last_seen_cwd": cwd,
                "updated_at_ms": 0,
            })
            .to_string(),
        )
        .unwrap();
        fs::write(known.join("memory.md"), format!("- {secret}\n")).unwrap();
        let unknown = memory.join("projects").join("legacy");
        fs::create_dir_all(&unknown).unwrap();
        fs::write(unknown.join("project.json"), "invalid").unwrap();
        fs::write(unknown.join("memory.md"), "- old").unwrap();
        fs::write(memory.join("user.md"), format!("- {secret}\n")).unwrap();

        let page = RuntimeSurfaceHostHandle::list_memory(home.path(), true).unwrap();
        let failure = |source: PathBuf| {
            page.failures
                .iter()
                .find(|failure| failure.source == source)
                .unwrap_or_else(|| panic!("{} in {:?}", source.display(), page.failures))
        };
        let named = failure(known.join("memory.md"));
        assert!(named.item);
        assert_eq!(named.project_id.as_deref(), Some(id.as_str()));
        assert_eq!(named.project_dir.as_deref(), Some(cwd.as_path()));
        let unnamed = failure(unknown.join("memory.md"));
        assert!(!unnamed.item);
        assert_eq!(unnamed.project_id.as_deref(), Some("legacy"));
        assert_eq!(unnamed.project_dir, None);
        let user = failure(memory.join("user.md"));
        assert_eq!(user.project_id, None);
        assert_eq!(user.project_dir, None);
    }
}
