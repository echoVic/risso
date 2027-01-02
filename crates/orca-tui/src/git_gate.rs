//! Whether the TUI may run git for the person outside the sandbox. Review's
//! reads and writes and the work location's run what the repository's
//! configuration names (its content filters, its hooks), so in a session
//! whose commands run in a sandbox they run only for a repository those
//! commands could not have made or changed
//! ([`orca_tools::git_guard::GitTrust::repository`]), as the runtime's own git
//! outside the sandbox does.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use orca_core::approval_types::ApprovalMode;
use orca_core::config::RunConfig;

use crate::surface_actions::TuiHostActions;
use crate::types::AppState;

const UNTRUSTED: &str = "Git does not run here: this folder is not trusted, and its repository may have come with it, so its configuration does not run outside the sandbox. Use /trust add to trust the folder.";
const ATTACHED: &str = "Git does not run here in an attached session: its commands run in the daemon's sandbox, whose approvals this window does not see. Use Git in a terminal, or give the session full access.";
const UNKNOWN: &str = "Git does not run here: this session's settings are not known.";
const REFUSED_PREFIX: &str = "refusing to run git outside the sandbox: ";
const REPOSITORY_TIMEOUT: Duration = Duration::from_secs(2);

/// What decides whether git may run for a folder: taken on the TUI's
/// thread when the work starts, and checked on the worker before git runs.
#[derive(Clone, Debug)]
pub(crate) enum GitGate {
    /// Git runs as before: the session's commands run without a sandbox and
    /// can already run anything.
    Open,
    /// The session's settings decide, for the session's own folder: git runs
    /// for a repository the trust they give lets git run in.
    Session {
        config: Arc<Mutex<RunConfig>>,
        /// The folder the session works in, whose commands' sandbox decides
        /// what they can write.
        folder: PathBuf,
        /// That folder's own git folder as the session accepted it.
        accepted_git_dir: Option<PathBuf>,
    },
    /// Git does not run, for this reason.
    Closed(String),
}

impl GitGate {
    /// The gate for git that the session `state` shows runs for the person.
    pub(crate) fn for_state(state: &AppState) -> Self {
        let Some(config) = &state.git_trust_config else {
            if state.attached_session {
                // The daemon's mode, once it has said it.
                return if state.session_settings_known
                    && state.approval_mode == ApprovalMode::FullAuto
                {
                    Self::Open
                } else {
                    Self::Closed(ATTACHED.into())
                };
            }
            // Only a test state has no session settings.
            return if cfg!(test) {
                Self::Open
            } else {
                Self::Closed(UNKNOWN.into())
            };
        };
        Self::Session {
            config: Arc::clone(config),
            folder: PathBuf::from(&state.workspace_path),
            accepted_git_dir: state.accepted_git_dir.clone(),
        }
    }

    /// `Ok` when git may run in `folder`: the gate is open, there is no
    /// repository there (git then runs nothing a repository names, and the
    /// caller's own reads say so), or the repository git finds there is one
    /// the session lets git run in. Otherwise why not.
    pub(crate) fn check(&self, folder: &Path) -> Result<(), String> {
        let (config, session_folder, accepted_git_dir) = match self {
            Self::Open => return Ok(()),
            Self::Closed(reason) => return Err(reason.clone()),
            Self::Session {
                config,
                folder,
                accepted_git_dir,
            } => (config, folder, accepted_git_dir),
        };
        let config = config
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut trust = TuiHostActions::git_trust(&config, session_folder);
        let Some(roots) = &trust.writable_roots else {
            return Ok(());
        };
        crate::git_command::note_guard_roots(roots);
        if trust.folder_untrusted {
            return Err(UNTRUSTED.into());
        }
        // The workspace's own repository as the session accepted it, not as
        // the runtime's copy of the settings may have it.
        trust.accepted_git_dir.clone_from(accepted_git_dir);
        if !in_repository(folder)? {
            return Ok(());
        }
        trust.repository(folder).map(|_| ()).map_err(|reason| {
            format!(
                "Git does not run here: {}",
                reason.strip_prefix(REFUSED_PREFIX).unwrap_or(&reason)
            )
        })
    }
}

/// Whether git finds a repository from `folder`, asked with a read that runs
/// nothing the repository names.
fn in_repository(folder: &Path) -> Result<bool, String> {
    let output = crate::git_command::run_git(
        folder,
        &["rev-parse", "--git-dir"],
        "tui:git-gate",
        REPOSITORY_TIMEOUT,
        4096,
    )
    .map_err(|error| format!("Git could not check the repository: {error}"))?;
    if output.timed_out || output.cancelled {
        return Err("Git timed out while checking the repository.".into());
    }
    Ok(output.success)
}

