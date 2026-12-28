use super::*;
use crate::thread_store::{SessionStore, ThreadStore};
use orca_core::approval_rules::PermissionRules;
use orca_core::approval_types::ApprovalMode;
use orca_core::config::{
    HistoryMode, OutputFormat, ProviderKind, RunConfig, ThemeName, ToolConfig, WorkflowConfig,
};
use orca_core::conversation::Message;
use orca_core::event_schema::{EventDraft, EventFactory};
use orca_core::event_sink::EventSink;
use orca_core::mcp_types::McpServerConfig;
use orca_core::model::ModelSelection;
use orca_core::subagent_config::SubagentConfig;
use orca_core::thread_identity::TurnId;
use orca_core::thread_item_projection::{CompletedModelResponse, ModelResponseIdentity};
use std::io::{Cursor, Read};
use tempfile::{TempDir, tempdir};

const EOF_EVENT_WAIT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a test server waits for the command under test to connect.
#[cfg(not(windows))]
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether a test of what restricted commands do is skipped: where
/// bubblewrap cannot make its namespaces and only Landlock works, as in
/// a default Docker container, every restricted shell is refused (its
/// policy hides the Orca home from a global read, which Landlock cannot
/// enforce), and there is nothing to observe.
#[cfg(not(windows))]
fn host_refuses_restricted_shells() -> bool {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let hidden = scratch.path().join("hidden");
    std::fs::create_dir(&hidden).expect("hidden directory");
    let refusal = orca_tools::sandbox::read_only_policy_refusal(
        &orca_tools::sandbox::ReadOnlySandboxCommandContext {
            pinned_root: None,
            command: "true",
            cwd: scratch.path(),
            readable_roots: &[],
            additional_roots: &[],
            metadata_writable_roots: &[],
            denied_roots: std::slice::from_ref(&hidden),
            network_access: false,
            allow_global_read: true,
            allowed_unix_socket_roots: &[],
        },
        &orca_tools::sandbox::enforcement_decision(),
    );
    if let Some(refusal) = &refusal {
        eprintln!(
            "skipped: this host runs no restricted shell: {}",
            refusal.detail
        );
    }
    refusal.is_some()
}

/// Accepts the one connection a test server expects. It fails the test
/// when the command never connects, where a plain `accept` would hang
/// it, and with it every test the harness runs beside it.
fn accept_within(listener: &std::net::TcpListener, timeout: Duration) -> std::net::TcpStream {
    listener
        .set_nonblocking(true)
        .expect("non-blocking listener");
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                // macOS gives the accepted stream the listener's O_NONBLOCK.
                stream.set_nonblocking(false).expect("blocking stream");
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the command never connected within {timeout:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("accept request: {error}"),
        }
    }
}

#[test]
#[should_panic(expected = "never connected")]
fn a_test_server_gives_up_when_nothing_connects() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
    accept_within(&listener, Duration::from_millis(100));
}

#[test]
fn command_sandbox_enforcement_reports_the_selected_backend() {
    let (danger_state, danger_backend) =
        command_sandbox_enforcement(&protocol::CommandSandboxPolicy::DangerFullAccess);
    assert_eq!(
        danger_state,
        orca_core::capability::EnforcementState::Advisory
    );
    assert_eq!(danger_backend, "trusted-host");

    let (external_state, external_backend) =
        command_sandbox_enforcement(&protocol::CommandSandboxPolicy::ExternalSandbox {
            network_access: protocol::NetworkAccess::Restricted,
        });
    assert_eq!(
        external_state,
        orca_core::capability::EnforcementState::Unavailable
    );
    assert_eq!(external_backend, "external-sandbox");

    let (restricted_state, restricted_backend) =
        command_sandbox_enforcement(&protocol::CommandSandboxPolicy::Default);
    #[cfg(windows)]
    {
        assert_eq!(
            restricted_state,
            orca_core::capability::EnforcementState::Enforced
        );
        assert_eq!(restricted_backend, "windows-sandbox");
    }
    #[cfg(not(windows))]
    {
        let decision = orca_tools::sandbox::enforcement_decision();
        assert_eq!(restricted_state, decision.state);
        assert_eq!(restricted_backend, decision.backend);
        assert_ne!(restricted_backend, "execution-broker");
    }
}

fn emit_runtime_event<W: Write>(writer: &mut W, event: EventDraft) {
    let mut sink = EventSink::new(writer, OutputFormat::Jsonl);
    sink.emit(event).expect("serialize runtime event");
}

#[derive(Clone, Default)]
struct SharedVecWriter(Arc<Mutex<Vec<u8>>>);

impl SharedVecWriter {
    fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
}

impl Write for SharedVecWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn test_command_argv(script: &str) -> Vec<String> {
    if cfg!(windows) {
        // `-NoProfile` for the reason the Unix branch is not a login
        // shell; ssc's `platform_command` passes it too.
        vec![
            "pwsh.exe".to_string(),
            "-NoProfile".to_string(),
            "-Command".to_string(),
            script.to_string(),
        ]
    } else {
        // Not a login shell (`-lc`): that reads the host's profile, which
        // on a developer's machine can take seconds (nvm.sh alone took
        // 2.6 s on one) and ran into these tests' 5 s command timeouts.
        vec!["sh".to_string(), "-c".to_string(), script.to_string()]
    }
}

#[cfg(not(windows))]
fn test_command_exec_request(id: &str, script: &str, mut params: Value) -> String {
    let params = params
        .as_object_mut()
        .expect("command/exec fixture params must be an object");
    assert!(
        params
            .insert("command".to_string(), json!(test_command_argv(script)))
            .is_none(),
        "command/exec fixture command must be owned by the platform helper"
    );
    json!({"id": id, "method": "command/exec", "params": params}).to_string()
}

fn test_shell_script(unix: &str, windows: &str) -> String {
    if cfg!(windows) {
        windows.to_string()
    } else {
        unix.to_string()
    }
}

fn platform_slash_tmp_path() -> PathBuf {
    PathBuf::from("/tmp")
}

fn platform_unix_socket_path(name: &str) -> PathBuf {
    platform_slash_tmp_path().join(name)
}

struct DelayedTerminalWriter {
    output: SharedVecWriter,
    delay_started: Arc<std::sync::atomic::AtomicBool>,
    delay_finished: Arc<std::sync::atomic::AtomicBool>,
    delay: Duration,
}

impl Write for DelayedTerminalWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        use std::sync::atomic::Ordering;

        let written = self.output.write(buf)?;
        if self
            .output
            .bytes()
            .windows(b"turn_completed".len())
            .any(|window| window == b"turn_completed")
            && self
                .delay_started
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            std::thread::sleep(self.delay);
            self.delay_finished.store(true, Ordering::Release);
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ErrorAfterPendingUserInputReader {
    phase: u8,
    output: SharedVecWriter,
}

struct EofAfterEventReader {
    line: String,
    awaited_event: &'static str,
    output: SharedVecWriter,
    submitted: bool,
}

impl EofAfterEventReader {
    fn new(
        line: impl Into<String>,
        awaited_event: &'static str,
        output: SharedVecWriter,
    ) -> Self {
        Self {
            line: line.into(),
            awaited_event,
            output,
            submitted: false,
        }
    }
}

impl Read for EofAfterEventReader {
    fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}

impl BufRead for EofAfterEventReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(&[])
    }

    fn consume(&mut self, _amount: usize) {}

    fn read_line(&mut self, buffer: &mut String) -> io::Result<usize> {
        if !self.submitted {
            self.submitted = true;
            buffer.push_str(&self.line);
            buffer.push('\n');
            return Ok(self.line.len() + 1);
        }
        wait_for_event(&self.output.0, EOF_EVENT_WAIT_TIMEOUT, |event| {
            event["event"] == self.awaited_event
        })
        .ok_or_else(|| {
            io::Error::other(format!("{} was not emitted before EOF", self.awaited_event))
        })?;
        Ok(0)
    }
}

impl Read for ErrorAfterPendingUserInputReader {
    fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}

impl BufRead for ErrorAfterPendingUserInputReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(&[])
    }

    fn consume(&mut self, _amount: usize) {}

    fn read_line(&mut self, buffer: &mut String) -> io::Result<usize> {
        match self.phase {
            0 => {
                self.phase = 1;
                let line = r#"{"id":"thread","method":"thread/start","params":{}}"#;
                buffer.push_str(line);
                buffer.push('\n');
                Ok(line.len() + 1)
            }
            1 => {
                let started = wait_for_event(&self.output.0, Duration::from_secs(2), |event| {
                    event["event"] == "thread_started"
                })
                .ok_or_else(|| io::Error::other("thread did not start"))?;
                let thread_id = started["threadId"]
                    .as_str()
                    .ok_or_else(|| io::Error::other("missing thread id"))?;
                self.phase = 2;
                let line = format!(
                    r#"{{"id":"turn","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"ask Continue?"}}]}}}}"#
                );
                buffer.push_str(&line);
                buffer.push('\n');
                Ok(line.len() + 1)
            }
            _ => {
                wait_for_event(&self.output.0, Duration::from_secs(2), |event| {
                    event["event"] == "user_input_request"
                })
                .ok_or_else(|| io::Error::other("user input request did not start"))?;
                Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "injected server input failure",
                ))
            }
        }
    }
}

#[test]
fn server_input_error_releases_pending_user_input_turn() {
    let temp = tempdir().expect("tempdir");
    let mut config = test_run_config();
    config.cwd = Some(temp.path().to_path_buf());
    let output = SharedVecWriter::default();
    let reader = ErrorAfterPendingUserInputReader {
        phase: 0,
        output: output.clone(),
    };

    let error = run_with_io(ServerConfig { run_config: config }, reader, output.clone())
        .expect_err("reader failure should be returned");

    assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while Arc::strong_count(&output.0) > 1 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        Arc::strong_count(&output.0),
        1,
        "server input failure must release the active turn writer"
    );
}

#[test]
fn run_with_io_waits_for_runtime_host_shutdown() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let temp = tempdir().expect("tempdir");
    let mut config = test_run_config();
    config.cwd = Some(temp.path().to_path_buf());
    let output = SharedVecWriter::default();
    let delay_started = Arc::new(AtomicBool::new(false));
    let delay_finished = Arc::new(AtomicBool::new(false));
    let reader = ErrorAfterPendingUserInputReader {
        phase: 0,
        output: output.clone(),
    };
    let writer = DelayedTerminalWriter {
        output,
        delay_started: Arc::clone(&delay_started),
        delay_finished: Arc::clone(&delay_finished),
        delay: Duration::from_secs(2),
    };

    let error = run_with_io(ServerConfig { run_config: config }, reader, writer)
        .expect_err("reader failure should be returned");

    assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
    assert!(
        delay_started.load(Ordering::Acquire),
        "test must hold the active turn until runtime-host shutdown begins"
    );
    assert!(
        delay_finished.load(Ordering::Acquire),
        "run_with_io must wait for actor-owned generation cleanup before returning"
    );
}

#[test]
fn maps_runtime_tool_events_to_protocol_shape() {
    let mapped = protocol::map_runtime_event_line(
        r#"{"type":"tool.call.requested","payload":{"name":"read_file","target":"src/main.rs"}}"#,
    )
    .expect("mapped event");
    let mapped = protocol::legacy_json_event(Value::from(1), mapped);

    assert_eq!(mapped["event"], "tool_requested");
    assert_eq!(mapped["tool"], "read_file");
    assert_eq!(mapped["target"], "src/main.rs");
    assert!(mapped.get("type").is_none());
}

#[test]
fn maps_runtime_plan_updated_event_to_protocol_shape() {
    let mapped = protocol::map_runtime_event_line(
        r#"{"type":"plan.updated","payload":{"explanation":"ship it","plan":[{"step":"Inspect","status":"completed"},{"step":"Implement","status":"in_progress"}]}}"#,
    )
    .expect("mapped event");
    let mapped = protocol::legacy_json_event(Value::from(7), mapped);

    assert_eq!(mapped["event"], "turn_plan_updated");
    assert!(mapped["threadId"].is_null());
    assert!(mapped["turnId"].is_null());
    assert_eq!(mapped["explanation"], "ship it");
    assert_eq!(mapped["plan"][0]["step"], "Inspect");
    assert_eq!(mapped["plan"][0]["status"], "completed");
    assert_eq!(mapped["plan"][1]["step"], "Implement");
    assert_eq!(mapped["plan"][1]["status"], "in_progress");
}

#[test]
fn maps_runtime_workflow_events_to_protocol_shape() {
    let mapped = protocol::map_runtime_event_line(
        r#"{"type":"workflow.started","payload":{"taskId":"task-1","runId":"workflow-run-1","workflowName":"audit"}}"#,
    )
    .expect("mapped event");
    let mapped = protocol::legacy_json_event(Value::from(1), mapped);

    assert_eq!(mapped["event"], "workflow_started");
    assert_eq!(mapped["taskId"], "task-1");
    assert_eq!(mapped["runId"], "workflow-run-1");
    assert_eq!(mapped["workflowName"], "audit");
}

#[test]
fn maps_runtime_workflow_result_available_event_to_protocol_shape() {
    let mapped = protocol::map_runtime_event_line(
        r#"{"type":"workflow.result.available","payload":{"taskId":"task-1","runId":"workflow-run-1","result":"done"}}"#,
    )
    .expect("mapped event");
    let mapped = protocol::legacy_json_event(Value::from(1), mapped);

    assert_eq!(mapped["event"], "workflow_result_available");
    assert_eq!(mapped["taskId"], "task-1");
    assert_eq!(mapped["runId"], "workflow-run-1");
    assert_eq!(mapped["result"], "done");
}

#[test]
fn maps_runtime_workflow_completed_event_to_protocol_shape() {
    let mapped = protocol::map_runtime_event_line(
        r#"{"type":"workflow.completed","payload":{"taskId":"task-1","runId":"workflow-run-1","workflowName":"audit"}}"#,
    )
    .expect("mapped event");
    let mapped = protocol::legacy_json_event(Value::from(1), mapped);

    assert_eq!(mapped["event"], "workflow_completed");
    assert_eq!(mapped["taskId"], "task-1");
    assert_eq!(mapped["runId"], "workflow-run-1");
    assert_eq!(mapped["workflowName"], "audit");
}

#[test]
fn maps_runtime_workflow_failed_event_to_protocol_shape() {
    let mapped = protocol::map_runtime_event_line(
        r#"{"type":"workflow.failed","payload":{"taskId":"task-1","runId":"workflow-run-1","error":"boom"}}"#,
    )
    .expect("mapped event");
    let mapped = protocol::legacy_json_event(Value::from(1), mapped);

    assert_eq!(mapped["event"], "workflow_failed");
    assert_eq!(mapped["taskId"], "task-1");
    assert_eq!(mapped["runId"], "workflow-run-1");
    assert_eq!(mapped["error"], "boom");
}

#[test]
fn server_writer_streams_events_as_lines_arrive() {
    let mut output = Vec::new();
    let id = Value::from(42);
    let identity = ModelResponseIdentity::new(TurnId::new());
    let item_id = identity.item_ids.agent_message_item_id().to_string();
    let completed =
        CompletedModelResponse::new(identity.clone(), Some("hi".to_string()), None, Vec::new());
    let mut events = EventFactory::new("server-writer-stream".to_string());
    {
        let mut writer = ServerRequestWriter::new(id, &mut output);
        emit_runtime_event(&mut writer, events.assistant_message_delta(&identity, "hi"));
        emit_runtime_event(&mut writer, events.model_response_completed(&completed));
    }
    let events = parse_jsonl(&output);
    assert!(events.iter().all(|event| event["id"] == 42));
    assert!(events.iter().any(|event| {
        event["event"] == "item_started"
            && event["item"]["type"] == "agent_message"
            && event["item"]["id"] == item_id
    }));
    assert!(events.iter().any(|event| {
        event["event"] == "item_message_delta"
            && event["itemId"] == item_id
            && event["delta"] == "hi"
    }));
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "message_delta" && event["text"] == "hi")
    );
}

#[test]
fn server_writer_streams_tool_call_item_lifecycle() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"tool-1","name":"bash","target":"cargo test"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"tool-1","name":"bash","status":"completed","output":"ok","exit_code":0}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let started = events
        .iter()
        .find(|event| {
            event["event"] == "item_started"
                && event["item"]["type"] == "commandExecution"
                && event["item"]["id"] == "tool-1"
        })
        .expect("tool item_started");
    assert_eq!(started["item"]["tool"], "bash");
    assert_eq!(started["item"]["command"], "cargo test");
    assert_eq!(started["item"]["status"], "in_progress");

    assert!(
        events
            .iter()
            .any(|event| event["event"] == "tool_requested" && event["tool"] == "bash")
    );

    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "commandExecution"
                && event["item"]["id"] == "tool-1"
        })
        .expect("tool item_completed");
    assert_eq!(completed["item"]["status"], "completed");
    assert_eq!(completed["item"]["aggregatedOutput"], "ok");
    assert!(completed["item"].get("output").is_none());
    assert_eq!(completed["item"]["exitCode"], 0);

    assert!(
        events
            .iter()
            .any(|event| event["event"] == "tool_completed" && event["status"] == "completed")
    );
    let legacy_completed = events
        .iter()
        .find(|event| event["event"] == "tool_completed" && event["tool"] == "bash")
        .expect("legacy tool_completed");
    assert_eq!(legacy_completed["exitCode"], 0);
}

#[test]
fn server_writer_preserves_failed_command_execution_output_for_diagnostics() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"tool-1","name":"bash","target":"cargo test"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"tool-1","name":"bash","status":"failed","output":"test failure details","error":"command failed","exit_code":101}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "commandExecution"
                && event["item"]["id"] == "tool-1"
        })
        .expect("tool item_completed");
    assert_eq!(completed["item"]["status"], "failed");
    assert_eq!(
        completed["item"]["aggregatedOutput"],
        "test failure details"
    );
    assert!(completed["item"].get("output").is_none());
    assert_eq!(completed["item"]["error"], "command failed");
    assert_eq!(completed["item"]["exitCode"], 101);
}

#[test]
fn command_exec_manager_rejects_duplicate_active_process_id_until_removed() {
    let mut manager = CommandExecManager::default();
    let first = command_exec_process("shell-1");
    let duplicate = command_exec_process("shell-2");

    assert!(manager.insert("proc-1".to_string(), first).is_ok());
    let duplicate_error = manager
        .insert("proc-1".to_string(), duplicate)
        .expect_err("duplicate process id should be rejected");
    assert_eq!(
        duplicate_error,
        "duplicate active command/exec process id: \"proc-1\""
    );

    assert_eq!(
        manager
            .get("proc-1")
            .expect("registered process")
            .shell_id
            .as_deref(),
        Some("shell-1")
    );
    manager.remove("proc-1");
    assert!(
        manager
            .insert("proc-1".to_string(), command_exec_process("shell-3"))
            .is_ok()
    );
    assert_eq!(
        manager
            .get("proc-1")
            .expect("re-registered process")
            .shell_id
            .as_deref(),
        Some("shell-3")
    );
}

#[test]
fn shell_list_does_not_reap_command_exec_owned_shells() {
    // A home of its own: every server in a home shares the "server-shell"
    // task session, and a server opening it marks the running commands
    // of the others interrupted (one test's server failed another's
    // command: "cannot mark_running task in Failed state").
    with_orca_home(|_home| {
        let cwd = tempdir().expect("tempdir");
        let mut state = ServerState::default();
        let handle = state
            .shells
            .spawn(
                cwd.path(),
                ShellSessionCommand {
                    pinned_root: None,
                    command: test_shell_script(
                        "printf command-owned",
                        "[Console]::Out.Write('command-owned')",
                    ),
                    argv: None,
                    cwd: cwd.path().to_path_buf(),
                    additional_readable_directories: Vec::new(),
                    additional_working_directories: Vec::new(),
                    denied_working_directories: Vec::new(),
                    allowed_unix_socket_roots: Vec::new(),
                    metadata_read_only_paths: Vec::new(),
                    env: std::collections::BTreeMap::new(),
                    description: "command exec owned shell".to_string(),
                    terminal: crate::shell_session::ShellTerminalMode::pipe(),
                    sandbox: ShellSandboxMode::DangerFullAccess,
                },
                None,
            )
            .expect("spawn command exec shell");
        state
            .command_exec
            .insert(
                "proc-shell-list".to_string(),
                CommandExecProcess {
                    shell_id: Some(handle.id),
                    command_event_id: Value::from("cmd-shell-list"),
                    command: test_command_argv("true"),
                    cwd: cwd.path().to_path_buf(),
                    display_cwd: cwd.path().to_path_buf(),
                    stream_output: false,
                    output_bytes_cap: None,
                    output_offset: 0,
                    stdout_len: 0,
                    stderr_len: 0,
                    stdout_cap_reached: false,
                    stderr_cap_reached: false,
                    network_permission_blocks: None,
                    permission_request: None,
                    _network_proxy: None,
                },
            )
            .expect("insert command exec process");
        let mut output = Vec::new();
        run_shell_list(&mut state, Value::from("shell-list"), &mut output).expect("shell/list");
        drain_command_exec_processes_with_timeout(
            &mut state,
            &mut output,
            Duration::from_secs(4),
        )
        .expect("drain command exec");
        let events = parse_jsonl(&output);

        assert!(
            events
                .iter()
                .all(|event| event["event"] != "shell_completed"),
            "shell/list should not complete command/exec-owned shells: {events:?}"
        );
        let listed = events
            .iter()
            .find(|event| event["event"] == "shell_listed")
            .expect("shell/list response");
        assert_eq!(
            listed["shells"].as_array().expect("shell list").len(),
            0,
            "shell/list should hide command/exec-owned shells: {events:?}"
        );
        assert!(
            events.iter().any(|event| {
                event["event"] == "command_exec_completed"
                    && event["processId"] == "proc-shell-list"
                    && event["stdout"] == "command-owned"
            }),
            "command/exec owner should still emit completion after shell/list: {events:?}"
        );
    });
}

