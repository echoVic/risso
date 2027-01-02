use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// Git's repository-local environment (git rev-parse --local-env-vars).
const GIT_LOCAL_ENV: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

#[derive(Debug)]
pub(crate) struct GitCommandResult {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub output_omitted: bool,
    pub stdout_omitted: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub(crate) fn run_git(
    workspace: &Path,
    args: &[&str],
    label: &'static str,
    timeout: Duration,
    limit: usize,
) -> io::Result<GitCommandResult> {
    run_git_with_index(workspace, args, label, timeout, limit, None)
}

pub(crate) fn run_git_with_index(
    workspace: &Path,
    args: &[&str],
    label: &'static str,
    timeout: Duration,
    limit: usize,
    index: Option<&Path>,
) -> io::Result<GitCommandResult> {
    run_git_read(workspace, args, label, timeout, limit, index, || false)
}

pub(crate) fn run_git_read(
    workspace: &Path,
    args: &[&str],
    label: &'static str,
    timeout: Duration,
    limit: usize,
    index: Option<&Path>,
    should_cancel: impl Fn() -> bool,
) -> io::Result<GitCommandResult> {
    let mut command = read_command(workspace, args, index)?;
    orca_tools::process::prepare_non_interactive_command(&mut command);
    collect_output(
        orca_tools::process::spawn_user_trusted(command, label, workspace)?,
        timeout,
        limit,
        should_cancel,
    )
}

#[allow(
    dead_code,
    reason = "Work location connects the new Git operations in Task 5"
)]
pub(crate) enum GitWrite<'a> {
    AddWorktree {
        path: &'a str,
        branch: &'a str,
    },
    RemoveWorktree {
        path: &'a str,
        force: bool,
    },
    PruneWorktrees,
    DeleteMergedBranch {
        branch: &'a str,
    },
    SwitchBranch {
        branch: &'a str,
    },
    CreateAndSwitchBranch {
        branch: &'a str,
    },
    Stage(&'a [&'a str]),
    RestoreStaged(&'a [&'a str]),
    RemoveIndex(&'a [&'a str]),
    StoreBlob {
        path: Option<&'a str>,
        bytes: &'a [u8],
    },
    SetIndex {
        mode: &'a str,
        id: &'a str,
        path: &'a str,
        add: bool,
    },
    Commit {
        message: &'a str,
        reflog_action: Option<&'a str>,
    },
    Push {
        tip: &'a str,
        remote: &'a str,
        destination: &'a str,
    },
    SetUpstream {
        upstream: &'a str,
        branch: &'a str,
    },
}

pub(crate) fn run_git_write(
    workspace: &Path,
    operation: GitWrite<'_>,
    label: &'static str,
    timeout: Duration,
) -> io::Result<GitCommandResult> {
    run_git_write_with_index(workspace, operation, label, timeout, None)
}

pub(crate) fn run_git_write_with_index(
    workspace: &Path,
    operation: GitWrite<'_>,
    label: &'static str,
    timeout: Duration,
    index: Option<&Path>,
) -> io::Result<GitCommandResult> {
    run_git_write_inner(workspace, operation, label, timeout, index, || false)
}

pub(crate) fn run_git_write_controlled(
    workspace: &Path,
    operation: GitWrite<'_>,
    label: &'static str,
    timeout: Duration,
    should_cancel: impl Fn() -> bool,
) -> io::Result<GitCommandResult> {
    run_git_write_inner(workspace, operation, label, timeout, None, should_cancel)
}

