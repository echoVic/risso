use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;
use tempfile::TempDir;

use super::parse_jsonl;

/// The mock's `bash_wait` form waits up to 30 s (the tool's maximum) for the
/// command, instead of the default 10 s yield: a cold PowerShell start on a
/// busy Windows runner can take longer than 10 s, and a command still running
/// when the call yields would truncate the history only after the run ended.
fn platform_history_truncation_command() -> &'static str {
    #[cfg(windows)]
    {
        r#"bash_wait 30000 :: Get-ChildItem -LiteralPath $env:ORCA_HOME -Recurse -Filter '*.jsonl' -File | ForEach-Object { $file = [System.IO.File]::Open($_.FullName, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Write, [System.IO.FileShare]::ReadWrite); try { $file.SetLength(0); if ($file.Length -ne 0) { throw 'history truncation failed' }; [System.IO.File]::WriteAllText((Join-Path (Get-Location) 'truncation-observed.txt'), 'truncated') } finally { $file.Dispose() } }"#
    }
    #[cfg(not(windows))]
    {
        r#"bash_wait 30000 :: find "$ORCA_HOME/sessions" -name '*.jsonl' -type f -exec sh -c ': > "$1"; test ! -s "$1" && printf "truncated" > truncation-observed.txt' sh {} \;"#
    }
}

fn platform_configure_fixture_shell(command: &mut Command) {
    #[cfg(windows)]
    command.env("ORCA_SHELL", "powershell.exe");
    #[cfg(not(windows))]
    command.env("ORCA_SHELL", "/bin/sh");
}

fn assert_observed_workspace_change(observation: &Value, path: &str) {
    assert_eq!(observation["attribution"], "unknown");
    #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
    {
        assert_eq!(observation["changed"], true);
        assert!(
            observation["changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["path"] == path)
        );
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
    {
        let _ = path;
        assert!(observation["changed"].is_null());
        assert_eq!(observation["complete"], false);
        assert!(
            observation["limitations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == "safe_directory_traversal_unavailable")
        );
    }
}

#[test]
fn exec_truncated_history_never_advertises_recoverability() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_risso"));
    platform_configure_fixture_shell(&mut command);
    let output = command
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "exec",
            "--json",
            "--provider",
            "mock",
            "--yolo",
            "--save-history",
            platform_history_truncation_command(),
        ])
        .output()
        .unwrap();
    let events = parse_jsonl(&output.stdout);
    let payload = &find_event(&events, "session.completed")["payload"];
    assert_eq!(payload["resumable"], false, "{output:?}");
    assert_eq!(payload["resume_unavailable_reason"], "history_write_failed");
    assert!(payload["resume"].is_null());
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("truncation-observed.txt")).unwrap(),
        "truncated",
        "fixture shell must confirm zero-length history before later records append"
    );
}

#[test]
fn exec_completion_exposes_actual_recovery_and_workspace_observation() {
    for save in [false, true] {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        std::fs::write(cwd.path().join("note.txt"), "before").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_risso"));
        command
            .env("ORCA_HOME", home.path())
            .env_remove("RISSO_HOME")
            .env_remove("RISSO_INVOKED_AS")
            .env_remove("RISSO_NPM_BRIDGE")
            .current_dir(cwd.path())
            .args(["exec", "--json", "--provider", "mock", "--yolo"]);
        if save {
            command.arg("--save-history");
        } else {
            command.arg("--no-history");
        }
        let output = command
            .arg("edit note.txt :: before => after")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let events = parse_jsonl(&output.stdout);
        let payload = &find_event(&events, "session.completed")["payload"];
        assert_eq!(payload["resumable"], save);
        if save {
            assert!(payload["resume"]["session_id"].as_str().is_some());
            assert_eq!(payload["resume"]["command"], "risso exec resume");
        } else {
            assert_eq!(payload["resume_unavailable_reason"], "history_disabled");
            assert!(payload["resume"].is_null());
        }
        assert_observed_workspace_change(&payload["workspace_observation"], "note.txt");
    }
}

