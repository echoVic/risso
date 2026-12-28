//! `git status` as the runtime runs it, for the `git_status` tool and for the
//! check of a finished subagent worktree: inside the sandbox a bash command
//! in the same folder gets, so what a repository's configuration names (a
//! file system monitor, hooks, content filters) runs with no more access than
//! the session's commands. Where those run without a sandbox, git runs on the
//! host, with the options of [`orca_tools::git::STATUS_ARGS`].
//!
//! On Windows git cannot start in the AppContainer the sandbox uses without
//! network access: git opens the NUL device on every start, and an
//! AppContainer cannot open it. There git runs in the restricted-token
//! sandbox instead, which keeps writes to the session's writable folders but
//! does not isolate the network. The strict read-only sandbox of a folder
//! that is not trusted needs the AppContainer to keep its reads narrow, so
//! there `git_status` is refused.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use orca_core::config::RunConfig;
use orca_core::task_types::TaskStatus;
use orca_core::tool_types::{ToolRequest, ToolResult};
use orca_tools::git::StatusRun;

use crate::shell_session::{
    RuntimeShellSessionManager, ShellSandboxMode, ShellSessionCommand, ShellTerminalMode,
};

const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// An empty configuration file on every platform.
const NO_GLOBAL_CONFIG: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// Whether git runs in a sandbox that lets the network through: only on
/// Windows, where the sandbox that isolates the network (an AppContainer)
/// cannot start git, as the module says.
const GIT_SANDBOX_NETWORK: bool = cfg!(windows);

/// Why `git_status` is refused in the strict read-only sandbox on Windows.
pub(crate) const WINDOWS_STRICT_SANDBOX_REFUSAL: &str = "git_status cannot run on Windows in the sandbox of a folder you have not trusted: git needs the NUL device, which that sandbox cannot open. Trust the folder to use git_status there.";

/// Where `git status` runs.
#[derive(Debug)]
pub(crate) enum StatusLaunch {
    /// On the host, in this folder: the session's commands run without a
    /// sandbox.
    Host(PathBuf),
    /// In the sandbox the session's commands get there.
    Sandboxed(Box<ShellSessionCommand>),
}

/// Where `git status` in `cwd` runs for a session with `config`. With
/// `pinned`, the resolved workspace the session accepted, `cwd` must still
/// resolve to it.
pub(crate) fn status_launch(
    config: &RunConfig,
    cwd: &Path,
    pinned: Option<&Path>,
) -> Result<StatusLaunch, String> {
    let root = orca_tools::workspace_write_root(cwd, pinned)?;
    let sandbox = crate::server::bash_sandbox_for_cwd(config, &root)
        .map_err(|error| format!("cannot decide the sandbox git status runs in: {error}"))?;
    let sandbox_mode = match sandbox.mode {
        ShellSandboxMode::DangerFullAccess => return Ok(StatusLaunch::Host(root)),
        // git status needs no network; see GIT_SANDBOX_NETWORK for Windows.
        ShellSandboxMode::WorkspaceWrite {
            exclude_tmpdir_env_var,
            exclude_slash_tmp,
            ..
        } => ShellSandboxMode::WorkspaceWrite {
            network_access: GIT_SANDBOX_NETWORK,
            exclude_tmpdir_env_var,
            exclude_slash_tmp,
        },
        ShellSandboxMode::ReadOnly {
            allow_global_read: false,
            ..
        } if cfg!(windows) => return Err(WINDOWS_STRICT_SANDBOX_REFUSAL.to_string()),
        ShellSandboxMode::ReadOnly {
            allow_global_read, ..
        } => ShellSandboxMode::ReadOnly {
            network_access: GIT_SANDBOX_NETWORK,
            allow_global_read,
        },
    };
    let command_line = orca_tools::git::status_command_line();
    // The read-only sandbox of a folder that is not trusted reads only the
    // workspace and the system's folders. git also reads the repository the
    // workspace is in, which can start above it or keep its git folder
    // elsewhere (a linked worktree), so those are readable too. git stops
    // when it cannot read the global configuration it is pointed at, so it
    // is pointed at none and uses the repository's own and the system's.
    // git finds the repository from the folder it runs in, not from
    // variables in Risso's environment that would point it elsewhere.
    let mut env: BTreeMap<String, Option<String>> = orca_tools::git_guard::GIT_REPOSITORY_ENV
        .iter()
        .map(|name| ((*name).to_string(), None))
        .collect();
    let mut readable = sandbox.additional_readable_roots;
    if matches!(
        sandbox_mode,
        ShellSandboxMode::ReadOnly {
            allow_global_read: false,
            ..
        }
    ) {
        env.insert(
            "GIT_CONFIG_GLOBAL".to_string(),
            Some(NO_GLOBAL_CONFIG.to_string()),
        );
        for folder in repository_read_roots(&root) {
            if !readable.contains(&folder) {
                readable.push(folder);
            }
        }
    }
    Ok(StatusLaunch::Sandboxed(Box::new(ShellSessionCommand {
        pinned_root: pinned.map(Path::to_path_buf),
        command: command_line.clone(),
        argv: Some(
            std::iter::once("git")
                .chain(orca_tools::git::STATUS_ARGS)
                .map(str::to_string)
                .collect(),
        ),
        cwd: root,
        additional_readable_directories: readable,
        additional_working_directories: Vec::new(),
        denied_working_directories: sandbox.denied_writable_roots,
        allowed_unix_socket_roots: Vec::new(),
        metadata_read_only_paths: Vec::new(),
        env,
        description: command_line,
        terminal: ShellTerminalMode::pipe(),
        sandbox: sandbox_mode,
    })))
}

