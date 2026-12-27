use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use orca_core::config::RunConfig;
use orca_tools::git_guard::{GitTrust, NO_HOOKS, TrustedRepository};

const WORKTREE_GIT_TIMEOUT: Duration = Duration::from_secs(120);
const WORKTREE_GIT_RETAINED_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeOutcome {
    pub path: PathBuf,
    pub preserved: bool,
}

#[derive(Debug)]
pub struct WorktreeGuard {
    repo_root: PathBuf,
    path: PathBuf,
    /// The repository the worktree was made in, as [`GitTrust::repository`]
    /// checked it then: the worktree is removed in it.
    repository: TrustedRepository,
    /// The settings of the session that asked for the worktree: its status
    /// is read in the sandbox they give.
    config: Box<RunConfig>,
}

impl WorktreeGuard {
    /// A new worktree for a subagent of a session with `config`, of the
    /// repository git finds from `cwd`. git runs outside the sandbox here,
    /// because it writes the repository's `.git`, which the sandbox keeps
    /// read-only; so it runs only in a repository the session's commands
    /// could not have made or changed (see
    /// [`crate::server::git_trust_for_cwd`]), with the repository named
    /// explicitly, and with no hook and no file system monitor.
    pub fn create(cwd: &Path, config: &RunConfig) -> io::Result<Self> {
        Self::create_with_trust(cwd, &crate::server::git_trust_for_cwd(config, cwd), config)
    }

