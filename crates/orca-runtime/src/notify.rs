use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;

use orca_core::capability::CapabilitySet;
use orca_core::config::RunConfig;
use orca_core::execution_broker::{ExecutionBroker, LaunchError};

/// The program that shows notifications on macOS, by its path.
const OSASCRIPT: &str = "/usr/bin/osascript";

/// Shows a desktop notification. `host_program_guard` is the folders the
/// session's sandboxed commands can write, or `None` where they run without
/// a sandbox: the notification program is not looked up in them, and its
/// search path leaves them out.
pub fn notify(
    title: &str,
    message: &str,
    host_program_guard: Option<&[PathBuf]>,
) -> Result<(), String> {
    let mut command = match std::env::consts::OS {
        "macos" => notify_macos(title, message),
        "linux" => notify_linux(
            title,
            message,
            std::env::var_os("PATH").as_deref(),
            host_program_guard,
        )?,
        _ => return Err("desktop notifications are not supported on this platform".to_string()),
    };
    orca_tools::process::narrow_search_path(&mut command, host_program_guard);
    run(command)
}

/// [`notify`] for a session with `config`: the notification program is not
/// looked up in the folders the session's commands can write
/// ([`crate::server::host_program_guard_roots`]).
pub fn notify_for(config: &RunConfig, title: &str, message: &str) -> Result<(), String> {
    let cwd = config
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    notify(
        title,
        message,
        crate::server::host_program_guard_roots(config, &cwd).as_deref(),
    )
}

fn notify_macos(title: &str, message: &str) -> Command {
    let script = format!(
        "display notification {} with title {}",
        applescript_string(message),
        applescript_string(title)
    );
    let mut command = Command::new(OSASCRIPT);
    command.arg("-e").arg(script);
    command
}

/// `notify-send` with `title` and `message`, found on the search path
/// `path`; with `guard_roots`, outside every one of them.
fn notify_linux(
    title: &str,
    message: &str,
    path: Option<&OsStr>,
    guard_roots: Option<&[PathBuf]>,
) -> Result<Command, String> {
    let program = match guard_roots {
        Some(roots) => orca_platform::shell::resolve_program_outside("notify-send", path, roots)
            .ok_or_else(|| {
                "found no notify-send on the search path (PATH) outside the folders this \
                 session's commands can change"
                    .to_string()
            })?,
        None => PathBuf::from("notify-send"),
    };
    let mut command = Command::new(program);
    command.arg(title).arg(message);
    Ok(command)
}

fn run(mut command: Command) -> Result<(), String> {
    orca_platform::process::remove_launch_marker_env(&mut command);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let broker = ExecutionBroker::with_backend(
        orca_core::capability::EnforcementState::Advisory,
        "desktop-notification",
    );
    let mut launched = broker
        .launch_user_trusted(command, "notification", cwd, CapabilitySet::read_only())
        .map_err(|error| match error {
            LaunchError::Spawn(error) => format!("failed to send notification: {error}"),
            other => format!("notification broker rejected launch: {other:?}"),
        })?;
    let status = launched
        .child
        .wait()
        .map_err(|error| format!("failed to wait for notification: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("notification command exited with {status}"))
    }
}

fn applescript_string(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applescript_string_escapes_quotes() {
        assert_eq!(applescript_string("a \"quote\""), "\"a \\\"quote\\\"\"");
    }

    #[test]
    fn macos_notifications_start_osascript_by_its_path() {
        assert_eq!(
            notify_macos("Risso", "done").get_program(),
            "/usr/bin/osascript"
        );
    }

    #[cfg(unix)]
    #[test]
    fn linux_notifications_are_not_looked_up_in_a_folder_the_commands_can_write() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let system = root.join("system");
        for folder in [&workspace, &system] {
            std::fs::create_dir_all(folder).unwrap();
            // A copy keeps the executable mode.
            std::fs::copy("/bin/sh", folder.join("notify-send")).unwrap();
        }
        let path = std::env::join_paths([&workspace, &system]).unwrap();
        let guard = [workspace.clone()];

        let guarded = notify_linux("Risso", "done", Some(&path), Some(&guard)).unwrap();
        assert_eq!(guarded.get_program(), system.join("notify-send"));

        let only_inside = std::env::join_paths([&workspace]).unwrap();
        assert!(notify_linux("Risso", "done", Some(&only_inside), Some(&guard)).is_err());

        let unguarded = notify_linux("Risso", "done", Some(&path), None).unwrap();
        assert_eq!(unguarded.get_program(), "notify-send");
    }
}