#[test]
fn exec_legacy_launch_advertises_orca_resume_in_jsonl_and_text() {
    let cwd = TempDir::new().unwrap();
    for format in ["jsonl", "text"] {
        let home = TempDir::new().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_risso"))
            .env("RISSO_HOME", home.path())
            .env("RISSO_INVOKED_AS", "orca")
            .env_remove("RISSO_NPM_BRIDGE")
            .current_dir(cwd.path())
            .args([
                "exec",
                "--output-format",
                format,
                "--save-history",
                "--provider",
                "mock",
                "report_blocker user_decision need a port ? Use port 8080?",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(5), "{output:?}");
        let documents = session_documents(home.path());
        let session_id = documents[0]
            .1
            .iter()
            .find(|record| record["type"] == "session.meta")
            .and_then(|record| record["session_id"].as_str())
            .expect("saved session id");

        if format == "jsonl" {
            let events = parse_jsonl(&output.stdout);
            let payload = &find_event(&events, "session.completed")["payload"];
            assert_eq!(payload["resume"]["session_id"], session_id);
            assert_eq!(payload["resume"]["command"], "orca exec resume");
        } else {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let hint = stdout
                .lines()
                .find(|line| line.starts_with("To continue this session, run:"))
                .expect("resume hint");
            assert_eq!(
                hint,
                format!(
                    "To continue this session, run: orca exec resume {session_id} \"<your answer>\""
                )
            );
        }
    }
}

/// #163: a headless run that records history keeps file checkpoints, so
/// `orca rewind` can undo its writes, even when `--cwd` spells the workspace
/// another way than its canonical path and the process runs from elsewhere,
/// as harnesses run it. On Unix the workspace is reached through a symlink, as
/// macOS reaches `/tmp` and `/var/folders`; on Windows a plain path is not the
/// verbatim `\\?\` form `canonicalize` returns.
#[test]
fn exec_with_saved_history_can_rewind_its_writes() {
    let workspace = TempDir::new().expect("temporary workspace");
    let home = TempDir::new().expect("temporary ORCA_HOME");
    std::fs::write(workspace.path().join("note.txt"), "before").unwrap();
    #[cfg(unix)]
    let links = TempDir::new().expect("a directory for the link");
    #[cfg(unix)]
    let configured = {
        let linked = links.path().join("workspace");
        std::os::unix::fs::symlink(workspace.path(), &linked).expect("a symlink to the workspace");
        linked
    };
    #[cfg(not(unix))]
    let configured = workspace.path().to_path_buf();
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .current_dir(home.path())
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "--save-history",
            "--mode",
            "full-auto",
            "--cwd",
        ])
        .arg(&configured)
        .arg("edit note.txt :: before => after")
        .stdin(Stdio::null())
        .output()
        .expect("run risso exec");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("note.txt")).unwrap(),
        "after"
    );

    let rewind = Command::new(env!("CARGO_BIN_EXE_risso"))
        .current_dir(workspace.path())
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args(["rewind", "--last", "--mode", "both"])
        .stdin(Stdio::null())
        .output()
        .expect("run risso rewind");

    assert_eq!(rewind.status.code(), Some(0), "{rewind:?}");
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("note.txt")).unwrap(),
        "before",
        "the code rewind restores the file"
    );
    let records = session_documents(home.path())
        .into_iter()
        .flat_map(|(_, records)| records)
        .collect::<Vec<_>>();
    assert!(
        records
            .iter()
            .any(|record| record["type"] == "session.snapshot"),
        "the headless turn recorded a file checkpoint"
    );
    assert!(
        records
            .iter()
            .any(|record| record["type"] == "session.rewind"),
        "the rewind is recorded in the transcript"
    );
}

#[test]
fn exec_session_completed_includes_subagent_writes() {
    for mode in ["sync", "async", "sync subagent sync"] {
        let workspace = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        std::fs::write(workspace.path().join("note.txt"), "before").unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_risso"))
            .current_dir(workspace.path())
            .env("ORCA_HOME", home.path())
            .env_remove("RISSO_HOME")
            .env_remove("RISSO_INVOKED_AS")
            .env_remove("RISSO_NPM_BRIDGE")
            .args([
                "exec",
                "--output-format",
                "jsonl",
                "--provider",
                "mock",
                "--no-history",
                "--mode",
                "full-auto",
                &format!("subagent {mode} edit note.txt :: before => after"),
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{mode}: {output:?}");
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("note.txt")).unwrap(),
            "after"
        );
        let events = parse_jsonl(&output.stdout);
        assert_eq!(
            find_event(&events, "session.completed")["payload"]["writes_applied"],
            true,
            "{mode}"
        );
    }
}