fn run_git_write_inner(
    workspace: &Path,
    operation: GitWrite<'_>,
    label: &'static str,
    timeout: Duration,
    index: Option<&Path>,
    should_cancel: impl Fn() -> bool,
) -> io::Result<GitCommandResult> {
    let reflog_action = match operation {
        GitWrite::Commit { reflog_action, .. } => reflog_action,
        _ => None,
    };
    let pushing = matches!(operation, GitWrite::Push { .. });
    let checking_worktree_diagnostics = matches!(
        operation,
        GitWrite::AddWorktree { .. } | GitWrite::DeleteMergedBranch { .. }
    );
    let worktree_path;
    let argument;
    let mirror_config;
    let (args, input) = match operation {
        GitWrite::AddWorktree { path, branch } => {
            worktree_path = worktree_path_argument(path)?;
            (
                vec![
                    "worktree",
                    "add",
                    "-b",
                    branch,
                    "--",
                    &worktree_path,
                    "HEAD",
                ],
                None,
            )
        }
        GitWrite::RemoveWorktree { path, force } => {
            worktree_path = worktree_path_argument(path)?;
            let mut args = vec!["worktree", "remove"];
            if force {
                args.push("--force");
            }
            args.extend(["--", &worktree_path]);
            (args, None)
        }
        GitWrite::PruneWorktrees => (vec!["worktree", "prune"], None),
        GitWrite::DeleteMergedBranch { branch } => (vec!["branch", "-d", "--", branch], None),
        GitWrite::SwitchBranch { branch } => (vec!["switch", "--", branch], None),
        GitWrite::CreateAndSwitchBranch { branch } => (vec!["switch", "-c", branch, "--"], None),
        GitWrite::Stage(paths) => (
            [&["--literal-pathspecs", "add", "--"][..], paths].concat(),
            None,
        ),
        GitWrite::RestoreStaged(paths) => (
            [
                &["--literal-pathspecs", "restore", "--staged", "--"][..],
                paths,
            ]
            .concat(),
            None,
        ),
        // Remove exact index entries without descending into replacement directories.
        GitWrite::RemoveIndex(paths) => (
            [&["update-index", "--force-remove", "--"][..], paths].concat(),
            None,
        ),
        GitWrite::StoreBlob { path, bytes } => {
            argument = path.map(|path| format!("--path={path}"));
            (
                vec![
                    "hash-object",
                    "-w",
                    argument.as_deref().unwrap_or("--no-filters"),
                    "--stdin",
                ],
                Some(bytes),
            )
        }
        GitWrite::SetIndex {
            mode,
            id,
            path,
            add,
        } => {
            let mut args = vec!["update-index"];
            if add {
                args.push("--add");
            }
            argument = Some(format!("{mode},{id},{path}"));
            args.extend(["--cacheinfo", argument.as_deref().unwrap()]);
            (args, None)
        }
        GitWrite::Commit { message, .. } => (vec!["commit", "-F", "-"], Some(message.as_bytes())),
        GitWrite::Push {
            tip,
            remote,
            destination,
        } => {
            mirror_config = format!("remote.{remote}.mirror=false");
            let mut args = vec![
                "-c",
                "credential.interactive=false",
                "-c",
                &mirror_config,
                "push",
                "--porcelain",
                "--no-follow-tags",
                "--no-recurse-submodules",
                "--no-mirror",
            ];
            argument = Some(format!("{tip}:refs/heads/{destination}"));
            args.extend(["--", remote, argument.as_deref().unwrap()]);
            (args, None)
        }
        GitWrite::SetUpstream { upstream, branch } => {
            argument = Some(format!("--set-upstream-to={upstream}"));
            (
                vec!["branch", argument.as_deref().unwrap(), "--", branch],
                None,
            )
        }
    };
    // No bare repository found by searching and no file system monitor
    // program, as for reads; the hooks of a repository the person writes
    // to run as they do for their own git.
    let guarded: Vec<&str> = orca_tools::git_guard::GUARD_ARGS
        .iter()
        .copied()
        .chain(args.iter().copied())
        .collect();
    let mut command = git_command(workspace, &guarded)?;
    if let Some(index) = index {
        set_git_index_file(&mut command, index)?;
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    if let Some(action) = reflog_action {
        command.env("GIT_REFLOG_ACTION", action);
    }
    if checking_worktree_diagnostics {
        // Worktree operations distinguish specific Git refusals from other failures.
        command.env("LC_ALL", "C");
    }
    if pushing {
        if std::env::var_os("GIT_SSH_COMMAND").is_none() && std::env::var_os("GIT_SSH").is_none() {
            let configured = run_git(
                workspace,
                &["config", "--get", "core.sshCommand"],
                label,
                Duration::from_secs(2),
                1024,
            )?;
            if configured.exit_code == Some(1) {
                command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
            }
        }
        // Configured credential helpers can supply credentials without a prompt.
        command
            .env("LC_ALL", "C")
            .env("GIT_ASKPASS", "")
            .env("SSH_ASKPASS_REQUIRE", "never");
    }
    if should_cancel() {
        return Ok(GitCommandResult {
            success: false,
            exit_code: None,
            timed_out: false,
            cancelled: true,
            output_omitted: false,
            stdout_omitted: false,
            stdout: Vec::new(),
            stderr: Vec::new(),
        });
    }
    let started = Instant::now();
    let mut launched =
        orca_tools::process::spawn_user_trusted_without_terminal(command, label, workspace)?;
    let mut stdin_written = None;
    let (allow_eof, wait_to_close) = std::sync::mpsc::channel::<()>();
    let allow_eof = std::cell::Cell::new(Some(allow_eof));
    if let Some((input, mut stdin)) = input.zip(launched.0.stdin.take()) {
        let input = input.to_vec();
        let (report, written) = std::sync::mpsc::channel();
        stdin_written = Some(written);
        // Keep the pipe open until the collector confirms the completed write
        // is still within its deadline and has not been cancelled.
        if let Err(error) = std::thread::Builder::new()
            .name("orca-tui-git-stdin".into())
            .spawn(move || {
                let _ = report.send(stdin.write_all(&input));
                let _ = wait_to_close.recv();
                drop(stdin);
            })
        {
            orca_tools::process::terminate_child_tree(&mut launched.0, &launched.1);
            let _ = launched.0.wait();
            return Err(error);
        }
    }
    let stdin_result = std::cell::Cell::new(None);
    let output = collect_output(
        launched,
        timeout.saturating_sub(started.elapsed()),
        64 * 1024,
        || {
            if should_cancel() {
                return true;
            }
            if started.elapsed() < timeout
                && let Some(written) = &stdin_written
                && let Ok(result) = written.try_recv()
            {
                let allow = result.is_ok();
                stdin_result.set(Some(result));
                if allow && let Some(permit) = allow_eof.take() {
                    let _ = permit.send(());
                }
            }
            false
        },
    )?;
    drop(allow_eof.take());
    if output.success && !output.timed_out && !output.cancelled && stdin_written.is_some() {
        stdin_result.into_inner().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Git closed before reading its input.",
            )
        })??;
    }
    Ok(output)
}