#[test]
fn command_exec_sandbox_resolves_custom_permission_profile_chain() {
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "locked-down".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some("read-base".to_string()),
            ..Default::default()
        },
    );
    config.permission_profiles.insert(
        "read-base".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("locked-down".to_string()),
        ..Default::default()
    };

    let sandbox =
        test_profile_sandbox(&config, &options).expect("custom permission profile sandbox");

    assert_eq!(
        sandbox.mode,
        ShellSandboxMode::ReadOnly {
            network_access: false,
            allow_global_read: false
        }
    );
}

#[test]
fn command_exec_finish_failure_answers_the_original_command_once() {
    use std::time::Instant;

    with_orca_home(|home| {
        let cwd = tempdir().expect("tempdir");
        let mut state = ServerState::default();
        let handle = state
            .shells
            .spawn(
                cwd.path(),
                ShellSessionCommand {
                    pinned_root: None,
                    command: test_shell_script("printf done", "[Console]::Out.Write('done')"),
                    argv: None,
                    cwd: cwd.path().to_path_buf(),
                    additional_readable_directories: Vec::new(),
                    additional_working_directories: Vec::new(),
                    denied_working_directories: Vec::new(),
                    allowed_unix_socket_roots: Vec::new(),
                    metadata_read_only_paths: Vec::new(),
                    env: Default::default(),
                    description: "command exec finish failure".to_string(),
                    terminal: crate::shell_session::ShellTerminalMode::pipe(),
                    sandbox: ShellSandboxMode::DangerFullAccess,
                },
                None,
            )
            .expect("spawn command exec shell");
        state
            .command_exec
            .insert("process".to_string(), command_exec_process(&handle.id))
            .expect("insert command exec process");
        let manager = state.shells.sessions_mut().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !manager.has_exited_for_test(&handle.id).expect("poll exit") {
            assert!(Instant::now() < deadline, "command did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        let records = home.join("task-sessions/server-shell/tasks.json");
        assert!(
            records.is_file(),
            "expected persistent server-shell records"
        );
        std::fs::write(records, b"{").expect("inject registry update failure");

        let config = ServerConfig {
            run_config: test_run_config(),
        };
        let mut output = Vec::new();
        for id in ["first-list", "next-list"] {
            handle_line_for_test(
                &config,
                &mut state,
                &json!({"id": id, "method": "command/exec/list", "params": {}}).to_string(),
                &mut output,
            )
            .expect("list command processes");
        }

        let events = parse_jsonl(&output);
        let command_events = events
            .iter()
            .filter(|event| event["id"] == "cmd")
            .collect::<Vec<_>>();
        assert_eq!(
            command_events.len(),
            1,
            "expected one terminal answer: {events:?}"
        );
        assert_eq!(command_events[0]["event"], "error");
        assert!(
            command_events[0]["message"]
                .as_str()
                .unwrap()
                .contains("EOF while parsing"),
            "{events:?}"
        );
        for id in ["first-list", "next-list"] {
            let listed = events
                .iter()
                .find(|event| event["id"] == id)
                .expect("list response");
            assert_eq!(listed["event"], "command_exec_listed");
            assert_eq!(listed["processes"], json!([]));
        }
    });
}

#[test]
fn command_exec_list_delivers_an_exit_after_the_pre_dispatch_drain() {
    use std::time::Instant;

    with_orca_home(|_home| {
        let cwd = tempdir().expect("tempdir");
        let mut state = ServerState::default();
        let command = test_shell_script(
            "read -r line; printf first-done",
            "$null = [Console]::ReadLine(); [Console]::Out.Write('first-done')",
        );
        let handle = state
            .shells
            .spawn(
                cwd.path(),
                ShellSessionCommand {
                    pinned_root: None,
                    command,
                    argv: None,
                    cwd: cwd.path().to_path_buf(),
                    additional_readable_directories: Vec::new(),
                    additional_working_directories: Vec::new(),
                    denied_working_directories: Vec::new(),
                    allowed_unix_socket_roots: Vec::new(),
                    metadata_read_only_paths: Vec::new(),
                    env: Default::default(),
                    description: "gated command".to_string(),
                    terminal: crate::shell_session::ShellTerminalMode::pipe(),
                    sandbox: ShellSandboxMode::DangerFullAccess,
                },
                None,
            )
            .expect("spawn command exec shell");
        state
            .command_exec
            .insert("process".to_string(), command_exec_process(&handle.id))
            .unwrap();

        let mut output = Vec::new();
        drain_command_exec_processes(&mut state, &mut output).expect("pre-dispatch drain");
        assert!(output.is_empty());
        let manager = state.shells.sessions_mut().unwrap();
        assert!(!manager.has_exited_for_test(&handle.id).unwrap());
        manager.write_stdin(&handle.id, "release\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !manager.has_exited_for_test(&handle.id).expect("poll exit") {
            assert!(Instant::now() < deadline, "command did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }

        run_command_exec_list(&mut state, Value::from("list"), &mut output).unwrap();
        let events = parse_jsonl(&output);
        assert_eq!(events.len(), 2, "expected completion and list: {events:?}");
        assert_eq!(events[0]["id"], "cmd");
        assert_eq!(events[0]["event"], "command_exec_completed");
        assert_eq!(events[0]["exitCode"], 0);
        assert_eq!(events[0]["stdout"], "first-done");
        assert_eq!(events[1]["id"], "list");
        assert_eq!(events[1]["event"], "command_exec_listed");
        assert_eq!(events[1]["processes"], json!([]));
    });
}

#[test]
fn command_exec_sandbox_applies_custom_permission_profile_network_override() {
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "read-network".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            network: orca_core::config::PermissionProfileNetworkConfig {
                enabled: Some(true),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    config.permission_profiles.insert(
        "workspace-offline".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":workspace".to_string()),
            network: orca_core::config::PermissionProfileNetworkConfig {
                enabled: Some(false),
                ..Default::default()
            },
            ..Default::default()
        },
    );

    let read_options = protocol::CommandExecOptions {
        permission_profile: Some("read-network".to_string()),
        ..Default::default()
    };
    let workspace_options = protocol::CommandExecOptions {
        permission_profile: Some("workspace-offline".to_string()),
        ..Default::default()
    };

    let read_sandbox =
        test_profile_sandbox(&config, &read_options).expect("read-only network profile");
    let workspace_sandbox =
        test_profile_sandbox(&config, &workspace_options).expect("workspace network profile");

    assert_eq!(
        read_sandbox.mode,
        ShellSandboxMode::ReadOnly {
            network_access: true,
            allow_global_read: false
        }
    );
    assert_eq!(
        workspace_sandbox.mode,
        ShellSandboxMode::WorkspaceWrite {
            network_access: false,
            exclude_tmpdir_env_var: false,
            exclude_slash_tmp: false
        }
    );
}

#[test]
fn command_exec_sandbox_materializes_custom_permission_profile_domain_policy() {
    let mut config = test_run_config();
    let file_config: orca_core::config::file::FileConfig = toml::from_str(
        r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"api.example.com" = "allow"
"blocked.example.com" = "deny"
"#,
    )
    .expect("domain policy config");
    config.permission_profiles = file_config.permission_profiles;
    let options = protocol::CommandExecOptions {
        permission_profile: Some("limited-network".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("domain policy profile");

    assert_eq!(
        sandbox.network_policy_domains.get("api.example.com"),
        Some(&orca_core::config::PermissionProfileNetworkAccess::Allow)
    );
    assert_eq!(
        sandbox.network_policy_domains.get("blocked.example.com"),
        Some(&orca_core::config::PermissionProfileNetworkAccess::Deny)
    );
}

#[test]
fn command_exec_sandbox_materializes_custom_permission_profile_unix_socket_allowlist() {
    let mut config = test_run_config();
    let file_config: orca_core::config::file::FileConfig = toml::from_str(
        r#"
[permission_profiles.browser-socket]
extends = ":workspace"

[permission_profiles.browser-socket.network.unix_sockets]
"/tmp/orca-browser.sock" = "allow"
"/tmp/orca-blocked.sock" = "deny"
"#,
    )
    .expect("unix socket policy config");
    config.permission_profiles = file_config.permission_profiles;
    let options = protocol::CommandExecOptions {
        permission_profile: Some("browser-socket".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("unix socket policy profile");

    assert_eq!(
        sandbox.allowed_unix_socket_roots,
        vec![platform_unix_socket_path("orca-browser.sock")]
    );
}

#[test]
fn command_exec_sandbox_child_domain_policy_overrides_parent_policy() {
    let mut config = test_run_config();
    let file_config: orca_core::config::file::FileConfig = toml::from_str(
        r#"
[permission_profiles.parent]
extends = ":workspace"

[permission_profiles.parent.network.domains]
"api.example.com" = "deny"

[permission_profiles.child]
extends = "parent"

[permission_profiles.child.network.domains]
"api.example.com" = "allow"
"#,
    )
    .expect("domain policy config");
    config.permission_profiles = file_config.permission_profiles;
    let options = protocol::CommandExecOptions {
        permission_profile: Some("child".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("domain policy profile");

    assert_eq!(
        sandbox.network_policy_domains.get("api.example.com"),
        Some(&orca_core::config::PermissionProfileNetworkAccess::Allow)
    );
}

#[cfg(not(windows))]
#[test]
fn command_exec_permission_profile_domain_policy_blocks_denied_http_request() {
    if host_refuses_restricted_shells() {
        return;
    }
    // A home of its own (see shell_list_does_not_reap_command_exec_owned_shells).
    with_orca_home(|_home| {
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"blocked.orca.invalid" = "deny"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        let cwd = tempdir().expect("cwd");
        config.cwd = Some(cwd.path().to_path_buf());
        let input = Cursor::new(
            test_command_exec_request(
                "cmd-deny",
                "curl --noproxy '' -sS -D - -o /dev/null http://blocked.orca.invalid/ || true",
                // Liveness guard only (see the allow test below): the asserted
                // behavior is the policy denial error, not the timeout.
                json!({"permissionProfile": "limited-network", "timeoutMs": 60000}),
            )
            .into_bytes(),
        );
        let output = SharedVecWriter::default();

        run_with_io(ServerConfig { run_config: config }, input, output.clone())
            .expect("server run");

        let events = parse_jsonl(&output.bytes());
        let error = events
            .iter()
            .find(|event| event["event"] == "error")
            .expect("policy denial error");
        assert_eq!(
            error["message"],
            "command/exec network access to blocked.orca.invalid was denied by configured network policy"
        );
    });
}

#[cfg(not(windows))]
#[test]
fn command_exec_permission_profile_domain_policy_reports_blocked_host() {
    if host_refuses_restricted_shells() {
        return;
    }
    // A home of its own (see shell_list_does_not_reap_command_exec_owned_shells).
    with_orca_home(|_home| {
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"api.orca.invalid" = "allow"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        let cwd = tempdir().expect("cwd");
        config.cwd = Some(cwd.path().to_path_buf());
        let input = Cursor::new(
            test_command_exec_request(
                "cmd-allowlist",
                "curl --noproxy '' -sS -D - -o /dev/null http://other.orca.invalid/ || true",
                // Liveness guard only (see the allow test below): the asserted
                // behavior is the allowlist block header, not the timeout.
                json!({"permissionProfile": "limited-network", "timeoutMs": 60000}),
            )
            .into_bytes(),
        );
        let output = SharedVecWriter::default();

        run_with_io(ServerConfig { run_config: config }, input, output.clone())
            .expect("server run");

        let events = parse_jsonl(&output.bytes());
        let completed = events
            .iter()
            .find(|event| event["event"] == "command_exec_completed")
            .expect("command completed");
        let stdout = completed["stdout"].as_str().expect("stdout");
        assert!(
            stdout.contains("x-proxy-error: blocked-by-allowlist"),
            "stdout should include structured proxy block reason: {completed:?}"
        );
        assert!(
            stdout.contains("x-proxy-host: other.orca.invalid"),
            "stdout should include blocked host for permission attribution: {completed:?}"
        );
        assert_eq!(completed["exitCode"], 0);
    });
}

#[cfg(not(windows))]
#[test]
fn command_exec_permission_profile_allowlist_miss_requests_permission_and_retries() {
    with_orca_home(|home| {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        let port = listener.local_addr().expect("server addr").port();
        let server = std::thread::spawn(move || {
            let mut stream = accept_within(&listener, ACCEPT_TIMEOUT);
            let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            while reader.read_line(&mut line).expect("read request") != 0 {
                if line == "\r\n" || line == "\n" {
                    break;
                }
                line.clear();
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 15\r\n\r\nnetwork-granted")
                .expect("write response");
        });
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"api.orca.invalid" = "allow"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let request = test_command_exec_request(
            "cmd-network",
            &format!("curl --noproxy '' -sS http://127.0.0.1:{port}/"),
            json!({"threadId": thread_id, "permissionProfile": "limited-network", "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");
        let events = drain_until_command_exec_permission_request(
            &mut state,
            &writer,
            Duration::from_secs(6),
        );
        let permission_request = events
            .iter()
            .find(|event| event["event"] == "permission_request")
            .unwrap_or_else(|| panic!("permission request; events: {events:?}"));
        let request_id = permission_request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(permission_request["threadId"], thread_id);
        assert_eq!(
            permission_request["permissions"]["network"]["domains"]["127.0.0.1"],
            "allow"
        );
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "command_exec_completed"),
            "command should wait for permission before completing: {events:?}"
        );

        let response = format!(
            r#"{{"id":"perm-allow","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"allow","scope":"session","permissions":{{"network":{{"domains":{{"127.0.0.1":"allow"}}}}}}}}}}"#
        );
        handle_line(&server_config, &mut state, &response, Arc::clone(&writer))
            .expect("permission response");
        server.join().expect("server joined");
        let retry = format!(
            r#"{{"id":"perm-allow-retry","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"allow","scope":"session","permissions":{{"network":{{"domains":{{"127.0.0.1":"allow"}}}}}}}}}}"#
        );
        handle_line(&server_config, &mut state, &retry, Arc::clone(&writer))
            .expect("idempotent permission response retry");
        let conflict = format!(
            r#"{{"id":"perm-deny-conflict","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"deny","scope":"session","permissions":{{"network":{{"domains":{{"127.0.0.1":"allow"}}}}}}}}}}"#
        );
        handle_line(&server_config, &mut state, &conflict, Arc::clone(&writer))
            .expect("conflicting permission response retry");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let resolved = events
            .iter()
            .find(|event| event["event"] == "permission_resolved")
            .expect("permission resolved");
        assert_eq!(resolved["requestId"], request_id);
        assert!(events.iter().any(|event| {
            event["event"] == "permission_resolved" && event["id"] == "perm-allow-retry"
        }));
        assert!(events.iter().any(|event| {
            event["event"] == "error"
                && event["id"] == "perm-deny-conflict"
                && event["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("different response"))
        }));
        let completed = events
            .iter()
            .find(|event| event["event"] == "command_exec_completed")
            .expect("command completed");
        assert_eq!(completed["stdout"], "network-granted");
        assert_eq!(completed["exitCode"], 0);
        let read = crate::thread_store::SessionStore::new()
            .load_session(&thread_id)
            .expect("stored thread");
        assert_eq!(
            read.meta.network_domain_permissions.get("127.0.0.1"),
            Some(&orca_core::config::PermissionProfileNetworkAccess::Allow)
        );
    });
}

#[cfg(not(windows))]
#[ignore = "legacy permission retries require a structured backend denial receipt"]
#[test]
fn command_exec_inherited_profile_allowlist_miss_requests_permission_and_retries() {
    with_orca_home(|home| {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        let port = listener.local_addr().expect("server addr").port();
        let server = std::thread::spawn(move || {
            let mut stream = accept_within(&listener, ACCEPT_TIMEOUT);
            let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            while reader.read_line(&mut line).expect("read request") != 0 {
                if line == "\r\n" || line == "\n" {
                    break;
                }
                line.clear();
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 15\r\n\r\nnetwork-granted")
                .expect("write response");
        });
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"api.orca.invalid" = "allow"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");
        let turn = format!(
            r#"{{"id":"turn","method":"turn/start","params":{{"threadId":"{thread_id}","activePermissionProfile":{{"id":"limited-network"}},"input":[{{"type":"text","text":"mock_history_echo"}}]}}}}"#
        );
        handle_line(&server_config, &mut state, &turn, Arc::clone(&writer))
            .expect("start profile turn");
        assert!(
            wait_for_event(&writer, Duration::from_secs(3), |event| {
                event["event"] == "turn_completed"
            })
            .is_some(),
            "profile turn should complete"
        );

        let request = test_command_exec_request(
            "cmd-inherited-network",
            &format!("curl --noproxy '' -sS http://127.0.0.1:{port}/"),
            json!({"threadId": thread_id, "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");
        let events = drain_until_command_exec_permission_request(
            &mut state,
            &writer,
            Duration::from_secs(6),
        );
        let permission_request = events
            .iter()
            .find(|event| event["event"] == "permission_request")
            .unwrap_or_else(|| panic!("permission request; events: {events:?}"));
        let request_id = permission_request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(permission_request["threadId"], thread_id);
        assert_eq!(
            permission_request["permissions"]["network"]["domains"]["127.0.0.1"],
            "allow"
        );

        let response = format!(
            r#"{{"id":"perm-inherited-allow","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"allow","scope":"session","permissions":{{"network":{{"domains":{{"127.0.0.1":"allow"}}}}}}}}}}"#
        );
        handle_line(&server_config, &mut state, &response, Arc::clone(&writer))
            .expect("permission response");
        server.join().expect("server joined");
        drain_command_exec_processes_with_timeout(
            &mut state,
            &mut *writer.lock().expect("writer"),
            Duration::from_secs(2),
        )
        .expect("drain retried process");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let completions = events
            .iter()
            .filter(|event| event["event"] == "command_exec_completed")
            .collect::<Vec<_>>();
        assert_eq!(
            completions.len(),
            1,
            "inherited profile should complete once after its retry: {events:?}"
        );
        let completed = completions[0];
        assert_eq!(completed["stdout"], "network-granted");
        assert_eq!(completed["exitCode"], 0);
        let read = crate::thread_store::SessionStore::new()
            .load_session(&thread_id)
            .expect("stored thread");
        assert_eq!(
            read.meta.network_domain_permissions.get("127.0.0.1"),
            Some(&orca_core::config::PermissionProfileNetworkAccess::Allow)
        );
    });
}

#[cfg(target_os = "macos")]
#[ignore = "legacy permission retries require a structured backend denial receipt"]
#[test]
fn command_exec_filesystem_sandbox_denial_requests_permission_and_retries() {
    assert!(
        std::process::Command::new("/usr/bin/sandbox-exec")
            .arg("-p")
            .arg("(version 1) (allow default)")
            .arg("true")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false),
        "macOS Seatbelt is required for command/exec sandbox tests"
    );

    with_orca_home(|home| {
        let repo = home.join("repo");
        let git_dir = repo.join(".git");
        std::fs::create_dir_all(&git_dir).expect("git dir");
        trust_test_folder(home, &repo);
        let index_lock = git_dir.join("index.lock");
        let mut config = test_run_config();
        config.approval_mode = ApprovalMode::AutoEdit;
        config.cwd = Some(repo.clone());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let request = test_command_exec_request(
            "cmd-fs",
            &format!("printf locked > {}", index_lock.display()),
            json!({"threadId": thread_id, "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");
        let events = drain_until_command_exec_permission_request(
            &mut state,
            &writer,
            Duration::from_secs(6),
        );
        let permission_request = events
            .iter()
            .find(|event| event["event"] == "permission_request")
            .unwrap_or_else(|| panic!("permission request; events: {events:?}"));
        let request_id = permission_request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(permission_request["threadId"], thread_id);
        assert_eq!(
            permission_request["permissions"]["fileSystem"]["write"][0],
            git_dir.display().to_string()
        );
        assert!(
            permission_request["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(
                    "command/exec attempted filesystem write outside the current sandbox"
                )),
            "permission request should explain sandbox denial: {permission_request:?}"
        );
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "command_exec_completed"),
            "command should wait for permission before completing: {events:?}"
        );

        let response = format!(
            r#"{{"id":"perm-allow","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"allow","scope":"session","permissions":{{"fileSystem":{{"write":["{}"],"read":null}},"network":null}}}}}}"#,
            git_dir.display()
        );
        handle_line(&server_config, &mut state, &response, Arc::clone(&writer))
            .expect("permission response");
        drain_command_exec_processes_with_timeout(
            &mut state,
            &mut *writer.lock().expect("writer"),
            Duration::from_secs(2),
        )
        .expect("drain retried process");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let completed = events
            .iter()
            .find(|event| event["event"] == "command_exec_completed")
            .expect("command completed");
        assert_eq!(completed["exitCode"], 0);
        assert_eq!(std::fs::read_to_string(&index_lock).unwrap(), "locked");
        let read = crate::thread_store::SessionStore::new()
            .load_session(&thread_id)
            .expect("stored thread");
        assert!(
            read.meta
                .additional_working_directories
                .iter()
                .all(|directory| directory.path != git_dir)
        );
        assert_eq!(read.meta.metadata_writable_directories, vec![git_dir]);

        let session_target = repo.join(".git").join("session.lock");
        let session_request = test_command_exec_request(
            "cmd-fs-session",
            &format!("printf persisted > {}", session_target.display()),
            json!({"threadId": thread_id, "timeoutMs": 5000}),
        );
        handle_line(
            &server_config,
            &mut state,
            &session_request,
            Arc::clone(&writer),
        )
        .expect("session metadata command");
        assert_eq!(
            std::fs::read_to_string(session_target).expect("session metadata write"),
            "persisted"
        );
    });
}

#[cfg(target_os = "macos")]
#[ignore = "legacy permission retries require a structured backend denial receipt"]
#[test]
fn command_exec_pathless_sandbox_denial_requests_unsandboxed_permission_and_retries() {
    assert!(
        std::process::Command::new("/usr/bin/sandbox-exec")
            .arg("-p")
            .arg("(version 1) (allow default)")
            .arg("true")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false),
        "macOS Seatbelt is required for command/exec sandbox tests"
    );

    with_orca_home(|home| {
        let parent = sandbox_test_parent("server-unsandboxed-");
        let workspace = parent.path().join("workspace-unsandboxed");
        let outside = parent.path().join("outside-unsandboxed");
        std::fs::create_dir_all(&workspace).expect("workspace dir");
        std::fs::create_dir_all(&outside).expect("outside dir");
        trust_test_folder(home, &workspace);
        let marker = outside.join("credential-helper-output");
        let mut config = test_run_config();
        config.approval_mode = ApprovalMode::AutoEdit;
        config.cwd = Some(workspace.clone());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let command = format!(
            "touch {} 2>/dev/null || {{ printf %s\\\\n \"fatal: could not read Username for 'https://github.com': Operation not permitted\" >&2; exit 128; }}",
            marker.display()
        );
        let request = test_command_exec_request(
            "cmd-unsandboxed",
            &command,
            json!({"threadId": thread_id, "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");
        let events = drain_until_command_exec_permission_request(
            &mut state,
            &writer,
            Duration::from_secs(6),
        );
        let permission_request = events
            .iter()
            .find(|event| event["event"] == "permission_request")
            .unwrap_or_else(|| panic!("permission request; events: {events:?}"));
        let request_id = permission_request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(permission_request["threadId"], thread_id);
        assert_eq!(
            permission_request["permissions"]["shell"]["unsandboxed"],
            true
        );
        assert!(
            permission_request["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("without the filesystem sandbox")),
            "permission request should explain unsandboxed retry: {permission_request:?}"
        );
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "command_exec_completed"),
            "command should wait for permission before completing: {events:?}"
        );

        let response = format!(
            r#"{{"id":"perm-allow","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"allow","scope":"session","permissions":{{"shell":{{"unsandboxed":true}}}}}}}}"#
        );
        handle_line(&server_config, &mut state, &response, Arc::clone(&writer))
            .expect("permission response");
        drain_command_exec_processes_with_timeout(
            &mut state,
            &mut *writer.lock().expect("writer"),
            Duration::from_secs(2),
        )
        .expect("drain retried process");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let completed = events
            .iter()
            .find(|event| event["event"] == "command_exec_completed")
            .expect("command completed");
        assert_eq!(completed["exitCode"], 0);
        assert!(marker.exists());

        let second_marker = outside.join("credential-helper-output-second");
        let second_request = test_command_exec_request(
            "cmd-unsandboxed-second",
            &format!("touch {}", second_marker.display()),
            json!({"threadId": thread_id, "timeoutMs": 5000}),
        );
        handle_line(
            &server_config,
            &mut state,
            &second_request,
            Arc::clone(&writer),
        )
        .expect("second command exec");
        drain_command_exec_processes_with_timeout(
            &mut state,
            &mut *writer.lock().expect("writer"),
            Duration::from_secs(2),
        )
        .expect("drain second retried process");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        assert!(
            events.iter().any(|event| {
                event["event"] == "command_exec_completed"
                    && event["id"] == "cmd-unsandboxed-second"
                    && event["exitCode"] == 0
            }),
            "session shell grant should suppress a second approval: {events:?}"
        );
        assert!(
            events.iter().all(|event| {
                !(event["event"] == "permission_request"
                    && event["requestId"] == "permission-command-cmd-unsandboxed-second")
            }),
            "second command unexpectedly requested approval: {events:?}"
        );
    });
}

#[cfg(target_os = "macos")]
#[ignore = "legacy permission retries require a structured backend denial receipt"]
#[test]
fn command_exec_streaming_pathless_sandbox_denial_requests_unsandboxed_permission_and_retries()
{
    assert!(
        std::process::Command::new("/usr/bin/sandbox-exec")
            .arg("-p")
            .arg("(version 1) (allow default)")
            .arg("true")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false),
        "macOS Seatbelt is required for command/exec sandbox tests"
    );

    with_orca_home(|home| {
        let parent = sandbox_test_parent("server-unsandboxed-stream-");
        let workspace = parent.path().join("workspace-unsandboxed-stream");
        let outside = parent.path().join("outside-unsandboxed-stream");
        std::fs::create_dir_all(&workspace).expect("workspace dir");
        std::fs::create_dir_all(&outside).expect("outside dir");
        trust_test_folder(home, &workspace);
        let marker = outside.join("credential-helper-output");
        let mut config = test_run_config();
        config.approval_mode = ApprovalMode::AutoEdit;
        config.cwd = Some(workspace.clone());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let command = format!(
            "touch {} 2>/dev/null || {{ printf %s\\\\n \"fatal: could not read Username for 'https://github.com': Operation not permitted\" >&2; exit 128; }}",
            marker.display()
        );
        let request = test_command_exec_request(
            "cmd-unsandboxed-stream",
            &command,
            json!({"threadId": thread_id, "processId": "unsandboxed-stream-1", "streamStdoutStderr": true, "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");
        let events = drain_until_command_exec_permission_request(
            &mut state,
            &writer,
            Duration::from_secs(6),
        );
        let permission_request = events
            .iter()
            .find(|event| event["event"] == "permission_request")
            .unwrap_or_else(|| panic!("permission request; events: {events:?}"));
        let request_id = permission_request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(
            permission_request["permissions"]["shell"]["unsandboxed"],
            true
        );

        let response = format!(
            r#"{{"id":"perm-allow","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"allow","scope":"turn","permissions":{{"shell":{{"unsandboxed":true}}}}}}}}"#
        );
        handle_line(&server_config, &mut state, &response, Arc::clone(&writer))
            .expect("permission response");
        drain_command_exec_processes_with_timeout(
            &mut state,
            &mut *writer.lock().expect("writer"),
            Duration::from_secs(2),
        )
        .expect("drain retried process");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let completed = events
            .iter()
            .find(|event| event["event"] == "command_exec_completed")
            .expect("command completed");
        assert_eq!(completed["exitCode"], 0);
        assert!(marker.exists());
    });
}

#[cfg(target_os = "macos")]
#[ignore = "legacy permission retries require a structured backend denial receipt"]
#[test]
fn command_exec_streaming_filesystem_sandbox_denial_requests_permission_and_retries() {
    assert!(
        std::process::Command::new("/usr/bin/sandbox-exec")
            .arg("-p")
            .arg("(version 1) (allow default)")
            .arg("true")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false),
        "macOS Seatbelt is required for command/exec sandbox tests"
    );

    with_orca_home(|home| {
        let repo = home.join("repo-stream");
        let git_dir = repo.join(".git");
        std::fs::create_dir_all(&git_dir).expect("git dir");
        trust_test_folder(home, &repo);
        let index_lock = git_dir.join("index.lock");
        let mut config = test_run_config();
        config.approval_mode = ApprovalMode::AutoEdit;
        config.cwd = Some(repo.clone());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let request = test_command_exec_request(
            "cmd-fs-stream",
            &format!("printf locked > {}", index_lock.display()),
            json!({"threadId": thread_id, "processId": "fs-stream-1", "streamStdoutStderr": true, "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");
        let events = drain_until_command_exec_permission_request(
            &mut state,
            &writer,
            Duration::from_secs(2),
        );
        assert!(
            events.iter().any(|event| {
                event["event"] == "command_exec_started" && event["processId"] == "fs-stream-1"
            }),
            "streaming command should initially start: {events:?}"
        );
        let permission_request = events
            .iter()
            .find(|event| event["event"] == "permission_request")
            .expect("permission request");
        let request_id = permission_request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(
            permission_request["permissions"]["fileSystem"]["write"][0],
            git_dir.display().to_string()
        );

        let response = format!(
            r#"{{"id":"perm-allow","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"allow","scope":"session","permissions":{{"fileSystem":{{"write":["{}"],"read":null}},"network":null}}}}}}"#,
            git_dir.display()
        );
        handle_line(&server_config, &mut state, &response, Arc::clone(&writer))
            .expect("permission response");
        drain_command_exec_processes_with_timeout(
            &mut state,
            &mut *writer.lock().expect("writer"),
            Duration::from_secs(2),
        )
        .expect("drain retried process");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let starts = events
            .iter()
            .filter(|event| {
                event["event"] == "command_exec_started" && event["processId"] == "fs-stream-1"
            })
            .count();
        assert_eq!(
            starts, 2,
            "same process id should restart after grant: {events:?}"
        );
        let completed = events
            .iter()
            .find(|event| {
                event["event"] == "command_exec_completed"
                    && event["processId"] == "fs-stream-1"
            })
            .expect("command completed");
        assert_eq!(completed["exitCode"], 0);
        assert_eq!(std::fs::read_to_string(&index_lock).unwrap(), "locked");
    });
}

#[cfg(not(windows))]
#[ignore = "legacy permission retries require a structured backend denial receipt"]
#[test]
fn command_exec_streaming_permission_profile_block_requests_permission_and_retries_process() {
    with_orca_home(|home| {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        let port = listener.local_addr().expect("server addr").port();
        let server = std::thread::spawn(move || {
            let mut stream = accept_within(&listener, ACCEPT_TIMEOUT);
            let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            while reader.read_line(&mut line).expect("read request") != 0 {
                if line == "\r\n" || line == "\n" {
                    break;
                }
                line.clear();
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 14\r\n\r\nstream-granted")
                .expect("write response");
        });
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"api.orca.invalid" = "allow"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let request = test_command_exec_request(
            "cmd-stream",
            &format!("curl --noproxy '' -sS http://127.0.0.1:{port}/"),
            json!({"threadId": thread_id, "processId": "net-stream-1", "streamStdoutStderr": true, "permissionProfile": "limited-network", "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");
        let events = drain_until_command_exec_permission_request(
            &mut state,
            &writer,
            Duration::from_secs(2),
        );
        assert!(
            events.iter().any(|event| {
                event["event"] == "command_exec_started" && event["processId"] == "net-stream-1"
            }),
            "streaming command should initially start: {events:?}"
        );
        let permission_request = events
            .iter()
            .find(|event| event["event"] == "permission_request")
            .expect("permission request");
        let request_id = permission_request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(
            permission_request["permissions"]["network"]["domains"]["127.0.0.1"],
            "allow"
        );
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "command_exec_completed"),
            "streaming command should wait for permission before completion: {events:?}"
        );

        let response = format!(
            r#"{{"id":"perm-allow","method":"permission/respond","params":{{"requestId":"{request_id}","decision":"allow","scope":"session","permissions":{{"network":{{"domains":{{"127.0.0.1":"allow"}}}}}}}}}}"#
        );
        handle_line(&server_config, &mut state, &response, Arc::clone(&writer))
            .expect("permission response");
        drain_command_exec_processes_with_timeout(
            &mut state,
            &mut *writer.lock().expect("writer"),
            Duration::from_secs(2),
        )
        .expect("drain retried process");
        server.join().expect("server joined");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let starts = events
            .iter()
            .filter(|event| {
                event["event"] == "command_exec_started" && event["processId"] == "net-stream-1"
            })
            .count();
        assert_eq!(
            starts, 2,
            "same process id should restart after grant: {events:?}"
        );
        assert!(events.iter().any(|event| {
            event["event"] == "command_exec_output_delta"
                && event["processId"] == "net-stream-1"
                && event["stream"] == "stdout"
                && event["delta"]
                    .as_str()
                    .is_some_and(|delta| delta.contains("stream-granted"))
        }));
        let completed = events
            .iter()
            .find(|event| {
                event["event"] == "command_exec_completed"
                    && event["processId"] == "net-stream-1"
            })
            .expect("command completed");
        assert_eq!(completed["exitCode"], 0);
    });
}

#[cfg(not(windows))]
#[ignore = "legacy permission retries require a structured backend denial receipt"]
#[test]
fn command_exec_streaming_permission_profile_delayed_block_requests_permission_on_next_drain() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"api.orca.invalid" = "allow"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let request = test_command_exec_request(
            "cmd-stream",
            "sleep 1.2; curl --noproxy '' -sS http://127.0.0.1:9/",
            json!({"threadId": thread_id, "processId": "net-stream-delayed", "streamStdoutStderr": true, "permissionProfile": "limited-network", "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "permission_request"),
            "delayed block should not be observed during initial drain: {events:?}"
        );

        let events = handle_thread_list_until_event(
            &server_config,
            &mut state,
            &writer,
            Duration::from_secs(3),
            |event| event["event"] == "permission_request",
        );
        let permission_request = events
            .iter()
            .find(|event| event["event"] == "permission_request")
            .unwrap_or_else(|| {
                panic!("permission request after delayed process drain: {events:?}")
            });
        assert_eq!(
            permission_request["permissions"]["network"]["domains"]["127.0.0.1"],
            "allow"
        );
        assert!(
            events.iter().all(|event| {
                !(event["event"] == "command_exec_completed"
                    && event["processId"] == "net-stream-delayed")
            }),
            "delayed block should request permission before completion: {events:?}"
        );
    });
}

#[cfg(not(windows))]
#[test]
fn command_exec_permission_profile_denylist_block_reports_policy_denial() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"blocked.orca.invalid" = "deny"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let request = test_command_exec_request(
            "cmd-deny",
            "curl --noproxy '' -sS -D - -o /dev/null http://blocked.orca.invalid/ || true",
            json!({"threadId": thread_id, "permissionProfile": "limited-network", "timeoutMs": 5000}),
        );
        handle_line(&server_config, &mut state, &request, Arc::clone(&writer))
            .expect("command exec");

        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "permission_request"),
            "denylist should not be escalated into a permission request: {events:?}"
        );
        let error = events
            .iter()
            .find(|event| event["event"] == "error")
            .expect("policy denial error");
        assert_eq!(
            error["message"],
            "command/exec network access to blocked.orca.invalid was denied by configured network policy"
        );
    });
}

#[cfg(not(windows))]
#[test]
fn command_exec_permission_profile_domain_policy_allows_http_request() {
    if host_refuses_restricted_shells() {
        return;
    }
    // A home of its own (see shell_list_does_not_reap_command_exec_owned_shells).
    with_orca_home(|_home| {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        let port = listener.local_addr().expect("server addr").port();
        let server = std::thread::spawn(move || {
            let mut stream = accept_within(&listener, ACCEPT_TIMEOUT);
            let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            while reader.read_line(&mut line).expect("read request") != 0 {
                if line == "\r\n" || line == "\n" {
                    break;
                }
                line.clear();
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 7\r\n\r\nallowed")
                .expect("write response");
        });
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"127.0.0.1" = "allow"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        let cwd = tempdir().expect("cwd");
        config.cwd = Some(cwd.path().to_path_buf());
        let request = test_command_exec_request(
            "cmd-allow",
            &format!("curl --noproxy '' -sS http://127.0.0.1:{port}/"),
            // The timeout is a liveness guard, not the behavior under test:
            // a kill removes the completed event these tests assert. The 5s
            // kills once seen under full-suite load came from the fixture's
            // login shell reading the host's profile (see
            // `test_command_argv`), not from the policy proxy, which serves
            // this curl in about 0.4s; a CPU-saturated machine can still
            // push the whole command past 5s.
            json!({"permissionProfile": "limited-network", "timeoutMs": 60000}),
        );
        let input = Cursor::new(request.into_bytes());
        let output = SharedVecWriter::default();

        run_with_io(ServerConfig { run_config: config }, input, output.clone())
            .expect("server run");

        server.join().expect("server joined");
        let events = parse_jsonl(&output.bytes());
        let completed = events
            .iter()
            .find(|event| event["event"] == "command_exec_completed")
            .expect("command completed");
        assert_eq!(completed["stdout"], "allowed");
        assert_eq!(completed["exitCode"], 0);
    });
}

#[cfg(not(windows))]
#[test]
fn command_exec_permission_profile_domain_policy_blocks_unallowlisted_local_request() {
    if host_refuses_restricted_shells() {
        return;
    }
    // A home of its own (see shell_list_does_not_reap_command_exec_owned_shells).
    with_orca_home(|_home| {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        let port = listener.local_addr().expect("server addr").port();
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"blocked.orca.invalid" = "deny"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        let cwd = tempdir().expect("cwd");
        config.cwd = Some(cwd.path().to_path_buf());
        let request = test_command_exec_request(
            "cmd-local-deny",
            &format!(
                "curl --noproxy '' -sS -D - -o /dev/null http://127.0.0.1:{port}/ || true"
            ),
            // Liveness guard only (see the allow test above): the asserted
            // behavior is the policy block header, not the timeout.
            json!({"permissionProfile": "limited-network", "timeoutMs": 60000}),
        );
        let input = Cursor::new(request.into_bytes());
        let output = SharedVecWriter::default();

        run_with_io(ServerConfig { run_config: config }, input, output.clone())
            .expect("server run");

        drop(listener);
        let events = parse_jsonl(&output.bytes());
        let completed = events
            .iter()
            .find(|event| event["event"] == "command_exec_completed")
            .expect("command completed");
        assert!(
            completed["stdout"]
                .as_str()
                .expect("stdout")
                .contains("x-proxy-error: blocked-by-policy"),
            "stdout should include local-network policy block: {completed:?}"
        );
        assert_eq!(completed["exitCode"], 0);
    });
}

#[cfg(not(windows))]
#[test]
fn command_exec_permission_profile_domain_policy_blocks_localhost_resolution() {
    if host_refuses_restricted_shells() {
        return;
    }
    // A home of its own (see shell_list_does_not_reap_command_exec_owned_shells).
    with_orca_home(|_home| {
        let mut config = test_run_config();
        let file_config: orca_core::config::file::FileConfig = toml::from_str(
            r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"blocked.orca.invalid" = "deny"
"#,
        )
        .expect("domain policy config");
        config.permission_profiles = file_config.permission_profiles;
        let cwd = tempdir().expect("cwd");
        config.cwd = Some(cwd.path().to_path_buf());
        let request = test_command_exec_request(
            "cmd-localhost-deny",
            "curl --noproxy '' -sS -D - -o /dev/null http://localhost/ || true",
            // Liveness guard only (see the allow test above): the asserted
            // behavior is the resolved-localhost policy block, not the timeout.
            json!({"permissionProfile": "limited-network", "timeoutMs": 60000}),
        );
        let input = Cursor::new(request.into_bytes());
        let output = SharedVecWriter::default();

        run_with_io(ServerConfig { run_config: config }, input, output.clone())
            .expect("server run");

        let events = parse_jsonl(&output.bytes());
        let completed = events
            .iter()
            .find(|event| event["event"] == "command_exec_completed")
            .expect("command completed");
        assert!(
            completed["stdout"]
                .as_str()
                .expect("stdout")
                .contains("x-proxy-error: blocked-by-policy"),
            "stdout should include resolved localhost policy block: {completed:?}"
        );
        assert_eq!(completed["exitCode"], 0);
    });
}

#[cfg(windows)]
#[test]
fn command_exec_permission_profile_domain_policy_fails_closed() {
    let mut config = test_run_config();
    let file_config: orca_core::config::file::FileConfig = toml::from_str(
        r#"
[permission_profiles.limited-network]
extends = ":workspace"

[permission_profiles.limited-network.network]
enabled = true

[permission_profiles.limited-network.network.domains]
"127.0.0.1" = "allow"
"blocked.orca.invalid" = "deny"
"#,
    )
    .expect("domain policy config");
    config.permission_profiles = file_config.permission_profiles;
    let cwd = tempdir().expect("cwd");
    config.cwd = Some(cwd.path().to_path_buf());
    let input = Cursor::new(
        br#"{"id":"cmd-domain-policy","method":"command/exec","params":{"command":["powershell.exe","-NoProfile","-Command","exit 0"],"permissionProfile":"limited-network","timeoutMs":5000}}"#
            .to_vec(),
    );
    let output = SharedVecWriter::default();

    run_with_io(ServerConfig { run_config: config }, input, output.clone())
        .expect("server run");

    let events = parse_jsonl(&output.bytes());
    assert_eq!(
        events.len(),
        1,
        "expected one fail-closed event: {events:?}"
    );
    assert_eq!(events[0]["event"], "error");
    assert_eq!(
        events[0]["message"],
        "Windows domain-restricted network sandbox is unavailable; refusing to run without an OS-enforced network boundary"
    );
}

#[test]
fn command_exec_sandbox_materializes_custom_permission_profile_workspace_roots() {
    let mut config = test_run_config();
    let runtime_root = std::env::current_dir().unwrap().join("runtime-root");
    let docs = runtime_root.join("docs");
    config.permission_profiles.insert(
        "docs".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                PathBuf::from(":workspace_roots/docs"),
                orca_core::config::PermissionProfileFileAccess::Write,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("docs".to_string()),
        ..Default::default()
    };

    let sandbox = command_exec_sandbox_mode(
        &config,
        &options,
        None,
        std::path::Path::new("/workspace"),
        std::slice::from_ref(&runtime_root),
        None,
    )
    .expect("workspace roots profile");

    assert_eq!(sandbox.additional_writable_roots, vec![docs]);
}

#[test]
fn command_exec_sandbox_collects_custom_permission_profile_read_roots() {
    let mut config = test_run_config();
    let readable = std::env::current_dir().unwrap().join("readable-root");
    config.permission_profiles.insert(
        "docs".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                readable.clone(),
                orca_core::config::PermissionProfileFileAccess::Read,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("docs".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("read roots profile");

    assert!(sandbox.additional_readable_roots.contains(&readable));
    assert_includes_platform_default_read_roots(&sandbox.additional_readable_roots);
    assert!(sandbox.additional_writable_roots.is_empty());
}

#[test]
fn command_exec_custom_read_profile_uses_strict_read_roots() {
    let mut config = test_run_config();
    let readable = std::env::current_dir()
        .unwrap()
        .join("strict-readable-root");
    config.permission_profiles.insert(
        "strict-docs".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                readable.clone(),
                orca_core::config::PermissionProfileFileAccess::Read,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("strict-docs".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("strict read profile");

    assert_eq!(
        sandbox.mode,
        ShellSandboxMode::ReadOnly {
            network_access: false,
            allow_global_read: false,
        }
    );
    assert!(sandbox.additional_readable_roots.contains(&readable));
    assert_includes_platform_default_read_roots(&sandbox.additional_readable_roots);
}

#[test]
fn command_exec_sandbox_collects_custom_permission_profile_read_write_roots() {
    let mut config = test_run_config();
    let root = std::env::current_dir().unwrap().join("read-write-root");
    config.permission_profiles.insert(
        "docs".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                root.clone(),
                orca_core::config::PermissionProfileFileAccess::ReadWrite,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("docs".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("read-write roots profile");

    assert!(sandbox.additional_readable_roots.contains(&root));
    assert_includes_platform_default_read_roots(&sandbox.additional_readable_roots);
    assert_eq!(sandbox.additional_writable_roots, vec![root]);
}

#[test]
fn command_exec_sandbox_keeps_exact_metadata_profile_roots_separate() {
    let workspace = std::env::current_dir()
        .unwrap()
        .join("metadata-profile-workspace");
    let git_dir = workspace.join(".git");
    let git_config = git_dir.join("config");
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "metadata".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":workspace".to_string()),
            filesystem: std::collections::HashMap::from([
                (
                    git_dir.clone(),
                    orca_core::config::PermissionProfileFileAccess::Write,
                ),
                (
                    git_config.clone(),
                    orca_core::config::PermissionProfileFileAccess::Write,
                ),
                (
                    workspace.clone(),
                    orca_core::config::PermissionProfileFileAccess::Write,
                ),
            ])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("metadata".to_string()),
        ..Default::default()
    };

    let sandbox = command_exec_sandbox_mode(&config, &options, None, &workspace, &[], None)
        .expect("metadata profile");

    assert_eq!(sandbox.metadata_writable_roots, vec![git_dir]);
    assert_eq!(sandbox.additional_writable_roots.len(), 2);
    assert!(sandbox.additional_writable_roots.contains(&git_config));
    assert!(sandbox.additional_writable_roots.contains(&workspace));
}

#[test]
fn command_exec_sandbox_expands_custom_permission_profile_deny_globs() {
    let temp = tempdir().expect("temp");
    let secret = temp.path().join("secret.env");
    let ordinary = temp.path().join("ordinary.txt");
    std::fs::write(&secret, "secret").expect("write secret");
    std::fs::write(&ordinary, "ordinary").expect("write ordinary");
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "deny-env".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([
                (
                    temp.path().to_path_buf(),
                    orca_core::config::PermissionProfileFileAccess::Write,
                ),
                (
                    temp.path().join("*.env"),
                    orca_core::config::PermissionProfileFileAccess::Deny,
                ),
            ])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("deny-env".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("deny glob profile");

    assert_eq!(sandbox.additional_writable_roots, vec![temp.path()]);
    assert!(sandbox.denied_writable_roots.contains(&secret));
    assert!(!sandbox.denied_writable_roots.contains(&ordinary));
    assert!(
        !sandbox
            .denied_writable_roots
            .contains(&temp.path().to_path_buf())
    );
}

#[test]
fn command_exec_sandbox_expands_custom_permission_profile_write_globs() {
    let temp = tempdir().expect("temp");
    let writable = temp.path().join("allowed.txt");
    let ordinary = temp.path().join("ordinary.md");
    std::fs::write(&writable, "allowed").expect("write allowed");
    std::fs::write(&ordinary, "ordinary").expect("write ordinary");
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "write-glob".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                temp.path().join("*.txt"),
                orca_core::config::PermissionProfileFileAccess::Write,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("write-glob".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("write glob profile");

    assert!(sandbox.additional_writable_roots.contains(&writable));
    assert!(!sandbox.additional_writable_roots.contains(&ordinary));
    assert!(
        !sandbox
            .additional_writable_roots
            .contains(&temp.path().to_path_buf())
    );
}

#[test]
fn command_exec_sandbox_expands_custom_permission_profile_read_write_globs() {
    let temp = tempdir().expect("temp");
    let shared = temp.path().join("shared");
    let nested = shared.join("docs");
    let matched = nested.join("guide.md");
    let ignored = nested.join("image.png");
    std::fs::create_dir_all(&nested).expect("mkdir nested");
    std::fs::write(&matched, "guide").expect("write matched");
    std::fs::write(&ignored, "image").expect("write ignored");
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "rw-glob".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                shared.join("**/*.md"),
                orca_core::config::PermissionProfileFileAccess::ReadWrite,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("rw-glob".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("read-write glob profile");

    assert!(sandbox.additional_readable_roots.contains(&matched));
    assert!(sandbox.additional_writable_roots.contains(&matched));
    assert!(!sandbox.additional_readable_roots.contains(&ignored));
    assert!(!sandbox.additional_writable_roots.contains(&ignored));
}

#[test]
fn command_exec_sandbox_respects_permission_profile_glob_scan_max_depth() {
    let temp = tempdir().expect("temp");
    let shallow = temp.path().join("docs");
    let deep = shallow.join("nested");
    let shallow_match = shallow.join("guide.md");
    let deep_match = deep.join("hidden.md");
    std::fs::create_dir_all(&deep).expect("mkdir nested");
    std::fs::write(&shallow_match, "guide").expect("write shallow");
    std::fs::write(&deep_match, "hidden").expect("write deep");
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "shallow-docs".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: orca_core::config::PermissionProfileFilesystemConfig::from_parts(
                Some(2),
                std::collections::HashMap::from([(
                    temp.path().join("**/*.md"),
                    orca_core::config::PermissionProfileFileAccess::Read,
                )]),
            ),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("shallow-docs".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("shallow glob profile");

    assert!(sandbox.additional_readable_roots.contains(&shallow_match));
    assert!(!sandbox.additional_readable_roots.contains(&deep_match));
}

#[test]
fn command_exec_sandbox_inherits_permission_profile_glob_scan_max_depth() {
    let temp = tempdir().expect("temp");
    let shallow = temp.path().join("docs");
    let deep = shallow.join("nested");
    let shallow_match = shallow.join("guide.md");
    let deep_match = deep.join("hidden.md");
    std::fs::create_dir_all(&deep).expect("mkdir nested");
    std::fs::write(&shallow_match, "guide").expect("write shallow");
    std::fs::write(&deep_match, "hidden").expect("write deep");
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "base-depth".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: orca_core::config::PermissionProfileFilesystemConfig::from_parts(
                Some(2),
                Default::default(),
            ),
            ..Default::default()
        },
    );
    config.permission_profiles.insert(
        "child-docs".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some("base-depth".to_string()),
            filesystem: std::collections::HashMap::from([(
                temp.path().join("**/*.md"),
                orca_core::config::PermissionProfileFileAccess::Read,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("child-docs".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("inherited depth profile");

    assert!(sandbox.additional_readable_roots.contains(&shallow_match));
    assert!(!sandbox.additional_readable_roots.contains(&deep_match));
}

#[test]
fn command_exec_sandbox_overrides_inherited_permission_profile_glob_scan_max_depth() {
    let temp = tempdir().expect("temp");
    let shallow = temp.path().join("docs");
    let deep = shallow.join("nested");
    let shallow_match = shallow.join("guide.md");
    let deep_match = deep.join("hidden.md");
    std::fs::create_dir_all(&deep).expect("mkdir nested");
    std::fs::write(&shallow_match, "guide").expect("write shallow");
    std::fs::write(&deep_match, "hidden").expect("write deep");
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "base-depth".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: orca_core::config::PermissionProfileFilesystemConfig::from_parts(
                Some(2),
                Default::default(),
            ),
            ..Default::default()
        },
    );
    config.permission_profiles.insert(
        "child-docs".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some("base-depth".to_string()),
            filesystem: orca_core::config::PermissionProfileFilesystemConfig::from_parts(
                Some(4),
                std::collections::HashMap::from([(
                    temp.path().join("**/*.md"),
                    orca_core::config::PermissionProfileFileAccess::Read,
                )]),
            ),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("child-docs".to_string()),
        ..Default::default()
    };

    let sandbox = test_profile_sandbox(&config, &options).expect("overridden depth profile");

    assert!(sandbox.additional_readable_roots.contains(&shallow_match));
    assert!(sandbox.additional_readable_roots.contains(&deep_match));
}

#[test]
fn command_exec_sandbox_rejects_broad_custom_permission_profile_deny_globs() {
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "broad-glob".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                PathBuf::from("/*.env"),
                orca_core::config::PermissionProfileFileAccess::Deny,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("broad-glob".to_string()),
        ..Default::default()
    };

    let error = test_profile_sandbox(&config, &options).expect_err("broad glob error");

    assert_eq!(
        error,
        "command/exec permissionProfile filesystem glob is too broad to scan safely: /*.env"
    );
}

#[test]
fn command_exec_sandbox_materializes_custom_permission_profile_special_tmp_roots() {
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "tmp".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([
                (
                    PathBuf::from(":slash_tmp"),
                    orca_core::config::PermissionProfileFileAccess::Write,
                ),
                (
                    PathBuf::from(":tmpdir"),
                    orca_core::config::PermissionProfileFileAccess::Deny,
                ),
            ])
            .into(),
            ..Default::default()
        },
    );
    let tmpdir = std::env::temp_dir().join("orca-special-tmpdir");
    let options = protocol::CommandExecOptions {
        permission_profile: Some("tmp".to_string()),
        ..Default::default()
    };

    let sandbox = command_exec_sandbox_mode(
        &config,
        &options,
        None,
        std::path::Path::new("/workspace"),
        &[],
        Some(&tmpdir),
    )
    .expect("special tmp profile");

    assert_eq!(
        sandbox.additional_writable_roots,
        vec![platform_slash_tmp_path()]
    );
    assert_eq!(sandbox.denied_writable_roots, vec![tmpdir]);
}

#[test]
fn command_exec_sandbox_materializes_custom_permission_profile_root_path() {
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "root".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                PathBuf::from(":root"),
                orca_core::config::PermissionProfileFileAccess::Write,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("root".to_string()),
        ..Default::default()
    };

    let sandbox = command_exec_sandbox_mode(
        &config,
        &options,
        None,
        std::path::Path::new("/workspace"),
        &[],
        None,
    )
    .expect("root profile");

    assert_eq!(sandbox.additional_writable_roots, vec![PathBuf::from("/")]);
}

#[test]
fn command_exec_sandbox_materializes_custom_permission_profile_minimal_path() {
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "minimal".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some(":read-only".to_string()),
            filesystem: std::collections::HashMap::from([(
                PathBuf::from(":minimal"),
                orca_core::config::PermissionProfileFileAccess::Read,
            )])
            .into(),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("minimal".to_string()),
        ..Default::default()
    };

    let sandbox = command_exec_sandbox_mode(
        &config,
        &options,
        None,
        std::path::Path::new("/workspace"),
        &[],
        None,
    )
    .expect("minimal profile");

    assert_eq!(
        sandbox.additional_readable_roots,
        orca_tools::sandbox::platform_default_read_roots()
    );
}

fn assert_includes_platform_default_read_roots(actual_roots: &[PathBuf]) {
    for root in orca_tools::sandbox::platform_default_read_roots() {
        assert!(
            actual_roots.contains(&root),
            "missing platform default read root: {root:?}"
        );
    }
}

#[test]
fn command_exec_sandbox_rejects_custom_permission_profile_cycle() {
    let mut config = test_run_config();
    config.permission_profiles.insert(
        "a".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some("b".to_string()),
            ..Default::default()
        },
    );
    config.permission_profiles.insert(
        "b".to_string(),
        orca_core::config::PermissionProfileConfig {
            extends: Some("a".to_string()),
            ..Default::default()
        },
    );
    let options = protocol::CommandExecOptions {
        permission_profile: Some("a".to_string()),
        ..Default::default()
    };

    let error = test_profile_sandbox(&config, &options).expect_err("cycle error");

    assert_eq!(error, "command/exec permissionProfile cycle: a -> b -> a");
}

fn test_profile_sandbox(
    config: &RunConfig,
    options: &protocol::CommandExecOptions,
) -> Result<CommandExecSandbox, String> {
    command_exec_sandbox_mode(
        config,
        options,
        None,
        std::path::Path::new("/workspace"),
        &[],
        None,
    )
}

fn command_exec_process(shell_id: &str) -> CommandExecProcess {
    CommandExecProcess {
        shell_id: Some(shell_id.to_string()),
        command_event_id: Value::from("cmd"),
        command: test_command_argv("true"),
        cwd: std::env::temp_dir(),
        display_cwd: std::env::temp_dir(),
        stream_output: false,
        output_bytes_cap: None,
        output_offset: 0,
        stdout_len: 0,
        stderr_len: 0,
        stdout_cap_reached: false,
        stderr_cap_reached: false,
        network_permission_blocks: None,
        permission_request: None,
        _network_proxy: None,
    }
}

#[test]
fn server_writer_streams_mcp_tool_call_item_lifecycle() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"mcp-1","name":"mcp__local__search","target":"{\"query\":\"orca\"}","raw_arguments":"{\"query\":\"orca\"}"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"mcp-1","name":"mcp__local__search","status":"completed","output":"{\"content\":[{\"type\":\"text\",\"text\":\"found\"}],\"structuredContent\":{\"count\":1},\"_meta\":{\"source\":\"test\"}}","exit_code":0}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let started = events
        .iter()
        .find(|event| {
            event["event"] == "item_started"
                && event["item"]["type"] == "mcpToolCall"
                && event["item"]["id"] == "mcp-1"
        })
        .expect("mcp item_started");
    assert_eq!(started["item"]["server"], "local");
    assert_eq!(started["item"]["tool"], "search");
    assert_eq!(started["item"]["status"], "in_progress");
    assert_eq!(started["item"]["arguments"]["query"], "orca");

    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "mcpToolCall"
                && event["item"]["id"] == "mcp-1"
        })
        .expect("mcp item_completed");
    assert_eq!(completed["item"]["status"], "completed");
    assert_eq!(completed["item"]["server"], "local");
    assert_eq!(completed["item"]["tool"], "search");
    assert_eq!(completed["item"]["result"]["content"][0]["text"], "found");
    assert_eq!(completed["item"]["result"]["structuredContent"]["count"], 1);
    assert_eq!(completed["item"]["result"]["_meta"]["source"], "test");
    assert!(completed["item"]["error"].is_null());
}

#[test]
fn server_writer_streams_failed_mcp_tool_exit_code_in_item_error() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"mcp-1","name":"mcp__local__search","target":"{\"query\":\"orca\"}","raw_arguments":"{\"query\":\"orca\"}"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"mcp-1","name":"mcp__local__search","status":"failed","error":"MCP request timed out","exit_code":124}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "mcpToolCall"
                && event["item"]["id"] == "mcp-1"
        })
        .expect("mcp item_completed");
    assert_eq!(completed["item"]["status"], "failed");
    assert!(completed["item"]["result"].is_null());
    assert_eq!(
        completed["item"]["error"]["message"],
        "MCP request timed out"
    );
    assert_eq!(completed["item"]["error"]["exitCode"], 124);
}

#[test]
fn server_writer_streams_external_tool_as_dynamic_tool_call_item() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"external-1","name":"deploy","target":"{\"env\":\"staging\"}","raw_arguments":"{\"env\":\"staging\"}"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"external-1","name":"deploy","status":"completed","output":"deployed staging","exit_code":0}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let started = events
        .iter()
        .find(|event| {
            event["event"] == "item_started"
                && event["item"]["type"] == "dynamicToolCall"
                && event["item"]["id"] == "external-1"
        })
        .expect("external item_started");
    assert!(started["item"]["namespace"].is_null());
    assert_eq!(started["item"]["tool"], "deploy");
    assert_eq!(started["item"]["status"], "in_progress");
    assert_eq!(started["item"]["arguments"]["env"], "staging");

    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "dynamicToolCall"
                && event["item"]["id"] == "external-1"
        })
        .expect("external item_completed");
    assert_eq!(completed["item"]["status"], "completed");
    assert_eq!(completed["item"]["success"], true);
    assert_eq!(completed["item"]["contentItems"][0]["type"], "text");
    assert_eq!(
        completed["item"]["contentItems"][0]["text"],
        "deployed staging"
    );
    assert!(completed["item"]["error"].is_null());
}

#[test]
fn server_writer_streams_denied_external_tool_as_failed_dynamic_item() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"external-denied-1","name":"deploy","target":"{\"env\":\"production\"}","raw_arguments":"{\"env\":\"production\"}"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"external-denied-1","name":"deploy","status":"denied","output":"policy denied deploy"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "dynamicToolCall"
                && event["item"]["id"] == "external-denied-1"
        })
        .expect("external item_completed");
    assert_eq!(completed["item"]["status"], "denied");
    assert_eq!(completed["item"]["success"], false);
    assert!(completed["item"]["contentItems"].is_null());
    assert_eq!(
        completed["item"]["error"]["message"],
        "policy denied deploy"
    );
}

