use std::io;

use orca_core::brand::{COMMAND_NAME, LEGACY_COMMAND_NAME};

use super::RunningProcess;
use crate::tasks::SUBAGENT_WORKER_PROCESS_PREFIX;

pub(super) fn product_processes(all: Vec<(u32, String)>, self_pid: u32) -> Vec<RunningProcess> {
    all.into_iter()
        .filter(|(pid, name)| {
            if *pid == self_pid {
                return false;
            }
            let basename = name.rsplit(['/', '\\']).next().unwrap_or(name);
            let lower = basename.to_ascii_lowercase();
            let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
            matches!(stem, COMMAND_NAME | LEGACY_COMMAND_NAME)
                || stem.starts_with(SUBAGENT_WORKER_PROCESS_PREFIX)
        })
        .map(|(pid, name)| RunningProcess { pid, name })
        .collect()
}

#[cfg(any(target_os = "macos", test))]
fn macos_ps_arguments(uid: u32) -> Vec<String> {
    vec![
        "-U".into(),
        uid.to_string(),
        "-o".into(),
        "pid=".into(),
        "-o".into(),
        "comm=".into(),
    ]
}

#[cfg(any(target_os = "linux", test))]
fn proc_executable_name(path: &std::path::Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    // /proc appends this suffix when an update unlinks a running executable.
    Some(name.strip_suffix(" (deleted)").unwrap_or(name))
}

/// List process IDs and executable names using the host's process table.
#[cfg(target_os = "linux")]
pub fn list_system_processes() -> io::Result<Vec<(u32, String)>> {
    use std::fs;

    let mut processes = Vec::new();
    for entry in fs::read_dir("/proc")?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        if let Ok(executable) = fs::read_link(entry.path().join("exe"))
            && let Some(name) = proc_executable_name(&executable)
        {
            processes.push((pid, name.to_owned()));
        }
    }
    Ok(processes)
}

/// List process IDs and executable names using the host's process table.
#[cfg(target_os = "macos")]
pub fn list_system_processes() -> io::Result<Vec<(u32, String)>> {
    let output = std::process::Command::new("ps")
        .args(macos_ps_arguments(unsafe { libc::getuid() }))
        .output()?;
    parse_command_output("ps", output, parse_ps)
}

/// List process IDs and executable names using the host's process table.
#[cfg(windows)]
pub fn list_system_processes() -> io::Result<Vec<(u32, String)>> {
    orca_platform::process::current_user_processes()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn list_system_processes() -> io::Result<Vec<(u32, String)>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "migration process listing is unsupported on this platform",
    ))
}

#[cfg(target_os = "macos")]
fn parse_command_output(
    command: &str,
    output: std::process::Output,
    parse: fn(&str) -> Vec<(u32, String)>,
) -> io::Result<Vec<(u32, String)>> {
    if output.status.success() {
        Ok(parse(&String::from_utf8_lossy(&output.stdout)))
    } else {
        Err(io::Error::other(format!(
            "{command} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim(),
        )))
    }
}

#[cfg(any(target_os = "macos", test))]
fn parse_ps(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .filter_map(|line| {
            let (pid, command) = line.trim().split_once(char::is_whitespace)?;
            Some((pid.parse().ok()?, command.trim_start().to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_processes_match_names_not_substrings_and_skip_self() {
        let all = vec![
            (10, "/usr/local/bin/orca".to_string()),
            (11, "risso".to_string()),
            (12, "ORCA.EXE".to_string()),
            (13, "orca-windows-runner.exe".to_string()),
            (14, "/usr/bin/python3".to_string()),
            (15, "orca".to_string()),
            (16, r"C:\Program Files\Risso\Risso.Exe".to_string()),
            (17, "orca.json".to_string()),
            (18, "/usr/bin/orca-subagent-worker-task-1234".to_string()),
            (
                19,
                "/usr/bin/not-orca-subagent-worker-task-1234".to_string(),
            ),
        ];
        let found = product_processes(all, 15);
        assert_eq!(
            found.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![10, 11, 12, 16, 18]
        );
        assert_eq!(
            found.last().unwrap().display_name(),
            "Risso background subagent worker task-1234"
        );
    }

    #[test]
    fn parse_ps_output() {
        assert_eq!(
            parse_ps("  10 /usr/local/bin/orca\n 11 risso\n  12 /a path/risso\n"),
            vec![
                (10, "/usr/local/bin/orca".into()),
                (11, "risso".into()),
                (12, "/a path/risso".into())
            ]
        );
    }

    #[test]
    fn platform_process_queries_are_scoped_to_the_current_user() {
        assert_eq!(
            macos_ps_arguments(501),
            ["-U", "501", "-o", "pid=", "-o", "comm="]
        );
    }

    #[test]
    fn linux_process_names_survive_an_executable_update() {
        let names = ["orca (deleted)", "risso (deleted)", "orca-helper (deleted)"];
        let processes = names
            .iter()
            .zip(1..)
            .map(|(path, pid)| {
                let name = proc_executable_name(std::path::Path::new(path)).unwrap();
                (pid, name.to_owned())
            })
            .collect();
        assert_eq!(
            product_processes(processes, 0)
                .iter()
                .map(|process| process.name.as_str())
                .collect::<Vec<_>>(),
            ["orca", "risso"]
        );
    }
}