fn worktree_path_argument(path: &str) -> io::Result<std::borrow::Cow<'_, str>> {
    #[cfg(windows)]
    return orca_platform::fs::ordinary_windows_path(path)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error));
    #[cfg(not(windows))]
    Ok(std::borrow::Cow::Borrowed(path))
}

/// A git read in `workspace`: it writes no index (`GIT_OPTIONAL_LOCKS=0`),
/// takes no folder that only looks like a bare repository for the
/// workspace's repository, and starts no file system monitor program, so a
/// repository made in the workspace cannot start one on its own.
fn read_command(workspace: &Path, args: &[&str], index: Option<&Path>) -> io::Result<Command> {
    let guarded: Vec<&str> = orca_tools::git_guard::GUARD_ARGS
        .iter()
        .copied()
        .chain(args.iter().copied())
        .collect();
    let mut command = git_command(workspace, &guarded)?;
    command.env("GIT_OPTIONAL_LOCKS", "0");
    if let Some(index) = index {
        set_git_index_file(&mut command, index)?;
    }
    Ok(command)
}

/// Names a git program for the TUI's own tests that stand in for git; read
/// only in test builds.
#[cfg(test)]
const TEST_GIT_PROGRAM: &str = "ORCA_TEST_GIT_PROGRAM";

/// The git the TUI runs for `workspace`, by its path. The TUI runs git
/// outside every sandbox, so the git is looked up outside the folders a
/// session's sandboxed commands can write whatever its settings:
/// `workspace` and the temporary folders.
fn git_program(workspace: &Path) -> io::Result<PathBuf> {
    #[cfg(test)]
    if let Some(program) = std::env::var_os(TEST_GIT_PROGRAM) {
        return Ok(PathBuf::from(program));
    }
    git_program_on(workspace, std::env::var_os("PATH").as_deref())
}

/// [`git_program`] on the search path `path`.
fn git_program_on(workspace: &Path, path: Option<&OsStr>) -> io::Result<PathBuf> {
    orca_tools::git_guard::git_program_in(path, &lookup_roots(workspace))
        .map_err(|error| io::Error::new(io::ErrorKind::NotFound, error))
}

/// The folders a session's sandboxed commands may have written that the
/// TUI has learned of so far ([`note_guard_roots`]): the ones the session's
/// settings give them, beyond the workspace and the temporary folders.
static GUARD_ROOTS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Adds `roots`, folders a session's sandboxed commands can write, to those
/// no git the TUI runs is looked up in. They stay for as long as the TUI
/// runs: what was writable once may already hold a planted program.
pub(crate) fn note_guard_roots(roots: &[PathBuf]) {
    let mut known = GUARD_ROOTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for root in roots {
        if !known.contains(root) {
            known.push(root.clone());
        }
    }
}

/// The folders git is not looked up in for `workspace`: the workspace, the
/// temporary folders, the ones [`note_guard_roots`] added, and the ones an
/// approval or a permission profile opened in this process.
fn lookup_roots(workspace: &Path) -> Vec<PathBuf> {
    let mut roots = vec![workspace.to_path_buf()];
    roots.extend(orca_tools::git_guard::temporary_roots());
    roots.extend(
        GUARD_ROOTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned(),
    );
    roots.extend(crate::surface_actions::TuiHostActions::opened_folders());
    roots
}

fn git_command(workspace: &Path, args: &[&str]) -> io::Result<Command> {
    #[cfg(windows)]
    let ordinary = workspace
        .to_str()
        .and_then(|path| orca_platform::fs::ordinary_windows_path(path).ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "The workspace path is too long or unusable by Git on Windows.",
            )
        })?;
    let program = git_program(workspace)?;
    #[cfg(windows)]
    let workspace = Path::new(ordinary.as_ref());
    let mut command = Command::new(program);
    command
        .current_dir(workspace)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in GIT_LOCAL_ENV {
        command.env_remove(name);
    }
    // The content filters and hooks the repository names are not looked up
    // where the session's commands could have put a program by that name.
    orca_tools::process::narrow_search_path(&mut command, Some(&lookup_roots(workspace)));
    Ok(command)
}

