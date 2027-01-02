use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::process::CommandExt;

use serde::{Deserialize, Serialize};

use orca_platform::process::ProcessJob;
use orca_platform::process::read_child_pipe_interruptibly;
use orca_platform::shell::{ShellResolver, ShellSpec};

use crate::capability::CapabilitySet;
use crate::execution_broker::{ExecutionBroker, LaunchError};
use crate::retained_output::{
    DEFAULT_RETAINED_OUTPUT_BYTES, RetainedOutputSnapshot, read_to_retained,
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct VerificationResult {
    pub command: String,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs the verification `command` through the platform shell in `cwd`, the
/// workspace of the run it checks, not the folder the process started in.
pub fn run(command: &str, cwd: &Path) -> VerificationResult {
    run_with_timeout(command, cwd, Duration::from_secs(30))
}

fn run_with_timeout(command: &str, cwd: &Path, timeout: Duration) -> VerificationResult {
    let shell = match ShellResolver::for_current_host().resolve_from_environment() {
        Ok(shell) => shell,
        Err(error) => {
            return VerificationResult {
                command: command.to_string(),
                success: false,
                exit_code: None,
                stdout: String::new(),
                stderr: format!("failed to resolve verifier shell: {error}"),
            };
        }
    };
    let child_command = build_verifier_command(&shell, command);

    let broker = ExecutionBroker::with_backend(
        crate::capability::EnforcementState::Advisory,
        "verification-user-trusted",
    );
    let output = broker
        .launch_user_trusted(
            child_command,
            "verification",
            cwd,
            CapabilitySet::read_only(),
        )
        .map(|launched| (launched.child, launched.process_job))
        .and_then(|(child, process_job)| {
            wait_for_child_output_with_timeout(child, process_job, timeout)
                .map_err(LaunchError::Spawn)
        })
        .map_err(|error| match error {
            LaunchError::Cwd(error) => error,
            LaunchError::Spawn(error) => error,
            LaunchError::EnforcementUnavailable { .. }
            | LaunchError::EnforcementAdvisory
            | LaunchError::UntrustedProcessClass
            | LaunchError::CapabilityCeilingExceeded
            | LaunchError::RemoteBackendUnavailable
            | LaunchError::NetworkTargetsUnsupported => io::Error::new(
                io::ErrorKind::Unsupported,
                format!("verification broker rejected launch: {error:?}"),
            ),
        });

    match output {
        Ok(output) => VerificationResult {
            command: command.to_string(),
            success: output.status.success() && !output.timed_out,
            exit_code: if output.timed_out {
                None
            } else {
                output.status.code()
            },
            stdout: output.stdout_text().trim().to_string(),
            stderr: if output.timed_out {
                let stderr = output.stderr_text().trim().to_string();
                if stderr.is_empty() {
                    format!("verifier timed out after {}s", timeout.as_secs())
                } else {
                    format!("verifier timed out after {}s: {stderr}", timeout.as_secs())
                }
            } else {
                output.stderr_text().trim().to_string()
            },
        },
        Err(error) => VerificationResult {
            command: command.to_string(),
            success: false,
            exit_code: None,
            stdout: String::new(),
            stderr: format!("failed to run verifier: {error}"),
        },
    }
}

fn build_verifier_command(shell: &ShellSpec, script: &str) -> Command {
    let command_spec = shell.command(script);
    let mut command = Command::new(command_spec.program);
    command
        .args(command_spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A verifier runs the project's own checks: it gets none of Risso's
    // credentials.
    for name in orca_platform::process::CREDENTIAL_ENV_VARS {
        command.env_remove(name);
    }
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    command
}

struct CommandOutput {
    stdout: RetainedOutputSnapshot,
    stderr: RetainedOutputSnapshot,
    status: ExitStatus,
    timed_out: bool,
}

impl CommandOutput {
    fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout.rendered_bytes()).to_string()
    }

    fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr.rendered_bytes()).to_string()
    }
}

/// How long the verifier's output may take to reach its end once the verifier
/// has exited, within the verifier's own deadline. A busy machine can keep the
/// readers from seeing the end for far longer than a few milliseconds; a child
/// that still holds the output after this counts as a timeout.
const VERIFIER_OUTPUT_DRAIN: Duration = Duration::from_secs(2);