#[test]
fn exec_session_completed_does_not_count_readonly_or_failed_subagent_writes() {
    for mode in ["sync", "async"] {
        for prompt in ["read note.txt", "edit note.txt :: missing => after"] {
            let workspace = TempDir::new().unwrap();
            let home = TempDir::new().unwrap();
            std::fs::write(workspace.path().join("note.txt"), "before").unwrap();
            let output = Command::new(env!("CARGO_BIN_EXE_risso"))
                .current_dir(workspace.path())
                .env("ORCA_HOME", home.path())
                .env_remove("RISSO_HOME")
                .env_remove("RISSO_INVOKED_AS")
                .env_remove("RISSO_NPM_BRIDGE")
                .args([
                    "exec",
                    "--output-format",
                    "jsonl",
                    "--provider",
                    "mock",
                    "--no-history",
                    "--mode",
                    "full-auto",
                    &format!("subagent {mode} {prompt}"),
                ])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(0), "{mode} {prompt}: {output:?}");
            assert_eq!(
                std::fs::read_to_string(workspace.path().join("note.txt")).unwrap(),
                "before"
            );
            let events = parse_jsonl(&output.stdout);
            assert_eq!(
                find_event(&events, "session.completed")["payload"]["writes_applied"],
                false,
                "{mode} {prompt}"
            );
        }
    }
}

#[test]
fn exec_pre_model_hook_injects_context_into_model_input() {
    let home = TempDir::new().expect("temp home");
    std::fs::write(
        home.path().join("config.toml"),
        r#"
[[hooks]]
event = "pre_model_call"
command = "printf '%s' '{\"action\":\"inject\",\"context\":\"hooked policy context\"}'"
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "mock_system_echo",
        ])
        .output()
        .expect("run orca");

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());

    let events = parse_jsonl(&output.stdout);
    assert!(events.iter().any(|event| {
        event["type"] == "assistant.message.delta"
            && event["payload"]["text"]
                .as_str()
                .unwrap_or("")
                .contains("hooked policy context")
    }));
}

#[test]
fn exec_pre_model_hook_rejects_unknown_structured_action() {
    let home = TempDir::new().expect("temp home");
    std::fs::write(
        home.path().join("config.toml"),
        r#"
[[hooks]]
event = "pre_model_call"
command = "printf '%s' '{\"action\":\"injcet\",\"context\":\"typo should fail\"}'"
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "hello",
        ])
        .output()
        .expect("run orca");

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());

    let events = parse_jsonl(&output.stdout);
    assert!(events.iter().any(|event| {
        event["type"] == "error"
            && event["payload"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("unsupported hook action 'injcet'")
    }));
    assert_eq!(events.last().unwrap()["type"], "session.completed");
    assert_eq!(events.last().unwrap()["payload"]["status"], "failed");
}

#[test]
fn exec_post_model_hook_observes_usage_environment() {
    let home = TempDir::new().expect("temp home");
    let usage_path = home.path().join("usage.txt");
    #[cfg(unix)]
    let hook_command = format!(
        "printf '%s %s %s' \"$ORCA_USAGE_INPUT_TOKENS\" \"$ORCA_USAGE_OUTPUT_TOKENS\" \"$ORCA_USAGE_CACHE_TOKENS\" > {}",
        shell_escape(&usage_path)
    );
    #[cfg(windows)]
    let hook_command = format!(
        "Set-Content -LiteralPath '{}' -Value \"$env:ORCA_USAGE_INPUT_TOKENS $env:ORCA_USAGE_OUTPUT_TOKENS $env:ORCA_USAGE_CACHE_TOKENS\" -NoNewline",
        usage_path.display().to_string().replace('\'', "''")
    );
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            r#"
update_check = false
auto_memory = false
mode = "full-auto"

[[hooks]]
event = "post_model_call"
command = {}
"#,
            toml::Value::String(hook_command)
        ),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "mock_usage",
        ])
        .output()
        .expect("run orca");

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        std::fs::read_to_string(&usage_path).expect("usage hook output"),
        "120 30 10"
    );
}