fn set_git_index_file(command: &mut Command, index: &Path) -> io::Result<()> {
    // Git for Windows can silently see an empty index with a verbatim path.
    #[cfg(windows)]
    let ordinary = index
        .to_str()
        .and_then(|path| orca_platform::fs::ordinary_windows_path(path).ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "The repository path is too long or unusable by Git on Windows.",
            )
        })?;
    #[cfg(windows)]
    let index = Path::new(ordinary.as_ref());
    command.env("GIT_INDEX_FILE", index);
    Ok(())
}

fn collect_output(
    (child, process_job, _): (
        std::process::Child,
        orca_platform::process::ProcessJob,
        orca_core::capability::CapabilityReceipt,
    ),
    timeout: Duration,
    limit: usize,
    should_cancel: impl Fn() -> bool,
) -> io::Result<GitCommandResult> {
    let output = orca_tools::process::wait_for_background_child_output_or_cancel(
        child,
        process_job,
        timeout,
        limit,
        should_cancel,
    )?;
    let stdout_omitted = output.stdout_omitted_bytes > 0;
    let output_omitted = output.output_was_omitted();
    let mut stdout = output.stdout;
    if stdout_omitted {
        stdout.truncate(output.stdout_head_bytes);
    }
    Ok(GitCommandResult {
        success: output.status.success(),
        exit_code: output.status.code(),
        timed_out: output.timed_out,
        cancelled: output.termination == orca_tools::process::CommandTermination::Cancelled,
        output_omitted,
        stdout_omitted,
        stdout,
        stderr: output.stderr,
    })
}

const LOCATION_READ_TIMEOUT: Duration = Duration::from_secs(10);
const LOCATION_WRITE_TIMEOUT: Duration = Duration::from_secs(120);
const LOCATION_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

pub(crate) fn read_location_git(cwd: &Path, args: &[&str]) -> Result<GitCommandResult, String> {
    let output = run_git_read(
        cwd,
        args,
        "tui:git-location",
        LOCATION_READ_TIMEOUT,
        LOCATION_OUTPUT_LIMIT,
        None,
        || false,
    )
    .map_err(|error| location_git_error(args[0], &error.to_string()))?;
    if output.timed_out || output.cancelled || output.stdout_omitted {
        return Err(location_git_failure(args[0], &output));
    }
    Ok(output)
}

pub(crate) fn location_git_stdout(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = read_location_git(cwd, args)?;
    if !output.success {
        return Err(location_git_failure(args[0], &output));
    }
    String::from_utf8(output.stdout)
        .map_err(|error| location_git_error(args[0], &error.to_string()))
}

pub(crate) fn write_location_git(
    cwd: &Path,
    op: &str,
    write: GitWrite<'_>,
) -> Result<GitCommandResult, String> {
    run_git_write(cwd, write, "tui:git-location", LOCATION_WRITE_TIMEOUT)
        .map_err(|error| location_git_error(op, &error.to_string()))
}

pub(crate) fn location_write_succeeded(output: &GitCommandResult) -> bool {
    output.success && !output.timed_out && !output.cancelled
}

pub(crate) fn location_git_failure(op: &str, output: &GitCommandResult) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = if output.timed_out {
        "timed out"
    } else if output.cancelled {
        "cancelled"
    } else if output.stdout_omitted {
        "output exceeded the read limit"
    } else if stderr.is_empty() {
        "no error details from Git"
    } else {
        &stderr
    };
    location_git_error(op, reason)
}

pub(crate) fn location_git_error(op: &str, reason: &str) -> String {
    format!(
        "git {op} failed: {}",
        reason.lines().next().unwrap_or(reason)
    )
}

#[cfg(test)]
pub(crate) mod test_repo {
    use super::*;
    use tempfile::TempDir;

    fn git_available(workspace: &Path) -> bool {
        run_git(
            workspace,
            &["--version"],
            "test:git",
            Duration::from_secs(10),
            4096,
        )
        .is_ok_and(|output| output.success)
    }

    pub(crate) fn init() -> Option<TempDir> {
        let directory = tempfile::Builder::new()
            .prefix("risso 界 ")
            .tempdir()
            .unwrap();
        if !git_available(directory.path()) {
            return None;
        }
        repo_git(directory.path(), &["init", "-q", "-b", "main"]);
        // Fixtures use only the hooks they install themselves.
        repo_git(
            directory.path(),
            &[
                "config",
                "core.hooksPath",
                directory.path().join(".git/hooks").to_str().unwrap(),
            ],
        );
        Some(directory)
    }

