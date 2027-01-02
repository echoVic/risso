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
    /// Why the worktree was kept although it may have no changes: its
    /// removal was refused or failed. Shown with the outcome.
    pub kept_because: Option<String>,
}

#[derive(Debug)]
pub struct WorktreeGuard {
    repo_root: PathBuf,
    path: PathBuf,
    /// The repository the worktree was made in, as [`GitTrust::repository`]
    /// checked it then: the worktree is removed in it.
    repository: TrustedRepository,
    /// The git folder that repository keeps for the worktree: its status is
    /// read with it named explicitly.
    admin_dir: PathBuf,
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
    ///
    /// The worktree is made in the repository's `.risso/worktrees` (or the
    /// legacy `.orca/worktrees`), never through a link: a project folder or
    /// `worktrees` folder that is a link is refused, and a worktree that
    /// still resolves outside the repository once made (a link swapped in
    /// meanwhile) is removed again and refused.
    pub fn create(cwd: &Path, config: &RunConfig) -> io::Result<Self> {
        Self::create_with_trust(cwd, &crate::server::git_trust_for_cwd(config, cwd), config)
    }

    fn create_with_trust(cwd: &Path, trust: &GitTrust, config: &RunConfig) -> io::Result<Self> {
        Self::create_in(cwd, trust, config, |_| {})
    }

    /// [`WorktreeGuard::create_with_trust`], with `before_add` run on the
    /// checked `worktrees` folder just before git adds the worktree.
    fn create_in(
        cwd: &Path,
        trust: &GitTrust,
        config: &RunConfig,
        before_add: impl FnOnce(&Path),
    ) -> io::Result<Self> {
        let pinned = config.tools.workspace_read_root.as_deref();
        // git runs in the repository found from `cwd`, so only while `cwd`
        // still leads into the workspace the session accepted.
        if let Some(pinned) = pinned
            && !cwd.canonicalize()?.starts_with(pinned)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                orca_tools::workspace_moved(pinned),
            ));
        }
        let repository = trust.repository(cwd).map_err(io::Error::other)?;
        let repo_root = repository.work_tree.clone();
        let base = worktree_folder(&repo_root)?;
        before_add(&base);
        let path = base.join(format!("subagent-{}", uuid::Uuid::new_v4()));
        let path_text = path.display().to_string();
        run_checked(
            repository.command(&add_worktree_args(&path_text)),
            &repo_root,
        )?;
        if let Err(error) = worktree_inside_repository(&path, &repo_root, pinned) {
            // git removes only a worktree it added, wherever it is; it may
            // know the worktree by the path given or by where it resolves.
            if remove_worktree(&repository, &path).is_err()
                && let Ok(resolved) = path.canonicalize()
            {
                let _ = remove_worktree(&repository, &orca_tools::git_guard::for_git(&resolved));
            }
            return Err(error);
        }
        let admin_dir = match worktree_admin_dir(&repository, &path) {
            Ok(admin_dir) => admin_dir,
            Err(error) => {
                let _ = remove_worktree(&repository, &path);
                return Err(error);
            }
        };
        Ok(Self {
            repo_root,
            path,
            repository,
            admin_dir,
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
            admin_dir,
            config,
            ..
        } = self;
        finish_in(&repository, &admin_dir, path, &config)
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
        let admin_dir = worktree_admin_dir(&repository, &path)?;
        finish_in(&repository, &admin_dir, path, config)
    }
}

/// The folder subagent worktrees of the repository at `repo_root` go in,
/// `.risso/worktrees` (or `.orca/worktrees` where only `.orca` exists),
/// made when missing. Each folder is looked at without following links:
/// one that is a link (on Windows also a junction) is refused, so the
/// folder is the repository's own.
fn worktree_folder(repo_root: &Path) -> io::Result<PathBuf> {
    worktree_folder_with(repo_root, |_| {})
}

