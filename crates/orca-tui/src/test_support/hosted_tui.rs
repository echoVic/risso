//! `orca` in a test, before its first message and after: the hosted
//! controller and its runtime as `orca` runs them, and the renderer's state,
//! shown each event as `orca` shows it. With it, stdio MCP servers that are
//! shell scripts, and say when they start.

// The shell-script servers run on unix only, and so do most of the tests
// that use the rest.
#![cfg_attr(not(unix), allow(dead_code))]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::KeyCode;
use orca_core::config::RunConfig;
use orca_core::mcp_types::McpServerConfig;

use crate::agent_runtime::TuiAgentRuntime;
use crate::attachment_routing::accept_attached_tui_event;
use crate::operation_controller::TuiSurfaceTaskControl;
use crate::protocol::TuiEvent;
use crate::surface_projection::{McpCatalogView, McpServerStatusView};
use crate::transcript_state::ChatMessage;
use crate::types::AppState;

/// How long a test waits for what it expects before it fails.
pub(crate) const WAIT: Duration = Duration::from_secs(20);

/// A stdio MCP server named `name`, run by `/bin/sh` from a script in
/// `dir`. It adds its process id to `<dir>/pids` as it starts, waits
/// `delay_secs`, and then offers one tool, `search`, and one prompt,
/// `review_pr <pr>`, which it expands to "Review pull request <pr>."
/// While `<dir>/refuse` exists, it exits at once instead, and while
/// `<dir>/silent` exists, it never answers. The one launch that finds
/// `<dir>/silent-once` renames it to `silent-once.taken` and never answers.
#[cfg(unix)]
pub(crate) fn mcp_server(name: &str, dir: &Path, delay_secs: u64) -> McpServerConfig {
    let script = dir.join("server.sh");
    std::fs::write(
        &script,
        r#"state_dir="$1"
printf '%s\n' "$$" >> "$state_dir/pids"
[ -f "$state_dir/refuse" ] && exit 0
if [ -f "$state_dir/silent" ] ||
  mv "$state_dir/silent-once" "$state_dir/silent-once.taken" 2>/dev/null; then
  while IFS= read -r line; do :; done
  exit 0
fi
sleep "$2"
while IFS= read -r line; do
  id=${line#*'"id":'}
  id=${id%%,*}
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05","capabilities":{"prompts":{}},"serverInfo":{"name":"docs","version":"1"}}}\n' "$id"
      ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"search","inputSchema":{"type":"object"}}]}}\n' "$id"
      ;;
    *'"method":"prompts/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"prompts":[{"name":"review_pr","arguments":[{"name":"pr","required":true}]}]}}\n' "$id"
      ;;
    *'"method":"prompts/get"'*)
      pr=${line#*'"pr":"'}
      pr=${pr%%'"'*}
      printf '{"jsonrpc":"2.0","id":%s,"result":{"messages":[{"role":"user","content":{"type":"text","text":"Review pull request %s."}}]}}\n' "$id" "$pr"
      ;;
  esac
done
"#,
    )
    .expect("write the MCP fixture");
    McpServerConfig {
        name: name.to_string(),
        command: Some("/bin/sh".to_string()),
        args: vec![
            script.to_string_lossy().into_owned(),
            dir.to_string_lossy().into_owned(),
            delay_secs.to_string(),
        ],
        startup_timeout_ms: Some(15_000),
        tool_timeout_ms: Some(15_000),
        ..McpServerConfig::default()
    }
}

/// A stdio MCP server named `name`, run by `/bin/sh` from a script in
/// `dir`, that offers the tools `<dir>/tools.json` lists when it is asked,
/// which starts as `tools`, and answers every call with "done". It adds its
/// process id to `<dir>/pids` as it starts, and while `<dir>/hold` exists it
/// answers nothing yet, as a server still starting.
#[cfg(unix)]
pub(crate) fn tools_mcp_server(name: &str, dir: &Path, tools: &str) -> McpServerConfig {
    std::fs::write(dir.join("tools.json"), tools).expect("write the MCP tools");
    let script = dir.join("tools-server.sh");
    std::fs::write(
        &script,
        r#"state_dir="$1"
printf '%s\n' "$$" >> "$state_dir/pids"
while [ -f "$state_dir/hold" ]; do sleep 0.05; done
while IFS= read -r line; do
  id=${line#*'"id":'}
  id=${id%%,*}
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"tools","version":"1"}}}\n' "$id"
      ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":%s}}\n' "$id" "$(cat "$state_dir/tools.json")"
      ;;
    *'"method":"tools/call"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"done"}]}}\n' "$id"
      ;;
  esac