    pub(crate) fn repo_git(workspace: &Path, args: &[&str]) -> String {
        let output = run_git(workspace, args, "test:git", Duration::from_secs(10), 65536).unwrap();
        assert!(
            output.success,
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    pub(crate) fn commit(workspace: &Path, subject: &str, date: Option<&str>) {
        repo_git(workspace, &["add", "-A"]);
        let mut args = vec![
            "-c",
            "user.name=Orca Test",
            "-c",
            "user.email=orca@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            subject,
        ];
        if let Some(date) = date {
            args.extend(["--date", date]);
            let mut command = git_command(workspace, &args).unwrap();
            command.env("GIT_COMMITTER_DATE", date);
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        } else {
            repo_git(workspace, &args);
        }
    }

    pub(crate) fn worktree_add(workspace: &Path, args: &[&str]) {
        let args = [&["worktree", "add"][..], args].concat();
        repo_git(workspace, &args);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every git read the TUI makes, Review's included, writes no index,
    /// takes no bare-looking folder for the repository and starts no file
    /// system monitor.
    #[test]
    fn git_reads_run_without_the_programs_a_repository_can_name() {
        let workspace = tempfile::tempdir().expect("workspace");
        let command = read_command(workspace.path(), &["status", "--porcelain=v1"], None)
            .expect("read command");

        let arguments: Vec<_> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            arguments,
            [
                "-c",
                "safe.bareRepository=explicit",
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v1"
            ]
        );
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == "GIT_OPTIONAL_LOCKS"
                    && value.is_some_and(|value| value == "0"))
        );
    }

    /// The programs a repository names, its content filters and hooks, are
    /// looked up on a search path without the folders the TUI does not look
    /// git up in.
    #[test]
    fn git_runs_with_a_search_path_of_its_own() {
        let workspace = tempfile::tempdir().expect("workspace");
        let command = read_command(workspace.path(), &["status"], None).expect("read command");

        let path = command
            .get_envs()
            .find(|(name, _)| *name == "PATH")
            .and_then(|(_, value)| value)
            .expect("the search path is set");
        let roots = lookup_roots(workspace.path());
        assert!(
            !std::env::split_paths(path)
                .any(|folder| roots.iter().any(|root| folder.starts_with(root))),
            "{path:?}"
        );
    }

