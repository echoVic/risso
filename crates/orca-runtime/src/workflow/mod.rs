pub mod command;
pub mod draft;
pub mod host;
pub(crate) mod ipc;
pub mod report;
pub mod runner;
pub mod script;
pub mod state;
pub mod verifier;

pub use draft::WorkflowDraftStore;
pub(crate) use runner::PreparedWorkflowBackgroundLaunch;
pub use runner::{
    WorkflowBackgroundLaunch, WorkflowLaunchRequest, WorkflowLaunchResult, WorkflowRunner,
};

use std::path::{Path, PathBuf};

/// Resolve existing workflow artifacts first, then choose storage for a new session.
pub(crate) fn session_dir(workspace: &Path, session_id: &str) -> PathBuf {
    use orca_core::project_dirs::{project_state_dir, project_state_dirs_for_read};

    let relative = Path::new("workflow-sessions").join(session_id);
    project_state_dirs_for_read(workspace)
        .into_iter()
        .map(|directory| directory.join(&relative))
        .find(|session| session.is_dir())
        .unwrap_or_else(|| project_state_dir(workspace).join(relative))
}