    fn create_with_trust(cwd: &Path, trust: &GitTrust, config: &RunConfig) -> io::Result<Self> {
        let repository = trust.repository(cwd).map_err(io::Error::other)?;
        let repo_root = repository.work_tree.clone();
        let base = orca_core::project_dirs::project_state_dir(&repo_root).join("worktrees");
        fs::create_dir_all(&base)?;
        let path = base.join(format!("subagent-{}", uuid::Uuid::new_v4()));
        let path_text = path.display().to_string();
        run_checked(
            repository.command(&add_worktree_args(&path_text)),
            &repo_root,
        )?;
        Ok(Self {
            repo_root,
            path,
            repository,
            config: Box::new(config.clone()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    pub fn finish(self) -> io::Result<WorktreeOutcome> {
        let Self {
            path,
            repository,
            config,
            ..
        } = self;
        finish_in(&repository, path, &config)
    }

    /// [`WorktreeGuard::finish`] for a worktree known only from records, as
    /// a detached worker knows its own: the repository at `repo_root` is
    /// checked again, from the worktree's side (what the session's commands
    /// in it can write), before git runs in it outside the sandbox.
    pub fn finish_existing(
        repo_root: PathBuf,
        path: PathBuf,
        config: &RunConfig,
    ) -> io::Result<WorktreeOutcome> {
        let repository = crate::server::git_trust_for_cwd(config, &path)
            .repository(&repo_root)
            .map_err(io::Error::other)?;
        finish_in(&repository, path, config)
    }
}

/// Keeps the worktree at `path` when it has changes and removes it from
/// `repository` otherwise. Its status is read as `git_status` reads one for
/// a session with `config`: in the sandbox the session's commands get.
fn finish_in(
    repository: &TrustedRepository,
    path: PathBuf,
    config: &RunConfig,
) -> io::Result<WorktreeOutcome> {
    let dirty = crate::git_status_tool::worktree_has_changes(config, &path)?;
    if !dirty {
        remove_worktree(repository, &path)?;
    }
    Ok(WorktreeOutcome {
        path,
        preserved: dirty,
    })
}

/// `git worktree add` of a detached worktree at `path`, without the
/// repository's hooks.
fn add_worktree_args(path: &str) -> Vec<&str> {
    let mut args = NO_HOOKS.to_vec();
    args.extend(["worktree", "add", "--detach", path, "HEAD"]);
    args
}

/// `git worktree remove --force` of the worktree at `path`, in
/// `repository`, named explicitly, without the repository's hooks.
fn remove_worktree(repository: &TrustedRepository, path: &Path) -> io::Result<()> {
    let path_text = path.display().to_string();
    let mut args = NO_HOOKS.to_vec();
    args.extend(["worktree", "remove", "--force", &path_text]);
    run_checked(repository.command(&args), &repository.work_tree)
}

/// Runs `command`, a git command for `cwd`, and fails when git fails.
fn run_checked(command: Command, cwd: &Path) -> io::Result<()> {
    let description = describe(&command);
    let output = run(command, cwd)?;
    if output.status.success() && !output.timed_out {
        Ok(())
    } else {
        Err(git_error(&description, &output))
    }
}

fn run(command: Command, cwd: &Path) -> io::Result<orca_tools::process::CommandOutput> {
    let (child, process_job, _receipt) =
        orca_tools::process::spawn_user_trusted(command, "worktree:git", cwd)?;
    orca_tools::process::wait_for_child_output_with_timeout_or_cancel_and_limit(
        child,
        process_job,
        WORKTREE_GIT_TIMEOUT,
        || false,
        WORKTREE_GIT_RETAINED_BYTES,
    )
}

/// The git arguments of `command`, for an error.
fn describe(command: &Command) -> String {
    command
        .get_args()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

fn git_error(description: &str, output: &orca_tools::process::CommandOutput) -> io::Error {
    let stderr = output.stderr_text();
    let stdout = output.stdout_text();
    let reason = if output.timed_out {
        format!("timed out after {}s", WORKTREE_GIT_TIMEOUT.as_secs())
    } else {
        format!("exited with {}", output.status)
    };
    io::Error::other(format!(
        "git {description} {reason}: {}{}",
        stdout.trim(),
        stderr.trim()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_git_output_is_bounded_at_ingress() {
        let repo = tempfile::tempdir().expect("repo");
        let init = Command::new("git")
            .arg("init")
            .current_dir(repo.path())
            .status()
            .expect("git init");
        assert!(init.success());

        let mut command = Command::new("git");
        command
            .args([
                "-c",
                "alias.noisy=!yes x | tr -d '\\n' | head -c 262144",
                "noisy",
            ])
            .current_dir(repo.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let output = run(command, repo.path()).expect("run noisy git alias");

        assert!(output.status.success());
        assert_eq!(output.stdout_observed_bytes, 262_144);
        assert_eq!(output.stdout.len(), WORKTREE_GIT_RETAINED_BYTES);
        assert_eq!(
            output.stdout_omitted_bytes,
            262_144 - WORKTREE_GIT_RETAINED_BYTES
        );
    }

    fn committed_repository() -> tempfile::TempDir {
        let repo = tempfile::tempdir().expect("repo");
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(repo.path())
                .args(args)
                .status()
                .expect("run git");
            assert!(status.success(), "git {}", args.join(" "));
        };
        git(&["init", "-q"]);
        std::fs::write(repo.path().join("tracked.txt"), "one\n").unwrap();
        git(&["add", "tracked.txt"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "init",
        ]);
        repo
    }

    /// A finished worktree is kept only when `git status` shows changes in
    /// it, read on the host where commands run without a sandbox and in the
    /// sandbox otherwise.
    #[test]
    fn a_finished_worktree_is_kept_only_when_it_has_changes() {
        let _home = crate::history::isolated_test_orca_home();
        for mode in [
            orca_core::approval_types::ApprovalMode::FullAuto,
            orca_core::approval_types::ApprovalMode::AutoEdit,
        ] {
            let repo = committed_repository();
            let mut config = crate::runtime_tool_call::tests::test_config();
            config.approval_mode = mode;

            let clean =
                WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &config)
                    .expect("clean worktree");
            let clean_path = clean.path().to_path_buf();
            let changed =
                WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &config)
                    .expect("changed worktree");
            std::fs::write(changed.path().join("tracked.txt"), "two\n").unwrap();

            let clean = clean.finish().expect("finish the clean worktree");
            let changed = changed.finish().expect("finish the changed worktree");

            assert!(!clean.preserved, "{mode:?}");
            assert!(!clean_path.exists(), "{mode:?}");
            assert!(changed.preserved, "{mode:?}");
            assert!(changed.path.join("tracked.txt").exists(), "{mode:?}");
        }
    }

    /// A worktree known only from records, as a detached worker knows its
    /// own, is removed only after its repository passes the check again:
    /// in a sandboxed session a repository in a temporary folder (which the
    /// session's commands can write) is refused, and nothing is removed.
    #[test]
    fn a_worktree_known_from_records_is_checked_again_before_removal() {
        let _home = crate::history::isolated_test_orca_home();
        let repo = committed_repository();
        let mut unconfined = crate::runtime_tool_call::tests::test_config();
        unconfined.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
        let first =
            WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &unconfined)
                .expect("worktree");
        let (repo_root, path) = (first.repo_root().to_path_buf(), first.path().to_path_buf());
        let mut sandboxed = unconfined.clone();
        sandboxed.approval_mode = orca_core::approval_types::ApprovalMode::AutoEdit;

        let refused = WorktreeGuard::finish_existing(repo_root.clone(), path.clone(), &sandboxed)
            .expect_err("a repository the commands can write is checked again");

        assert!(
            refused
                .to_string()
                .contains("refusing to run git outside the sandbox"),
            "{refused}"
        );
        assert!(path.exists(), "nothing was removed");
        let finished = WorktreeGuard::finish_existing(repo_root, path.clone(), &unconfined)
            .expect("unconfined");
        assert!(!finished.preserved);
        assert!(!path.exists());
    }

    /// `git worktree add` names the repository and runs none of its hooks
    /// and no file system monitor.
    #[test]
    fn a_worktree_is_added_without_the_repository_s_hooks() {
        let repository = TrustedRepository {
            program: PathBuf::from("/usr/bin/git"),
            git_dir: PathBuf::from("/repo/.git"),
            work_tree: PathBuf::from("/repo"),
        };

        let command = repository.command(&add_worktree_args("/repo/.risso/worktrees/w"));

        assert_eq!(
            describe(&command),
            "-c safe.bareRepository=explicit -c core.fsmonitor=false --git-dir=/repo/.git \
             --work-tree=/repo -c core.hooksPath=/dev/null worktree add --detach \
             /repo/.risso/worktrees/w HEAD"
        );
    }

    /// A session whose commands run in a sandbox gets no worktree of a
    /// repository they could have made: one that was not there when the
    /// session accepted the workspace.
    #[test]
    fn no_worktree_is_added_for_a_repository_made_after_the_workspace_was_accepted() {
        let repo = committed_repository();
        let trust = GitTrust {
            accepted_git_dir: None,
            writable_roots: Some(vec![repo.path().to_path_buf()]),
        };

        let config = crate::runtime_tool_call::tests::test_config();
        let error =
            WorktreeGuard::create_with_trust(repo.path(), &trust, &config).expect_err("refused");

        assert!(
            error
                .to_string()
                .contains("refusing to run git outside the sandbox"),
            "{error}"
        );
        let accepted = GitTrust {
            accepted_git_dir: orca_tools::git_guard::own_git_dir(repo.path()),
            ..trust
        };
        let guard = WorktreeGuard::create_with_trust(repo.path(), &accepted, &config)
            .expect("accepted repository");
        assert!(guard.path().join("tracked.txt").exists());
    }
}