#[test]
fn exec_config_layers_respect_project_env_and_cli_precedence() {
    let home = TempDir::new().expect("temp home");
    let project = TempDir::new().expect("temp project");
    std::fs::create_dir_all(project.path().join(".orca")).unwrap();
    std::fs::write(
        home.path().join("config.toml"),
        r#"
model = "deepseek-flash"
mode = "suggest"
"#,
    )
    .unwrap();
    std::fs::write(
        project.path().join(".orca/config.toml"),
        r#"
model = "deepseek-v4-pro"
mode = "auto-edit"
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .env("ORCA_MODEL", "deepseek-flash")
        .env("ORCA_MODE", "full-auto")
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "--cwd",
            project.path().to_str().unwrap(),
            "--model",
            "auto",
            "--mode",
            "plan",
            "hello",
        ])
        .output()
        .expect("run orca");

    assert_eq!(output.status.code(), Some(0));

    let events = parse_jsonl(&output.stdout);
    assert_eq!(events[0]["payload"]["approval_mode"], "plan");
    let routed = events
        .iter()
        .find(|event| event["type"] == "model.routed")
        .expect("model routed event");
    assert_eq!(routed["payload"]["requested_model"], "auto");
}

#[test]
fn session_completed_carries_durable_session_id_when_history_is_recorded() {
    let home = TempDir::new().expect("temporary ORCA_HOME");
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--save-history",
            "--provider",
            "mock",
            "mock_usage",
        ])
        .output()
        .expect("run orca");

    assert_eq!(output.status.code(), Some(0));
    let events = parse_jsonl(&output.stdout);
    let terminal = events.last().unwrap();
    assert_eq!(terminal["type"], "session.completed");
    let session_id = terminal["payload"]["session_id"]
        .as_str()
        .expect("durable session id in terminal event");
    assert!(!session_id.is_empty());

    let documents = session_documents(home.path());
    assert_eq!(documents.len(), 1);
    let meta = documents[0]
        .1
        .iter()
        .find(|record| record["type"] == "session.meta")
        .expect("session metadata");
    assert_eq!(meta["session_id"].as_str(), Some(session_id));
}

#[test]
fn session_completed_omits_session_id_when_history_is_disabled() {
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "mock_usage",
        ])
        .output()
        .expect("run orca");

    assert_eq!(output.status.code(), Some(0));
    let events = parse_jsonl(&output.stdout);
    let terminal = events.last().unwrap();
    assert_eq!(terminal["type"], "session.completed");
    assert!(terminal["payload"]["session_id"].is_null());
}

#[test]
fn budget_exhausted_text_mode_prints_resume_hint_with_session_id() {
    let home = TempDir::new().expect("temporary ORCA_HOME");
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args([
            "exec",
            "--provider",
            "mock",
            "--max-budget",
            "0.000001",
            "mock_usage",
        ])
        .output()
        .expect("run budget-limited fixture");

    assert_eq!(output.status.code(), Some(4));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let documents = session_documents(home.path());
    assert_eq!(documents.len(), 1);
    let session_id = documents[0]
        .1
        .iter()
        .find(|record| record["type"] == "session.meta")
        .and_then(|record| record["session_id"].as_str())
        .expect("session metadata")
        .to_string();
    assert!(
        stdout.contains(&format!(
            "To continue this session, run: risso exec resume {session_id}"
        )),
        "headless exit must surface the exact resume command"
    );
}

#[test]
fn successful_text_mode_does_not_print_resume_hint() {
    let home = TempDir::new().expect("temporary ORCA_HOME");
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args(["exec", "--provider", "mock", "mock_usage"])
        .output()
        .expect("run orca");

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("To continue this session, run:"),
        "successful runs do not print a resume hint"
    );
}

fn session_documents(home: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<Value>)> {
    fn collect(path: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.extension().and_then(|extension| extension.to_str()) == Some("jsonl") {
                files.push(path);
            }
        }
    }

    let mut files = Vec::new();
    collect(&home.join("sessions"), &mut files);
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let records = std::fs::read_to_string(&path)
                .expect("read saved conversation")
                .lines()
                .map(|line| serde_json::from_str(line).expect("valid saved conversation record"))
                .collect();
            (path, records)
        })
        .collect()
}

fn find_event<'a>(events: &'a [Value], event_type: &str) -> &'a Value {
    events
        .iter()
        .find(|event| event["type"] == event_type)
        .unwrap_or_else(|| panic!("missing {event_type}"))
}