/// [`worktree_folder`], with `before_create` run on a missing folder just
/// before it is made.
fn worktree_folder_with(repo_root: &Path, before_create: impl Fn(&Path)) -> io::Result<PathBuf> {
    let project = orca_core::project_dirs::project_state_dir(repo_root);
    let worktrees = project.join("worktrees");
    for folder in [&project, &worktrees] {
        if !existing_folder(folder)? {
            before_create(folder);
            // `create_dir` makes the folder itself and does not follow a
            // link put in its place meanwhile.
            match fs::create_dir(folder) {
                Ok(()) => {}
                // Another subagent's worktree made it meanwhile: it is taken
                // only when it is a real folder.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if !existing_folder(folder)? {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(worktrees)
}

/// Whether `folder`, looked at without following a link, is a folder:
/// `false` when nothing is there, refused when it is a link (on Windows
/// also a junction) or not a folder.
fn existing_folder(folder: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(folder) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "refusing to make a subagent worktree: {} is a link",
                folder.display()
            ),
        )),
        Ok(metadata) if !metadata.is_dir() => Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!(
                "refusing to make a subagent worktree: {} is not a folder",
                folder.display()
            ),
        )),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// The worktree at `path`, resolved, when it lies inside the repository at
/// `repo_root`, resolved, and that repository holds the workspace the
/// session pinned (`pinned`, when it has one): where Risso makes a
/// subagent's worktree. A link swapped in on the way to either would
/// otherwise put the worktree, and the subagent's workspace, elsewhere.
pub(crate) fn worktree_inside_repository(
    path: &Path,
    repo_root: &Path,
    pinned: Option<&Path>,
) -> io::Result<PathBuf> {
    let repository = repo_root.canonicalize()?;
    if let Some(pinned) = pinned
        && !pinned.starts_with(&repository)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "refusing the subagent worktree: the repository at {} no longer holds the workspace the session accepted, {}",
                repository.display(),
                pinned.display()
            ),
        ));
    }
    let worktree = path.canonicalize()?;
    if worktree == repository || !worktree.starts_with(&repository) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "refusing the subagent worktree at {}: it resolves to {}, outside the repository at {}",
                path.display(),
                worktree.display(),
                repository.display()
            ),
        ));
    }
    Ok(worktree)
}

/// The git folder `repository` keeps for the worktree at `path`, among
/// `<common git folder>/worktrees`: the one whose `gitdir` file names
/// `path`'s `.git`, by an absolute path or, as git writes it with
/// `worktree.useRelativePaths`, by one relative to that folder. It is found
/// from the repository's side, which the session's sandboxed commands cannot
/// write; the `.git` file in the worktree, which they can, is not read.
fn worktree_admin_dir(repository: &TrustedRepository, path: &Path) -> io::Result<PathBuf> {
    use std::io::Read;

    let worktree = path.canonicalize()?;
    for entry in fs::read_dir(repository.common_dir.join("worktrees"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let admin_dir = entry.path();
        let mut named = String::new();
        let read = fs::File::open(admin_dir.join("gitdir"))
            .and_then(|file| file.take(GITDIR_FILE_BYTES).read_to_string(&mut named));
        if read.is_err() {
            continue;
        }
        let named = admin_dir.join(named.trim());
        if named.file_name() == Some(std::ffi::OsStr::new(".git"))
            && named.parent().and_then(|folder| folder.canonicalize().ok())
                == Some(worktree.clone())
        {
            return Ok(admin_dir);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "found no git folder the repository keeps for the worktree at {}",
            path.display()
        ),
    ))
}

/// The most of a worktree's `gitdir` file read to find the folder it names.
const GITDIR_FILE_BYTES: u64 = 4096;

