#[cfg(windows)]
use std::ffi::OsString;
use std::path::Path;
#[cfg(windows)]
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use orca_core::task_types::TaskStatus;
use orca_runtime::shell_session::{
    RuntimeShellSessionManager, ShellSandboxMode, ShellSessionCommand, ShellSessionTermination,
    ShellTerminalMode,
};
use orca_runtime::tasks::TaskRegistry;

use crate::restricted_shell::host_refuses_restricted_shells;

#[cfg(windows)]
static ORCA_HOME_TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(windows)]
struct WindowsSandboxTestHome {
    previous_home: Option<OsString>,
    _risso_home: orca_core::home::TestRissoHomeGuard,
    _home: tempfile::TempDir,
    _lock: MutexGuard<'static, ()>,
}

#[cfg(not(windows))]
struct WindowsSandboxTestHome;

#[cfg(windows)]
impl WindowsSandboxTestHome {
    fn new(workspace: &Path) -> Self {
        let lock = ORCA_HOME_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let home = tempfile::Builder::new()
            .prefix("orca-shell-session-contract-")
            .tempdir()
            .expect("create isolated ORCA_HOME");
        let risso_home = orca_core::home::TestRissoHomeGuard::clear();
        let previous_home = std::env::var_os("ORCA_HOME");
        unsafe { std::env::set_var("ORCA_HOME", home.path()) };
        orca_windows_sandbox::CapabilityStore::new(home.path().join("windows-capabilities"))
            .provision_setup(workspace, orca_windows_sandbox::SETUP_HELPER_VERSION)
            .expect("provision Windows sandbox setup for shell session workspace");
        Self {
            previous_home,
            _risso_home: risso_home,
            _home: home,
            _lock: lock,
        }
    }
}

#[cfg(windows)]
impl Drop for WindowsSandboxTestHome {
    fn drop(&mut self) {
        match self.previous_home.take() {
            Some(previous) => unsafe { std::env::set_var("ORCA_HOME", previous) },
            None => unsafe { std::env::remove_var("ORCA_HOME") },
        }
    }
}

#[cfg(windows)]
fn prepare_windows_sandbox(workspace: &Path) -> WindowsSandboxTestHome {
    WindowsSandboxTestHome::new(workspace)
}

#[cfg(not(windows))]
fn prepare_windows_sandbox(_workspace: &Path) -> WindowsSandboxTestHome {
    WindowsSandboxTestHome
}

fn platform_shell_script(unix: &str, windows: &str) -> String {
    if cfg!(windows) {
        windows.to_string()
    } else {
        unix.to_string()
    }
}

#[test]
fn shell_session_applies_environment_overrides_and_unsets() {
    if host_refuses_restricted_shells() {
        return;
    }
    let temp = tempfile::tempdir().expect("tempdir");
    let _windows_sandbox = prepare_windows_sandbox(temp.path());
    let tasks = TaskRegistry::new("session-shell".to_string());
    let mut sessions = RuntimeShellSessionManager::new(tasks);

    let handle = sessions
        .spawn(ShellSessionCommand {
            pinned_root: None,
            command: platform_shell_script(
                "printf '%s|%s' \"$ORCA_SHELL_ENV_ADDED\" \"${ORCA_SHELL_ENV_REMOVED-unset}\"",
                "if ($null -eq $env:ORCA_SHELL_ENV_REMOVED) { $removed = 'unset' } else { $removed = $env:ORCA_SHELL_ENV_REMOVED }; Write-Host -NoNewline \"$env:ORCA_SHELL_ENV_ADDED|$removed\"",
            ),
            argv: None,
            cwd: temp.path().to_path_buf(),
            additional_readable_directories: Vec::new(),
            additional_working_directories: Vec::new(),
            denied_working_directories: Vec::new(),
            allowed_unix_socket_roots: Vec::new(),
            metadata_read_only_paths: Vec::new(),
            env: std::collections::BTreeMap::from([
                (
                    "ORCA_SHELL_ENV_ADDED".to_string(),
                    Some("added".to_string()),
                ),
                ("ORCA_SHELL_ENV_REMOVED".to_string(), None),
            ]),
            description: "env shell".to_string(),
            terminal: ShellTerminalMode::pipe(),
            sandbox: ShellSandboxMode::default(),
        })
        .expect("spawn shell session");

    let output = sessions
        .wait(&handle.id, Duration::from_secs(5))
        .expect("wait shell session");

    assert_eq!(output.exit_code, Some(0));
    assert_eq!(output.stdout, "added|unset");
    assert_eq!(output.stderr, "");
}

#[cfg(target_os = "macos")]
#[test]
fn sandboxed_shell_session_cannot_override_seatbelt_marker() {
    let temp = tempfile::tempdir().expect("tempdir");
    let tasks = TaskRegistry::new("session-shell".to_string());
    let mut sessions = RuntimeShellSessionManager::new(tasks);

    let handle = sessions
        .spawn(ShellSessionCommand {
            pinned_root: None,
            command: "printf %s \"$ORCA_SANDBOX\"".to_string(),
            argv: None,
            cwd: temp.path().to_path_buf(),
            additional_readable_directories: Vec::new(),
            additional_working_directories: Vec::new(),
            denied_working_directories: Vec::new(),
            allowed_unix_socket_roots: Vec::new(),
            metadata_read_only_paths: Vec::new(),
            env: std::collections::BTreeMap::from([(
                "ORCA_SANDBOX".to_string(),
                Some("spoofed".to_string()),
            )]),
            description: "sandbox marker".to_string(),
            terminal: ShellTerminalMode::pipe(),
            sandbox: ShellSandboxMode::default(),
        })
        .expect("spawn shell session");

    let output = sessions
        .wait(&handle.id, Duration::from_secs(5))
        .expect("wait shell session");

    assert_eq!(output.exit_code, Some(0));
    assert_eq!(output.stdout, "seatbelt");
}