/// The folders git reads for the repository `root` is in: the folder that
/// holds its `.git`, which can be above `root`, and the git folders a `.git`
/// file leads to (the worktree's own and the one it shares).
fn repository_read_roots(root: &Path) -> Vec<PathBuf> {
    let Some(top) = root
        .ancestors()
        .find(|folder| std::fs::symlink_metadata(folder.join(".git")).is_ok())
    else {
        return Vec::new();
    };
    let mut roots = vec![top.to_path_buf()];
    if let Some(git_dir) = orca_tools::git_guard::own_git_dir(top) {
        if let Ok(common) = std::fs::read_to_string(git_dir.join("commondir")) {
            let common = git_dir.join(common.trim());
            roots.push(common.canonicalize().unwrap_or(common));
        }
        roots.push(git_dir);
    }
    roots.retain(|folder| folder == top || !folder.starts_with(top));
    roots
}

/// Runs the `git_status` tool for a session with `config` in `cwd`, the
/// session's workspace.
pub(crate) fn execute(
    request: &ToolRequest,
    config: &RunConfig,
    cwd: &Path,
    max_bytes: usize,
    should_cancel: impl Fn() -> bool,
) -> ToolResult {
    let pinned = config.tools.workspace_read_root.as_deref();
    match status_launch(config, cwd, pinned) {
        Err(error) => ToolResult::failed_before_start(request, error, None),
        Ok(StatusLaunch::Host(root)) => {
            orca_tools::git::status_or_cancel(request, &root, max_bytes, should_cancel)
        }
        Ok(StatusLaunch::Sandboxed(command)) => match run_sandboxed(*command, &should_cancel) {
            Ok(run) => orca_tools::git::status_result(request, run, max_bytes),
            Err(error) => ToolResult::failed(
                request,
                format!("failed to run git status in the sandbox: {error}"),
                None,
            ),
        },
    }
}

/// Whether the worktree at `path` has changes, as `git status` in it says,
/// run as the `git_status` tool runs for a session with `config`.
pub(crate) fn worktree_has_changes(config: &RunConfig, path: &Path) -> io::Result<bool> {
    let request = ToolRequest {
        id: "worktree-status".to_string(),
        name: orca_core::tool_types::ToolName::GitStatus,
        action: orca_core::approval_types::ActionKind::Read,
        target: None,
        raw_arguments: None,
    };
    let result = match status_launch(config, path, None).map_err(io::Error::other)? {
        StatusLaunch::Host(root) => {
            orca_tools::git::status_or_cancel(&request, &root, usize::MAX, || false)
        }
        StatusLaunch::Sandboxed(command) => orca_tools::git::status_result(
            &request,
            run_sandboxed(*command, &|| false)?,
            usize::MAX,
        ),
    };
    match (result.status, result.output.as_deref()) {
        (orca_core::tool_types::ToolStatus::Completed, Some(output)) => {
            Ok(output.trim() != "(no changes)")
        }
        _ => Err(io::Error::other(
            result
                .error
                .as_deref()
                .unwrap_or("git status failed")
                .to_string(),
        )),
    }
}