fn history_replay_command(
    home: &TempDir,
    cwd: &TempDir,
    id_override: Option<&str>,
) -> (Command, String) {
    let mut records = parse_jsonl(include_bytes!("../fixtures/session-history-replay.jsonl"));
    if let Some(id) = id_override {
        records[0]["session_id"] = id.into();
    }
    records[0]["cwd"] = serde_json::json!(cwd.path());
    records[0]["provider"] = "mock".into();
    records[0]["model"] = Value::Null;
    let id = records[0]["session_id"].as_str().unwrap().to_owned();
    let dir = home.path().join("sessions/2026/07/11");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("session-2026-07-11T00-00-00-{id}.jsonl")),
        records
            .iter()
            .map(|record| format!("{record}\n"))
            .collect::<String>(),
    )
    .unwrap();
    (isolated_history_command(home, cwd), id)
}

fn isolated_history_command(home: &TempDir, cwd: &TempDir) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_risso"));
    command
        .env("RISSO_HOME", home.path())
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path());
    command
}

#[test]
fn exec_history_replay_repairs_unanswered_call_and_continues() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let (mut command, id) = history_replay_command(&home, &cwd, None);
    let resumed = command
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "--mode",
            "full-auto",
            "--resume",
            "latest",
            "mock_history_echo",
        ])
        .output()
        .unwrap();
    assert!(
        resumed.status.success(),
        "legacy history fixture must resume: {}",
        String::from_utf8_lossy(&resumed.stderr)
    );
    let events = parse_jsonl(&resumed.stdout);
    let response = events
        .iter()
        .filter(|event| event["type"] == "assistant.message.delta")
        .filter_map(|event| event["payload"]["text"].as_str())
        .collect::<String>();
    assert_eq!(
        response,
        "Mock history users: Legacy valid user context. | mock_history_echo"
    );
    let completed = &find_event(&events, "session.completed")["payload"];
    assert_eq!(completed["session_id"], id);
    assert_eq!(completed["status"], "success");

    let request = serde_json::json!({
        "id": "history-replay-items", "method": "thread/items/list",
        "params": {"threadId": id, "limit": 20},
    });
    let mut server = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("RISSO_HOME", home.path())
        .env("ORCA_HOME", home.path())
        .current_dir(cwd.path())
        .args(["--mode", "server"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(server.stdin.take().unwrap(), "{request}").unwrap();
    let projection = server.wait_with_output().unwrap();
    assert!(projection.status.success(), "{projection:?}");
    let items = parse_jsonl(&projection.stdout);
    let repaired = items
        .iter()
        .find(|event| event["event"] == "thread_items_list")
        .and_then(|event| event["data"].as_array())
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["item"]["id"] == "legacy-missing-tool-call")
        })
        .map(|item| &item["item"])
        .expect("the missing tool result must have a projected terminal");
    assert_eq!(repaired["kind"], "indeterminate");
    assert_eq!(repaired["status"], "indeterminate");
    assert_eq!(repaired["terminalSource"], "compatibility_repair");
    assert!(
        !cwd.path()
            .join("legacy-missing-tool-call-reexecuted")
            .exists(),
        "resume must never run the missing legacy invocation again"
    );
}

#[test]
fn exec_resume_with_non_uuid_names_the_session_and_recovery() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let (mut command, id) = history_replay_command(&home, &cwd, Some("history-replay-e2e"));
    let output = command
        .args([
            "exec",
            "--provider",
            "mock",
            "--resume",
            "latest",
            "continue",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let fork = isolated_history_command(&home, &cwd)
        .args([
            "exec",
            "--json",
            "--provider",
            "mock",
            "--fork",
            &id,
            "mock_history_echo",
        ])
        .output()
        .unwrap();
    assert!(
        fork.status.success(),
        "fork must preserve the legacy conversation: {fork:?}"
    );
    let events = parse_jsonl(&fork.stdout);
    let completed = &find_event(&events, "session.completed")["payload"];
    assert_eq!(completed["status"], "success");
    let fork_id = completed["session_id"].as_str().unwrap();
    assert!(
        uuid::Uuid::parse_str(fork_id).is_ok(),
        "the fork must have a resumable UUID"
    );
    assert!(
        String::from_utf8_lossy(&fork.stdout)
            .contains("Mock history users: Legacy valid user context. | mock_history_echo")
    );
    let histories = session_documents(home.path());
    assert!(
        histories
            .iter()
            .any(|(_, records)| records[0]["session_id"] == id && records.len() == 3),
        "fork must leave the source conversation intact"
    );
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostic.contains(&id) && diagnostic.contains("UUID") && diagnostic.contains("--fork"),
        "resume must identify the invalid session and give a recovery step: {diagnostic}"
    );
}