#[test]
fn shell_session_kill_preserves_already_exited_terminal_with_buffered_output() {
    let temp = tempfile::tempdir().expect("tempdir");
    let _windows_sandbox = prepare_windows_sandbox(temp.path());
    let tasks = TaskRegistry::new("session-shell".to_string());
    let mut sessions = RuntimeShellSessionManager::new(tasks.clone());
    let handle = sessions
        .spawn(ShellSessionCommand {
            pinned_root: None,
            command: platform_shell_script("printf completed", "Write-Host -NoNewline 'completed'"),
            argv: None,
            cwd: temp.path().to_path_buf(),
            additional_readable_directories: Vec::new(),
            additional_working_directories: Vec::new(),
            denied_working_directories: Vec::new(),
            allowed_unix_socket_roots: Vec::new(),
            metadata_read_only_paths: Vec::new(),
            env: Default::default(),
            description: "already completed shell".to_string(),
            terminal: ShellTerminalMode::pipe(),
            sandbox: ShellSandboxMode::DangerFullAccess,
        })
        .expect("spawn shell session");

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while sessions.output_store().size(&handle.task_id) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "output was not buffered"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    loop {
        let status = sessions
            .list()
            .into_iter()
            .find(|snapshot| snapshot.id == handle.id)
            .expect("shell snapshot")
            .status;
        if status != TaskStatus::Running {
            assert_eq!(status, TaskStatus::Completed);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "shell did not exit");
        std::thread::sleep(Duration::from_millis(5));
    }

    let output = sessions.kill(&handle.id).expect("collect exited shell");

    assert_eq!(output.termination, ShellSessionTermination::Exited);
    assert_eq!(output.status, TaskStatus::Completed);
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(output.stdout, "completed");
    assert_eq!(
        tasks.get(&handle.task_id).expect("shell task").status,
        TaskStatus::Completed
    );
}

#[test]
fn shell_session_terminate_all_preserves_natural_completion() {
    if host_refuses_restricted_shells() {
        return;
    }
    let temp = tempfile::tempdir().expect("tempdir");
    let _windows_sandbox = prepare_windows_sandbox(temp.path());
    let tasks = TaskRegistry::new("session-shell".to_string());
    let mut sessions = RuntimeShellSessionManager::new(tasks.clone());
    let handle = sessions
        .spawn(ShellSessionCommand {
            pinned_root: None,
            command: platform_shell_script("printf completed", "Write-Host -NoNewline 'completed'"),
            argv: None,
            cwd: temp.path().to_path_buf(),
            additional_readable_directories: Vec::new(),
            additional_working_directories: Vec::new(),
            denied_working_directories: Vec::new(),
            allowed_unix_socket_roots: Vec::new(),
            metadata_read_only_paths: Vec::new(),
            env: Default::default(),
            description: "naturally completed shell".to_string(),
            terminal: ShellTerminalMode::pipe(),
            sandbox: ShellSandboxMode::default(),
        })
        .expect("spawn shell session");
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while sessions
        .list()
        .iter()
        .any(|snapshot| snapshot.id == handle.id && snapshot.status == TaskStatus::Running)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "shell did not complete"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    sessions.terminate_all();

    let task = tasks.get(&handle.task_id).expect("shell task");
    assert_eq!(task.status, TaskStatus::Completed);
    assert_eq!(task.result.as_deref(), Some("completed"));
}

#[cfg(unix)]
#[test]
fn shell_session_pty_starts_with_configured_window_size() {
    if host_refuses_restricted_shells() {
        return;
    }
    let temp = tempfile::tempdir().expect("tempdir");
    let tasks = TaskRegistry::new("session-shell".to_string());
    let mut sessions = RuntimeShellSessionManager::new(tasks);

    let handle = sessions
        .spawn(ShellSessionCommand {
            pinned_root: None,
            command: "python3 -c 'import fcntl,termios,struct,sys; data=fcntl.ioctl(sys.stdin.fileno(), termios.TIOCGWINSZ, struct.pack(\"HHHH\",0,0,0,0)); rows,cols,_,_=struct.unpack(\"HHHH\", data); print(f\"{rows} {cols}\")'".to_string(),
            argv: None,
            cwd: temp.path().to_path_buf(),
            additional_readable_directories: Vec::new(),
            additional_working_directories: Vec::new(),
            denied_working_directories: Vec::new(),
            allowed_unix_socket_roots: Vec::new(),
            metadata_read_only_paths: Vec::new(),
            env: Default::default(),
            description: "sized pty shell".to_string(),
            terminal: ShellTerminalMode::pty(Some(132), Some(41)),
            sandbox: ShellSandboxMode::default(),
        })
        .expect("spawn sized pty shell session");

    let output = sessions
        .wait(&handle.id, Duration::from_secs(5))
        .expect("wait sized pty shell session");

    assert_eq!(output.exit_code, Some(0));
    assert!(
        output.stdout.contains("41 132"),
        "expected initial pty size 41 rows and 132 cols, got: {}",
        output.stdout
    );
}