/// Runs `command` in its sandbox, under a session manager of its own so that
/// the run is no task of the session, and returns what it printed. Stops it
/// when `should_cancel` says so, or after
/// [`orca_tools::git::STATUS_TIMEOUT`].
fn run_sandboxed(
    command: ShellSessionCommand,
    should_cancel: &dyn Fn() -> bool,
) -> io::Result<StatusRun> {
    let mut sessions = RuntimeShellSessionManager::new(crate::tasks::TaskRegistry::new(format!(
        "git-status-{}",
        uuid::Uuid::new_v4()
    )));
    let handle = sessions.spawn(command)?;
    let deadline = Instant::now() + orca_tools::git::STATUS_TIMEOUT;
    loop {
        if let Some(output) = sessions
            .reap_completed()?
            .into_iter()
            .find(|output| output.id == handle.id)
        {
            return Ok(StatusRun {
                success: output.status == TaskStatus::Completed,
                exit_code: output.exit_code,
                stdout: output.stdout,
                stderr: output.stderr,
                ..StatusRun::default()
            });
        }
        if should_cancel() {
            let _ = sessions.kill(&handle.id);
            return Ok(StatusRun {
                cancelled: true,
                ..StatusRun::default()
            });
        }
        if Instant::now() >= deadline {
            let stopped = sessions.kill(&handle.id);
            return Ok(StatusRun {
                timed_out: true,
                stderr: stopped.map(|output| output.stderr).unwrap_or_default(),
                ..StatusRun::default()
            });
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use orca_core::approval_types::{ActionKind, ApprovalMode};
    use orca_core::config::RunConfig;
    use orca_core::config::folder_trust::{TrustLevel, set_trust_with_config_dir};
    use orca_core::tool_types::{ToolName, ToolRequest, ToolResult, ToolStatus};

    use super::{StatusLaunch, execute, status_launch};
    use crate::shell_session::ShellSandboxMode;

    fn request() -> ToolRequest {
        ToolRequest {
            id: "git-status".to_string(),
            name: ToolName::GitStatus,
            action: ActionKind::Read,
            target: None,
            raw_arguments: None,
        }
    }

    fn git(cwd: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {}", args.join(" "));
    }

    /// A repository with one committed file, changed since, in a folder the
    /// session accepted, in `mode`; trusted when `trusted`.
    fn session(
        mode: ApprovalMode,
        trusted: bool,
    ) -> (tempfile::TempDir, std::path::PathBuf, RunConfig) {
        let (fixture, workspace, mut config) =
            crate::runtime_normal_tool::pinned_workspace_tests::accepted_workspace();
        git(&workspace, &["init", "-q"]);
        std::fs::write(workspace.join("tracked.txt"), "one\n").unwrap();
        git(&workspace, &["add", "tracked.txt"]);
        git(
            &workspace,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "init",
            ],
        );
        std::fs::write(workspace.join("tracked.txt"), "two\n").unwrap();
        if trusted {
            set_trust_with_config_dir(
                &workspace,
                crate::history::isolated_test_orca_home(),
                TrustLevel::Trusted,
            )
            .unwrap();
        }
        config.approval_mode = mode;
        (fixture, workspace, config)
    }

    fn output(result: &ToolResult) -> &str {
        assert_eq!(result.status, ToolStatus::Completed, "{result:?}");
        result.output.as_deref().unwrap_or_default()
    }

    /// git status runs in the sandbox a bash command in the folder gets,
    /// without network, and on the host only where commands run without
    /// one.
    #[test]
    fn git_status_runs_in_the_sandbox_the_session_commands_get() {
        let _home = crate::history::isolated_test_orca_home();
        // Without network, except on Windows (see GIT_SANDBOX_NETWORK).
        let network_access = super::GIT_SANDBOX_NETWORK;
        let read_only = |allow_global_read| ShellSandboxMode::ReadOnly {
            network_access,
            allow_global_read,
        };
        let workspace_write = ShellSandboxMode::WorkspaceWrite {
            network_access,
            exclude_tmpdir_env_var: false,
            exclude_slash_tmp: false,
        };
        for (mode, trusted, profile, expected) in [
            (ApprovalMode::Suggest, true, None, Some(workspace_write)),
            (ApprovalMode::AutoEdit, true, None, Some(workspace_write)),
            (ApprovalMode::AutoEdit, false, None, Some(read_only(false))),
            (ApprovalMode::Plan, true, None, Some(read_only(true))),
            (ApprovalMode::FullAuto, true, None, None),
            (
                ApprovalMode::FullAuto,
                true,
                Some(":workspace"),
                Some(workspace_write),
            ),
            (
                ApprovalMode::AutoEdit,
                true,
                Some(":danger-full-access"),
                None,
            ),
        ] {
            let (_fixture, workspace, mut config) = session(mode, trusted);
            config.active_permission_profile =
                profile.map(|id| orca_core::config::ActivePermissionProfile {
                    id: id.to_string(),
                    extends: None,
                });

            let launch = status_launch(&config, &workspace, None);
            if cfg!(windows) && expected == Some(read_only(false)) {
                assert_eq!(
                    launch.unwrap_err(),
                    super::WINDOWS_STRICT_SANDBOX_REFUSAL,
                    "{mode:?}"
                );
                continue;
            }
            let launch = launch.unwrap();

            match (launch, expected) {
                (StatusLaunch::Host(root), None) => assert_eq!(root, workspace),
                (StatusLaunch::Sandboxed(command), Some(expected)) => {
                    assert_eq!(command.sandbox, expected, "{mode:?} {profile:?}");
                    assert_eq!(command.cwd, workspace);
                    assert_eq!(command.command, orca_tools::git::status_command_line());
                    assert_eq!(
                        command.env.contains_key("GIT_CONFIG_GLOBAL"),
                        expected == read_only(false),
                        "only the sandbox that cannot read the global configuration skips it"
                    );
                }
                (launch, expected) => {
                    panic!("{mode:?} {profile:?}: {launch:?}, expected {expected:?}")
                }
            }
        }
    }

    /// On Windows git_status reports the status from the sandbox of a folder
    /// the person trusts, and is refused in a folder that is not trusted,
    /// whose sandbox cannot start git.
    #[cfg(windows)]
    #[test]
    fn git_status_on_windows_runs_in_a_trusted_folder_and_is_refused_in_another() {
        let _home = crate::history::isolated_test_orca_home();
        let (_fixture, workspace, config) = session(ApprovalMode::AutoEdit, true);
        assert!(matches!(
            status_launch(&config, &workspace, None).unwrap(),
            StatusLaunch::Sandboxed(_)
        ));

        let trusted = execute(&request(), &config, &workspace, 64 * 1024, || false);

        assert_eq!(output(&trusted), " M tracked.txt\n");
        let (_fixture, workspace, config) = session(ApprovalMode::AutoEdit, false);
        let untrusted = execute(&request(), &config, &workspace, 64 * 1024, || false);
        assert_eq!(untrusted.status, ToolStatus::Failed, "{untrusted:?}");
        assert_eq!(
            untrusted.error.as_deref(),
            Some(super::WINDOWS_STRICT_SANDBOX_REFUSAL)
        );
    }

    #[cfg(unix)]
    #[test]
    fn git_status_reports_the_status_from_inside_the_sandbox() {
        let _home = crate::history::isolated_test_orca_home();
        for trusted in [true, false] {
            let (_fixture, workspace, config) = session(ApprovalMode::AutoEdit, trusted);
            assert!(matches!(
                status_launch(&config, &workspace, None).unwrap(),
                StatusLaunch::Sandboxed(_)
            ));

            let result = execute(&request(), &config, &workspace, 64 * 1024, || false);

            assert_eq!(output(&result), " M tracked.txt\n", "trusted: {trusted}");
        }
    }

    /// In a folder that is not trusted the sandbox reads only the workspace,
    /// so git is given the repository the workspace is in as well.
    #[cfg(unix)]
    #[test]
    fn git_status_in_a_folder_inside_a_repository_reads_the_repository() {
        let _home = crate::history::isolated_test_orca_home();
        let (_fixture, repository, mut config) = session(ApprovalMode::AutoEdit, false);
        let workspace = repository.join("sub");
        std::fs::create_dir(&workspace).unwrap();
        crate::command::config::accept_workspace(&mut config, &workspace).unwrap();
        config.cwd = Some(workspace.clone());

        let result = execute(&request(), &config, &workspace, 64 * 1024, || false);

        assert_eq!(output(&result), " M ../tracked.txt\n");
    }

    /// A folder at the workspace root that only looks like a bare
    /// repository is not taken for the workspace's repository, in the
    /// sandbox either.
    #[cfg(unix)]
    #[test]
    fn git_status_in_the_sandbox_does_not_take_a_bare_looking_folder_for_the_repository() {
        let _home = crate::history::isolated_test_orca_home();
        let (_fixture, workspace, mut config) =
            crate::runtime_normal_tool::pinned_workspace_tests::accepted_workspace();
        git(&workspace, &["init", "--bare", "-q", "."]);
        set_trust_with_config_dir(
            &workspace,
            crate::history::isolated_test_orca_home(),
            TrustLevel::Trusted,
        )
        .unwrap();
        config.approval_mode = ApprovalMode::AutoEdit;

        let result = execute(&request(), &config, &workspace, 64 * 1024, || false);

        assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("safe.bareRepository")),
            "{result:?}"
        );
    }

    #[test]
    fn git_status_refuses_after_the_workspace_path_changed() {
        let _home = crate::history::isolated_test_orca_home();
        for mode in [ApprovalMode::AutoEdit, ApprovalMode::FullAuto] {
            let (_fixture, workspace, config) = session(mode, true);
            let outside = workspace.with_file_name("outside");
            std::fs::create_dir(&outside).unwrap();
            std::fs::rename(&workspace, workspace.with_file_name("moved")).unwrap();
            crate::runtime_normal_tool::link_folder_for_test(&workspace, &outside);

            let result = execute(&request(), &config, &workspace, 64 * 1024, || false);

            assert_eq!(result.status, ToolStatus::Failed, "{mode:?}: {result:?}");
            assert!(
                result.error.as_deref().is_some_and(|error| error
                    .contains(crate::runtime_normal_tool::pinned_workspace_tests::MOVED)),
                "{mode:?}: {result:?}"
            );
        }
    }
}
