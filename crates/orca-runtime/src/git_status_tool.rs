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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orca_core::config::RunConfig;
use orca_core::retained_output::RetainedOutput;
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

/// On Windows git runs in a sandbox that lets the network through (see the
/// module), so `git_status` runs there only for a repository git may run in
/// outside the sandbox ([`orca_tools::git_guard::GitTrust::repository`]):
/// the workspace's own `.git` as accepted, or one outside what the
/// session's commands can write, with none of its configuration reached
/// through such a folder. A repository those commands could have made or
/// changed is refused. The repository accepted is returned: the run names
/// it, so git finds no other `.git` on its way, and starts the git it was
/// checked with, so the sandbox looks up no other git.
pub(crate) fn networked_sandbox_check(
    trust: &orca_tools::git_guard::GitTrust,
    root: &Path,
) -> Result<orca_tools::git_guard::TrustedRepository, String> {
    trust.repository(root).map_err(|reason| {
        format!(
            "git_status cannot run on Windows for this repository, since git runs there in a sandbox that lets the network through: {reason}"
        )
    })
}

/// A repository a status run names explicitly, so git consults no `.git` in
/// the folder it runs in: the git folder the repository keeps for a
/// worktree, and the git folder its worktrees share; and the git program
/// the repository was checked with, which the run starts by its path.
pub(crate) struct NamedRepository<'a> {
    pub program: &'a Path,
    pub git_dir: &'a Path,
    pub common_dir: &'a Path,
}

/// Where `git status` in `cwd` runs for a session with `config`. With
/// `pinned`, the resolved workspace the session accepted, `cwd` must still
/// resolve to it.
pub(crate) fn status_launch(
    config: &RunConfig,
    cwd: &Path,
    pinned: Option<&Path>,
) -> Result<StatusLaunch, String> {
    launch(config, cwd, pinned, None)
}