#[test]
fn server_writer_streams_failed_external_tool_exit_code_in_dynamic_item_error() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"external-1","name":"deploy","target":"{\"env\":\"staging\"}","raw_arguments":"{\"env\":\"staging\"}"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"external-1","name":"deploy","status":"failed","error":"deploy failed","exit_code":42}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "dynamicToolCall"
                && event["item"]["id"] == "external-1"
        })
        .expect("external item_completed");
    assert_eq!(completed["item"]["status"], "failed");
    assert_eq!(completed["item"]["success"], false);
    assert!(completed["item"]["contentItems"].is_null());
    assert_eq!(completed["item"]["error"]["message"], "deploy failed");
    assert_eq!(completed["item"]["error"]["exitCode"], 42);
}

#[test]
fn server_writer_streams_file_change_item_lifecycle_for_edit() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"edit-1","name":"edit","target":"note.txt :: hello => hi"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"edit-1","name":"edit","status":"completed","output":"edited note.txt","exit_code":0}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let started = events
        .iter()
        .find(|event| {
            event["event"] == "item_started"
                && event["item"]["type"] == "fileChange"
                && event["item"]["id"] == "edit-1:file-change"
        })
        .expect("file_change item_started");
    assert_eq!(started["item"]["status"], "inProgress");
    assert!(started["item"].get("tool").is_none());
    assert_eq!(started["item"]["changes"][0]["path"], "note.txt");
    assert_eq!(started["item"]["changes"][0]["kind"], "edit");
    assert!(started["item"]["changes"][0]["diff"].as_str().is_some());

    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "fileChange"
                && event["item"]["id"] == "edit-1:file-change"
        })
        .expect("file_change item_completed");
    assert_eq!(completed["item"]["status"], "completed");
    assert!(completed["item"].get("output").is_none());
    assert!(completed["item"].get("error").is_none());
    assert!(completed["item"].get("tool").is_none());
    assert_eq!(completed["item"]["changes"][0]["path"], "note.txt");
    assert!(completed["item"]["changes"][0]["diff"].as_str().is_some());
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "tool_completed" && event["tool"] == "edit")
    );
}