    #[test]
    fn a_bare_looking_workspace_is_not_read_as_a_repository() {
        let workspace = tempfile::tempdir().expect("workspace");
        let init = Command::new("git")
            .args(["init", "--bare", "-q", "."])
            .current_dir(workspace.path())
            .status()
            .expect("git init --bare");
        assert!(init.success());

        let result = run_git(
            workspace.path(),
            &["rev-parse", "--absolute-git-dir"],
            "test:git",
            Duration::from_secs(10),
            4096,
        )
        .expect("run git");

        assert!(!result.success);
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("safe.bareRepository"),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn init_write_fixture(path: &Path) -> bool {
        let run = |args: &[&str]| run_git(path, args, "test:git", Duration::from_secs(2), 4096);
        if !run(&["--version"]).is_ok_and(|output| output.success) {
            return false;
        }
        assert!(run(&["init", "-q"]).unwrap().success);
        true
    }

    #[test]
    fn git_reads_and_updates_a_canonical_index_copy() {
        let repo = tempfile::tempdir().unwrap();
        let workspace = repo.path().canonicalize().unwrap();
        let timeout = Duration::from_secs(5);
        let run = |args: &[&str], index: Option<&Path>| {
            let output =
                run_git_with_index(&workspace, args, "test:git", timeout, 4096, index).unwrap();
            assert!(output.success, "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        run(&["init", "-q"], None);
        std::fs::write(workspace.join("tracked.txt"), "tracked\n").unwrap();
        run(&["add", "--", "tracked.txt"], None);
        let git_dir = workspace.join(".git");
        let temporary = tempfile::tempdir_in(&git_dir).unwrap();
        let copy = temporary.path().join("index");
        std::fs::copy(git_dir.join("index"), &copy).unwrap();

        let ls_files = ["ls-files", "-s"];
        let tracked = run(&ls_files, Some(&copy));
        let (entry, path) = tracked
            .trim_end()
            .split_once('\t')
            .unwrap_or_else(|| panic!("Git did not list the tracked file: {tracked:?}"));
        assert_eq!(path, "tracked.txt");
        let id = entry.split_whitespace().nth(1).unwrap();
        let tree = run(&["write-tree"], Some(&copy));
        let tree = tree.trim();
        assert!(matches!(tree.len(), 40 | 64) && tree.bytes().all(|byte| byte.is_ascii_hexdigit()));

        let output = run_git_write_with_index(
            &workspace,
            GitWrite::SetIndex {
                mode: "100644",
                id,
                path: "added.txt",
                add: true,
            },
            "test:git-write",
            timeout,
            Some(&copy),
        )
        .unwrap();
        assert!(output.success, "{output:?}");
        let updated = run(&ls_files, Some(&copy));
        let added = format!("100644 {id} 0\tadded.txt");
        assert!(updated.lines().any(|line| line == added), "{updated:?}");
        assert_eq!(run(&ls_files, None), tracked);
    }

    #[cfg(windows)]
    #[test]
    fn git_index_environment_requires_an_ordinary_windows_path() {
        let mut command = Command::new("git");
        set_git_index_file(&mut command, Path::new(r"\\?\C:\work\.git\copy\index")).unwrap();
        assert_eq!(
            command.get_envs().next().unwrap(),
            (
                std::ffi::OsStr::new("GIT_INDEX_FILE"),
                Some(std::ffi::OsStr::new(r"C:\work\.git\copy\index"))
            )
        );

        let long_path = format!(r"\\?\C:\{}\.git\copy\index", "a".repeat(245));
        let error = set_git_index_file(&mut command, Path::new(&long_path)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn git_write_returns_stderr() {
        let repo = tempfile::tempdir().unwrap();
        if !init_write_fixture(repo.path()) {
            return;
        }
        let output = run_git_write(
            repo.path(),
            GitWrite::Stage(&["missing-file"]),
            "test:git-write",
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(!output.success && !output.timed_out);
        assert!(String::from_utf8_lossy(&output.stderr).contains("missing-file"));
    }

    #[cfg(unix)]
    #[test]
    fn git_push_uses_the_configured_ssh_wrapper() {
        const CHILD: &str = "ORCA_TEST_GIT_SSH";
        if let Some(workspace) = std::env::var_os(CHILD) {
            let output = run_git_write(
                Path::new(&workspace),
                GitWrite::Push {
                    tip: "HEAD",
                    remote: "ssh://example.invalid/repo",
                    destination: "main",
                },
                "test:git-write",
                Duration::from_secs(5),
            )
            .unwrap();
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("Orca test SSH wrapper"),
                "{output:?}"
            );
            return;
        }
        let repo = tempfile::tempdir().unwrap();
        if !init_write_fixture(repo.path()) {
            return;
        }
        let wrapper = repo.path().join("test-ssh");
        make_test_program(&repo.path().join("ssh"), "#!/bin/sh\nexit 99\n");
        let path = std::env::join_paths(std::iter::once(repo.path().to_owned()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        make_test_program(
            &wrapper,
            "#!/bin/sh\necho Orca test SSH wrapper >&2\nexit 1\n",
        );
        let git = |args: &[&str]| {
            let output =
                run_git(repo.path(), args, "test:git", Duration::from_secs(2), 4096).unwrap();
            assert!(output.success, "{output:?}");
        };
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=.git/no-hooks",
            "commit",
            "--allow-empty",
            "-qm",
            "test",
        ]);
        for setting in ["GIT_SSH", "GIT_SSH_COMMAND", "core.sshCommand"] {
            let mut test = Command::new(std::env::current_exe().unwrap());
            test.args([
                "--exact",
                "git_command::tests::git_push_uses_the_configured_ssh_wrapper",
            ])
            .env(CHILD, repo.path())
            .env("PATH", &path)
            .env_remove("GIT_SSH")
            .env_remove("GIT_SSH_COMMAND")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_SSH_VARIANT", "simple");
            if setting == "core.sshCommand" {
                git(&["config", setting, wrapper.to_str().unwrap()]);
            } else {
                test.env(setting, &wrapper);
            }
            let output = test.output().unwrap();
            assert!(
                output.status.success(),
                "{setting}: {}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_during_ssh_config_lookup_does_not_launch_push() {
        const CHILD: &str = "ORCA_TEST_CANCEL_GIT_PUSH";
        if let Some(workspace) = std::env::var_os(CHILD) {
            let workspace = Path::new(&workspace);
            let output = run_git_write_controlled(
                workspace,
                GitWrite::Push {
                    tip: "HEAD",
                    remote: "origin",
                    destination: "main",
                },
                "test:git-write",
                Duration::from_secs(3),
                || workspace.join("lookup-finished").is_file(),
            )
            .unwrap();
            assert!(output.cancelled && !output.success);
            assert!(workspace.join("lookup-finished").is_file());
            return;
        }
        let repo = tempfile::tempdir().unwrap();
        make_test_program(
            &repo.path().join("git"),
            // The lookup is a read, so the guard options come first.
            "#!/bin/sh\n[ \"$5\" = config ] || exit 98\n/bin/chmod -x \"$0\"\n: > lookup-finished\nexit 1\n",
        );
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "git_command::tests::cancelling_during_ssh_config_lookup_does_not_launch_push",
            ])
            .env(CHILD, repo.path())
            .env("PATH", repo.path())
            .env(TEST_GIT_PROGRAM, repo.path().join("git"))
            .env_remove("GIT_SSH")
            .env_remove("GIT_SSH_COMMAND")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[cfg(unix)]
    #[test]
    fn git_stdin_requires_the_full_payload() {
        const CHILD: &str = "ORCA_TEST_GIT_STDIN";
        if let Some(workspace) = std::env::var_os(CHILD) {
            let workspace = Path::new(&workspace);
            let mode = std::env::var("ORCA_TEST_STDIN_MODE").unwrap();
            let timeout = if mode == "deadline" {
                Duration::from_secs(1)
            } else {
                Duration::from_secs(5)
            };
            let payload = vec![b'x'; 8 * 1024 * 1024];
            let result = run_git_write_controlled(
                workspace,
                GitWrite::StoreBlob {
                    path: None,
                    bytes: &payload,
                },
                "test:git-write",
                timeout,
                || {
                    if mode == "cancel-before-eof" && workspace.join("draining-input").is_file() {
                        let until = Instant::now() + Duration::from_millis(500);
                        while Instant::now() < until && !workspace.join("changed-index").is_file() {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        return true;
                    }
                    mode == "cancel" && workspace.join("reading-input").is_file()
                },
            );
            match mode.as_str() {
                "deadline" => assert!(result.unwrap().timed_out),
                "cancel" | "cancel-before-eof" => assert!(result.unwrap().cancelled),
                _ => assert!(result.is_err() || !result.unwrap().success),
            }
            assert_eq!(
                std::fs::read(workspace.join("index")).unwrap(),
                b"original index"
            );
            return;
        }
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("index"), b"original index").unwrap();
        for (mode, script) in [
            (
                "short",
                "#!/bin/sh\n/bin/dd bs=1 count=1 >/dev/null 2>&1\nexit 0\n",
            ),
            (
                "deadline",
                "#!/bin/sh\n/bin/dd bs=1 count=1 >/dev/null 2>&1\nexec /bin/sleep 20\n",
            ),
            (
                "cancel",
                "#!/bin/sh\n/bin/dd bs=1 count=1 >/dev/null 2>&1\n: > reading-input\nexec /bin/sleep 20\n",
            ),
            (
                "cancel-before-eof",
                "#!/bin/sh\n/bin/dd bs=1 count=1 >/dev/null 2>&1\n: > draining-input\n/bin/cat >/dev/null\nprintf changed > index\n: > changed-index\n",
            ),
        ] {
            make_test_program(&repo.path().join("git"), script);
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "git_command::tests::git_stdin_requires_the_full_payload",
                ])
                .env(CHILD, repo.path())
                .env("PATH", repo.path())
                .env(TEST_GIT_PROGRAM, repo.path().join("git"))
                .env("ORCA_TEST_STDIN_MODE", mode)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{mode}: {}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }

    /// The TUI runs git outside every sandbox, so it never runs a git from
    /// a folder a session's sandboxed commands can write, the workspace or
    /// a temporary folder: one there is passed over for the system's, and
    /// with none elsewhere git is refused.
    #[cfg(unix)]
    #[test]
    fn git_is_not_run_from_a_folder_a_session_can_write() {
        let workspace = tempfile::tempdir().unwrap();
        let planted = workspace.path().join("bin");
        std::fs::create_dir(&planted).unwrap();
        make_test_program(&planted.join("git"), "#!/bin/sh\nexit 0\n");
        let temporary = tempfile::tempdir().unwrap();
        make_test_program(&temporary.path().join("git"), "#!/bin/sh\nexit 0\n");
        let planted_only = std::env::join_paths([planted.as_path(), temporary.path()]).unwrap();

        let refused = git_program_on(workspace.path(), Some(&planted_only))
            .expect_err("no git outside the folders a session can write");

        assert_eq!(refused.kind(), io::ErrorKind::NotFound);
        assert!(
            refused.to_string().contains("refusing to run git"),
            "{refused}"
        );
        let system = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(system_git) = git_program_on(workspace.path(), Some(&system)) {
            let planted_first = std::env::join_paths(
                [planted.clone(), temporary.path().to_path_buf()]
                    .into_iter()
                    .chain(std::env::split_paths(&system)),
            )
            .unwrap();
            assert_eq!(
                git_program_on(workspace.path(), Some(&planted_first)).unwrap(),
                system_git
            );
            // A link in the workspace to the system's git is passed over
            // too: what the workspace holds can change before git runs.
            let linked = workspace.path().join("linked");
            std::fs::create_dir(&linked).unwrap();
            std::os::unix::fs::symlink(&system_git, linked.join("git")).unwrap();
            let through_a_link = git_program_on(workspace.path(), Some(linked.as_os_str()));
            assert!(through_a_link.is_err(), "{through_a_link:?}");
        }
    }

    /// A folder a session's settings or an approval gave its sandboxed
    /// commands to write is passed over when the TUI looks git up, as the
    /// workspace is, for as long as the TUI runs.
    #[test]
    fn git_is_not_looked_up_in_a_folder_a_session_was_given() {
        let workspace = tempfile::tempdir().unwrap();
        let given = PathBuf::from("/risso-test-folder-a-session-was-given");
        assert!(!lookup_roots(workspace.path()).contains(&given));

        note_guard_roots(std::slice::from_ref(&given));

        assert!(lookup_roots(workspace.path()).contains(&given));
    }

    /// A git write the TUI makes starts no file system monitor the
    /// repository names, as its reads do not.
    #[cfg(unix)]
    #[test]
    fn git_writes_start_no_file_system_monitor_a_repository_names() {
        let repo = tempfile::tempdir().unwrap();
        let workspace = repo.path().canonicalize().unwrap();
        if !init_write_fixture(&workspace) {
            return;
        }
        let marker = workspace.join("monitored");
        let monitor = workspace.join("monitor.sh");
        make_test_program(
            &monitor,
            &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        );
        std::fs::write(workspace.join("notes.txt"), "notes\n").unwrap();
        let plain = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&workspace)
                .output()
                .unwrap()
        };
        assert!(
            plain(&["config", "core.fsmonitor", monitor.to_str().unwrap()])
                .status
                .success()
        );

        let staged = run_git_write(
            &workspace,
            GitWrite::Stage(&["notes.txt"]),
            "test:git",
            Duration::from_secs(10),
        )
        .unwrap();

        assert!(staged.success, "{staged:?}");
        assert!(!marker.exists(), "a TUI git write started the monitor");
        plain(&["status", "--porcelain"]);
        assert!(marker.exists(), "git starts the monitor unguarded");
    }

    #[cfg(unix)]
    fn make_test_program(path: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn git_write_has_no_controlling_terminal() {
        use std::fs::{File, Permissions};
        use std::os::fd::FromRawFd;
        use std::os::unix::{fs::PermissionsExt, process::CommandExt};

        const CHILD: &str = "ORCA_TEST_GIT_WRITE_TTY";
        if let Some(workspace) = std::env::var_os(CHILD) {
            assert!(File::open("/dev/tty").is_ok(), "test needs a terminal");
            let output = run_git_write(
                Path::new(&workspace),
                GitWrite::Commit {
                    message: "Test message",
                    reflog_action: None,
                },
                "test:git-write",
                Duration::from_secs(8),
            )
            .unwrap();
            assert!(!output.timed_out);
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("No controlling terminal"),
                "{output:?}"
            );
            return;
        }
        let repo = tempfile::tempdir().unwrap();
        if !init_write_fixture(repo.path()) {
            return;
        }
        let askpass = repo.path().join("askpass");
        std::fs::write(
            &askpass,
            "#!/bin/sh\n[ \"$GIT_TERMINAL_PROMPT/$GCM_INTERACTIVE\" = 0/never ] || exit 8\n(: </dev/tty) 2>/dev/null && exit 9\necho 'No controlling terminal' >&2\nexit 7\n",
        ).unwrap();
        std::fs::set_permissions(&askpass, Permissions::from_mode(0o700)).unwrap();
        let hooks = repo.path().join(".git/tty-hooks");
        std::fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        std::fs::write(&hook, "#!/bin/sh\nexec \"$GIT_ASKPASS\"\n").unwrap();
        std::fs::set_permissions(&hook, Permissions::from_mode(0o700)).unwrap();
        std::fs::write(repo.path().join("notes"), "staged\n").unwrap();
        for args in [
            &["config", "core.hooksPath", ".git/tty-hooks"][..],
            &["config", "user.name", "Orca Test"],
            &["config", "user.email", "orca@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["add", "notes"],
        ] {
            assert!(
                run_git(repo.path(), args, "test:git", Duration::from_secs(2), 4096)
                    .unwrap()
                    .success
            );
        }
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: the descriptors are initialized by openpty on success and owned below.
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            0
        );
        let (_master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "git_command::tests::git_write_has_no_controlling_terminal",
            ])
            .env(CHILD, repo.path())
            .env("GIT_ASKPASS", askpass)
            .stdin(slave);
        // SAFETY: setsid and ioctl only set the test child's terminal session.
        unsafe {
            child.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn git_reads_the_workspace_when_orca_inherits_a_different_git_directory() {
        const CHILD: &str = "ORCA_TEST_GIT_WORKSPACE";
        const FIXTURE_CHILD: &str = "ORCA_TEST_GIT_FIXTURE";
        if let Some(workspace) = std::env::var_os(CHILD) {
            assert_eq!(
                crate::workspace_status::snapshot(Path::new(&workspace)).git,
                Some(crate::workspace_status::GitIdentity::Branch(
                    "workspace".into()
                ))
            );
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "git_command::tests::git_reads_the_workspace_when_orca_inherits_a_different_git_directory"]);
        if std::env::var_os(FIXTURE_CHILD).is_none() {
            child
                .env(FIXTURE_CHILD, "1")
                .env("GIT_DIR", root.path().join(".git"))
                .env("GIT_WORK_TREE", root.path());
        } else {
            let workspace = root.path().join("workspace");
            let other = root.path().join("other");
            for (path, branch) in [(&workspace, "workspace"), (&other, "other")] {
                std::fs::create_dir(path).unwrap();
                let mut init = Command::new("git");
                init.current_dir(path).args(["init", "-q", "-b", branch]);
                for name in GIT_LOCAL_ENV {
                    init.env_remove(name);
                }
                let output = init.output().unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            child
                .env(CHILD, &workspace)
                .env("GIT_DIR", other.join(".git"))
                .env("GIT_WORK_TREE", &other);
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