/// [`status_launch`], naming the repository explicitly when `named` is
/// given (a worktree's status).
fn launch(
    config: &RunConfig,
    cwd: &Path,
    pinned: Option<&Path>,
    named: Option<&NamedRepository<'_>>,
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
    // A named repository is the worktree's own, as the repository it was
    // made in keeps it; anything else must be one git may run in.
    let gated = if GIT_SANDBOX_NETWORK && named.is_none() {
        Some(networked_sandbox_check(
            &crate::server::git_trust_for_cwd(config, &root),
            &root,
        )?)
    } else {
        None
    };
    let arguments = status_arguments(&root, named, gated.as_ref());
    let program = status_program(named, gated.as_ref());
    let command_line = std::iter::once(shell_quoted(&program))
        .chain(arguments.iter().map(|argument| shell_quoted(argument)))
        .collect::<Vec<_>>()
        .join(" ");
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
        let folders = match named {
            Some(named) => vec![named.git_dir.to_path_buf(), named.common_dir.to_path_buf()],
            None => repository_read_roots(&root),
        };
        for folder in folders {
            if !readable.contains(&folder) {
                readable.push(folder);
            }
        }
    }
    Ok(StatusLaunch::Sandboxed(Box::new(ShellSessionCommand {
        pinned_root: pinned.map(Path::to_path_buf),
        command: command_line.clone(),
        argv: Some(std::iter::once(program).chain(arguments).collect()),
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
    let Some(top) = root.ancestors().find(|folder| {
        let dot_git = folder.join(".git");
        std::fs::symlink_metadata(&dot_git).is_ok()
            && !orca_core::project_dirs::is_empty_git_folder(&dot_git)
    }) else {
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
        Ok(StatusLaunch::Sandboxed(command)) => {
            match run_sandboxed(*command, max_bytes, &should_cancel) {
                Ok(run) => orca_tools::git::status_result(request, run, max_bytes),
                Err(error) => ToolResult::failed(
                    request,
                    format!("failed to run git status in the sandbox: {error}"),
                    None,
                ),
            }
        }
    }
}

/// The arguments of `git status` run in `root`. They name the repository
/// for a worktree's check (`named`, with `root` the worktree) and for the
/// repository the Windows gate accepted (`gated`, so that in the sandbox
/// that lets the network through git finds no other `.git` on its way);
/// otherwise git finds the repository from `root`. git prints its paths
/// from `root` either way.
fn status_arguments(
    root: &Path,
    named: Option<&NamedRepository<'_>>,
    gated: Option<&orca_tools::git_guard::TrustedRepository>,
) -> Vec<String> {
    let naming = |git_dir: &Path, work_tree: &Path| {
        orca_tools::git::status_args_naming(git_dir, work_tree)
            .into_iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect()
    };
    match (named, gated) {
        (Some(named), _) => naming(named.git_dir, root),
        (None, Some(gated)) => naming(&gated.git_dir, &gated.work_tree),
        (None, None) => orca_tools::git::STATUS_ARGS
            .iter()
            .map(|argument| (*argument).to_string())
            .collect(),
    }
}

/// The git a status run in the sandbox starts: when the run names its
/// repository (`named`, a worktree's check, or `gated`, the repository the
/// Windows gate accepted), the git program that repository was checked
/// with, by its path, so that the sandbox looks up no other git on its
/// search path, where a folder the session's commands can write may come
/// first; `git` otherwise, found as a command in the sandbox finds it.
fn status_program(
    named: Option<&NamedRepository<'_>>,
    gated: Option<&orca_tools::git_guard::TrustedRepository>,
) -> String {
    match (named, gated) {
        (Some(named), _) => named.program.to_string_lossy().into_owned(),
        (None, Some(gated)) => gated.program.to_string_lossy().into_owned(),
        (None, None) => "git".to_string(),
    }
}

/// `argument` for a POSIX shell: as it is when it needs no quoting, in
/// single quotes otherwise.
fn shell_quoted(argument: &str) -> String {
    let plain = !argument.is_empty()
        && argument
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.,=/:@%+".contains(character));
    if plain {
        argument.to_string()
    } else {
        format!("'{}'", argument.replace('\'', "'\\''"))
    }
}

/// Whether the worktree at `path` has changes, as `git status` says when it
/// is run as the `git_status` tool runs for a session with `config`, with
/// the repository named explicitly (`named`): the worktree's own `.git`
/// file, which its subagent's commands can rewrite, is not consulted.
pub(crate) fn worktree_has_changes(
    config: &RunConfig,
    path: &Path,
    named: &NamedRepository<'_>,
) -> io::Result<bool> {
    let request = ToolRequest {
        id: "worktree-status".to_string(),
        name: orca_core::tool_types::ToolName::GitStatus,
        action: orca_core::approval_types::ActionKind::Read,
        target: None,
        raw_arguments: None,
    };
    let result = match launch(config, path, None, Some(named)).map_err(io::Error::other)? {
        StatusLaunch::Host(root) => orca_tools::git::status_naming_or_cancel(
            &request,
            &root,
            named.program,
            named.git_dir,
            &root,
            usize::MAX,
            || false,
        ),
        StatusLaunch::Sandboxed(command) => orca_tools::git::status_result(
            &request,
            run_sandboxed(*command, usize::MAX, &|| false)?,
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
    max_bytes: usize,
    should_cancel: &dyn Fn() -> bool,
) -> io::Result<StatusRun> {
    let tasks = crate::tasks::TaskRegistry::new(format!("git-status-{}", uuid::Uuid::new_v4()));
    let stdout = Arc::new(Mutex::new(RetainedOutput::new(
        orca_tools::git::status_capture_limit(max_bytes),
    )));
    let store = crate::task_output::TaskOutputStore::with_stdout_capture(Arc::clone(&stdout));
    let mut sessions = RuntimeShellSessionManager::with_output_store(tasks, store);
    let handle = sessions.spawn(command)?;
    let interrupted = sessions.interrupt_token(&handle.id)?;
    let deadline = Instant::now() + orca_tools::git::STATUS_TIMEOUT;
    loop {
        // A direct Esc can make git exit before the turn cancel arrives.
        // Recheck both stop signals after reaping and before using the exit.
        let completed = sessions.reap_completed();
        if interrupted.is_cancelled() || should_cancel() {
            let _ = sessions.kill(&handle.id);
            return Ok(StatusRun {
                cancelled: true,
                ..StatusRun::default()
            });
        }
        if let Some(output) = completed?.into_iter().find(|output| output.id == handle.id) {
            let captured = stdout.lock().expect("stdout capture poisoned").snapshot();
            return Ok(StatusRun {
                success: output.status == TaskStatus::Completed,
                exit_code: output.exit_code,
                stderr: output.stderr,
                ..StatusRun::default()
            }
            .with_stdout(
                &captured.bytes,
                captured.retained_head_bytes(),
                captured.omitted_bytes,
            ));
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

    #[test]
    fn the_read_roots_pass_over_an_empty_git_folder_to_the_repository_above() {
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().canonicalize().unwrap().join("repo");
        let workspace = repo.join("sub");
        std::fs::create_dir_all(&workspace).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::create_dir(workspace.join(".git")).unwrap();

        let roots = super::repository_read_roots(&workspace);

        assert_eq!(roots.first(), Some(&repo), "{roots:?}");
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
            // On Windows the sandbox lets the network through, so these
            // repositories, made after the session accepted the workspace,
            // are refused (see networked_sandbox_check).
            if cfg!(windows) && expected.is_some() {
                let error = launch.unwrap_err();
                assert!(error.contains("cannot run on Windows"), "{mode:?}: {error}");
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

    /// On Windows git runs in a sandbox that lets the network through, so
    /// only for a repository git may run in outside the sandbox: not for one
    /// the session's commands could have made, such as one planted where
    /// none was when the session accepted the workspace.
    #[test]
    fn the_networked_sandbox_takes_only_a_repository_the_session_could_not_have_made() {
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().canonicalize().unwrap().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        git(&workspace, &["init", "-q"]);
        let planted = orca_tools::git_guard::GitTrust {
            accepted_git_dir: None,
            writable_roots: Some(vec![workspace.clone()]),
            folder_untrusted: false,
            opened_metadata: Vec::new(),
        };
        let accepted = orca_tools::git_guard::GitTrust {
            accepted_git_dir: orca_tools::git_guard::own_git_dir(&workspace),
            ..planted.clone()
        };

        let refused = super::networked_sandbox_check(&planted, &workspace);

        let error = refused.expect_err("a repository the commands could have made");
        assert!(error.contains("cannot run on Windows"), "{error}");
        let taken = super::networked_sandbox_check(&accepted, &workspace).expect("accepted");
        assert_eq!(
            taken.git_dir.canonicalize().unwrap(),
            workspace.join(".git")
        );
    }

    /// The run in the sandbox that lets the network through names the
    /// repository the gate accepted, so git finds no other `.git` on its
    /// way, and starts the git the gate checked it with, by its path, so the
    /// sandbox looks up no other git; it still runs in the workspace, so the
    /// paths it prints are the workspace's.
    #[test]
    fn the_networked_run_names_the_repository_the_gate_accepted() {
        let gated = orca_tools::git_guard::TrustedRepository {
            program: std::path::PathBuf::from("/opt/checked/bin/git"),
            git_dir: std::path::PathBuf::from("/repo/.git"),
            work_tree: std::path::PathBuf::from("/repo"),
            common_dir: std::path::PathBuf::from("/repo/.git"),
            search_path: None,
        };

        let named = super::status_arguments(Path::new("/repo/sub"), None, Some(&gated));
        let found = super::status_arguments(Path::new("/repo/sub"), None, None);

        assert_eq!(
            named[named.len() - 4..],
            [
                "--git-dir=/repo/.git",
                "--work-tree=/repo",
                "status",
                "--short"
            ]
        );
        assert_eq!(found, orca_tools::git::STATUS_ARGS);
        assert_eq!(
            super::status_program(None, Some(&gated)),
            "/opt/checked/bin/git"
        );
        assert_eq!(super::status_program(None, None), "git");
    }

    /// A worktree's check starts the git its repository was checked with,
    /// by its path, in the sandbox too, so the sandbox looks up no other git
    /// on its search path.
    #[test]
    fn a_worktree_s_check_starts_the_git_its_repository_was_checked_with() {
        let _home = crate::history::isolated_test_orca_home();
        let (_fixture, workspace, config) = session(ApprovalMode::AutoEdit, true);
        let git_dir = workspace.join(".git");
        let program = workspace.join("checked git").join("git");
        let named = super::NamedRepository {
            program: &program,
            git_dir: &git_dir,
            common_dir: &git_dir,
        };

        let StatusLaunch::Sandboxed(command) =
            super::launch(&config, &workspace, None, Some(&named)).unwrap()
        else {
            panic!("a worktree's check in a sandboxed session runs in the sandbox");
        };

        let argv = command.argv.as_deref().unwrap();
        assert_eq!(Path::new(&argv[0]), program);
        assert!(
            command
                .command
                .starts_with(&format!("'{}' ", program.display())),
            "{}",
            command.command
        );
    }

    /// git status run in a folder below the repository's root, with the
    /// repository named, prints its paths from that folder, as it does when
    /// it finds the repository itself.
    #[test]
    fn a_named_status_prints_paths_from_the_folder_it_runs_in() {
        let (_fixture, repository, _config) = session(ApprovalMode::FullAuto, true);
        let workspace = repository.join("sub");
        std::fs::create_dir(&workspace).unwrap();

        let program =
            orca_tools::git_guard::git_program_in(std::env::var_os("PATH").as_deref(), &[])
                .unwrap();
        let result = orca_tools::git::status_naming_or_cancel(
            &request(),
            &workspace,
            &program,
            &repository.join(".git"),
            &repository,
            64 * 1024,
            || false,
        );

        assert_eq!(output(&result), " M ../tracked.txt\n");
    }

    /// On Windows git_status reports the status of a repository the session
    /// accepted, in a folder the person trusts; it is refused for one
    /// planted after the session started, and in a folder that is not
    /// trusted, whose sandbox cannot start git.
    #[cfg(windows)]
    #[test]
    fn git_status_on_windows_runs_only_for_an_accepted_repository() {
        let _home = crate::history::isolated_test_orca_home();
        // Outside the temporary folders, which the session's commands can
        // write: a repository there could be swapped.
        let target = std::env::current_exe().unwrap();
        let fixture = tempfile::tempdir_in(target.parent().unwrap().parent().unwrap()).unwrap();
        let workspace = fixture.path().canonicalize().unwrap();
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
        set_trust_with_config_dir(
            &workspace,
            crate::history::isolated_test_orca_home(),
            TrustLevel::Trusted,
        )
        .unwrap();
        let mut config = crate::runtime_tool_call::tests::test_config();
        config.approval_mode = ApprovalMode::AutoEdit;
        crate::command::config::accept_workspace(&mut config, &workspace).unwrap();
        config.cwd = Some(workspace.clone());

        let accepted = execute(&request(), &config, &workspace, 64 * 1024, || false);

        assert_eq!(output(&accepted), " M tracked.txt\n");
        // The run starts the git the gate checked the repository with.
        let checked = crate::server::git_trust_for_cwd(&config, &workspace)
            .repository(&workspace)
            .unwrap();
        let StatusLaunch::Sandboxed(command) = status_launch(&config, &workspace, None).unwrap()
        else {
            panic!("git_status in a sandboxed session runs in the sandbox");
        };
        assert_eq!(
            Path::new(&command.argv.as_deref().unwrap()[0]),
            checked.program
        );
        // From a workspace below the repository's root, the paths are the
        // workspace's.
        let below = workspace.join("sub");
        std::fs::create_dir(&below).unwrap();
        let mut below_config = config.clone();
        crate::command::config::accept_workspace(&mut below_config, &below).unwrap();
        below_config.cwd = Some(below.clone());
        let from_below = execute(&request(), &below_config, &below, 64 * 1024, || false);
        assert_eq!(output(&from_below), " M ../tracked.txt\n");
        let (_fixture, workspace, config) = session(ApprovalMode::AutoEdit, true);
        let planted = execute(&request(), &config, &workspace, 64 * 1024, || false);
        assert_eq!(planted.status, ToolStatus::Failed, "{planted:?}");
        assert!(
            planted
                .error
                .as_deref()
                .is_some_and(|error| error.contains("cannot run on Windows")),
            "{planted:?}"
        );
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

    #[cfg(unix)]
    #[test]
    fn git_status_in_the_sandbox_fits_both_ends_and_the_count_before_the_truncation_mark() {
        let _home = crate::history::isolated_test_orca_home();
        let (_fixture, workspace, config) = session(ApprovalMode::AutoEdit, true);
        let mut full = String::from(" M tracked.txt\n");
        for i in 0..100 {
            let name = format!("file-{i:03}-{}.txt", "x".repeat(80));
            std::fs::write(workspace.join(&name), "new").unwrap();
            full.push_str(&format!("?? {name}\n"));
        }
        assert!(full.len() > 8192);
        let result = execute(&request(), &config, &workspace, 128, || false);
        assert!(result.truncated);
        let text = crate::agent_common::format_tool_result_for_model(&result);
        let page = text
            .strip_suffix("\n[output truncated]")
            .expect("git_status truncation mark");
        assert!(page.len() <= 128, "{page}");
        let (head, rest) = page.split_once("\n[").unwrap();
        let (count, tail) = rest.split_once(" bytes of output omitted]\n").unwrap();
        assert!(head.starts_with(" M tracked.txt\n?? file-000") && full.starts_with(head));
        assert!(!tail.is_empty() && full.ends_with(tail));
        assert_eq!(
            count.parse::<usize>().unwrap(),
            full.len() - head.len() - tail.len()
        );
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