#[test]
fn server_writer_streams_failed_file_change_item_lifecycle_for_edit() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"edit-1","name":"edit","target":"note.txt :: hello => hi"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"edit-1","name":"edit","status":"failed","error":"edit old text was not found","exit_code":1}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "fileChange"
                && event["item"]["id"] == "edit-1:file-change"
        })
        .expect("file_change item_completed");
    assert_eq!(completed["item"]["status"], "failed");
    assert!(completed["item"].get("output").is_none());
    assert!(completed["item"].get("error").is_none());
    assert!(completed["item"].get("tool").is_none());
    assert_eq!(completed["item"]["changes"][0]["path"], "note.txt");
    assert_eq!(completed["item"]["changes"][0]["kind"], "edit");
    assert!(completed["item"]["changes"][0]["diff"].as_str().is_some());
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "tool_completed" && event["tool"] == "edit")
    );
}

#[test]
fn server_writer_streams_failed_file_change_output_as_error_detail() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"edit-1","name":"edit","target":"note.txt :: hello => hi"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"edit-1","name":"edit","status":"failed","output":"edit old text was not found","exit_code":1}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "fileChange"
                && event["item"]["id"] == "edit-1:file-change"
        })
        .expect("file_change item_completed");
    assert_eq!(completed["item"]["status"], "failed");
    assert!(completed["item"].get("output").is_none());
    assert!(completed["item"].get("error").is_none());
    assert!(completed["item"].get("tool").is_none());
    assert_eq!(completed["item"]["changes"][0]["path"], "note.txt");
    assert_eq!(completed["item"]["changes"][0]["kind"], "edit");
    assert!(completed["item"]["changes"][0]["diff"].as_str().is_some());
}