/// The workspace's own git folder as a session accepting `workspace` now
/// takes it ([`orca_tools::git_guard::own_git_dir`] of the resolved folder).
pub(crate) fn accepted_git_dir(workspace: &Path) -> Option<PathBuf> {
    orca_tools::git_guard::own_git_dir(&workspace.canonicalize().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn session(state: &mut AppState, mode: ApprovalMode) {
        let mut config = orca_core::config::RunConfig {
            approval_mode: mode,
            ..Default::default()
        };
        config.cwd = Some(std::path::PathBuf::from(&state.workspace_path));
        state.git_trust_config = Some(Arc::new(Mutex::new(config)));
        state.approval_mode = mode;
    }

    /// In a session whose commands run in a sandbox, git does not run for
    /// a folder the person has not trusted, nor in an attached session; it
    /// runs as before with full access.
    #[test]
    fn git_runs_only_where_the_session_lets_it() {
        let _home = crate::test_support::isolate_orca_home();
        let workspace = tempfile::tempdir().unwrap();
        let mut state = crate::test_support::test_state();
        state.workspace_path = workspace.path().display().to_string();

        session(&mut state, ApprovalMode::Suggest);
        let refused = GitGate::for_state(&state).check(workspace.path());
        assert_eq!(refused, Err(UNTRUSTED.to_string()));

        session(&mut state, ApprovalMode::FullAuto);
        assert_eq!(GitGate::for_state(&state).check(workspace.path()), Ok(()));

        state.git_trust_config = None;
        state.attached_session = true;
        state.approval_mode = ApprovalMode::AutoEdit;
        assert_eq!(
            GitGate::for_state(&state).check(workspace.path()),
            Err(ATTACHED.to_string())
        );
        state.approval_mode = ApprovalMode::FullAuto;
        assert_eq!(
            GitGate::for_state(&state).check(workspace.path()),
            Err(ATTACHED.to_string()),
            "the daemon has not said its mode yet"
        );
        state.session_settings_known = true;
        assert!(matches!(GitGate::for_state(&state), GitGate::Open));
    }

    /// A repository the session's commands could have made, whose
    /// configuration names a content filter: at the end of a turn Review
    /// runs no git for it, so the filter does not run. With full access
    /// Review reads it as before, and the filter runs.
    #[cfg(unix)]
    #[test]
    fn review_at_the_end_of_a_turn_runs_no_filter_of_a_repository_the_session_did_not_accept() {
        use crate::console::review::{ReviewState, refresh, with_worker};
        use crate::git_command::test_repo::{commit, init, repo_git};
        use crate::protocol::TuiEvent;

        let _home = crate::test_support::isolate_orca_home();
        let Some(repository) = init() else {
            return;
        };
        let workspace = repository.path().canonicalize().unwrap();
        let markers = tempfile::tempdir().unwrap();
        let marker = markers.path().join("filtered");
        repo_git(
            &workspace,
            &[
                "config",
                "filter.mark.clean",
                &format!("touch '{}'; cat", marker.display()),
            ],
        );
        std::fs::write(workspace.join(".gitattributes"), "*.txt filter=mark\n").unwrap();
        std::fs::write(workspace.join("notes.txt"), "one\n").unwrap();
        commit(&workspace, "first", None);
        let _ = std::fs::remove_file(&marker);
        std::fs::write(workspace.join("notes.txt"), "two\n").unwrap();
        TuiHostActions::set_folder_trust(&workspace, true).unwrap();

        let mut state = crate::test_support::test_state();
        state.workspace_path = workspace.display().to_string();
        // The folder had no repository when the session accepted it.
        state.accepted_git_dir = None;
        state.console = Some(Default::default());
        let (events, results) = crossbeam_channel::unbounded();
        state.console_event_tx = Some(events);
        let timeout = Duration::from_secs(10);

        session(&mut state, ApprovalMode::AutoEdit);
        with_worker(|| {
            state.update(TuiEvent::SessionCompleted {
                status: "success".into(),
            });
            state.update(results.recv_timeout(timeout).unwrap());
        });
        match &state.console.as_ref().unwrap().review.state {
            ReviewState::Failed(reason) => assert!(
                reason.starts_with("Git does not run here: the repository at"),
                "{reason}"
            ),
            _ => panic!("Review ran git for a repository the session did not accept"),
        }
        assert!(!marker.exists(), "the repository's filter ran");

        session(&mut state, ApprovalMode::FullAuto);
        with_worker(|| {
            refresh(&mut state);
            state.update(results.recv_timeout(timeout).unwrap());
        });
        assert!(matches!(
            state.console.as_ref().unwrap().review.state,
            ReviewState::Ready(_)
        ));
        assert!(marker.exists(), "git runs the filter when Review reads");
    }
}