/// Keeps the worktree at `path` when it has changes and removes it from
/// `repository` otherwise. Its status is read as `git_status` reads one for
/// a session with `config`, in the sandbox the session's commands get, with
/// `admin_dir`, the git folder the repository keeps for the worktree, named
/// explicitly. Refused, keeping the worktree, once a grant has opened the
/// repository's git folders for the session's commands to write.
fn finish_in(
    repository: &TrustedRepository,
    admin_dir: &Path,
    path: PathBuf,
    config: &RunConfig,
) -> io::Result<WorktreeOutcome> {
    // A grant can have come since the repository was checked. git runs for
    // it below on the host, and on Windows the check runs in a sandbox that
    // lets the network through, so only while none has.
    crate::server::git_trust_for_cwd(config, &path)
        .refuse_opened(repository)
        .map_err(io::Error::other)?;
    let named = crate::git_status_tool::NamedRepository {
        program: &repository.program,
        git_dir: admin_dir,
        common_dir: &repository.common_dir,
    };
    let dirty = crate::git_status_tool::worktree_has_changes(config, &path, &named)?;
    if !dirty {
        #[cfg(test)]
        tests::before_removal_check();
        // Reading the status can take seconds, and a grant can come
        // meanwhile: git removes the worktree only while none has.
        crate::server::git_trust_for_cwd(config, &path)
            .refuse_opened(repository)
            .map_err(io::Error::other)?;
        remove_worktree(repository, &path)?;
    }
    Ok(WorktreeOutcome {
        path,
        preserved: dirty,
        kept_because: None,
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

    thread_local! {
        /// Runs in [`finish_in`] after the status is read, before the check
        /// that comes right before the removal.
        static BEFORE_REMOVAL_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
    }

    pub(super) fn before_removal_check() {
        if let Some(run) = BEFORE_REMOVAL_CHECK.with(|hook| hook.borrow_mut().take()) {
            run();
        }
    }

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
        commit_repository_in(repo.path());
        repo
    }

    /// On Windows, trusts `folder` in the test home: git cannot start in
    /// the sandbox of a folder that is not trusted there, so a worktree's
    /// status is read only in a trusted one (see `crate::git_status_tool`).
    fn trust_on_windows(folder: &Path) {
        if cfg!(windows) {
            orca_core::config::folder_trust::set_trust_with_config_dir(
                folder,
                crate::history::isolated_test_orca_home(),
                orca_core::config::folder_trust::TrustLevel::Trusted,
            )
            .unwrap();
        }
    }

    /// Makes `folder` a repository with one commit.
    fn commit_repository_in(folder: &Path) {
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(folder)
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .status()
                .expect("run git");
            assert!(status.success(), "git {}", args.join(" "));
        };
        git(&["init", "-q"]);
        std::fs::write(folder.join("tracked.txt"), "one\n").unwrap();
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
            trust_on_windows(repo.path());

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

    /// A worktree with changes is kept whatever repository git's variables
    /// in Risso's environment name: its status is read in the worktree, the
    /// repository its removal names, on the host and in the sandbox.
    #[test]
    fn a_changed_worktree_is_kept_whatever_repository_the_environment_names() {
        const CHILD: &str = "ORCA_TEST_WORKTREE_GIT_DIR_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let _home = crate::history::isolated_test_orca_home();
            for mode in [
                orca_core::approval_types::ApprovalMode::FullAuto,
                orca_core::approval_types::ApprovalMode::AutoEdit,
            ] {
                let repo = committed_repository();
                let mut config = crate::runtime_tool_call::tests::test_config();
                config.approval_mode = mode;
                trust_on_windows(repo.path());
                let changed =
                    WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &config)
                        .expect("worktree");
                std::fs::write(changed.path().join("tracked.txt"), "two\n").unwrap();

                let outcome = changed.finish().expect("finish the worktree");

                assert!(outcome.preserved, "{mode:?}");
                assert!(outcome.path.join("tracked.txt").exists(), "{mode:?}");
            }
            return;
        }
        let clean = committed_repository();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "worktree::tests::a_changed_worktree_is_kept_whatever_repository_the_environment_names",
            ])
            .env(CHILD, "1")
            .env("GIT_DIR", clean.path().join(".git"))
            .env("GIT_WORK_TREE", clean.path())
            // The child takes its own test home, as every test process does.
            .env_remove("ORCA_HOME")
            .env_remove("RISSO_HOME")
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A worktree's status is read from the git folder the repository keeps
    /// for it, not through the `.git` file in the worktree, which the
    /// subagent's commands can rewrite: pointing that file at a clean
    /// repository does not hide the worktree's changes.
    #[test]
    fn a_rewritten_git_file_does_not_hide_a_worktree_s_changes() {
        let _home = crate::history::isolated_test_orca_home();
        for mode in [
            orca_core::approval_types::ApprovalMode::FullAuto,
            orca_core::approval_types::ApprovalMode::AutoEdit,
        ] {
            let repo = committed_repository();
            let mut config = crate::runtime_tool_call::tests::test_config();
            config.approval_mode = mode;
            trust_on_windows(repo.path());
            let changed =
                WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &config)
                    .expect("worktree");
            std::fs::write(changed.path().join("tracked.txt"), "two\n").unwrap();
            // A clean repository whose tracked.txt says what the worktree's
            // says now.
            let decoy = committed_repository();
            std::fs::write(decoy.path().join("tracked.txt"), "two\n").unwrap();
            let commit = Command::new("git")
                .current_dir(decoy.path())
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "commit",
                    "-qam",
                    "two",
                ])
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .status()
                .unwrap();
            assert!(commit.success());
            let decoy_git_dir = decoy.path().join(".git").display().to_string();
            std::fs::write(
                changed.path().join(".git"),
                format!("gitdir: {}\n", decoy_git_dir.replace('\\', "/")),
            )
            .unwrap();

            let outcome = changed.finish().expect("finish the worktree");

            assert!(outcome.preserved, "{mode:?}");
            assert!(outcome.path.join("tracked.txt").exists(), "{mode:?}");
        }
    }

    /// Whether this git records a worktree by a relative path when
    /// `worktree.useRelativePaths` is set: git 2.48 and later.
    fn git_records_relative_worktree_paths() -> bool {
        let output = Command::new("git").arg("--version").output().unwrap();
        let version = String::from_utf8_lossy(&output.stdout);
        let mut numbers = version
            .split_whitespace()
            .nth(2)
            .unwrap_or_default()
            .split('.')
            .map(|number| number.parse::<u32>().unwrap_or(0));
        (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0)) >= (2, 48)
    }

    /// With `worktree.useRelativePaths`, git records a worktree in the
    /// repository's git folder by a path relative to that record: the
    /// worktree's git folder is still found, so the worktree is made, and
    /// removed when it is finished, on the host and in the sandbox.
    #[test]
    fn a_worktree_git_records_by_a_relative_path_is_found() {
        if !git_records_relative_worktree_paths() {
            eprintln!("skipped: this git records worktrees by absolute paths only");
            return;
        }
        let _home = crate::history::isolated_test_orca_home();
        for mode in [
            orca_core::approval_types::ApprovalMode::FullAuto,
            orca_core::approval_types::ApprovalMode::AutoEdit,
        ] {
            let repo = committed_repository();
            let set = Command::new("git")
                .current_dir(repo.path())
                .args(["config", "worktree.useRelativePaths", "true"])
                .status()
                .unwrap();
            assert!(set.success());
            let mut config = crate::runtime_tool_call::tests::test_config();
            config.approval_mode = mode;
            trust_on_windows(repo.path());

            let guard =
                WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &config)
                    .expect("a worktree recorded by a relative path is found");

            let record = fs::read_to_string(guard.admin_dir.join("gitdir")).unwrap();
            assert!(Path::new(record.trim()).is_relative(), "{mode:?}: {record}");
            let path = guard.path().to_path_buf();
            let outcome = guard.finish().expect("finish the worktree");
            assert!(!outcome.preserved, "{mode:?}");
            assert!(!path.exists(), "{mode:?}");
        }
    }

    /// A grant that opens the repository's git folder for the session's
    /// commands after a worktree of it was made, such as a
    /// `request_permissions` approval, keeps git outside the sandbox away
    /// from the repository when the worktree is finished: the finish is
    /// refused, and the worktree is kept.
    #[test]
    fn a_worktree_whose_repository_a_grant_opened_since_is_kept() {
        let _home = crate::history::isolated_test_orca_home();
        let repo = committed_repository();
        let mut config = crate::runtime_tool_call::tests::test_config();
        config.approval_mode = orca_core::approval_types::ApprovalMode::AutoEdit;
        trust_on_windows(repo.path());
        let guard = WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &config)
            .expect("worktree");
        let path = guard.path().to_path_buf();
        let mut overlay = crate::runtime_permission::TurnPermissionOverlay::default();
        overlay.merge_permissions(&crate::protocol::RequestPermissionProfile {
            file_system: Some(crate::protocol::RequestFileSystemPermissions {
                read: None,
                write: Some(vec![repo.path().join(".git")]),
                entries: None,
            }),
            network: None,
        });

        let error = guard.finish().expect_err("refused");

        assert!(
            error
                .to_string()
                .contains("request_permissions approval opened"),
            "{error}"
        );
        assert!(path.join("tracked.txt").exists(), "the worktree is kept");
    }

    /// A grant that opens the repository's git folder while the finished
    /// worktree's status is read keeps the worktree too: the check runs
    /// again right before git removes it.
    #[test]
    fn a_worktree_whose_repository_a_grant_opened_during_the_status_read_is_kept() {
        let _home = crate::history::isolated_test_orca_home();
        let repo = committed_repository();
        let mut config = crate::runtime_tool_call::tests::test_config();
        config.approval_mode = orca_core::approval_types::ApprovalMode::AutoEdit;
        trust_on_windows(repo.path());
        let guard = WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &config)
            .expect("worktree");
        let path = guard.path().to_path_buf();
        let git_dir = repo.path().join(".git");
        BEFORE_REMOVAL_CHECK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                crate::runtime_permission::note_metadata_opened(&git_dir);
            }));
        });

        let error = guard.finish().expect_err("refused");

        assert!(
            error
                .to_string()
                .contains("request_permissions approval opened"),
            "{error}"
        );
        assert!(path.join("tracked.txt").exists(), "the worktree is kept");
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

    fn unconfined_config() -> RunConfig {
        let mut config = crate::runtime_tool_call::tests::test_config();
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
        config
    }

    /// Worktrees are made only inside the repository: a project folder
    /// (`.risso`, or `.orca` where only it exists) or its `worktrees`
    /// folder that is a link is refused, and nothing is made where it
    /// leads.
    #[test]
    fn no_worktree_is_made_through_a_linked_project_folder() {
        let _home = crate::history::isolated_test_orca_home();
        let config = unconfined_config();
        for linked in [".risso", ".orca", ".risso/worktrees"] {
            let repo = committed_repository();
            let outside = tempfile::tempdir().unwrap();
            if linked == ".risso/worktrees" {
                fs::create_dir(repo.path().join(".risso")).unwrap();
            }
            crate::runtime_normal_tool::link_folder_for_test(
                &repo.path().join(linked),
                outside.path(),
            );

            let error =
                WorktreeGuard::create_with_trust(repo.path(), &GitTrust::default(), &config)
                    .expect_err(linked);

            assert!(error.to_string().contains("is a link"), "{linked}: {error}");
            assert_eq!(
                fs::read_dir(outside.path()).unwrap().count(),
                0,
                "{linked}: nothing is made outside"
            );
        }
    }

    /// A session whose commands run in the sandbox of a folder the person
    /// has not trusted gets no worktree: making one would run git, and with
    /// it the repository's configuration, outside the sandbox. Nothing is
    /// made.
    #[test]
    fn no_worktree_is_made_in_a_folder_that_is_not_trusted() {
        let _home = crate::history::isolated_test_orca_home();
        let repo = committed_repository();
        let mut config = crate::runtime_tool_call::tests::test_config();
        config.approval_mode = orca_core::approval_types::ApprovalMode::AutoEdit;
        crate::command::config::accept_workspace(&mut config, repo.path()).unwrap();

        let error = WorktreeGuard::create(repo.path(), &config).expect_err("refused");

        assert!(error.to_string().contains("not trusted"), "{error}");
        assert!(!repo.path().join(".risso").exists(), "nothing is made");
    }

    /// A repository the session accepted, in a folder its commands can
    /// write, could have its path given to another folder between the check
    /// and git: it gets no worktree, and nothing is made in it.
    #[test]
    fn no_worktree_is_made_for_an_accepted_repository_in_a_writable_folder() {
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().join("repo");
        fs::create_dir(&repo).unwrap();
        commit_repository_in(&repo);
        let trust = GitTrust {
            accepted_git_dir: orca_tools::git_guard::own_git_dir(&repo),
            writable_roots: Some(vec![fixture.path().to_path_buf()]),
            folder_untrusted: false,
            opened_metadata: Vec::new(),
        };

        let config = crate::runtime_tool_call::tests::test_config();
        let error = WorktreeGuard::create_with_trust(&repo, &trust, &config).expect_err("refused");

        assert!(
            error
                .to_string()
                .contains("worktree isolation is not available"),
            "{error}"
        );
        assert!(!repo.join(".risso").exists(), "nothing is made");
    }

    /// No worktree is made, and git does not run, once the workspace path
    /// leads somewhere other than the folder the session accepted.
    #[test]
    fn no_worktree_is_made_after_the_workspace_moved() {
        let _home = crate::history::isolated_test_orca_home();
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        commit_repository_in(&workspace);
        let mut config = unconfined_config();
        crate::command::config::accept_workspace(&mut config, &workspace).unwrap();
        fs::rename(&workspace, fixture.path().join("moved")).unwrap();
        let other = committed_repository();
        crate::runtime_normal_tool::link_folder_for_test(&workspace, other.path());

        let error = WorktreeGuard::create_with_trust(&workspace, &GitTrust::default(), &config)
            .expect_err("refused");

        assert!(
            error.to_string().contains("workspace path changed"),
            "{error}"
        );
        assert!(
            !other.path().join(".risso").exists(),
            "nothing is made in the repository the path leads to now"
        );
    }

    /// Another subagent's worktree can make the folder between the look and
    /// the making: it is looked at again, and taken only when it is a real
    /// folder, never a link.
    #[test]
    fn a_worktree_folder_made_meanwhile_is_taken_only_when_it_is_a_real_folder() {
        let repo = tempfile::tempdir().unwrap();
        let made = worktree_folder_with(repo.path(), |folder| {
            fs::create_dir(folder).unwrap();
        })
        .expect("a folder made meanwhile is taken");
        assert_eq!(made, repo.path().join(".risso/worktrees"));
        assert!(fs::symlink_metadata(&made).unwrap().is_dir());

        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let error = worktree_folder_with(repo.path(), |folder| {
            crate::runtime_normal_tool::link_folder_for_test(folder, outside.path());
        })
        .expect_err("a link made meanwhile is refused");
        assert!(error.to_string().contains("is a link"), "{error}");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    /// A `worktrees` folder swapped for a link after it was checked, before
    /// git makes the worktree, is caught once the worktree exists: one that
    /// resolves outside the repository is removed again and refused.
    #[test]
    fn a_worktree_made_outside_the_repository_is_removed_and_refused() {
        let _home = crate::history::isolated_test_orca_home();
        let repo = committed_repository();
        let outside = tempfile::tempdir().unwrap();

        let error = WorktreeGuard::create_in(
            repo.path(),
            &GitTrust::default(),
            &unconfined_config(),
            |base| {
                fs::remove_dir(base).unwrap();
                crate::runtime_normal_tool::link_folder_for_test(base, outside.path());
            },
        )
        .expect_err("refused");

        assert!(
            error.to_string().contains("outside the repository"),
            "{error}"
        );
        assert_eq!(
            fs::read_dir(outside.path()).unwrap().count(),
            0,
            "the worktree made outside is removed"
        );
        let listed = Command::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&listed.stdout);
        assert_eq!(
            listed
                .lines()
                .filter(|line| line.starts_with("worktree "))
                .count(),
            1,
            "{listed}"
        );
    }

    /// `git worktree add` names the repository and runs none of its hooks
    /// and no file system monitor.
    #[test]
    fn a_worktree_is_added_without_the_repository_s_hooks() {
        let repository = TrustedRepository {
            program: PathBuf::from("/usr/bin/git"),
            git_dir: PathBuf::from("/repo/.git"),
            work_tree: PathBuf::from("/repo"),
            common_dir: PathBuf::from("/repo/.git"),
            search_path: None,
        };

        let command = repository.command(&add_worktree_args("/repo/.risso/worktrees/w"));

        assert_eq!(
            describe(&command),
            "-c safe.bareRepository=explicit -c core.fsmonitor=false --git-dir=/repo/.git \
             --work-tree=/repo -c core.hooksPath=/dev/null worktree add --detach \
             /repo/.risso/worktrees/w HEAD"
        );
    }

    /// A repository whose git folder a permission profile or a
    /// `request_permissions` approval opened for the session's commands to
    /// write gets no worktree, the workspace's own as accepted too: they
    /// could have changed its configuration, which git would run outside the
    /// sandbox. It is refused before git adds anything, and nothing is made;
    /// without such a grant the worktree is made.
    #[test]
    fn no_worktree_is_made_for_a_repository_whose_git_folder_a_grant_opened() {
        let repo = committed_repository();
        let accepted = GitTrust {
            accepted_git_dir: orca_tools::git_guard::own_git_dir(repo.path()),
            writable_roots: Some(vec![repo.path().to_path_buf()]),
            folder_untrusted: false,
            opened_metadata: Vec::new(),
        };
        let opened = GitTrust {
            opened_metadata: vec![repo.path().join(".git")],
            ..accepted.clone()
        };
        let config = crate::runtime_tool_call::tests::test_config();

        let error =
            WorktreeGuard::create_with_trust(repo.path(), &opened, &config).expect_err("refused");

        assert!(
            error
                .to_string()
                .contains("request_permissions approval opened"),
            "{error}"
        );
        assert!(!repo.path().join(".risso").exists(), "nothing is made");
        let guard = WorktreeGuard::create_with_trust(repo.path(), &accepted, &config)
            .expect("no grant opened the git folder");
        assert!(guard.path().join("tracked.txt").exists());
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
            folder_untrusted: false,
            opened_metadata: Vec::new(),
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