#[test]
fn server_writer_streams_file_change_item_lifecycle_for_write_file() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"tool.call.requested","payload":{"id":"write-1","name":"write_file","target":"new.txt"}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"tool.call.completed","payload":{"id":"write-1","name":"write_file","status":"completed","output":"wrote 3 bytes to new.txt","exit_code":0}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let started = events
        .iter()
        .find(|event| {
            event["event"] == "item_started"
                && event["item"]["type"] == "fileChange"
                && event["item"]["id"] == "write-1:file-change"
        })
        .expect("file_change item_started");
    assert!(started["item"].get("tool").is_none());
    assert_eq!(started["item"]["status"], "inProgress");
    assert_eq!(started["item"]["changes"][0]["path"], "new.txt");
    assert_eq!(started["item"]["changes"][0]["kind"], "write");
    assert!(started["item"]["changes"][0]["diff"].as_str().is_some());

    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "fileChange"
                && event["item"]["id"] == "write-1:file-change"
        })
        .expect("file_change item_completed");
    assert_eq!(completed["item"]["status"], "completed");
    assert!(completed["item"].get("output").is_none());
    assert!(completed["item"].get("error").is_none());
    assert!(completed["item"].get("tool").is_none());
    assert_eq!(completed["item"]["changes"][0]["path"], "new.txt");
    assert_eq!(completed["item"]["changes"][0]["kind"], "write");
    assert!(completed["item"]["changes"][0]["diff"].as_str().is_some());
}

#[test]
fn server_writer_streams_workflow_item_lifecycle() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"workflow.started","payload":{"taskId":"task-1","runId":"workflow-run-1","workflowName":"audit","task":{"kind":"workflow","status":"running"}}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"workflow.result.available","payload":{"taskId":"task-1","runId":"workflow-run-1","result":"done","task":{"kind":"workflow","status":"running"}}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"workflow.completed","payload":{"taskId":"task-1","runId":"workflow-run-1","workflowName":"audit","task":{"kind":"workflow","status":"completed"}}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let started = events
        .iter()
        .find(|event| {
            event["event"] == "item_started"
                && event["item"]["type"] == "workflow"
                && event["item"]["id"] == "workflow-run-1"
        })
        .expect("workflow item_started");
    assert_eq!(started["item"]["workflowName"], "audit");
    assert_eq!(started["item"]["taskId"], "task-1");
    assert_eq!(started["item"]["status"], "running");

    assert!(
        events
            .iter()
            .any(|event| event["event"] == "workflow_started"),
        "workflow start was not projected: {events:#?}"
    );
    assert!(events.iter().any(|event| {
        event["event"] == "workflow_result_available" && event["result"] == "done"
    }));

    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "workflow"
                && event["item"]["id"] == "workflow-run-1"
        })
        .expect("workflow item_completed");
    assert_eq!(completed["item"]["id"], started["item"]["id"]);
    assert_eq!(completed["item"]["workflowName"], "audit");
    assert_eq!(completed["item"]["taskId"], "task-1");
    assert_eq!(completed["item"]["status"], "completed");
    assert_eq!(completed["item"]["result"], "done");
}

#[test]
fn server_writer_streams_failed_workflow_item_lifecycle() {
    let mut output = Vec::new();
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        writer
            .write_all(
                br#"{"type":"workflow.started","payload":{"taskId":"task-1","runId":"workflow-run-1","workflowName":"audit","task":{"kind":"workflow","status":"running"}}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
        writer
            .write_all(
                br#"{"type":"workflow.failed","payload":{"taskId":"task-1","runId":"workflow-run-1","error":"boom","task":{"kind":"workflow","status":"failed"}}}"#,
            )
            .unwrap();
        writer.write_all(b"\n").unwrap();
    }

    let events = parse_jsonl(&output);
    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "workflow"
                && event["item"]["id"] == "workflow-run-1"
        })
        .expect("workflow item_completed");
    assert_eq!(completed["item"]["workflowName"], "audit");
    assert_eq!(completed["item"]["status"], "failed");
    assert_eq!(completed["item"]["error"], "boom");
    assert!(completed["item"]["result"].is_null());
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "workflow_failed" && event["error"] == "boom")
    );
}

#[test]
fn server_writer_streams_reasoning_item_lifecycle() {
    let mut output = Vec::new();
    let identity = ModelResponseIdentity::new(TurnId::new());
    let item_id = identity.item_ids.reasoning_item_id.to_string();
    let completed = CompletedModelResponse::new(
        identity.clone(),
        Some("answer".to_string()),
        Some("thinking".to_string()),
        Vec::new(),
    );
    let mut events = EventFactory::new("server-writer-reasoning".to_string());
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        emit_runtime_event(
            &mut writer,
            events.assistant_reasoning_delta(&identity, "thinking"),
        );
        emit_runtime_event(&mut writer, events.model_response_completed(&completed));
    }

    let events = parse_jsonl(&output);
    let started = events
        .iter()
        .find(|event| {
            event["event"] == "item_started"
                && event["item"]["type"] == "reasoning"
                && event["item"]["id"] == item_id
        })
        .expect("reasoning item_started");
    assert_eq!(started["item"]["summary"], "");
    assert_eq!(started["item"]["content"], "");

    assert!(events.iter().any(|event| {
        event["event"] == "item_reasoning_delta"
            && event["itemId"] == item_id
            && event["delta"] == "thinking"
    }));
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "reasoning_delta" && event["text"] == "thinking")
    );

    let completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "reasoning"
                && event["item"]["id"] == item_id
        })
        .expect("reasoning item_completed");
    assert_eq!(completed["item"]["summary"], "thinking");
    assert_eq!(completed["item"]["content"], "");
}

#[test]
fn server_writer_streams_proposed_plan_item_lifecycle() {
    let mut output = Vec::new();
    let content = "Preface\n<proposed_plan>\n# Final plan\n- first\n- second\n</proposed_plan>\nPostscript";
    let identity = ModelResponseIdentity::new(TurnId::new());
    let agent_message_item_id = identity.item_ids.agent_message_item_id().to_string();
    let plan_item_id = identity.item_ids.plan_item_id.to_string();
    let completed = CompletedModelResponse::new(
        identity.clone(),
        Some(content.to_string()),
        None,
        Vec::new(),
    );
    let mut events = EventFactory::new("server-writer-plan".to_string());
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        emit_runtime_event(
            &mut writer,
            events.assistant_message_delta(&identity, content),
        );
        emit_runtime_event(&mut writer, events.model_response_completed(&completed));
    }

    let events = parse_jsonl(&output);
    let plan_started = events
        .iter()
        .find(|event| {
            event["event"] == "item_started"
                && event["item"]["type"] == "plan"
                && event["item"]["id"] == plan_item_id
        })
        .expect("plan item_started");
    assert_eq!(plan_started["item"]["text"], "");

    let plan_delta = events
        .iter()
        .find(|event| event["event"] == "item_plan_delta")
        .expect("plan delta");
    assert_eq!(plan_delta["itemId"], plan_item_id);
    assert_eq!(plan_delta["delta"], "# Final plan\n- first\n- second\n");

    let plan_completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "plan"
                && event["item"]["id"] == plan_item_id
        })
        .expect("plan item_completed");
    assert_eq!(
        plan_completed["item"]["text"],
        "# Final plan\n- first\n- second\n"
    );

    let message_delta_text = events
        .iter()
        .filter(|event| event["event"] == "item_message_delta")
        .filter_map(|event| event["delta"].as_str())
        .collect::<String>();
    assert_eq!(message_delta_text, "Preface\n\nPostscript");

    let agent_completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed"
                && event["item"]["type"] == "agent_message"
                && event["item"]["id"] == agent_message_item_id
        })
        .expect("agent message item_completed");
    assert_eq!(agent_completed["item"]["text"], "Preface\n\nPostscript");
}

#[test]
fn server_writer_parses_proposed_plan_tag_split_across_deltas() {
    let mut output = Vec::new();
    let identity = ModelResponseIdentity::new(TurnId::new());
    let completed = CompletedModelResponse::new(
        identity.clone(),
        Some("Intro\n<proposed_plan>\n- Step 1\n</proposed_plan>\nOutro".to_string()),
        None,
        Vec::new(),
    );
    let mut events = EventFactory::new("server-writer-split-plan".to_string());
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        emit_runtime_event(
            &mut writer,
            events.assistant_message_delta(&identity, "Intro\n<proposed"),
        );
        emit_runtime_event(
            &mut writer,
            events.assistant_message_delta(
                &identity,
                "_plan>\n- Step 1\n</proposed_plan>\nOutro",
            ),
        );
        emit_runtime_event(&mut writer, events.model_response_completed(&completed));
    }

    let events = parse_jsonl(&output);
    let plan_delta = events
        .iter()
        .find(|event| event["event"] == "item_plan_delta")
        .expect("plan delta");
    assert_eq!(plan_delta["delta"], "- Step 1\n");

    let message_delta_text = events
        .iter()
        .filter(|event| event["event"] == "item_message_delta")
        .filter_map(|event| event["delta"].as_str())
        .collect::<String>();
    assert_eq!(message_delta_text, "Intro\n\nOutro");

    let agent_completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed" && event["item"]["type"] == "agent_message"
        })
        .expect("agent message item_completed");
    assert_eq!(agent_completed["item"]["text"], "Intro\n\nOutro");
}

#[test]
fn server_writer_leaves_incomplete_proposed_plan_tag_as_agent_message() {
    let mut output = Vec::new();
    let content = "Intro\n<proposed_plan> not a complete block";
    let identity = ModelResponseIdentity::new(TurnId::new());
    let completed = CompletedModelResponse::new(
        identity.clone(),
        Some(content.to_string()),
        None,
        Vec::new(),
    );
    let mut events = EventFactory::new("server-writer-incomplete-plan".to_string());
    {
        let mut writer = ServerRequestWriter::new(Value::from("turn"), &mut output);
        emit_runtime_event(
            &mut writer,
            events.assistant_message_delta(&identity, content),
        );
        emit_runtime_event(&mut writer, events.model_response_completed(&completed));
    }

    let events = parse_jsonl(&output);
    assert!(
        !events
            .iter()
            .any(|event| event["event"] == "item_started" && event["item"]["type"] == "plan")
    );
    let agent_completed = events
        .iter()
        .find(|event| {
            event["event"] == "item_completed" && event["item"]["type"] == "agent_message"
        })
        .expect("agent message item_completed");
    assert_eq!(
        agent_completed["item"]["text"],
        "Intro\n<proposed_plan> not a complete block"
    );
}

#[test]
fn workflow_submit_streams_background_result() {
    let output = SharedVecWriter::default();
    let input = EofAfterEventReader::new(
        r#"{"id":7,"op":"submit","prompt":"workflow inline"}"#,
        "turn_completed",
        output.clone(),
    );

    run_with_io(
        ServerConfig {
            run_config: test_run_config(),
        },
        input,
        output.clone(),
    )
    .expect("server run");

    let events = parse_jsonl(&output.bytes());
    assert!(events.iter().all(|event| event["id"] == 7));
    assert!(events.iter().any(|event| {
        event["event"] == "tool_completed"
            && event["tool"] == "Workflow"
            && event["status"] == "completed"
    }));
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "workflow_started"),
        "workflow start was not projected: {events:#?}"
    );
    let workflow_started = events
        .iter()
        .find(|event| event["event"] == "workflow_started")
        .expect("workflow started event");
    assert_eq!(workflow_started["task"]["kind"], "workflow");
    assert_eq!(workflow_started["task"]["status"], "running");
    let turn_completed = events
        .iter()
        .position(|event| event["event"] == "turn_completed")
        .expect("turn completed event");
    for required in [
        "workflow_started",
        "workflow_completed",
        "workflow_result_available",
    ] {
        let position = events
            .iter()
            .position(|event| event["event"] == required)
            .unwrap_or_else(|| panic!("missing {required}: {events:#?}"));
        assert!(
            position < turn_completed,
            "{required} must be projected before turn_completed"
        );
    }
    let item_completed = events
        .iter()
        .position(|event| {
            event["event"] == "item_completed" && event["item"]["type"] == "workflow"
        })
        .expect("workflow item completion");
    assert!(
        item_completed < turn_completed,
        "workflow item must complete before turn_completed"
    );
}

#[test]
fn a_submitted_turn_streams_its_proposed_plan_once() {
    let output = SharedVecWriter::default();
    let input = EofAfterEventReader::new(
        r#"{"id":9,"op":"submit","prompt":"mock_proposed_plan"}"#,
        "turn_completed",
        output.clone(),
    );
    run_with_io(
        ServerConfig {
            run_config: test_run_config(),
        },
        input,
        output.clone(),
    )
    .expect("server clean EOF completion");

    let events = parse_jsonl(&output.bytes());
    let deltas = |kind: &str| {
        events
            .iter()
            .filter(|event| event["event"] == kind)
            .filter_map(|event| event["delta"].as_str())
            .collect::<String>()
    };
    let completed = |kind: &str| {
        events
            .iter()
            .find(|event| event["event"] == "item_completed" && event["item"]["type"] == kind)
            .and_then(|event| event["item"]["text"].as_str())
            .map(str::to_string)
    };
    // Each item's deltas add up to its completed text: the plan streamed
    // while the reply did is not sent again when the reply completes.
    assert_eq!(
        deltas("item_plan_delta"),
        "# Final plan\n- first\n- second\n"
    );
    assert_eq!(
        completed("plan").as_deref(),
        Some("# Final plan\n- first\n- second\n")
    );
    assert_eq!(deltas("item_message_delta"), "Preface\n\nPostscript");
    assert_eq!(
        completed("agent_message").as_deref(),
        Some("Preface\n\nPostscript")
    );
}

#[test]
fn stateless_submit_clean_eof_waits_for_terminal_and_joins_the_actor() {
    let output = SharedVecWriter::default();
    let input = EofAfterEventReader::new(
        r#"{"id":8,"op":"submit","prompt":"mock_stream_delay_ms 2500"}"#,
        "turn_started",
        output.clone(),
    );
    let started_at = std::time::Instant::now();

    run_with_io(
        ServerConfig {
            run_config: test_run_config(),
        },
        input,
        output.clone(),
    )
    .expect("server clean EOF completion");

    assert!(
        started_at.elapsed() >= Duration::from_secs(2),
        "clean EOF returned before the slow stateless actor reached terminal"
    );
    assert_eq!(
        Arc::strong_count(&output.0),
        1,
        "EOF shutdown retained the stateless projection writer"
    );
    let events = parse_jsonl(&output.bytes());
    assert!(events.iter().any(|event| event["event"] == "turn_started"));
    assert_eq!(
        events
            .iter()
            .filter(|event| {
                event["event"] == "turn_completed" && event["status"] == "success"
            })
            .count(),
        1,
        "clean EOF must preserve one successful terminal: {events:?}"
    );
}

#[test]
fn stateless_submit_clean_eof_cancels_published_user_input_before_shutdown() {
    let output = SharedVecWriter::default();
    let input = EofAfterEventReader::new(
        r#"{"id":"input","op":"submit","prompt":"ask Continue?"}"#,
        "user_input_request",
        output.clone(),
    );

    run_with_io(
        ServerConfig {
            run_config: test_run_config(),
        },
        input,
        output.clone(),
    )
    .expect("server resolves published user input at clean EOF");

    assert_eq!(
        Arc::strong_count(&output.0),
        1,
        "EOF shutdown retained the stateless projection writer"
    );
    let events = parse_jsonl(&output.bytes());
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "user_input_request"),
        "the reader must close only after physical interaction publication: {events:?}"
    );
    let completed = events
        .iter()
        .filter(|event| event["event"] == "turn_completed")
        .collect::<Vec<_>>();
    assert_eq!(
        completed.len(),
        1,
        "clean EOF must project exactly one terminal after cancelling user input: {events:?}"
    );
    assert_eq!(completed[0]["status"], "cancelled");
}

#[test]
fn stateless_provider_failure_emits_one_failed_terminal_and_reaps_runtime_resources() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"provider-failure","op":"submit","prompt":"mock_provider_error"}"#,
            Arc::clone(&writer),
        )
        .expect("start stateless provider failure");
        state.join_active_turns();

        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let turn_started = events
            .iter()
            .find(|event| event["id"] == "provider-failure" && event["event"] == "turn_started")
            .expect("stateless turn started");
        let task_id = turn_started["task"]["task_id"]
            .as_str()
            .expect("ephemeral task id");
        let thread_id = task_id
            .rsplit_once(":task-")
            .map(|(thread_id, _)| thread_id)
            .expect("task id binds the ephemeral thread");
        let terminal = events
            .iter()
            .filter(|event| {
                event["id"] == "provider-failure" && event["event"] == "turn_completed"
            })
            .collect::<Vec<_>>();
        assert_eq!(terminal.len(), 1, "provider failure must have one terminal");
        assert_eq!(terminal[0]["status"], "failed");
        let provider_errors = events
            .iter()
            .filter(|event| event["id"] == "provider-failure" && event["event"] == "error")
            .collect::<Vec<_>>();
        assert_eq!(
            provider_errors.len(),
            1,
            "provider failure must preserve one error event: {events:#?}"
        );
        let error_index = events
            .iter()
            .position(|event| event == provider_errors[0])
            .expect("provider error remains in event stream");
        let terminal_index = events
            .iter()
            .position(|event| event == terminal[0])
            .expect("terminal remains in event stream");
        assert!(
            error_index < terminal_index,
            "provider error must precede its terminal: {events:#?}"
        );
        let provider_error = provider_errors[0]["message"]
            .as_str()
            .expect("provider error message");
        assert_eq!(
            provider_error, "mock provider error: api_key=<redacted>",
            "provider failure must preserve a redacted diagnostic"
        );
        assert!(
            !provider_error.contains("super-secret"),
            "provider error leaked a secret: {events:#?}"
        );
        assert!(
            state.threads.jsonl_surface(thread_id).is_none(),
            "terminal transport must release the ephemeral runtime actor"
        );
        assert_eq!(
            Arc::strong_count(&writer),
            1,
            "terminal transport worker retained its projection writer"
        );
        assert_stateless_session_is_unpersisted(&state, home);

        state
            .shutdown(JsonlSupervisorCloseTrigger::NonIo(
                JsonlNonIoCloseTrigger::SupervisorShutdown,
            ))
            .expect("shutdown server after provider failure");
    });
}