#[cfg(unix)]
fn shell_escape(path: &std::path::Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

#[test]
fn exec_blocked_jsonl_resume_uses_advertised_durable_session() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "exec",
            "--json",
            "--save-history",
            "--provider",
            "mock",
            "report_blocker user_decision need a port ? Use port 8080?",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let events = parse_jsonl(&output.stdout);
    let payload = &find_event(&events, "session.completed")["payload"];
    assert_eq!(payload["resumable"], true);
    let session_id = payload["resume"]["session_id"].as_str().unwrap();
    let resumed = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "exec",
            "resume",
            session_id,
            "--json",
            "--provider",
            "mock",
            "Yes, use port 8080",
        ])
        .output()
        .unwrap();
    assert_eq!(resumed.status.code(), Some(0), "{resumed:?}");
    let events = parse_jsonl(&resumed.stdout);
    let payload = &find_event(&events, "session.completed")["payload"];
    assert_eq!(payload["status"], "success");
    assert_eq!(payload["resume"]["session_id"], session_id);
    assert!(payload["blockers"].as_array().unwrap().is_empty());
    let documents = session_documents(home.path());
    assert!(
        documents
            .iter()
            .flat_map(|(_, records)| records)
            .any(|record| record.to_string().contains("Yes, use port 8080"))
    );
}

#[test]
fn exec_blocked_text_mode_prints_answer_resume_hint_with_saved_session_id() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "exec",
            "--output-format",
            "text",
            "--save-history",
            "--provider",
            "mock",
            "report_blocker user_decision need a port ? Use port 8080?",
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(5),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let documents = session_documents(home.path());
    assert_eq!(documents.len(), 1);
    let session_id = documents[0]
        .1
        .iter()
        .find(|record| record["type"] == "session.meta")
        .and_then(|record| record["session_id"].as_str())
        .expect("saved session id");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("blocked: user_decision — need a port\nQuestion: Use port 8080?"),
        "{stdout}"
    );
    let hint = stdout
        .lines()
        .find(|line| line.starts_with("To continue this session, run:"))
        .expect("resume hint");
    assert_eq!(
        hint,
        format!("To continue this session, run: risso exec resume {session_id} \"<your answer>\"")
    );
}

#[test]
fn exec_blocked_text_mode_without_question_keeps_the_plain_resume_hint() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "exec",
            "--output-format",
            "text",
            "--save-history",
            "--provider",
            "mock",
            "report_blocker user_decision need a port",
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(5),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let documents = session_documents(home.path());
    assert_eq!(documents.len(), 1);
    let session_id = documents[0]
        .1
        .iter()
        .find(|record| record["type"] == "session.meta")
        .and_then(|record| record["session_id"].as_str())
        .expect("saved session id");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("blocked: user_decision — need a port"),
        "{stdout}"
    );
    let hint = stdout
        .lines()
        .find(|line| line.starts_with("To continue this session, run:"))
        .expect("resume hint");
    assert_eq!(
        hint,
        format!("To continue this session, run: risso exec resume {session_id}")
    );
    assert!(!stdout.contains("<your answer>"), "{stdout}");
}