fn wait_for_child_output_with_timeout(
    mut child: Child,
    process_job: ProcessJob,
    timeout: Duration,
) -> io::Result<CommandOutput> {
    let child_pid = child.id();
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            return child_setup_error(&mut child, &process_job, "child process has no stdout");
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            return child_setup_error(&mut child, &process_job, "child process has no stderr");
        }
    };
    #[cfg(unix)]
    if let Err(error) = set_nonblocking(&stdout).and_then(|()| set_nonblocking(&stderr)) {
        terminate_child_tree(&mut child, &process_job);
        let _ = child.wait();
        return Err(error);
    }
    let reader_stop = Arc::new(AtomicBool::new(false));
    let stdout_handle = spawn_stoppable_reader(stdout, Arc::clone(&reader_stop));
    let stderr_handle = spawn_stoppable_reader(stderr, Arc::clone(&reader_stop));
    let deadline = std::time::Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(std::time::Instant::now);
    let mut timed_out = false;
    let mut status = None;
    let status = loop {
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(exit_status)) => {
                    status = Some(exit_status);
                    let drain_deadline = std::time::Instant::now()
                        .checked_add(VERIFIER_OUTPUT_DRAIN)
                        .map_or(deadline, |drain| drain.min(deadline));
                    while (!stdout_handle.is_finished() || !stderr_handle.is_finished())
                        && std::time::Instant::now() < drain_deadline
                    {
                        thread::sleep(Duration::from_millis(1));
                    }
                    if !stdout_handle.is_finished() || !stderr_handle.is_finished() {
                        timed_out = true;
                    }
                    let _ = process_job.terminate(1);
                    kill_process_group_by_pid(child_pid);
                    reader_stop.store(true, Ordering::Release);
                }
                Ok(None) => {}
                Err(error) => {
                    terminate_child_tree(&mut child, &process_job);
                    let _ = child.wait();
                    break Err(error);
                }
            }
        }
        if let Some(exit_status) = status
            && stdout_handle.is_finished()
            && stderr_handle.is_finished()
        {
            break Ok(exit_status);
        }
        if std::time::Instant::now() >= deadline {
            timed_out = true;
            if status.is_none() {
                terminate_child_tree(&mut child, &process_job);
                status = Some(child.wait()?);
            }
            reader_stop.store(true, Ordering::Release);
            break Ok(status.expect("timed out verifier status"));
        }
        thread::sleep(Duration::from_millis(50));
    };
    reader_stop.store(true, Ordering::Release);
    let stdout = stdout_handle
        .join()
        .map_err(|_| io::Error::other("verifier stdout reader panicked"))??;
    let stderr = stderr_handle
        .join()
        .map_err(|_| io::Error::other("verifier stderr reader panicked"))??;
    Ok(CommandOutput {
        stdout,
        stderr,
        status: status?,
        timed_out,
    })
}

#[cfg(not(windows))]
fn spawn_stoppable_reader<R: Read + Send + 'static>(
    reader: R,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<io::Result<RetainedOutputSnapshot>> {
    thread::spawn(move || {
        let mut reader = StoppableReader { reader, stop };
        read_to_retained(&mut reader, DEFAULT_RETAINED_OUTPUT_BYTES)
    })
}

#[cfg(windows)]
fn spawn_stoppable_reader<R: Read + std::os::windows::io::AsRawHandle + Send + 'static>(
    reader: R,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<io::Result<RetainedOutputSnapshot>> {
    thread::spawn(move || {
        let mut reader = StoppableReader { reader, stop };
        read_to_retained(&mut reader, DEFAULT_RETAINED_OUTPUT_BYTES)
    })
}

struct StoppableReader<R> {
    reader: R,
    stop: Arc<AtomicBool>,
}

#[cfg(not(windows))]
impl<R: Read> Read for StoppableReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // Output that never pauses must not outlast a stop.
        if self.stop.load(Ordering::Acquire) {
            return Ok(0);
        }
        read_child_pipe_interruptibly(&mut self.reader, self.stop.as_ref(), buffer)
    }
}