#[test]
fn stateless_adapter_shutdown_cancels_joins_and_reaps_the_in_flight_turn() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"shutdown","op":"submit","prompt":"mock_stream_delay_ms 30000"}"#,
            Arc::clone(&writer),
        )
        .expect("start slow stateless turn");
        let started = wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["id"] == "shutdown" && event["event"] == "turn_started"
        })
        .expect("stateless turn started");
        let task_id = started["task"]["task_id"]
            .as_str()
            .expect("ephemeral task id");
        let thread_id = task_id
            .rsplit_once(":task-")
            .map(|(thread_id, _)| thread_id)
            .expect("task id binds the ephemeral thread")
            .to_string();
        assert!(state.threads.jsonl_surface(&thread_id).is_some());
        assert_stateless_session_is_unpersisted(&state, home);

        let shutdown_started = std::time::Instant::now();
        state
            .threads
            .shutdown()
            .expect("shutdown JSONL runtime adapter");

        assert!(
            shutdown_started.elapsed() < Duration::from_secs(3),
            "adapter shutdown did not cancel the slow stateless actor promptly"
        );
        assert!(
            state.threads.jsonl_surface(&thread_id).is_none(),
            "adapter shutdown returned before the ephemeral actor was reaped"
        );
        assert_eq!(
            Arc::strong_count(&writer),
            1,
            "adapter shutdown returned before the transport worker released its writer"
        );
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let terminals = events
            .iter()
            .filter(|event| event["id"] == "shutdown" && event["event"] == "turn_completed")
            .collect::<Vec<_>>();
        assert_eq!(terminals.len(), 1, "shutdown must emit one terminal");
        assert_eq!(terminals[0]["status"], "cancelled");
        assert_eq!(
            recorded_session_files_under(home),
            Vec::<std::path::PathBuf>::new(),
            "adapter shutdown materialized a recorded session transcript"
        );

        state
            .shutdown(JsonlSupervisorCloseTrigger::NonIo(
                JsonlNonIoCloseTrigger::SupervisorShutdown,
            ))
            .expect("close supervisor after adapter shutdown");
    });
}

#[test]
fn stateless_adapter_shutdown_cancels_a_turn_waiting_for_user_input() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"waiting","op":"submit","prompt":"ask Continue?"}"#,
            Arc::clone(&writer),
        )
        .expect("start stateless turn that asks for input");
        wait_for_event(&writer, Duration::from_secs(5), |event| {
            event["event"] == "user_input_request"
        })
        .expect("user input request published");

        // The shutdown cancels the request, then closes the thread's
        // mailbox while the cancelled tool's result is still on its way.
        state
            .threads
            .shutdown()
            .expect("shutdown JSONL runtime adapter");

        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let terminals = events
            .iter()
            .filter(|event| event["id"] == "waiting" && event["event"] == "turn_completed")
            .collect::<Vec<_>>();
        assert_eq!(
            terminals.len(),
            1,
            "shutdown must emit one terminal: {events:?}"
        );
        assert_eq!(
            terminals[0]["status"], "cancelled",
            "a host closing during a turn sees it cancelled: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| event["id"] == "waiting" && event["event"] == "error"),
            "the mailbox the shutdown closed must not reach the host as an error: {events:?}"
        );

        state
            .shutdown(JsonlSupervisorCloseTrigger::NonIo(
                JsonlNonIoCloseTrigger::SupervisorShutdown,
            ))
            .expect("close supervisor after adapter shutdown");
    });
}

#[test]
fn submit_turn_started_event_preserves_task_lifecycle_metadata() {
    let input = Cursor::new(br#"{"id":7,"op":"submit","prompt":"reply once"}"#.to_vec());
    let output = SharedVecWriter::default();

    run_with_io(
        ServerConfig {
            run_config: test_run_config(),
        },
        input,
        output.clone(),
    )
    .expect("server run");

    let events = parse_jsonl(&output.bytes());
    let turn_started = events
        .iter()
        .find(|event| event["event"] == "turn_started")
        .expect("turn started event");

    assert_eq!(turn_started["turn"], 1);
    let turn_id = turn_started["turnId"].as_str().expect("logical turn id");
    assert!(turn_id.starts_with("turn_"));
    assert_eq!(turn_started["task"]["kind"], "agent");
    assert_eq!(turn_started["task"]["status"], "running");
    assert_eq!(turn_started["task"]["turn"], 1);
    assert_ne!(turn_started["task"]["task_id"], turn_id);
    assert!(
        turn_started["task"]["task_id"]
            .as_str()
            .unwrap()
            .contains(":task-1")
    );
}

#[test]
fn stateless_submit_uses_non_catalogued_one_shot_surface() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let mut state = ServerState::default();

        let prepared = state
            .threads
            .prepare_stateless_turn_with_interactions(
                &config,
                "reply once",
                None,
                PermissionProfileOverride::default(),
                &serde_json::json!("stateless-submit"),
                surface_adapter::JsonlInteractionTransport::new(
                    state.permission_routes.clone(),
                    state.direct_interactions.clone(),
                ),
            )
            .expect("prepare stateless typed turn");
        let ephemeral_thread_id = prepared.thread_id().to_string();

        assert!(
            !state.threads.has_thread(&ephemeral_thread_id),
            "stateless submit must not enter the recorded thread catalog"
        );
        assert!(
            state
                .threads
                .read_session(&ephemeral_thread_id, true, true)
                .is_err(),
            "stateless submit must not materialize persisted history"
        );

        let output = Arc::new(Mutex::new(Vec::new()));
        let operation = prepared
            .start_with_output(ServerTurnOutput::new(
                serde_json::json!("stateless-submit"),
                Arc::clone(&output),
            ))
            .expect("start stateless typed turn");
        state.threads.register_transport_turn(operation);
        state.join_active_turns();

        let events = parse_jsonl(&output.lock().expect("output").clone());
        assert!(events.iter().any(|event| {
            event["id"] == "stateless-submit" && event["event"] == "turn_started"
        }));
        assert!(events.iter().any(|event| {
            event["id"] == "stateless-submit" && event["event"] == "turn_completed"
        }));
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "thread_started"),
            "stateless submit must not publish recorded-thread lifecycle"
        );
    });
}

#[test]
fn stateless_submit_wire_route_stays_out_of_thread_catalog() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &config,
            &mut state,
            r#"{"id":"wire-stateless","op":"submit","prompt":"reply once"}"#,
            &mut output,
        )
        .expect("route stateless wire submit");

        let events = parse_jsonl(&output);
        assert!(events.iter().any(|event| {
            event["id"] == "wire-stateless" && event["event"] == "turn_started"
        }));
        assert!(events.iter().any(|event| {
            event["id"] == "wire-stateless" && event["event"] == "turn_completed"
        }));
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "thread_started")
        );
        assert!(
            state
                .threads
                .list_threads(
                    None,
                    usize::MAX,
                    ThreadListFilters::active(),
                    ThreadSortKey::UpdatedAt,
                    SortDirection::Desc,
                    None,
                )
                .expect("list recorded threads")
                .data
                .is_empty(),
            "wire stateless submit must not create a recorded catalog entry"
        );
    });
}

#[test]
fn stateless_submit_can_be_interrupted_by_admitted_turn_id() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"stateless-wait","op":"submit","prompt":"ask Continue?"}"#,
            Arc::clone(&writer),
        )
        .expect("start stateless interactive turn");
        let started = wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["event"] == "turn_started"
        })
        .expect("stateless turn started");
        let turn_id = started["turnId"]
            .as_str()
            .expect("canonical stateless turn id")
            .to_string();
        wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["event"] == "user_input_request"
        })
        .expect("stateless turn paused for input");

        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"stateless-interrupt","method":"turn/interrupt","params":{{"turnId":"{turn_id}"}}}}"#
            ),
            Arc::clone(&writer),
        )
        .expect("interrupt stateless turn");
        state.join_active_turns();

        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        assert!(events.iter().any(|event| {
            event["id"] == "stateless-interrupt"
                && event["event"] == "turn_controlled"
                && event["turnId"] == turn_id
                && event["status"] == "interrupted"
        }));
        assert!(
            state
                .threads
                .list_threads(
                    None,
                    usize::MAX,
                    ThreadListFilters::active(),
                    ThreadSortKey::UpdatedAt,
                    SortDirection::Desc,
                    None,
                )
                .expect("list recorded threads")
                .data
                .is_empty()
        );
    });
}

#[test]
fn jsonl_interrupt_keeps_the_published_reply() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));
        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .unwrap();
        let started = wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["event"] == "thread_started"
        })
        .unwrap();
        let thread_id = started["threadId"].as_str().unwrap();
        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"mock_stream_delay_ms 30000"}}]}}}}"#
            ),
            Arc::clone(&writer),
        )
        .unwrap();
        let started = wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["id"] == "turn" && event["event"] == "turn_started"
        })
        .unwrap();
        let turn_id = started["turnId"].as_str().unwrap();
        let surface = state.threads.jsonl_surface(thread_id).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let crate::surface::AttachResult::FreshAttached { attachment } = surface
                .attach_fresh(crate::surface::FreshAttachRequest {
                    request_id: crate::surface::SurfaceRequestId::new(),
                    role: crate::surface::SurfaceAttachmentRole::Jsonl,
                    requested_capabilities: std::collections::BTreeSet::from([
                        crate::surface::SurfaceCapability::ReadSnapshot,
                    ]),
                    interaction_capabilities: Default::default(),
                })
            else {
                panic!("attach reply reader");
            };
            let published =
                attachment
                    .baseline
                    .snapshot
                    .assistant_streams
                    .iter()
                    .any(|stream| {
                        stream.channel == crate::surface::AssistantChannel::Message
                            && stream.text.as_str() == "Mock slow stream started."
                    });
            surface.detach(
                &attachment.client,
                crate::surface::DetachRequest {
                    request_id: crate::surface::SurfaceRequestId::new(),
                },
            );
            if published {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "reply text never published"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"interrupt","method":"turn/interrupt","params":{{"threadId":"{thread_id}","turnId":"{turn_id}"}}}}"#
            ),
            Arc::clone(&writer),
        )
        .unwrap();
        state.join_active_turns();

        let events = parse_jsonl(&writer.lock().unwrap());
        assert!(
            events.iter().any(|event| {
                event["id"] == "turn"
                    && event["event"] == "turn_completed"
                    && event["status"] == "cancelled"
            }),
            "{events:?}"
        );
        let transcript = crate::thread_store::SessionStore::new()
            .load_session(thread_id)
            .unwrap();
        let replies: Vec<_> = transcript
            .messages
            .iter()
            .filter(|message| matches!(message, Message::Assistant { .. }))
            .collect();
        assert!(
            matches!(replies.as_slice(), [Message::Assistant {
            content: Some(text),
            cut_short: Some(orca_core::conversation::CutShort::Interrupted),
            tool_calls,
            ..
        }] if text == "Mock slow stream started." && tool_calls.is_empty()),
            "{replies:?}"
        );
    });
}

#[test]
fn stateless_submit_user_input_response_resumes_one_shot_turn() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"stateless-input","op":"submit","prompt":"ask Continue?"}"#,
            Arc::clone(&writer),
        )
        .expect("start stateless interactive turn");
        let request = wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["event"] == "user_input_request"
        })
        .expect("stateless user input request");
        let request_id = request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();

        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"stateless-input-response","method":"user_input/respond","params":{{"requestId":"{request_id}","answer":"yes"}}}}"#
            ),
            Arc::clone(&writer),
        )
        .expect("respond to stateless user input");
        state.join_active_turns();

        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        assert!(events.iter().any(|event| {
            event["id"] == "stateless-input-response"
                && event["event"] == "user_input_resolved"
                && event["answered"] == true
        }));
        assert!(events.iter().any(|event| {
            event["id"] == "stateless-input" && event["event"] == "turn_completed"
        }));
        assert!(
            state
                .threads
                .list_threads(
                    None,
                    usize::MAX,
                    ThreadListFilters::active(),
                    ThreadSortKey::UpdatedAt,
                    SortDirection::Desc,
                    None,
                )
                .expect("list recorded threads")
                .data
                .is_empty()
        );
    });
}

#[test]
fn thread_start_materializes_recorded_history_when_enabled() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            &mut output,
        )
        .expect("thread start");

        let events = parse_jsonl(&output);
        let thread_id = events
            .iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str())
            .expect("thread id")
            .to_string();

        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"persist this server thread"}}]}}}}"#
            ),
            &mut output,
        )
        .expect("thread turn");

        let store = crate::thread_store::SessionStore::new();
        let transcript = store.load_session("latest").expect("latest transcript");
        assert_eq!(transcript.meta.session_id, thread_id);
        assert!(transcript.messages.iter().any(|message| {
            matches!(message, Message::User { content, .. } if content == "persist this server thread")
        }));
        assert!(transcript.messages.iter().any(|message| {
            matches!(message, Message::Assistant { content: Some(content), .. } if content == "Mock runtime completed the headless harness contract.")
        }));
    });
}

#[test]
fn thread_read_returns_persisted_thread_projection() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            &mut output,
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&output)
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"readable server thread"}}]}}}}"#
            ),
            &mut output,
        )
        .expect("thread turn");

        let mut read_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"read","method":"thread/read","params":{{"threadId":"{thread_id}","includeMessages":true}}}}"#
            ),
            &mut read_output,
        )
        .expect("thread read");

        let events = parse_jsonl(&read_output);
        assert_eq!(events.len(), 1);
        let read = &events[0];
        assert_eq!(read["id"], "read");
        assert_eq!(read["event"], "thread_read");
        assert_eq!(read["threadId"], thread_id);
        assert_eq!(read["storageHealth"], "healthy");
        assert!(read["storageHealthIssue"].is_null());
        assert!(
            read["sourceFingerprint"]
                .as_str()
                .is_some_and(|fingerprint| !fingerprint.is_empty())
        );
        assert!(
            read["storageIdentity"]
                .as_str()
                .is_some_and(|identity| identity.starts_with("storage-"))
        );
        let messages = read["messages"].as_array().expect("messages");
        assert_eq!(read["messageCount"], messages.len());
        assert!(messages.iter().any(|message| {
            message["role"] == "user" && message["content"] == "readable server thread"
        }));
        assert!(
            messages
                .iter()
                .any(|message| message["role"] == "assistant")
        );

        let mut turns_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"read-turns","method":"thread/read","params":{{"threadId":"{thread_id}","includeTurns":true}}}}"#
            ),
            &mut turns_output,
        )
        .expect("thread read with turns");

        let turn_events = parse_jsonl(&turns_output);
        assert_eq!(turn_events.len(), 1);
        assert_eq!(turn_events[0]["event"], "thread_read");
        let turns = turn_events[0]["turns"].as_array().expect("turns");
        let projected_users = turns
            .iter()
            .flat_map(|turn| {
                turn["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| item["role"] == "user")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            projected_users.len(),
            1,
            "one server turn must project one user item: {projected_users:#?}"
        );
        assert!(turns.iter().any(|turn| {
            turn["items"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["role"] == "user" && item["content"] == "readable server thread"
                }) && items.iter().any(|item| {
                    item["type"] == "agent_message"
                        && item["text"]
                            == "Mock runtime completed the headless harness contract."
                })
            })
        }));

        drop(state);
        let mut cold_state = ServerState::default();
        let mut cold_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut cold_state,
            &format!(
                r#"{{"id":"cold-read","method":"thread/read","params":{{"threadId":"{thread_id}","includeMessages":true,"includeTurns":true}}}}"#
            ),
            &mut cold_output,
        )
        .expect("cold thread read");

        let cold_events = parse_jsonl(&cold_output);
        assert_eq!(cold_events.len(), 1);
        let cold_read = &cold_events[0];
        assert_eq!(cold_read["event"], "thread_read");
        let cold_messages = cold_read["messages"].as_array().expect("cold messages");
        assert_eq!(
            cold_messages
                .iter()
                .filter(|message| {
                    message["role"] == "user" && message["content"] == "readable server thread"
                })
                .count(),
            1
        );
        let cold_users = cold_read["turns"]
            .as_array()
            .expect("cold turns")
            .iter()
            .flat_map(|turn| turn["items"].as_array().into_iter().flatten())
            .filter(|item| {
                item["role"] == "user" && item["content"] == "readable server thread"
            })
            .collect::<Vec<_>>();
        assert_eq!(
            cold_users.len(),
            1,
            "cold projection must preserve one canonical user item: {cold_users:#?}"
        );
    });
}

#[test]
fn thread_read_reports_typed_quarantine_without_mutating_the_source() {
    with_orca_home(|home| {
        let path = home
            .join("sessions")
            .join("2026")
            .join("01")
            .join("01")
            .join("corrupt.jsonl");
        std::fs::create_dir_all(path.parent().expect("session parent"))
            .expect("create session parent");
        let source = b"{\"type\":\"session.meta\",bad}\n";
        std::fs::write(&path, source).expect("write corrupt session");
        let summary = SessionStore::new()
            .list_sessions(1)
            .expect("catalog corrupt session")
            .into_iter()
            .next()
            .expect("corrupt summary");

        let server_config = ServerConfig {
            run_config: test_run_config(),
        };
        let mut state = ServerState::default();
        let mut output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"read-corrupt","method":"thread/read","params":{{"threadId":"{}","includeMessages":true}}}}"#,
                summary.storage_identity
            ),
            &mut output,
        )
        .expect("typed corrupt thread read");

        let events = parse_jsonl(&output);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "error");
        assert_eq!(events[0]["code"], "stored_session_health");
        assert_eq!(events[0]["storageHealth"], "quarantined");
        assert_eq!(events[0]["storageHealthIssue"]["code"], "malformed_record");
        assert_eq!(std::fs::read(path).expect("read source"), source);
    });
}

#[test]
fn thread_projections_prefer_the_live_owner_over_persisted_records() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            &mut output,
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&output)
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let expected_read = state
            .threads
            .read_thread(&thread_id, true, false)
            .expect("live read projection");
        let expected_turns = state
            .threads
            .list_thread_turns(
                &thread_id,
                None,
                10,
                SortDirection::Asc,
                TurnItemsView::Full,
            )
            .expect("live turns projection");
        let expected_items = state
            .threads
            .list_thread_items(&thread_id, None, None, 10, SortDirection::Asc)
            .expect("live items projection");

        let transcript = SessionStore::new()
            .load_session(&thread_id)
            .expect("load live transcript path");
        let mut persisted = std::fs::OpenOptions::new()
            .append(true)
            .open(&transcript.path)
            .expect("open persisted transcript");
        writeln!(
            persisted,
            "{}",
            serde_json::json!({
                "type": "conversation.message",
                "message": {
                    "role": "user",
                    "content": "disk-only stale message",
                    "pinned": false
                }
            })
        )
        .expect("append stale user record");
        writeln!(
            persisted,
            "{}",
            serde_json::json!({
                "type": "conversation.message",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "reasoning_content": null,
                    "tool_calls": [{
                        "id": "disk-only-call",
                        "function_name": "bash",
                        "arguments": "{\"command\":\"printf stale\"}"
                    }],
                    "pinned": false
                }
            })
        )
        .expect("append stale assistant record");
        persisted.flush().expect("flush stale records");

        let requests = [
            format!(
                r#"{{"id":"read","method":"thread/read","params":{{"threadId":"{thread_id}","includeMessages":true}}}}"#
            ),
            format!(
                r#"{{"id":"turns","method":"thread/turns/list","params":{{"threadId":"{thread_id}","limit":10}}}}"#
            ),
            format!(
                r#"{{"id":"items","method":"thread/items/list","params":{{"threadId":"{thread_id}","limit":10}}}}"#
            ),
        ];
        let mut projection_output = Vec::new();
        for request in requests {
            handle_line_for_test(&server_config, &mut state, &request, &mut projection_output)
                .expect("project live thread");
        }

        let events = parse_jsonl(&projection_output);
        let read = events
            .iter()
            .find(|event| event["event"] == "thread_read")
            .expect("thread_read event");
        assert_eq!(read["messageCount"], expected_read.message_count);
        assert_eq!(read["messages"], serde_json::json!(expected_read.messages));
        let turns = events
            .iter()
            .find(|event| event["event"] == "thread_turns_list")
            .expect("thread_turns_list event");
        assert_eq!(
            turns["data"],
            serde_json::json!(
                expected_turns
                    .data
                    .into_iter()
                    .map(thread_turn_to_json)
                    .collect::<Vec<_>>()
            )
        );
        let items = events
            .iter()
            .find(|event| event["event"] == "thread_items_list")
            .expect("thread_items_list event");
        assert_eq!(
            items["data"],
            serde_json::json!(
                expected_items
                    .data
                    .into_iter()
                    .map(thread_item_to_json)
                    .collect::<Vec<_>>()
            )
        );
    });
}