#[test]
fn exec_subagent_report_blocker_reports_blocked_to_parent() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "--no-history",
            "subagent sync report_blocker",
        ])
        .output()
        .expect("run orca");
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let events = parse_jsonl(&output.stdout);
    let terminal = events.last().unwrap();
    assert_eq!(terminal["type"], "session.completed");
    assert_eq!(terminal["payload"]["status"], "success");
    assert_eq!(
        events
            .iter()
            .filter(|e| e["type"] == "session.completed")
            .count(),
        1
    );
    let tasks = events
        .iter()
        .rev()
        .find(|e| e["type"] == "workflow.tasks.updated")
        .expect("task snapshot")["payload"]["tasks"]
        .as_array()
        .unwrap();
    let child = tasks
        .iter()
        .find(|task| task["type"] == "subagent")
        .expect("child task");
    assert_eq!(child["status"], "blocked", "{tasks:?}");
    let blockers = terminal["payload"]["blockers"]
        .as_array()
        .expect("aggregated blockers");
    assert_eq!(blockers.len(), 1);
    assert_eq!(blockers[0]["task_id"], child["id"]);
    assert_eq!(blockers[0]["kind"], "environment_contradiction");
    assert_eq!(blockers[0]["summary"], "child cannot write");
    assert_eq!(blockers[0]["resolution"], "unresolved");
    let parent = tasks
        .iter()
        .find(|task| task["type"] == "main_session")
        .expect("root task");
    assert_eq!(parent["status"], "completed");
    let listed = events
        .iter()
        .find(|e| e["type"] == "tool.call.completed" && e["payload"]["name"] == "task_list")
        .expect("parent lists tasks after child blocks");
    let listed: Value =
        serde_json::from_str(listed["payload"]["output"].as_str().unwrap()).unwrap();
    assert!(
        listed["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["id"] == child["id"] && task["status"] == "blocked"),
        "{listed}"
    );
    assert!(
        listed["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["id"] == parent["id"] && task["status"] == "running"),
        "{listed}"
    );
    let completed = events
        .iter()
        .find(|e| e["type"] == "tool.call.completed" && e["payload"]["name"] == "subagent")
        .expect("subagent tool result");
    assert_eq!(completed["payload"]["status"], "failed");
    let output = completed["payload"]["output"]
        .as_str()
        .expect("blocked output");
    for line in [
        "Subagent status: Blocked",
        "kind: environment_contradiction",
        "summary: child cannot write",
    ] {
        assert!(output.contains(line), "{output}");
    }
}

#[test]
fn exec_subagent_report_blocker_carries_its_question_to_parent() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "--no-history",
            "subagent sync report_blocker ? Can you allow writes?",
        ])
        .output()
        .expect("run orca");
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let events = parse_jsonl(&output.stdout);
    let terminal = events.last().unwrap();
    assert_eq!(terminal["type"], "session.completed");
    assert_eq!(terminal["payload"]["status"], "success");
    assert_eq!(
        events
            .iter()
            .filter(|e| e["type"] == "session.completed")
            .count(),
        1
    );
    let tasks = events
        .iter()
        .rev()
        .find(|e| e["type"] == "workflow.tasks.updated")
        .expect("task snapshot")["payload"]["tasks"]
        .as_array()
        .unwrap();
    let child = tasks
        .iter()
        .find(|task| task["type"] == "subagent")
        .expect("child task");
    assert_eq!(child["status"], "blocked", "{tasks:?}");
    let parent = tasks
        .iter()
        .find(|task| task["type"] == "main_session")
        .expect("root task");
    assert_eq!(parent["status"], "completed");
    let listed = events
        .iter()
        .find(|e| e["type"] == "tool.call.completed" && e["payload"]["name"] == "task_list")
        .expect("parent lists tasks after child blocks");
    let listed: Value =
        serde_json::from_str(listed["payload"]["output"].as_str().unwrap()).unwrap();
    assert!(
        listed["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["id"] == child["id"] && task["status"] == "blocked"),
        "{listed}"
    );
    assert!(
        listed["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["id"] == parent["id"] && task["status"] == "running"),
        "{listed}"
    );
    let completed = events
        .iter()
        .find(|e| e["type"] == "tool.call.completed" && e["payload"]["name"] == "subagent")
        .expect("subagent tool result");
    assert_eq!(completed["payload"]["status"], "failed");
    let output = completed["payload"]["output"]
        .as_str()
        .expect("blocked output");
    for line in [
        "Subagent status: Blocked",
        "kind: environment_contradiction",
        "summary: child cannot write",
        "question: Can you allow writes?",
    ] {
        assert!(output.contains(line), "{output}");
    }
}

fn blocker_task_view(home: &std::path::Path, cwd: &std::path::Path, task_id: &str) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home)
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd)
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--provider",
            "mock",
            "--save-history",
            &format!("task_read_output {task_id}"),
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let events = parse_jsonl(&output.stdout);
    let completed = events
        .iter()
        .find(|e| e["type"] == "tool.call.completed" && e["payload"]["name"] == "task_read_output")
        .unwrap();
    serde_json::from_str(completed["payload"]["output"].as_str().unwrap()).unwrap()
}