done
"#,
    )
    .expect("write the MCP fixture");
    McpServerConfig {
        name: name.to_string(),
        command: Some("/bin/sh".to_string()),
        args: vec![
            script.to_string_lossy().into_owned(),
            dir.to_string_lossy().into_owned(),
        ],
        startup_timeout_ms: Some(15_000),
        tool_timeout_ms: Some(15_000),
        ..McpServerConfig::default()
    }
}

/// A stdio MCP server named `name` that reads `initialize` and exits
/// without answering it.
#[cfg(unix)]
pub(crate) fn exiting_mcp_server(name: &str, dir: &Path) -> McpServerConfig {
    let script = dir.join(format!("{name}.sh"));
    std::fs::write(&script, "read -r line\nexit 0\n").expect("write the MCP fixture");
    McpServerConfig {
        name: name.to_string(),
        command: Some("/bin/sh".to_string()),
        args: vec![script.to_string_lossy().into_owned()],
        startup_timeout_ms: Some(15_000),
        ..McpServerConfig::default()
    }
}

/// The process ids the server of [`mcp_server`] in `dir` started
/// with, in order.
#[cfg(unix)]
pub(crate) fn launches(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("pids"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// Waits for the server in `dir` to have started `count` times, and
/// returns their process ids.
#[cfg(unix)]
pub(crate) fn wait_for_launches(dir: &Path, count: usize) -> Vec<String> {
    let deadline = Instant::now() + WAIT;
    loop {
        let pids = launches(dir);
        if pids.len() >= count {
            return pids;
        }
        assert!(Instant::now() < deadline, "{pids:?}: not {count} launches");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
pub(crate) fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Waits up to `within` for each of `pids` to be gone.
#[cfg(unix)]
pub(crate) fn wait_until_gone(pids: &[String], within: Duration) {
    let deadline = Instant::now() + within;
    while pids.iter().any(|pid| alive(pid)) {
        assert!(
            Instant::now() < deadline,
            "MCP server processes still running: {:?}",
            pids.iter().filter(|pid| alive(pid)).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The status the catalog in view gives `server`.
pub(crate) fn status_of(state: &AppState, server: &str) -> Option<McpServerStatusView> {
    state
        .mcp_catalog
        .servers
        .iter()
        .find(|listed| listed.name == server)
        .map(|listed| listed.status.clone())
}

pub(crate) fn connected(state: &AppState, server: &str) -> bool {
    status_of(state, server) == Some(McpServerStatusView::Connected)
}

/// The notices the conversation shows.
pub(crate) fn notices(state: &AppState) -> Vec<&str> {
    state
        .transcript
        .messages
        .iter()
        .filter_map(|message| match message {
            ChatMessage::System { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The config of a TUI started in `home` with `servers`.
pub(crate) fn config(home: &Path, servers: Vec<McpServerConfig>) -> RunConfig {
    let mut config = crate::test_support::test_run_config();
    config.cwd = Some(home.to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Record;
    config.api_key = Some("sk-test".to_string());
    config.mcp_servers = servers;
    config
}

/// A model on this machine, as `orca` reaches a provider's: it holds each
/// request until the test answers it, as a slow model does, and every
/// answer says how many tokens the model read, as a provider's does.
pub(crate) struct HeldModel {
    requests: std::sync::mpsc::Receiver<HeldRequest>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl HeldModel {
    /// Points `config` at a new model on this machine.
    pub(crate) fn serve(config: &mut RunConfig) -> Self {
        use std::sync::atomic::Ordering;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        config.provider = orca_core::config::ProviderKind::DeepSeek;
        config.api_key = Some("test-only".into());
        config.base_url = Some(format!("http://{}", listener.local_addr().unwrap()));
        let (sender, requests) = std::sync::mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        socket.set_read_timeout(Some(WAIT)).unwrap();
                        let body = read_http_body(&socket);
                        if sender
                            .send(HeldRequest {
                                body,
                                socket,
                                streaming: false,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept a model request: {error}"),
                }
            }
        });
        Self { requests, stop }
    }

    /// The next request `orca` sends the model, held until it is answered.
    pub(crate) fn next(&self) -> HeldRequest {
        self.requests.recv_timeout(WAIT).expect("a model request")
    }

    pub(crate) fn next_within(&self, timeout: Duration) -> Option<HeldRequest> {
        match self.requests.recv_timeout(timeout) {
            Ok(request) => Some(request),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            Err(error) => panic!("model request channel: {error}"),
        }
    }
}

impl Drop for HeldModel {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// One request to a [`HeldModel`], held until the test answers it.
pub(crate) struct HeldRequest {
    pub(crate) body: serde_json::Value,
    socket: std::net::TcpStream,
    streaming: bool,
}

impl HeldRequest {
    /// Answers with `text`, having read `prompt_tokens` tokens.
    pub(crate) fn say(self, text: &str, prompt_tokens: u64) {
        self.answer(serde_json::json!({"content": text}), "stop", prompt_tokens);
    }

    pub(crate) fn start_text(&mut self, text: &str) {
        use std::io::Write;

        assert!(!self.streaming);
        let chunk = serde_json::json!({
            "choices": [{"index": 0, "delta": {"content": text}, "finish_reason": null}],
        });
        write!(
            self.socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {chunk}\n\n"
        )
        .unwrap();
        self.streaming = true;
    }

    pub(crate) fn say_with_reasoning(self, text: &str, reasoning: &str, finish: &str) {
        self.answer(
            serde_json::json!({"content": text, "reasoning_content": reasoning}),
            finish,
            120,
        );
    }

    pub(crate) fn fail_stream(mut self) {
        use std::io::Write;

        assert!(self.streaming);
        self.socket.write_all(b"data: {\"error\":{\"type\":\"invalid_request_error\",\"message\":\"Scripted stream failure\"}}\n\n").unwrap();
    }

    /// Answers with a call of tool `name` with `arguments`, having read
    /// `prompt_tokens` tokens.
    pub(crate) fn call(self, name: &str, arguments: serde_json::Value, prompt_tokens: u64) {
        self.calls(&[(name, arguments)], prompt_tokens);
    }

    /// Answers with the calls `calls`, as (tool, arguments), in one reply,
    /// with the ids `call-1`, `call-2` and so on, having read
    /// `prompt_tokens` tokens.
    pub(crate) fn calls(self, calls: &[(&str, serde_json::Value)], prompt_tokens: u64) {
        let calls = calls
            .iter()
            .enumerate()
            .map(|(index, (name, arguments))| {
                serde_json::json!({
                    "index": index, "id": format!("call-{}", index + 1), "type": "function",
                    "function": {"name": name, "arguments": arguments.to_string()}
                })
            })
            .collect::<Vec<_>>();
        self.answer(
            serde_json::json!({"tool_calls": calls}),
            "tool_calls",
            prompt_tokens,
        );
    }

    /// Answers with a call of tool `name` with `arguments`, of the id `id`,
    /// having read `prompt_tokens` tokens.
    pub(crate) fn call_with_id(
        self,
        id: &str,
        name: &str,
        arguments: serde_json::Value,
        prompt_tokens: u64,
    ) {
        let call = serde_json::json!({
            "index": 0, "id": id, "type": "function",
            "function": {"name": name, "arguments": arguments.to_string()}
        });
        self.answer(
            serde_json::json!({"tool_calls": [call]}),
            "tool_calls",
            prompt_tokens,
        );
    }

    fn answer(mut self, delta: serde_json::Value, finish: &str, prompt_tokens: u64) {
        use std::io::Write;

        let chunk = serde_json::json!({
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
            "usage": {
                "prompt_tokens": prompt_tokens,
                "completion_tokens": 7,
                "total_tokens": prompt_tokens + 7,
            },
        });
        let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        // The test may answer after `orca` gave up on the request.
        if self.streaming {
            let _ = self.socket.write_all(body.as_bytes());
            return;
        }
        let _ = write!(
            self.socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
}

fn read_http_body(socket: &std::net::TcpStream) -> serde_json::Value {
    use std::io::{BufRead, Read};

    let mut reader = std::io::BufReader::new(socket);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(
            reader.read_line(&mut line).unwrap(),
            0,
            "request ended early"
        );
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

/// `orca` with `config`, before its first message: the controller
/// and its runtime as `orca` runs them, and the renderer's state,
/// shown each event as `orca` shows it.
pub(crate) struct Tui {
    pub(crate) state: AppState,
    config: RunConfig,
    events: crossbeam_channel::Receiver<TuiEvent>,
    runtime: Option<TuiAgentRuntime>,
}

impl Tui {
    pub(crate) fn start(config: RunConfig) -> Self {
        let control = TuiSurfaceTaskControl::for_folder_for_test(
            &crate::workspace_config::syntax_workspace_root(&config),
        );
        Self::start_with_control(config, control)
    }

    /// `orca` with `config` on a first run, before setup is done: its MCP
    /// servers wait for it, as `orca` has them do. The workspace is `config`'s
    /// cwd, reviewed against the ORCA_HOME the test set.
    pub(crate) fn start_in_setup(config: RunConfig) -> Self {
        let first_run =
            orca_runtime::onboarding::inspect_first_run(&config).expect("first-run state");
        assert!(
            !first_run.acknowledged,
            "the workspace was accepted already"
        );
        let control = TuiSurfaceTaskControl::for_folder_for_test(
            &crate::workspace_config::syntax_workspace_root(&config),
        );
        control.hold_mcp_prestart();
        let mut tui = Self::start_with_control(config, control);
        tui.state.status = crate::types::AppStatus::Setup;
        tui.state.setup_step = 0;
        tui.state.first_run = Some(first_run);
        tui
    }

    fn start_with_control(config: RunConfig, control: TuiSurfaceTaskControl) -> Self {
        let (event_tx, events) = crossbeam_channel::unbounded();
        let (action_tx, action_rx) = crossbeam_channel::unbounded();
        let shared = Arc::new(Mutex::new(config.clone()));
        let runtime = TuiAgentRuntime::spawn_hosted(
            action_rx,
            event_tx.clone(),
            8,
            control,
            move |control, commands, host| {
                crate::hosted_controller::hosted_tui_controller_loop(
                    shared,
                    Arc::new(Mutex::new(None)),
                    event_tx,
                    commands,
                    control,
                    crate::bridge::PendingWorkflowNotifications::new(),
                    host,
                );
            },
        )
        .expect("hosted TUI runtime");
        Self {
            state: AppState::new(
                action_tx,
                "test".to_string(),
                "mock".to_string(),
                "/tmp".to_string(),
            ),
            config,
            events,
            runtime: Some(runtime),
        }
    }

    /// The config `orca` started with.
    pub(crate) fn run_config(&self) -> &RunConfig {
        &self.config
    }

    pub(crate) fn control(&self) -> TuiSurfaceTaskControl {
        self.runtime
            .as_ref()
            .expect("the TUI is running")
            .controller()
            .clone()
    }

    /// Shows the renderer what comes until `done`.
    pub(crate) fn until(&mut self, what: &str, done: impl Fn(&AppState) -> bool) {
        self.show_until(what, |state, _| done(state));
    }

    /// Shows the renderer what comes until an event `matches`.
    pub(crate) fn until_event(&mut self, what: &str, matches: impl Fn(&TuiEvent) -> bool) {
        self.show_until(what, |_, event| event.is_some_and(&matches));
    }

    pub(crate) fn until_event_serving_model(
        &mut self,
        what: &str,
        model: &HeldModel,
        serve: impl Fn(HeldRequest),
        matches: impl Fn(&TuiEvent) -> bool,
    ) {
        self.show_until(what, |_, event| {
            if event.is_some_and(&matches) {
                return true;
            }
            while let Some(request) = model.next_within(Duration::ZERO) {
                serve(request);
            }
            false
        });
    }

    fn show_until(&mut self, what: &str, done: impl Fn(&AppState, Option<&TuiEvent>) -> bool) {
        let deadline = Instant::now() + WAIT;
        if done(&self.state, None) {
            return;
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting for {what}: {:?}",
                self.state.transcript.messages
            );
            let Ok(event) = self
                .events
                .recv_timeout(left.min(Duration::from_millis(50)))
            else {
                if done(&self.state, None) {
                    return;
                }
                continue;
            };
            let Ok(Some(event)) = accept_attached_tui_event(&mut self.state, event) else {
                continue;
            };
            let seen = event.clone();
            self.show(event);
            if done(&self.state, Some(&seen)) {
                return;
            }
        }
    }

    /// Shows the renderer what comes for `long`, telling `seen` of each
    /// event.
    pub(crate) fn show_for(&mut self, long: Duration, mut seen: impl FnMut(&TuiEvent)) {
        let deadline = Instant::now() + long;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            let Ok(event) = self.events.recv_timeout(left) else {
                continue;
            };
            let Ok(Some(event)) = accept_attached_tui_event(&mut self.state, event) else {
                continue;
            };
            seen(&event);
            self.show(event);
        }
    }

    /// Shows the renderer `event` as `orca` does: the word that the turn a
    /// held message waits for is active, or will not be, ends the hold; and
    /// after each event, parked calls the session's policy runs continue.
    fn show(&mut self, event: TuiEvent) {
        let action_tx = self.state.event_tx.clone();
        match event {
            TuiEvent::OperationActive { token } => {
                crate::idle_submit_actions::release_held_submissions(
                    &mut self.state,
                    &action_tx,
                    token,
                );
            }
            TuiEvent::TurnNotStarted { token } => {
                crate::idle_submit_actions::continue_held_submissions(
                    &mut self.state,
                    &action_tx,
                    token,
                );
            }
            event => self.state.update(event),
        }
        crate::background_approval_actions::continue_allowed_background_approvals(
            &mut self.state,
            &self.config,
            &action_tx,
        );
    }

    /// Runs the slash command `command`, as the composer does.
    pub(crate) fn command(&mut self, command: &str) {
        let action_tx = self.state.event_tx.clone();
        let shared = Arc::new(Mutex::new(self.config.clone()));
        crate::slash_command_actions::handle_slash_command(
            command,
            &mut self.config,
            &shared,
            &mut self.state,
            &action_tx,
        );
    }

    /// Sends `text` as the user's message, as the composer does.
    pub(crate) fn send(&mut self, text: &str) {
        let action_tx = self.state.event_tx.clone();
        let target = self.state.submission_target(false);
        crate::idle_submit_actions::submit_user_message(
            &mut self.state,
            &action_tx,
            crate::idle_submit_actions::ComposerSubmission {
                visible_text: text.to_string(),
                prompt: text.to_string(),
                bindings: orca_runtime::mentions::MentionBindings::new(text),
                images: Vec::new(),
            },
            Vec::new(),
            target,
        );
    }

    /// Presses `key` in the `/mcp` panel.
    pub(crate) fn press(&mut self, key: char) {
        super::press_in_mcp_panel(&mut self.state, KeyCode::Char(key));
    }

    /// Presses `key` on the first-run setup screen, as the renderer does.
    pub(crate) fn press_in_setup(&mut self, key: KeyCode) -> crate::setup_actions::SetupFlow {
        let key = crossterm::event::KeyEvent::new(key, crossterm::event::KeyModifiers::NONE);
        let shared = Arc::new(Mutex::new(self.config.clone()));
        let theme = crate::theme::Theme::named(orca_core::config::ThemeName::Dark);
        let vim_state = crate::vim::VimState::new(false);
        let mut textarea = crate::composer_textarea::make_textarea(&vim_state, &theme);
        let action_tx = self.state.event_tx.clone();
        crate::setup_actions::handle_setup_key(
            &crossterm::event::Event::Key(key),
            &key,
            &mut self.state,
            &mut self.config,
            &shared,
            &action_tx,
            &mut textarea,
            &vim_state,
            &theme,
            None,
        )
        .expect("handle the setup key")
    }

    /// The thread the conversation has, with its catalog once
    /// `ready` accepts it.
    pub(crate) fn thread_catalog(&self, ready: impl Fn(&McpCatalogView) -> bool) -> McpCatalogView {
        let thread = self
            .control()
            .runtime_thread()
            .expect("the conversation has a thread");
        let deadline = Instant::now() + WAIT;
        loop {
            let snapshot = crate::surface_client::read_snapshot(&thread.typed_surface())
                .expect("thread snapshot");
            let catalog = McpCatalogView::from_surface(&snapshot.mcp_catalog);
            if ready(&catalog) {
                return catalog;
            }
            assert!(Instant::now() < deadline, "{catalog:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Quits, as `orca` does.
    pub(crate) fn quit(&mut self) {
        drop(self.runtime.take());
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        self.quit();
    }
}