#[test]
fn thread_read_returns_in_memory_thread_projection() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Disabled;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            &mut output,
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&output)
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"readable memory thread"}}]}}}}"#
            ),
            &mut output,
        )
        .expect("thread turn");

        let mut read_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"read","method":"thread/read","params":{{"threadId":"{thread_id}","includeMessages":true}}}}"#
            ),
            &mut read_output,
        )
        .expect("thread read");

        let events = parse_jsonl(&read_output);
        assert_eq!(events.len(), 1);
        let read = &events[0];
        assert_eq!(read["event"], "thread_read");
        assert_eq!(read["threadId"], thread_id);
        let messages = read["messages"].as_array().expect("messages");
        assert!(messages.iter().any(|message| {
            message["role"] == "user" && message["content"] == "readable memory thread"
        }));
    });
}

#[test]
fn concurrent_threads_receive_distinct_active_turn_routes() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Disabled;
        let run_config = thread_run_config(&config);
        let mut state = ServerState::default();
        let first_thread = state
            .threads
            .start_thread(&config)
            .expect("start first thread");
        let second_thread = state
            .threads
            .start_thread(&config)
            .expect("start second thread");

        let first = state
            .threads
            .prepare_turn(
                &run_config,
                &first_thread,
                "mock_stream_delay_ms 500",
                PermissionProfileOverride::default(),
                &serde_json::json!("first-turn"),
            )
            .expect("prepare first thread turn");
        let second = state
            .threads
            .prepare_turn(
                &run_config,
                &second_thread,
                "mock_stream_delay_ms 500",
                PermissionProfileOverride::default(),
                &serde_json::json!("second-turn"),
            )
            .expect("prepare second thread turn");
        let first_turn_id = first.turn_id().clone();
        let second_turn_id = second.turn_id().clone();

        assert_ne!(
            first_turn_id, second_turn_id,
            "process-level active-turn routing must not reuse a per-thread message index"
        );
        let writer = Arc::new(Mutex::new(Vec::new()));
        let first_operation = first
            .start_with_output(ServerTurnOutput::new(
                serde_json::json!("first-turn"),
                Arc::clone(&writer),
            ))
            .expect("start first thread turn");
        let second_operation = second
            .start_with_output(ServerTurnOutput::new(
                serde_json::json!("second-turn"),
                Arc::clone(&writer),
            ))
            .expect("start second thread turn");
        state.threads.register_transport_turn(first_operation);
        state.threads.register_transport_turn(second_operation);

        assert_eq!(
            state
                .threads
                .resolve_turn_thread_id(first_turn_id.as_str())
                .as_deref(),
            Some(first_thread.as_str())
        );
        assert_eq!(
            state
                .threads
                .resolve_turn_thread_id(second_turn_id.as_str())
                .as_deref(),
            Some(second_thread.as_str())
        );
        state.join_active_turns();
    });
}

#[test]
fn completed_hosted_turn_allows_next_thread_turn() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Disabled;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            &mut output,
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&output)
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let writer = Arc::new(Mutex::new(Vec::new()));
        let first = format!(
            r#"{{"id":"turn-1","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"first prompt"}}]}}}}"#
        );
        handle_line(&server_config, &mut state, &first, Arc::clone(&writer))
            .expect("first turn");
        let first_turn_id = wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["id"] == "turn-1" && event["event"] == "turn_started"
        })
        .and_then(|event| event["turnId"].as_str().map(ToString::to_string))
        .expect("first logical turn id");
        let completion = wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["id"] == "turn-1" && event["event"] == "turn_completed"
        });
        if completion.is_none() {
            panic!(
                "timed out waiting for first turn completion; route={:?}, events={:?}",
                state.threads.resolve_turn_thread_id(&first_turn_id),
                parse_complete_jsonl(&writer.lock().expect("writer").clone()),
            );
        }

        let second = format!(
            r#"{{"id":"turn-2","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"mock_history_echo"}}]}}}}"#
        );
        handle_line(&server_config, &mut state, &second, Arc::clone(&writer))
            .expect("second turn");
        state.join_active_turns();
        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let echoed = events
            .iter()
            .filter(|event| event["id"] == "turn-2" && event["event"] == "message_delta")
            .filter_map(|event| event["text"].as_str())
            .collect::<String>();

        assert!(
            echoed.contains("first prompt | mock_history_echo"),
            "expected second turn to see prior thread history, got: {echoed}"
        );
        assert!(
            !events.iter().any(|event| {
                event["id"] == "turn-2"
                    && event["event"] == "error"
                    && event["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("unknown thread"))
            }),
            "second turn must not race with thread reclamation"
        );
    });
}

#[test]
fn thread_metadata_update_changes_read_title() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.history_mode = HistoryMode::Record;
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            &mut output,
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&output)
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        let mut metadata_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"rename","method":"thread/metadata/update","params":{{"threadId":"{thread_id}","title":"renamed from server"}}}}"#
            ),
            &mut metadata_output,
        )
        .expect("metadata update");
        let metadata_events = parse_jsonl(&metadata_output);
        assert_eq!(metadata_events.len(), 1);
        assert_eq!(metadata_events[0]["event"], "thread_metadata_updated");
        assert_eq!(metadata_events[0]["threadId"], thread_id);
        assert_eq!(metadata_events[0]["title"], "renamed from server");

        let mut read_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"read","method":"thread/read","params":{{"threadId":"{thread_id}"}}}}"#
            ),
            &mut read_output,
        )
        .expect("thread read");

        let read_events = parse_jsonl(&read_output);
        assert_eq!(read_events.len(), 1);
        assert_eq!(read_events[0]["event"], "thread_read");
        assert_eq!(read_events[0]["title"], "renamed from server");
    });
}

#[test]
fn thread_list_returns_persisted_thread_summaries() {
    with_orca_home(|home| {
        let store = SessionStore::new();
        let mut first = store
            .create_live_thread(home, "mock", None, "first listed thread")
            .expect("create first thread");
        first.complete("success").expect("complete first");
        let mut second = store
            .create_live_thread(home, "mock", None, "second listed thread")
            .expect("create second thread");
        second.complete("success").expect("complete second");

        let server_config = ServerConfig {
            run_config: test_run_config(),
        };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"list","method":"thread/list","params":{"limit":1}}"#,
            &mut output,
        )
        .expect("thread list");

        let events = parse_jsonl(&output);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "thread_list");
        let data = events[0]["data"].as_array().expect("thread list data");
        assert_eq!(data.len(), 1);
        let first_page_title = data[0]["title"].as_str().expect("thread title");
        assert!(matches!(
            first_page_title,
            "first listed thread" | "second listed thread"
        ));
        assert_eq!(data[0]["cwd"], home.display().to_string());
        assert_eq!(events[0]["nextCursor"], "1");
        assert_eq!(events[0]["backwardsCursor"], "0");

        let mut page_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"list-page","method":"thread/list","params":{"cursor":"1","limit":1}}"#,
            &mut page_output,
        )
        .expect("thread list page");

        let page_events = parse_jsonl(&page_output);
        assert_eq!(page_events.len(), 1);
        assert_eq!(page_events[0]["event"], "thread_list");
        let page_data = page_events[0]["data"]
            .as_array()
            .expect("thread list page data");
        assert_eq!(page_data.len(), 1);
        let second_page_title = page_data[0]["title"].as_str().expect("thread title");
        assert!(matches!(
            second_page_title,
            "first listed thread" | "second listed thread"
        ));
        assert_ne!(first_page_title, second_page_title);
        assert_eq!(page_events[0]["nextCursor"], Value::Null);
        assert_eq!(page_events[0]["backwardsCursor"], "1");

        let mut filtered_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"list-filtered","method":"thread/list","params":{"searchTerm":"second listed","limit":10}}"#,
            &mut filtered_output,
        )
        .expect("filtered thread list");

        let filtered_events = parse_jsonl(&filtered_output);
        assert_eq!(filtered_events.len(), 1);
        assert_eq!(filtered_events[0]["event"], "thread_list");
        let filtered_data = filtered_events[0]["data"]
            .as_array()
            .expect("filtered thread list data");
        assert_eq!(filtered_data.len(), 1);
        assert_eq!(filtered_data[0]["title"], "second listed thread");
        assert_eq!(filtered_events[0]["nextCursor"], Value::Null);
    });
}

#[test]
fn thread_search_returns_persisted_hits() {
    with_orca_home(|home| {
        let store = SessionStore::new();
        let mut thread = store
            .create_live_thread(home, "mock", None, "searchable thread")
            .expect("create thread");
        let thread_id = thread.thread_id().to_string();
        thread
            .writer_mut()
            .enter_turn(orca_core::thread_identity::TurnId::new());
        thread
            .append_items(&[Message::User {
                content: "needle appears in this transcript".to_string(),
                images: Vec::new(),
                pinned: false,
                origin: Default::default(),
                typed: None,
            }])
            .expect("append search message");
        thread.complete("success").expect("complete thread");
        let mut second = store
            .create_live_thread(home, "mock", None, "searchable thread second")
            .expect("create second thread");
        let second_id = second.thread_id().to_string();
        second
            .writer_mut()
            .enter_turn(orca_core::thread_identity::TurnId::new());
        second
            .append_items(&[Message::User {
                content: "needle appears again".to_string(),
                images: Vec::new(),
                pinned: false,
                origin: Default::default(),
                typed: None,
            }])
            .expect("append second search message");
        second.complete("success").expect("complete second thread");

        let server_config = ServerConfig {
            run_config: test_run_config(),
        };
        let mut state = ServerState::default();
        let mut output = Vec::new();

        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"search","method":"thread/search","params":{"searchTerm":"needle","limit":1}}"#,
            &mut output,
        )
        .expect("thread search");

        let events = parse_jsonl(&output);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "thread_search");
        let data = events[0]["data"].as_array().expect("thread search data");
        assert_eq!(data.len(), 1);
        let first_hit_id = data[0]["thread"]["threadId"]
            .as_str()
            .expect("thread id")
            .to_string();
        assert!(first_hit_id == thread_id || first_hit_id == second_id);
        assert!(
            data[0]["snippet"]
                .as_str()
                .is_some_and(|snippet| snippet.contains("needle"))
        );
        assert_eq!(data[0]["thread"]["storageHealth"], "healthy");
        assert!(events[0]["diagnostics"].is_array());
        assert_eq!(events[0]["nextCursor"], "1");

        let mut page_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            r#"{"id":"search-page","method":"thread/search","params":{"searchTerm":"needle","cursor":"1","limit":1}}"#,
            &mut page_output,
        )
        .expect("thread search page");

        let page_events = parse_jsonl(&page_output);
        assert_eq!(page_events.len(), 1);
        assert_eq!(page_events[0]["event"], "thread_search");
        let page_data = page_events[0]["data"]
            .as_array()
            .expect("thread search page data");
        assert_eq!(page_data.len(), 1);
        let second_hit_id = page_data[0]["thread"]["threadId"]
            .as_str()
            .expect("thread id")
            .to_string();
        assert!(second_hit_id == thread_id || second_hit_id == second_id);
        assert_ne!(first_hit_id, second_hit_id);
        assert_eq!(page_events[0]["nextCursor"], Value::Null);
        assert_eq!(page_events[0]["backwardsCursor"], "1");
    });
}

#[test]
fn thread_turns_and_items_list_return_persisted_projection() {
    with_orca_home(|home| {
        let store = SessionStore::new();
        let mut thread = store
            .create_live_thread(home, "mock", None, "projected server thread")
            .expect("create thread");
        let thread_id = thread.thread_id().to_string();
        let first_turn_id = orca_core::thread_identity::TurnId::new();
        let second_turn_id = orca_core::thread_identity::TurnId::new();
        thread.writer_mut().enter_turn(first_turn_id.clone());
        thread
            .append_items(&[
                Message::User {
                    content: "server projected user".to_string(),
                    images: Vec::new(),
                    pinned: false,
                    origin: Default::default(),
                    typed: None,
                },
                Message::Assistant {
                    cut_short: None,
                    content: Some("server projected assistant".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    pinned: false,
                },
            ])
            .expect("append first turn projection messages");
        thread.writer_mut().enter_turn(second_turn_id.clone());
        thread
            .append_items(&[
                Message::User {
                    content: "server projected second user".to_string(),
                    images: Vec::new(),
                    pinned: false,
                    origin: Default::default(),
                    typed: None,
                },
                Message::Assistant {
                    cut_short: None,
                    content: Some("server projected second assistant".to_string()),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    pinned: false,
                },
            ])
            .expect("append second turn projection messages");
        thread.complete("success").expect("complete thread");

        let server_config = ServerConfig {
            run_config: test_run_config(),
        };
        let mut state = ServerState::default();
        let mut turns_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turns","method":"thread/turns/list","params":{{"threadId":"{thread_id}","limit":10}}}}"#
            ),
            &mut turns_output,
        )
        .expect("thread turns list");

        let turn_events = parse_jsonl(&turns_output);
        assert_eq!(turn_events.len(), 1);
        assert_eq!(turn_events[0]["event"], "thread_turns_list");
        let turns = turn_events[0]["data"].as_array().expect("turn data");
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0]["turnId"], first_turn_id.as_str());
        assert_eq!(turns[0]["role"], "user");
        assert_eq!(turns[0]["itemsView"], "full");
        assert_eq!(turns[0]["items"][0]["content"], "server projected user");
        assert_eq!(
            turns[0]["items"][1]["content"],
            "server projected assistant"
        );
        assert_eq!(turn_events[0]["nextCursor"], Value::Null);
        assert_eq!(turn_events[0]["backwardsCursor"], "0");

        let mut second_turn_page_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn-page","method":"thread/turns/list","params":{{"threadId":"{thread_id}","cursor":"1","limit":1}}}}"#
            ),
            &mut second_turn_page_output,
        )
        .expect("second thread turns page");

        let second_turn_page_events = parse_jsonl(&second_turn_page_output);
        assert_eq!(second_turn_page_events.len(), 1);
        assert_eq!(second_turn_page_events[0]["event"], "thread_turns_list");
        let page_turns = second_turn_page_events[0]["data"]
            .as_array()
            .expect("paged turn data");
        assert_eq!(page_turns.len(), 1);
        assert_eq!(page_turns[0]["turnId"], second_turn_id.as_str());
        assert_eq!(
            page_turns[0]["items"][0]["content"],
            "server projected second user"
        );
        assert_eq!(second_turn_page_events[0]["nextCursor"], Value::Null);
        assert_eq!(second_turn_page_events[0]["backwardsCursor"], "1");

        let mut latest_turn_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn-desc","method":"thread/turns/list","params":{{"threadId":"{thread_id}","limit":1,"sortDirection":"desc"}}}}"#
            ),
            &mut latest_turn_output,
        )
        .expect("latest thread turns page");

        let latest_turn_events = parse_jsonl(&latest_turn_output);
        assert_eq!(latest_turn_events.len(), 1);
        assert_eq!(latest_turn_events[0]["event"], "thread_turns_list");
        let latest_turns = latest_turn_events[0]["data"]
            .as_array()
            .expect("latest turn data");
        assert_eq!(latest_turns.len(), 1);
        assert_eq!(latest_turns[0]["turnId"], second_turn_id.as_str());
        assert_eq!(
            latest_turns[0]["items"][1]["content"],
            "server projected second assistant"
        );
        assert_eq!(latest_turn_events[0]["nextCursor"], "1");

        let mut unloaded_turn_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn-unloaded","method":"thread/turns/list","params":{{"threadId":"{thread_id}","limit":1,"itemsView":"notLoaded"}}}}"#
            ),
            &mut unloaded_turn_output,
        )
        .expect("unloaded thread turns page");

        let unloaded_turn_events = parse_jsonl(&unloaded_turn_output);
        assert_eq!(unloaded_turn_events.len(), 1);
        assert_eq!(unloaded_turn_events[0]["event"], "thread_turns_list");
        let unloaded_turns = unloaded_turn_events[0]["data"]
            .as_array()
            .expect("unloaded turn data");
        assert_eq!(unloaded_turns.len(), 1);
        assert_eq!(unloaded_turns[0]["turnId"], first_turn_id.as_str());
        assert_eq!(unloaded_turns[0]["itemsView"], "notLoaded");
        assert_eq!(
            unloaded_turns[0]["items"].as_array().expect("items").len(),
            0
        );

        let mut items_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"items","method":"thread/items/list","params":{{"threadId":"{thread_id}","turnId":"{first_turn_id}","limit":10}}}}"#
            ),
            &mut items_output,
        )
        .expect("thread items list");

        let item_events = parse_jsonl(&items_output);
        assert_eq!(item_events.len(), 1);
        assert_eq!(item_events[0]["event"], "thread_items_list");
        let items = item_events[0]["data"].as_array().expect("item data");
        assert_eq!(items.len(), 2);
        assert!(
            items[1]["itemId"]
                .as_str()
                .is_some_and(|item_id| item_id.starts_with("item_"))
        );
        assert_ne!(items[0]["itemId"], items[1]["itemId"]);
        assert_eq!(items[1]["turnId"], first_turn_id.as_str());
        assert_eq!(items[1]["item"]["content"], "server projected assistant");
        assert_eq!(item_events[0]["nextCursor"], Value::Null);
        assert_eq!(item_events[0]["backwardsCursor"], "0");

        let mut second_items_page_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"items-page","method":"thread/items/list","params":{{"threadId":"{thread_id}","cursor":"2","limit":2}}}}"#
            ),
            &mut second_items_page_output,
        )
        .expect("second thread items page");

        let second_items_page_events = parse_jsonl(&second_items_page_output);
        assert_eq!(second_items_page_events.len(), 1);
        assert_eq!(second_items_page_events[0]["event"], "thread_items_list");
        let page_items = second_items_page_events[0]["data"]
            .as_array()
            .expect("paged item data");
        assert_eq!(page_items.len(), 2);
        assert!(
            page_items[0]["itemId"]
                .as_str()
                .is_some_and(|item_id| item_id.starts_with("item_"))
        );
        assert_eq!(page_items[0]["turnId"], second_turn_id.as_str());
        assert_eq!(
            page_items[0]["item"]["content"],
            "server projected second user"
        );
        assert_eq!(second_items_page_events[0]["nextCursor"], Value::Null);
        assert_eq!(second_items_page_events[0]["backwardsCursor"], "2");

        let mut latest_item_output = Vec::new();
        handle_line_for_test(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"item-desc","method":"thread/items/list","params":{{"threadId":"{thread_id}","limit":1,"sortDirection":"desc"}}}}"#
            ),
            &mut latest_item_output,
        )
        .expect("latest thread items page");

        let latest_item_events = parse_jsonl(&latest_item_output);
        assert_eq!(latest_item_events.len(), 1);
        assert_eq!(latest_item_events[0]["event"], "thread_items_list");
        let latest_items = latest_item_events[0]["data"]
            .as_array()
            .expect("latest item data");
        assert_eq!(latest_items.len(), 1);
        assert!(
            latest_items[0]["itemId"]
                .as_str()
                .is_some_and(|item_id| item_id.starts_with("item_"))
        );
        assert_eq!(
            latest_items[0]["item"]["content"],
            "server projected second assistant"
        );
        assert_eq!(latest_item_events[0]["nextCursor"], "1");
    });
}

#[test]
fn user_input_response_with_unknown_request_id_reports_error() {
    let server_config = ServerConfig {
        run_config: test_run_config(),
    };
    let mut state = ServerState::default();
    let mut output = Vec::new();

    handle_line_for_test(
        &server_config,
        &mut state,
        r#"{"id":"input-response","method":"user_input/respond","params":{"requestId":"missing-input","answer":"ship it"}}"#,
        &mut output,
    )
    .expect("user input response");

    let events = parse_jsonl(&output);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["id"], "input-response");
    assert_eq!(events[0]["event"], "error");
    assert_eq!(
        events[0]["message"],
        "unknown user input request: missing-input"
    );
}

#[test]
fn mcp_elicitation_response_with_unknown_request_id_reports_error() {
    let server_config = ServerConfig {
        run_config: test_run_config(),
    };
    let mut state = ServerState::default();
    let mut output = Vec::new();

    handle_line_for_test(
        &server_config,
        &mut state,
        r#"{"id":"mcp-response","method":"mcp_elicitation/respond","params":{"requestId":"mcp_elicitation:github:missing","accepted":false}}"#,
        &mut output,
    )
    .expect("mcp elicitation response");

    let events = parse_jsonl(&output);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["id"], "mcp-response");
    assert_eq!(events[0]["event"], "error");
    assert_eq!(
        events[0]["message"],
        "unknown MCP elicitation request: mcp_elicitation:github:missing"
    );
}