#[test]
fn exec_async_subagent_report_blocker_persists_blocked() {
    for question in [None, Some("Can the workspace be made writable?")] {
        let prompt = question.map_or_else(
            || "subagent async report_blocker".to_string(),
            |question| format!("subagent async report_blocker ? {question}"),
        );
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_risso"))
            .env("ORCA_HOME", home.path())
            .env_remove("RISSO_HOME")
            .env_remove("RISSO_INVOKED_AS")
            .env_remove("RISSO_NPM_BRIDGE")
            .current_dir(cwd.path())
            .args([
                "exec",
                "--output-format",
                "jsonl",
                "--provider",
                "mock",
                "--approval-mode",
                "full-auto",
                "--save-history",
                &prompt,
            ])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let events = parse_jsonl(&output.stdout);
        let launch = events
            .iter()
            .find(|e| e["type"] == "tool.call.completed" && e["payload"]["name"] == "subagent")
            .unwrap();
        let launch: Value =
            serde_json::from_str(launch["payload"]["output"].as_str().unwrap()).unwrap();
        let task_id = launch["agent_id"].as_str().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            let child = blocker_task_view(home.path(), cwd.path(), task_id);
            if child["status"] == "blocked" {
                let result = child["error"]
                    .as_str()
                    .or_else(|| child["result"].as_str())
                    .expect("blocked child result");
                for expected in [
                    "Subagent status: Blocked",
                    "kind: environment_contradiction",
                    "summary: child cannot write",
                ] {
                    assert!(result.contains(expected), "{child}");
                }
                assert!(!result.contains("BlockerSummary {"), "{child}");
                if let Some(question) = question {
                    assert!(result.contains(&format!("question: {question}")), "{child}");
                }
                break;
            }
            assert_ne!(child["status"], "failed", "{child}");
            assert!(
                std::time::Instant::now() < deadline,
                "child did not block: {child}"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

#[test]
fn root_exec_mode_json_and_common_options_reach_the_runtime() {
    for mode in ["plan", "full-auto"] {
        let home = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        std::fs::write(cwd.path().join("note.txt"), "before").unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_risso"))
            .env("ORCA_HOME", home.path())
            .env_remove("RISSO_HOME")
            .env_remove("RISSO_INVOKED_AS")
            .env_remove("RISSO_NPM_BRIDGE")
            .env("ORCA_MODE", "suggest")
            .args([
                "--mode",
                mode,
                "-m",
                "deepseek-v4-pro",
                "-C",
                cwd.path().to_str().unwrap(),
                "--provider",
                "mock",
                "exec",
                "--json",
                "--no-history",
                "edit note.txt :: before => after",
            ])
            .output()
            .unwrap();
        let expected_status = if mode == "plan" { 3 } else { 0 };
        assert_eq!(output.status.code(), Some(expected_status), "{output:?}");
        let events = parse_jsonl(&output.stdout);
        assert_eq!(events[0]["payload"]["approval_mode"], mode);
        assert_eq!(
            find_event(&events, "model.routed")["payload"]["requested_model"],
            "deepseek-v4-pro"
        );
        let expected = if mode == "full-auto" {
            "after"
        } else {
            "before"
        };
        assert_eq!(
            std::fs::read_to_string(cwd.path().join("note.txt")).unwrap(),
            expected
        );
    }
}

#[test]
fn exec_last_multiword_prompt_resumes_the_saved_session_with_an_explicit_mode() {
    let home = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let initial = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "exec",
            "--json",
            "--save-history",
            "--provider",
            "mock",
            "--mode",
            "suggest",
            "hello",
        ])
        .output()
        .unwrap();
    assert_eq!(initial.status.code(), Some(0), "{initial:?}");
    let initial_events = parse_jsonl(&initial.stdout);
    let session = find_event(&initial_events, "session.completed")["payload"]["session_id"]
        .as_str()
        .unwrap();
    let resumed = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .current_dir(cwd.path())
        .args([
            "--plan",
            "exec",
            "resume",
            "--last",
            "--json",
            "--provider",
            "mock",
            "fix",
            "failing",
            "test",
        ])
        .output()
        .unwrap();
    assert_eq!(resumed.status.code(), Some(0), "{resumed:?}");
    let events = parse_jsonl(&resumed.stdout);
    assert_eq!(events[0]["payload"]["approval_mode"], "plan");
    assert_eq!(
        find_event(&events, "session.completed")["payload"]["session_id"],
        session
    );
    let documents = session_documents(home.path());
    assert_eq!(documents.len(), 1);
    assert!(
        documents[0]
            .1
            .iter()
            .any(|record| record["type"] == "conversation.message"
                && record["message"]["content"] == "fix failing test"),
        "saved prompt: {:?}",
        documents[0].1
    );
}