#[cfg(windows)]
impl<R: Read + std::os::windows::io::AsRawHandle> Read for StoppableReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // Output that never pauses must not outlast a stop.
        if self.stop.load(Ordering::Acquire) {
            return Ok(0);
        }
        read_child_pipe_interruptibly(&mut self.reader, self.stop.as_ref(), buffer)
    }
}

#[cfg(unix)]
fn set_nonblocking(reader: &impl AsRawFd) -> io::Result<()> {
    let fd = reader.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn child_setup_error<T>(
    child: &mut Child,
    process_job: &ProcessJob,
    message: &str,
) -> io::Result<T> {
    terminate_child_tree(child, process_job);
    let _ = child.wait();
    Err(io::Error::other(message))
}

fn terminate_child_tree(child: &mut Child, process_job: &ProcessJob) {
    let _ = process_job.terminate(1);
    kill_child_tree_without_job(child);
}

fn kill_child_tree_without_job(child: &mut Child) {
    kill_process_group_by_pid(child.id());
    #[cfg(not(windows))]
    let _ = child.kill();
}

fn kill_process_group_by_pid(pid: u32) {
    #[cfg(unix)]
    kill_process_group(pid);
    #[cfg(not(unix))]
    let _ = pid;
}

#[cfg(unix)]
fn kill_process_group(pid: u32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let pgid = -(pid as i32);
    let terminated = unsafe { kill(pgid, 15) } == 0;
    if !terminated {
        return;
    }
    thread::sleep(Duration::from_millis(50));
    unsafe {
        let _ = kill(pgid, 9);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orca_platform::host::{Architecture, HostPlatform, OperatingSystem};
    use orca_platform::shell::ShellResolver;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn platform_verifier_script(unix: &str, windows: &str) -> String {
        if cfg!(windows) {
            windows.to_string()
        } else {
            unix.to_string()
        }
    }

    /// A folder of its own for one verifier run, removed when dropped.
    fn verifier_folder() -> tempfile::TempDir {
        tempfile::tempdir().expect("create a folder for the verifier")
    }

    /// A verifier does not inherit Risso's provider keys.
    #[test]
    fn a_verifier_gets_none_of_the_provider_keys() {
        let shell = ShellResolver::new(
            HostPlatform::new(OperatingSystem::Linux, Architecture::X86_64),
            |name| (name == "sh").then(|| PathBuf::from("/bin/sh")),
        )
        .resolve(None)
        .expect("resolve sh");

        let command = build_verifier_command(&shell, "true");
        let removed = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        for name in orca_platform::process::CREDENTIAL_ENV_VARS {
            assert!(removed.iter().any(|removed| removed == name), "{name}");
        }
    }

    #[test]
    fn verifier_command_uses_resolved_windows_shell_dialect() {
        let shell = ShellResolver::new(
            HostPlatform::new(OperatingSystem::Windows, Architecture::X86_64),
            |name| {
                (name == "pwsh.exe")
                    .then(|| PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe"))
            },
        )
        .resolve(None)
        .expect("resolve PowerShell");

        let command = build_verifier_command(&shell, "Write-Output ok");
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert_eq!(
            command.get_program(),
            r"C:\Program Files\PowerShell\7\pwsh.exe"
        );
        assert_eq!(
            &args[..4],
            ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]
        );
        assert!(args[4].contains("[Console]::OutputEncoding"));
        assert!(args[4].ends_with("Write-Output ok"));
    }

    #[test]
    fn verifier_command_timeout_kills_descendant_processes() {
        let folder = verifier_folder();
        let start = Instant::now();
        let command = platform_verifier_script(
            "printf before; sleep 30 && printf after",
            "[Console]::Out.Write('before'); [Console]::Out.Flush(); & \"$env:WINDIR\\System32\\ping.exe\" -n 31 127.0.0.1 > $null; [Console]::Out.Write('after')",
        );

        // Long enough that process startup cannot consume it (PowerShell on a
        // loaded Windows runner has taken more than 5 s to print "before"),
        // and far shorter than the 30 s descendant.
        let budget = if cfg!(windows) {
            Duration::from_secs(10)
        } else {
            Duration::from_secs(5)
        };
        let result = run_with_timeout(&command, folder.path(), budget);

        assert!(
            start.elapsed() < budget + Duration::from_secs(10),
            "verifier should not wait for descendant processes"
        );
        assert!(!result.success);
        assert!(result.stderr.contains("timed out"), "{result:?}");
        assert_eq!(result.stdout, "before");
    }

    #[test]
    fn verifier_output_is_bounded_at_ingress() {
        let command = platform_verifier_script(
            "printf HEAD; yes x | tr -d '\\n' | head -c 2097144; printf TAIL",
            "[Console]::Out.Write('HEAD'); [Console]::Out.Write([string]::new([char]'x', 2097144)); [Console]::Out.Write('TAIL')",
        );
        let folder = verifier_folder();
        let result = run(&command, folder.path());

        assert!(result.success, "{}", result.stderr);
        assert!(result.stdout.len() <= 1024 * 1024 + 128);
        assert!(result.stdout.starts_with("HEAD"));
        assert!(result.stdout.ends_with("TAIL"));
        assert!(result.stdout.contains("omitted"));
    }

    #[test]
    #[cfg(unix)]
    fn inherited_pipe_descendant_cannot_extend_verifier_deadline() {
        let folder = verifier_folder();
        let start = Instant::now();

        let result = run_with_timeout(
            "(sleep 5) & printf parent-done",
            folder.path(),
            Duration::from_millis(200),
        );

        assert!(
            start.elapsed() < Duration::from_secs(2),
            "verifier reader join exceeded deadline: {:?}",
            start.elapsed()
        );
        assert!(!result.success);
        assert!(result.stdout.contains("parent-done"), "{result:?}");
        assert!(result.stderr.contains("timed out"), "{result:?}");
    }

    #[test]
    #[cfg(unix)]
    fn escaped_session_descendant_cannot_extend_verifier_deadline() {
        let helper = std::env::current_exe().expect("resolve test executable");
        let command = format!(
            "ORCA_VERIFIER_ESCAPE_HOLDER=1 {helper:?} --exact verification::tests::escaped_verifier_pipe_holder_helper --nocapture & printf parent-done"
        );
        let folder = verifier_folder();
        let start = Instant::now();

        let result = run_with_timeout(&command, folder.path(), Duration::from_millis(200));

        assert!(
            start.elapsed() < Duration::from_secs(2),
            "escaped verifier reader join exceeded deadline: {:?}",
            start.elapsed()
        );
        assert!(!result.success);
        assert!(result.stdout.contains("parent-done"), "{result:?}");
        assert!(result.stderr.contains("timed out"), "{result:?}");
    }

    #[test]
    #[cfg(unix)]
    fn a_verifier_whose_child_writes_after_it_exits_still_passes() {
        // The shell exits at once while its child keeps the output open for a
        // moment, as a busy machine can keep the readers from seeing the end.
        // Output that finishes soon after the exit is not a timeout.
        let folder = verifier_folder();

        let result = run_with_timeout(
            "printf early; (sleep 0.3; printf late) &",
            folder.path(),
            Duration::from_secs(30),
        );

        assert!(result.success, "{result:?}");
        assert_eq!(result.exit_code, Some(0), "{result:?}");
        assert_eq!(result.stdout, "earlylate", "{result:?}");
        assert!(!result.stderr.contains("timed out"), "{result:?}");
    }

    #[test]
    #[cfg(not(windows))]
    fn a_stopped_reader_returns_even_while_output_keeps_coming() {
        // An escaped descendant can keep the pipe full after the verifier has
        // been given up on; a reader that looked at its stop flag only when the
        // pipe was empty would then keep the caller waiting past the deadline.
        let (sender, receiver) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut reader = StoppableReader {
                reader: std::io::repeat(b'x'),
                stop: Arc::new(AtomicBool::new(true)),
            };
            let _ = sender.send(read_to_retained(&mut reader, DEFAULT_RETAINED_OUTPUT_BYTES));
        });

        let finished = receiver.recv_timeout(Duration::from_secs(5));

        assert!(
            finished.is_ok(),
            "a stopped reader kept reading endless output"
        );
    }

    #[test]
    #[cfg(unix)]
    fn escaped_verifier_pipe_holder_helper() {
        if std::env::var_os("ORCA_VERIFIER_ESCAPE_HOLDER").is_none() {
            return;
        }
        unsafe {
            libc::setsid();
        }
        thread::sleep(Duration::from_secs(5));
    }
}