#[test]
fn turn_tool_and_permission_interactions_project_and_route_typed_responses() {
    with_orca_home(|home| {
        for (label, prompt, expect_permissions) in [
            ("tool-approval", "bash printf jsonl-matrix-approval", false),
            (
                "permission-request",
                "request_network_permissions_then_done example.com",
                true,
            ),
        ] {
            let mut config = test_run_config();
            config.cwd = Some(home.to_path_buf());
            config.approval_mode = ApprovalMode::Suggest;
            let server_config = ServerConfig { run_config: config };
            let mut state = ServerState::default();
            let writer = Arc::new(Mutex::new(Vec::new()));

            handle_line(
                &server_config,
                &mut state,
                &format!(r#"{{"id":"thread-{label}","method":"thread/start","params":{{}}}}"#),
                Arc::clone(&writer),
            )
            .expect("thread start");
            let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
                .into_iter()
                .find(|event| event["event"] == "thread_started")
                .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
                .expect("thread id");

            let turn_id = format!("turn-{label}");
            handle_line(
                &server_config,
                &mut state,
                &serde_json::json!({
                    "id": turn_id,
                    "method": "turn/start",
                    "params": {
                        "threadId": thread_id,
                        "input": [{ "type": "text", "text": prompt }],
                    },
                })
                .to_string(),
                Arc::clone(&writer),
            )
            .expect("turn start");

            let request = wait_for_event(&writer, Duration::from_secs(5), |event| {
                event["event"] == "permission_request"
            })
            .unwrap_or_else(|| panic!("{label} permission projection"));
            let request_id = request["requestId"]
                .as_str()
                .expect("request id")
                .to_string();
            assert_eq!(request["threadId"], thread_id);
            assert_eq!(
                request["permissions"]
                    .as_object()
                    .is_some_and(|permissions| !permissions.is_empty()),
                expect_permissions,
                "unexpected JSONL permission payload for {label}: {request:?}"
            );

            let response_id = format!("response-{label}");
            handle_line(
                &server_config,
                &mut state,
                &serde_json::json!({
                    "id": response_id,
                    "method": "permission/respond",
                    "params": {
                        "requestId": request_id,
                        "decision": "allow",
                        "scope": "turn",
                        "permissions": request["permissions"].clone(),
                        "strictAutoReview": false,
                    },
                })
                .to_string(),
                Arc::clone(&writer),
            )
            .expect("typed permission response");

            let events = parse_jsonl(&writer.lock().expect("writer").clone());
            assert!(events.iter().any(|event| {
                event["event"] == "permission_resolved" && event["id"] == response_id
            }));
            state
                .shutdown(JsonlSupervisorCloseTrigger::NonIo(
                    JsonlNonIoCloseTrigger::SupervisorShutdown,
                ))
                .expect("shutdown JSONL matrix case");
        }
    });
}

#[test]
fn turn_user_input_request_waits_for_protocol_response() {
    with_orca_home(|home| {
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");

        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"ask Continue?"}}]}}}}"#
            ),
            Arc::clone(&writer),
        )
        .expect("turn start");

        let request = wait_for_event(&writer, Duration::from_secs(2), |event| {
            event["event"] == "user_input_request"
        })
        .expect("user input request");
        let request_id = request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(request["threadId"], thread_id);
        assert!(
            request["question"]
                .as_str()
                .is_some_and(|question| question == "Confirm: Continue?")
        );
        assert_eq!(request["choices"], json!(["yes - Continue", "no - Stop"]));
        assert_eq!(request["questions"][0]["id"], "question-1");
        assert_eq!(request["questions"][0]["question"], "Continue?");

        handle_line(
            &server_config,
            &mut state,
            &json!({
                "id": "input-response",
                "method": "user_input/respond",
                "params": {
                    "requestId": request_id,
                    "answers": [{
                        "questionId": "question-1",
                        "answers": ["yes"],
                    }],
                },
            })
            .to_string(),
            Arc::clone(&writer),
        )
        .expect("user input response");
        state.join_active_turns();

        handle_line(
            &server_config,
            &mut state,
            &json!({
                "id": "input-response-retry",
                "method": "user_input/respond",
                "params": {
                    "requestId": request_id,
                    "answers": [{
                        "questionId": "question-1",
                        "answers": ["yes"],
                    }],
                },
            })
            .to_string(),
            Arc::clone(&writer),
        )
        .expect("idempotent user input response retry");
        handle_line(
            &server_config,
            &mut state,
            &json!({
                "id": "input-response-conflict",
                "method": "user_input/respond",
                "params": {
                    "requestId": request_id,
                    "answers": [{
                        "questionId": "question-1",
                        "answers": ["no"],
                    }],
                },
            })
            .to_string(),
            Arc::clone(&writer),
        )
        .expect("conflicting user input response retry");

        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let resolved = events
            .iter()
            .find(|event| event["event"] == "user_input_resolved")
            .expect("user input resolved");
        assert_eq!(resolved["id"], "input-response");
        assert_eq!(resolved["requestId"], request_id);
        assert_eq!(resolved["answered"], true);
        assert!(events.iter().any(|event| {
            event["event"] == "user_input_resolved" && event["id"] == "input-response-retry"
        }));
        assert!(events.iter().any(|event| {
            event["event"] == "error"
                && event["id"] == "input-response-conflict"
                && event["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("different response"))
        }));
        assert!(
            events
                .iter()
                .any(|event| event["event"] == "turn_completed"),
            "turn should complete after user input response: {events:?}"
        );
    });
}

#[test]
fn turn_mcp_elicitation_request_waits_for_protocol_response() {
    with_orca_home(|home| {
        let script = home.join("eliciting-mcp-server.js");
        std::fs::write(
            &script,
            r#"
const readline = require("node:readline");
const rl = readline.createInterface({ input: process.stdin });
let pendingToolCallId = null;

function send(message) {
  process.stdout.write(JSON.stringify(message) + "\n");
}

rl.on("line", (line) => {
  const message = JSON.parse(line);
  if (message.method === "initialize") {
    send({ jsonrpc: "2.0", id: message.id, result: { capabilities: {} } });
    return;
  }
  if (message.method === "notifications/initialized") {
    return;
  }
  if (message.method === "tools/list") {
    send({
      jsonrpc: "2.0",
      id: message.id,
      result: {
        tools: [
          {
            name: "wait",
            description: "Waits for an elicitation response",
            inputSchema: { type: "object", properties: {}, required: [] }
          }
        ]
      }
    });
    return;
  }
  if (message.method === "tools/call") {
    pendingToolCallId = message.id;
    send({
      jsonrpc: "2.0",
      id: "device-flow",
      method: "elicitation/create",
      params: {
        message: "Authorize slow wait",
        url: "https://example.test/device",
        requestedSchema: {
          type: "object",
          properties: { code: { type: "string" } },
          required: ["code"]
        }
      }
    });
    return;
  }
  if (message.id === "device-flow" && pendingToolCallId !== null) {
    const action = message.result?.action || "missing";
    const code = message.result?.content?.code || "";
    send({
      jsonrpc: "2.0",
      id: pendingToolCallId,
      result: {
        content: [{ type: "text", text: `elicitation ${action} ${code}` }],
        isError: false
      }
    });
    pendingToolCallId = null;
  }
});
"#,
        )
        .expect("write fake MCP server");

        let node = orca_platform::shell::resolve_program("node")
            .expect("node must be discoverable for the MCP fixture");
        let mut config = test_run_config();
        config.cwd = Some(home.to_path_buf());
        config.mcp_servers = vec![McpServerConfig {
            name: "slow".to_string(),
            command: Some(node.display().to_string()),
            args: vec![script.display().to_string()],
            startup_timeout_ms: Some(10_000),
            tool_timeout_ms: Some(5_000),
            ..Default::default()
        }];
        let server_config = ServerConfig { run_config: config };
        let mut state = ServerState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));

        handle_line(
            &server_config,
            &mut state,
            r#"{"id":"thread","method":"thread/start","params":{}}"#,
            Arc::clone(&writer),
        )
        .expect("thread start");
        let thread_id = parse_jsonl(&writer.lock().expect("writer").clone())
            .into_iter()
            .find(|event| event["event"] == "thread_started")
            .and_then(|event| event["threadId"].as_str().map(ToString::to_string))
            .expect("thread id");
        let startup_warnings = state
            .threads
            .thread(&thread_id)
            .map(|thread| thread.mcp_registry.errors())
            .unwrap_or_default();

        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"turn","method":"turn/start","params":{{"threadId":"{thread_id}","input":[{{"type":"text","text":"mcp__slow__wait"}}]}}}}"#
            ),
            Arc::clone(&writer),
        )
        .expect("turn start");

        let request = wait_for_event(&writer, Duration::from_secs(10), |event| {
            event["event"] == "mcp_elicitation_request"
        })
        .unwrap_or_else(|| {
            panic!(
                "MCP elicitation request; startup warnings: {startup_warnings:?}; observed events: {:?}",
                parse_complete_jsonl(&writer.lock().expect("writer").clone()),
            )
        });
        let request_id = request["requestId"]
            .as_str()
            .expect("request id")
            .to_string();
        assert_eq!(request["threadId"], thread_id);
        orca_core::thread_identity::TurnId::parse(
            request["turnId"].as_str().expect("logical turn id"),
        )
        .expect("typed logical turn id");
        assert_eq!(request["serverName"], "slow");
        assert_eq!(request["mode"], "url");
        assert_eq!(request["message"], "Authorize slow wait");
        assert_eq!(request["url"], "https://example.test/device");

        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"mcp-response","method":"mcp_elicitation/respond","params":{{"requestId":"{request_id}","accepted":true,"contentJson":{{"code":"ABCD-1234"}}}}}}"#
            ),
            Arc::clone(&writer),
        )
        .expect("MCP elicitation response");
        state.join_active_turns();

        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"mcp-response-retry","method":"mcp_elicitation/respond","params":{{"requestId":"{request_id}","accepted":true,"contentJson":{{"code":"ABCD-1234"}}}}}}"#
            ),
            Arc::clone(&writer),
        )
        .expect("idempotent MCP elicitation response retry");
        handle_line(
            &server_config,
            &mut state,
            &format!(
                r#"{{"id":"mcp-response-conflict","method":"mcp_elicitation/respond","params":{{"requestId":"{request_id}","accepted":false}}}}"#
            ),
            Arc::clone(&writer),
        )
        .expect("conflicting MCP elicitation response retry");

        let events = parse_jsonl(&writer.lock().expect("writer").clone());
        let resolved = events
            .iter()
            .find(|event| event["event"] == "mcp_elicitation_resolved")
            .expect("MCP elicitation resolved");
        assert_eq!(resolved["id"], "mcp-response");
        assert_eq!(resolved["requestId"], request_id);
        assert_eq!(resolved["accepted"], true);
        assert!(events.iter().any(|event| {
            event["event"] == "mcp_elicitation_resolved" && event["id"] == "mcp-response-retry"
        }));
        assert!(events.iter().any(|event| {
            event["event"] == "error"
                && event["id"] == "mcp-response-conflict"
                && event["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("different response"))
        }));
        assert!(
            events
                .iter()
                .any(|event| event["event"] == "turn_completed"),
            "turn should complete after MCP elicitation response: {events:?}"
        );
        assert!(
            events.iter().any(|event| event["event"] == "tool_completed"
                && event["output"]
                    .as_str()
                    .is_some_and(|output| output.contains("elicitation accept ABCD-1234"))),
            "tool output should include the accepted elicitation content: {events:?}"
        );
    });
}

fn test_run_config() -> RunConfig {
    // Every test resolves ORCA_HOME to the process-wide isolated home so
    // parallel tests never contend with live `orca` processes or each
    // other's deleted temp dirs; an explicitly provided home (recovery
    // child fixture) is preserved.
    let _ = crate::history::claim_isolated_test_orca_home_if_unset();
    RunConfig {
        app_version: "0.0.0-test".to_string(),
        prompt: String::new(),
        cwd: Some(std::env::current_dir().expect("cwd")),
        output_format: OutputFormat::Text,
        execution_profile: orca_core::capability::ExecutionProfile::Workspace,
        approval_mode: ApprovalMode::FullAuto,
        startup_approval_mode: None,
        provider: ProviderKind::Mock,
        verifier: None,
        model: ModelSelection::parse(None).expect("model"),
        model_runtime: Default::default(),
        reasoning_effort: orca_core::config::ReasoningEffort::Max,
        api_key: None,
        base_url: None,
        mcp_servers: Vec::new(),
        mcp_credentials_path: None,
        hooks: Vec::new(),
        external_tools: Vec::new(),
        history_mode: HistoryMode::Disabled,
        show_session_picker: false,
        active_permission_profile: None,
        permission_profiles: Default::default(),
        runtime_workspace_roots: None,
        permission_rules: PermissionRules::default(),
        additional_working_directories: Vec::new(),
        budget: Default::default(),
        subagents: SubagentConfig::default(),
        computer_use: orca_core::config::ComputerUseConfig::default(),
        alarms: Default::default(),
        tools: ToolConfig {
            shell_enforcement_decision: Some(
                orca_core::capability::SandboxEnforcementDecision::new(
                    orca_core::capability::EnforcementState::Enforced,
                    "test-sandbox",
                    Vec::new(),
                ),
            ),
            ..ToolConfig::default()
        },
        workflows: WorkflowConfig::default(),
        theme: ThemeName::Dark,
        vim_mode: false,
        vim_insert_escape: None,
        update_check: false,
        pricing_refresh: false,
        desktop_notifications: false,
        terminal_notifications: false,
        auto_memory: false,
        agent_memory: false,
    }
}

fn assert_stateless_session_is_unpersisted(state: &ServerState, home: &std::path::Path) {
    assert!(
        state
            .threads
            .list_threads(
                None,
                usize::MAX,
                ThreadListFilters::active(),
                ThreadSortKey::UpdatedAt,
                SortDirection::Desc,
                None,
            )
            .expect("list recorded threads")
            .data
            .is_empty(),
        "stateless submit entered the recorded thread catalog"
    );
    assert_eq!(
        recorded_session_files_under(home),
        Vec::<std::path::PathBuf>::new(),
        "stateless submit materialized a recorded session transcript"
    );
}

fn recorded_session_files_under(home: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut pending = [home.join("sessions"), home.join("archive")]
        .into_iter()
        .filter(|path| path.exists())
        .collect::<Vec<_>>();
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries {
            let entry = entry.expect("read ORCA_HOME entry");
            let file_type = entry.file_type().expect("read ORCA_HOME entry type");
            let path = entry.path();
            if file_type.is_dir() {
                pending.push(path);
            } else if file_type.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.ends_with(".jsonl") || name.ends_with(".jsonl.zst")
                    })
            {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn parse_jsonl(stdout: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("valid jsonl line"))
        .collect()
}

#[cfg(not(windows))]
fn drain_until_command_exec_permission_request(
    state: &mut ServerState,
    writer: &Arc<Mutex<Vec<u8>>>,
    timeout: Duration,
) -> Vec<Value> {
    let deadline = std::time::Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(std::time::Instant::now);
    loop {
        let events = parse_complete_jsonl(&writer.lock().expect("writer").clone());
        if events
            .iter()
            .any(|event| event["event"] == "permission_request")
        {
            return events;
        }
        let drain_outcome = {
            let mut output = writer.lock().expect("writer");
            drain_command_exec_processes_until_output_or_timeout(
                state,
                &mut *output,
                Duration::from_millis(100),
            )
            .expect("drain command/exec process")
        };
        match drain_outcome {
            CommandExecDrainOutcome::NetworkPermissionRequired { request, block } => {
                let mut output = writer.lock().expect("writer");
                request_command_exec_network_permission(state, request, block, &mut *output)
                    .expect("request network permission");
            }
            CommandExecDrainOutcome::NetworkPermissionDenied {
                command_event_id,
                reason,
            } => {
                let mut output = writer.lock().expect("writer");
                protocol::write_server_event(
                    &mut *output,
                    &command_event_id,
                    ServerEvent::error(reason),
                )
                .expect("write network denial");
            }
            CommandExecDrainOutcome::Drained => {}
        }
        let events = parse_complete_jsonl(&writer.lock().expect("writer").clone());
        if events
            .iter()
            .any(|event| event["event"] == "permission_request")
        {
            return events;
        }
        if std::time::Instant::now() >= deadline {
            return events;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_event(
    writer: &Arc<Mutex<Vec<u8>>>,
    timeout: Duration,
    mut predicate: impl FnMut(&Value) -> bool,
) -> Option<Value> {
    let deadline = std::time::Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(std::time::Instant::now);
    loop {
        let events = parse_complete_jsonl(&writer.lock().expect("writer").clone());
        if let Some(event) = events.into_iter().find(|event| predicate(event)) {
            return Some(event);
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(not(windows))]
fn handle_thread_list_until_event(
    config: &ServerConfig,
    state: &mut ServerState,
    writer: &Arc<Mutex<Vec<u8>>>,
    timeout: Duration,
    mut predicate: impl FnMut(&Value) -> bool,
) -> Vec<Value> {
    let deadline = std::time::Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(std::time::Instant::now);
    loop {
        handle_line(
            config,
            state,
            r#"{"id":"threads","method":"thread/list","params":{}}"#,
            Arc::clone(writer),
        )
        .expect("thread list");
        let events = parse_complete_jsonl(&writer.lock().expect("writer").clone());
        if events.iter().any(&mut predicate) {
            return events;
        }
        if std::time::Instant::now() >= deadline {
            panic!("timed out waiting for server event: {events:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn parse_complete_jsonl(stdout: &[u8]) -> Vec<Value> {
    let text = String::from_utf8_lossy(stdout);
    let lines = text.lines();
    let has_trailing_newline = stdout.ends_with(b"\n");
    let last_index = lines.clone().count().saturating_sub(1);
    lines
        .enumerate()
        .filter_map(|(index, line)| {
            if !has_trailing_newline && index == last_index {
                return None;
            }
            Some(serde_json::from_str(line).expect("valid complete jsonl line"))
        })
        .collect()
}

#[test]
fn parse_complete_jsonl_ignores_trailing_partial_line_while_writer_is_active() {
    let output = br#"{"event":"turn_completed"}
{"event":"message_delta","text":"partial"#;

    let events = parse_complete_jsonl(output);

    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event"], "turn_completed");
}

#[test]
fn replaced_generation_drops_terminal_event_until_current_generation_commits() {
    let output = Arc::new(Mutex::new(Vec::new()));
    let mut writer = ServerTurnOutput::new(json!("turn"), Arc::clone(&output));
    writer
        .write_all(b"{\"type\":\"session.completed\",\"payload\":{\"status\":\"cancelled\"}}\n")
        .expect("write cancelled terminal");
    writer.finish(false).expect("drop replaced terminal");
    assert!(output.lock().expect("output").is_empty());

    let output = Arc::new(Mutex::new(Vec::new()));
    let mut writer = ServerTurnOutput::new(json!("turn"), Arc::clone(&output));
    writer
        .write_all(b"{\"type\":\"session.completed\",\"payload\":{\"status\":\"success\"}}\n")
        .expect("write successful terminal");
    writer.finish(true).expect("commit current terminal");
    let events = parse_complete_jsonl(&output.lock().expect("output"));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event"], "turn_completed");
    assert_eq!(events[0]["status"], "success");
}

#[test]
fn replaced_generation_drops_runtime_cancellation_error() {
    let output = Arc::new(Mutex::new(Vec::new()));
    let mut writer = ServerTurnOutput::new(json!("turn"), Arc::clone(&output));
    writer
        .write_all(
            b"{\"version\":\"1\",\"run_id\":\"run\",\"seq\":1,\"timestamp_ms\":1,\"type\":\"error\",\"payload\":{\"message\":\"turn cancelled\"}}\n",
        )
        .expect("write cancellation error");
    writer.finish(false).expect("drop replaced error");

    assert!(output.lock().expect("output").is_empty());
}

fn with_orca_home<T>(f: impl FnOnce(&std::path::Path) -> T) -> T {
    // Provide an exclusive never-removed subdirectory of the process-wide
    // isolated home for repository/trust fixtures, and resolve ORCA_HOME
    // to it for this thread and any host spawned inside the closure.
    // `ORCA_HOME` itself is never mutated: the override is a thread-local
    // that concurrent tests, background hosts, and server threads cannot
    // observe, so they always resolve the process-wide home.
    let _guard = crate::history::lock_test_env();
    let home = crate::history::isolated_test_orca_home_subdir("with-orca-home");
    crate::history::with_test_orca_home(&home, f)
}

#[allow(dead_code, reason = "used by platform-specific sandbox tests")]
fn trust_test_folder(home: &std::path::Path, folder: &std::path::Path) {
    orca_core::config::folder_trust::set_trust_with_config_dir(
        folder,
        home,
        orca_core::config::folder_trust::TrustLevel::Trusted,
    )
    .expect("trust test folder");
}

#[allow(dead_code, reason = "used by platform-specific sandbox tests")]
fn sandbox_test_parent(prefix: &str) -> TempDir {
    #[cfg(target_os = "macos")]
    {
        let home = PathBuf::from(
            std::env::var_os("HOME").expect("HOME is required for macOS Seatbelt tests"),
        )
        .canonicalize()
        .expect("canonical macOS HOME");
        for root in [
            Some(platform_slash_tmp_path()),
            std::env::var_os("TMPDIR").map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        {
            let root = root.canonicalize().unwrap_or(root);
            assert!(
                !home.starts_with(&root),
                "macOS Seatbelt fixtures require HOME outside temporary allow root {}",
                root.display()
            );
        }
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(home)
            .expect("sandbox parent outside temporary allow roots")
    }
    #[cfg(not(target_os = "macos"))]
    {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir()
            .expect("sandbox parent")
    }
}
