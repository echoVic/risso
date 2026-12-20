#![allow(dead_code)]
//! Isolated runs of the real `risso` binary for the `e2e` and `interface`
//! tests.
//!
//! A [`TestEnv`] is one test's own folder with a Risso home, an account home
//! and a workspace named `work space`, as people's folders have spaces.
//! [`TestEnv::command`] starts the binary there without the caller's Risso,
//! Orca, DeepSeek and proxy settings, so a developer's shell cannot steer a
//! run. [`Exec`] runs `risso exec` against a [`ScriptedModel`] and returns
//! what a client of it sees: the exit code, stdout, stderr and the JSONL
//! events.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

use crate::scripted_model::ScriptedModel;

/// The API key of every run; the scripted model takes any key.
pub const TEST_KEY: &str = "scripted-model-key";

/// How long one run of the binary may take before it is killed and its test
/// fails.
const RUN_LIMIT: Duration = Duration::from_secs(60);
/// How long a killed process may take to be gone.
const KILL_LIMIT: Duration = Duration::from_secs(10);
/// The workspace folder. Its name has a space, as people's folders do.
const WORKSPACE: &str = "work space";
/// A caller's variable whose name starts with one of these, in any case,
/// never reaches a run.
const SCRUBBED_PREFIXES: [&str; 3] = ["RISSO_", "ORCA_", "DEEPSEEK_"];
/// Proxy variables, in any case: a proxy would carry the run's requests past
/// the scripted model.
const PROXY_VARIABLES: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"];
/// The product's web search key: a caller's key would send a search to Brave.
const WEB_SEARCH_KEY: &str = "BRAVE_SEARCH_API_KEY";
/// How many lines of output, and events, a failure message shows.
const TAIL: usize = 40;
/// A failure message cuts longer lines to this many characters.
const TAIL_LINE_CHARS: usize = 400;

/// One test's folder, removed with everything in it when dropped:
/// `home/` is the Risso home, `account/` the account home (`HOME`), and
/// `work space/` the workspace.
pub struct TestEnv {
    dir: TempDir,
    /// `dir`'s path; on Unix with symlinks resolved, see `new`.
    root: PathBuf,
}

impl TestEnv {
    /// A new folder whose workspace holds `README.md` = `# Test workspace\n`.
    pub fn new() -> TestEnv {
        // A short name leaves room below Windows' 260-character path limit.
        let dir = tempfile::Builder::new()
            .prefix("risso-")
            .tempdir()
            .expect("create a test folder");
        // macOS keeps temporary folders behind the /var -> /private/var link,
        // and a process started in one reports the resolved path as its
        // folder; resolved, `workspace()` is the path the product reports.
        // Windows keeps the path as given: resolved, it starts with \\?\,
        // which git and cmd.exe refuse.
        let root = if cfg!(windows) {
            dir.path().to_path_buf()
        } else {
            dir.path()
                .canonicalize()
                .expect("resolve the test folder's path")
        };
        let env = TestEnv { dir, root };
        for folder in [env.home(), env.account(), env.workspace()] {
            fs::create_dir(&folder)
                .unwrap_or_else(|error| panic!("create {}: {error}", folder.display()));
        }
        env.write("README.md", "# Test workspace\n");
        env
    }

    /// The Risso home, `RISSO_HOME` and `ORCA_HOME` of every run.
    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// The account home, `HOME` (and `USERPROFILE` on Windows) of every run.
    pub fn account(&self) -> PathBuf {
        self.root.join("account")
    }

    /// The folder runs start in.
    pub fn workspace(&self) -> PathBuf {
        self.root.join(WORKSPACE)
    }

    /// The folder that holds the home, the account and the workspace.
    pub fn root(&self) -> PathBuf {
        self.root.clone()
    }

    /// Writes a file of the workspace, creating its folders.
    pub fn write(&self, relative: &str, contents: &str) {
        let path = self.workspace().join(relative);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)
                .unwrap_or_else(|error| panic!("create {}: {error}", folder.display()));
        }
        fs::write(&path, contents)
            .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    }

    /// Reads a file of the workspace.
    pub fn read(&self, relative: &str) -> String {
        let path = self.workspace().join(relative);
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
    }

    /// Whether the workspace has this file or folder.
    pub fn exists(&self, relative: &str) -> bool {
        self.workspace().join(relative).exists()
    }

    /// Writes the user config, `<home>/config.toml`.
    pub fn write_user_config(&self, toml: &str) {
        let path = self.home().join("config.toml");
        fs::write(&path, toml).unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    }

    /// Trusts `folder` the way a person does, with
    /// `risso trust add --cwd <folder>`; panics when that fails.
    pub fn trust(&self, folder: &Path) {
        let mut command = self.command();
        command.args(["trust", "add", "--cwd"]).arg(folder);
        let description = describe(&command);
        let finished = run_to_end(command, &description, None, RUN_LIMIT);
        assert_eq!(
            finished.code,
            Some(0),
            "{description} failed\nstdout:\n{}\nstderr:\n{}",
            tail(&String::from_utf8_lossy(&finished.stdout)),
            tail(&String::from_utf8_lossy(&finished.stderr))
        );
    }

    /// The binary, to start in the workspace with this test's home and
    /// account. The caller's environment is kept, which Windows processes
    /// need (`SystemRoot` and friends), except for every variable that could
    /// steer a run: Risso's, Orca's and DeepSeek's, proxies and the web
    /// search key.
    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_risso"));
        for (name, _) in std::env::vars_os() {
            if is_scrubbed(&name) {
                command.env_remove(name);
            }
        }
        // Set after the removals: on Windows, `no_proxy` and `NO_PROXY` are
        // one variable.
        command
            .env("RISSO_HOME", self.home())
            .env("ORCA_HOME", self.home())
            .env("HOME", self.account())
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("RISSO_API_KEY", TEST_KEY)
            .env("RISSO_PRICING_URL", "off")
            .current_dir(self.workspace());
        if cfg!(windows) {
            command.env("USERPROFILE", self.account());
        }
        command
    }

    /// `risso exec --output-format jsonl --mode full-auto --base-url <model>`
    /// in the workspace; see [`Exec`].
    pub fn exec(&self, model: &ScriptedModel) -> Exec {
        Exec {
            command: self.command(),
            base_url: model.url(),
            args: Vec::new(),
            prompt: None,
            stdin: None,
            jsonl: true,
            full_auto: true,
            limit: RUN_LIMIT,
        }
    }
}

/// Whether a caller's variable is kept from every run. Names compare in any
/// case, as Windows compares them.
fn is_scrubbed(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    SCRUBBED_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || PROXY_VARIABLES.contains(&name.as_str())
        || name == WEB_SEARCH_KEY
}

/// One `risso exec` run, set up before it starts:
/// `risso exec --output-format jsonl --mode full-auto --base-url <url>`, then
/// the added arguments, then the prompt. Stdin is null unless the test gives
/// bytes. A run still going after 60 s is killed and fails its test.
pub struct Exec {
    command: Command,
    base_url: String,
    args: Vec<OsString>,
    prompt: Option<String>,
    stdin: Option<Vec<u8>>,
    jsonl: bool,
    full_auto: bool,
    limit: Duration,
}

impl Exec {
    /// The prompt, the last argument.
    pub fn prompt(mut self, prompt: &str) -> Self {
        self.prompt = Some(prompt.to_owned());
        self
    }

    /// An argument after `--base-url <url>` and before the prompt.
    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    /// Arguments after `--base-url <url>` and before the prompt.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
        self
    }

    /// Sets a variable of the run, over the harness's own values too.
    pub fn env(mut self, key: &str, value: impl AsRef<OsStr>) -> Self {
        self.command.env(key, value);
        self
    }

    /// Removes a variable from the run, the harness's own values too.
    pub fn env_remove(mut self, key: &str) -> Self {
        self.command.env_remove(key);
        self
    }

    /// Starts the run in `dir` instead of the workspace.
    pub fn current_dir(mut self, dir: &Path) -> Self {
        self.command.current_dir(dir);
        self
    }

    /// Writes `bytes` to the run's stdin, then closes it.
    pub fn stdin(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(bytes.into());
        self
    }

    /// Leaves out `--output-format jsonl`; the run's `events` stay empty.
    pub fn text_output(mut self) -> Self {
        self.jsonl = false;
        self
    }

    /// Leaves out `--mode full-auto`.
    pub fn without_full_auto(mut self) -> Self {
        self.full_auto = false;
        self
    }

    /// Runs `risso exec` to its end. Panics when it is still going after
    /// 60 s, after killing it, and when a line of its JSONL output is not
    /// JSON.
    pub fn run(self) -> ExecRun {
        let Exec {
            mut command,
            base_url,
            args,
            prompt,
            stdin,
            jsonl,
            full_auto,
            limit,
        } = self;
        command.arg("exec");
        if jsonl {
            command.args(["--output-format", "jsonl"]);
        }
        if full_auto {
            command.args(["--mode", "full-auto"]);
        }
        command.arg("--base-url").arg(base_url).args(args);
        if let Some(prompt) = prompt {
            command.arg(prompt);
        }
        let description = describe(&command);
        let finished = run_to_end(command, &description, stdin, limit);
        let stderr = String::from_utf8_lossy(&finished.stderr).into_owned();
        let stdout = String::from_utf8(finished.stdout).unwrap_or_else(|error| {
            panic!(
                "{description} wrote stdout that is not UTF-8 ({error})\nstdout:\n{}\nstderr:\n{}",
                tail(&String::from_utf8_lossy(error.as_bytes())),
                tail(&stderr)
            )
        });
        let events = if jsonl {
            parse_events(&description, &stdout, &stderr)
        } else {
            Vec::new()
        };
        ExecRun {
            code: finished.code,
            stdout,
            stderr,
            events,
        }
    }
}

/// Every line of JSONL output as JSON. The contract is one JSON event per
/// line, so a line that is not JSON fails the run.
fn parse_events(description: &str, stdout: &str, stderr: &str) -> Vec<Value> {
    stdout
        .lines()
        .enumerate()
        .map(|(index, line)| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                panic!(
                    "{description}: stdout line {} is not JSON ({error}):\n{line}\nstderr:\n{}",
                    index + 1,
                    tail(stderr)
                )
            })
        })
        .collect()
}

/// What a client of `risso exec` sees once the run has ended.
pub struct ExecRun {
    /// `None` when a signal ended the process.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// Each stdout line as JSON; empty for text output.
    pub events: Vec<Value>,
}

impl ExecRun {
    /// The whole events whose `type` is `kind`, in order.
    pub fn events_of(&self, kind: &str) -> Vec<&Value> {
        self.events
            .iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }

    /// The payload of the last event, which must be `session.completed`.
    pub fn completed(&self) -> &Value {
        match self.events.last() {
            Some(event) if event["type"] == "session.completed" => &event["payload"],
            _ => panic!(
                "the run's last event is not session.completed\n{}",
                self.transcript()
            ),
        }
    }

    /// The run's status, from `session.completed`.
    pub fn status(&self) -> &str {
        self.completed()["status"].as_str().unwrap_or_else(|| {
            panic!(
                "session.completed has no status string\n{}",
                self.transcript()
            )
        })
    }

    /// Asserts the exit code and the status of `session.completed`, the last
    /// event.
    pub fn expect(&self, code: i32, status: &str) {
        let actual = self
            .events
            .last()
            .filter(|event| event["type"] == "session.completed")
            .and_then(|event| event["payload"]["status"].as_str());
        assert!(
            self.code == Some(code) && actual == Some(status),
            "expected exit code {code} and status {status:?}, got {:?} and {actual:?}\n{}",
            self.code,
            self.transcript()
        );
    }

    /// The `assistant.message.delta` texts, joined in order.
    pub fn message_text(&self) -> String {
        self.joined_text("assistant.message.delta")
    }

    /// The `assistant.reasoning.delta` texts, joined in order.
    pub fn reasoning_text(&self) -> String {
        self.joined_text("assistant.reasoning.delta")
    }

    fn joined_text(&self, kind: &str) -> String {
        self.events_of(kind)
            .into_iter()
            .map(|event| {
                event["payload"]["text"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{kind} without a payload.text string: {event}"))
            })
            .collect()
    }

    /// The exit code, the event types (the last ones), the
    /// `session.completed` payload and the end of stderr, for a failure
    /// message.
    fn transcript(&self) -> String {
        let code = self.code.map_or_else(
            || "none, a signal ended it".to_owned(),
            |code| code.to_string(),
        );
        let mut transcript = format!("exit code: {code}\n");
        if self.events.is_empty() {
            transcript.push_str(&format!("no events; stdout:\n{}", tail(&self.stdout)));
        } else {
            let skipped = self.events.len().saturating_sub(TAIL);
            let kinds: Vec<&str> = self.events[skipped..]
                .iter()
                .map(|event| event["type"].as_str().unwrap_or("<no type>"))
                .collect();
            let shown = if skipped > 0 {
                format!(", the last {TAIL}")
            } else {
                String::new()
            };
            transcript.push_str(&format!(
                "event types ({} events{shown}): {}\n",
                self.events.len(),
                kinds.join(", ")
            ));
            match self
                .events
                .iter()
                .rev()
                .find(|event| event["type"] == "session.completed")
            {
                Some(completed) => transcript.push_str(&format!(
                    "session.completed payload: {:#}\n",
                    completed["payload"]
                )),
                None => transcript.push_str("no session.completed event\n"),
            }
        }
        transcript.push_str(&format!("stderr:\n{}", tail(&self.stderr)));
        transcript
    }
}

/// The command for this platform's shell: `unix` on Unix, `windows` on
/// Windows.
pub fn platform_command(unix: &str, windows: &str) -> String {
    if cfg!(windows) { windows } else { unix }.to_owned()
}

/// What a process left behind once it had ended.
struct Finished {
    /// `None` when a signal ended the process.
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// What the threads watching a process report.
enum Watch {
    Exited(io::Result<ExitStatus>),
    /// stdout or stderr reached its end.
    Closed,
}

/// Starts `command` with `stdin` (null when `None`) and waits until it has
/// exited and closed stdout and stderr, at most `limit`. When the limit
/// passes, kills it if it still runs and panics with the end of its output.
fn run_to_end(
    mut command: Command,
    description: &str,
    stdin: Option<Vec<u8>>,
    limit: Duration,
) -> Finished {
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let deadline = Instant::now() + limit;
    let mut child = command
        .spawn()
        .unwrap_or_else(|error| panic!("start {description}: {error}"));
    let (report, watch) = mpsc::channel();
    let stdout = capture(child.stdout.take().expect("piped stdout"), report.clone());
    let stderr = capture(child.stderr.take().expect("piped stderr"), report.clone());
    if let Some(bytes) = stdin {
        let mut pipe = child.stdin.take().expect("piped stdin");
        // Dropping the pipe after the write ends the process's input. A
        // process that ends without reading all of it fails the write; what
        // it read is what the test checks.
        thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
    let pid = child.id();
    // The waiter returns the `Child`, so on Windows the process handle stays
    // open, and the process id taken, until the waiter is joined.
    let waiter = thread::spawn(move || {
        let status = child.wait();
        let _ = report.send(Watch::Exited(status));
        child
    });

    let mut status = None;
    let mut open_pipes = 2;
    while status.is_none() || open_pipes > 0 {
        match watch.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Watch::Exited(result)) => {
                status =
                    Some(result.unwrap_or_else(|error| panic!("wait for {description}: {error}")));
            }
            Ok(Watch::Closed) => open_pipes -= 1,
            Err(RecvTimeoutError::Timeout) => {
                let problem = match status {
                    Some(status) => format!(
                        "exited ({status}), but its stdout or stderr was still open \
                         {limit:?} after the start: a process it started holds them"
                    ),
                    None => {
                        kill(pid);
                        if exited_within(&watch, KILL_LIMIT) {
                            format!("was still running {limit:?} after the start; killed")
                        } else {
                            format!(
                                "was still running {limit:?} after the start, and still \
                                 {KILL_LIMIT:?} after it was killed"
                            )
                        }
                    }
                };
                panic!(
                    "{description} {problem}\nstdout:\n{}\nstderr:\n{}",
                    tail(&String::from_utf8_lossy(&lock(&stdout))),
                    tail(&String::from_utf8_lossy(&lock(&stderr)))
                );
            }
            Err(RecvTimeoutError::Disconnected) => {
                panic!("a thread watching {description} ended without reporting")
            }
        }
    }
    drop(waiter.join().expect("the waiter thread"));
    let status = status.expect("the loop ends once the process has exited");
    Finished {
        code: status.code(),
        stdout: std::mem::take(&mut *lock(&stdout)),
        stderr: std::mem::take(&mut *lock(&stderr)),
    }
}

/// Reads `pipe` to its end on a thread of its own, so a full pipe never
/// blocks the process, and reports `Closed` then. The buffer holds what was
/// read so far at any time, for a failure message.
fn capture(mut pipe: impl Read + Send + 'static, report: Sender<Watch>) -> Arc<Mutex<Vec<u8>>> {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    thread::spawn({
        let buffer = Arc::clone(&buffer);
        move || {
            let mut chunk = [0; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => lock(&buffer).extend_from_slice(&chunk[..read]),
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    // A pipe that fails to read has no more to give.
                    Err(_) => break,
                }
            }
            let _ = report.send(Watch::Closed);
        }
    });
    buffer
}

/// Waits at most `limit` for the waiter to report that a killed process has
/// exited.
fn exited_within(watch: &Receiver<Watch>, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        match watch.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Watch::Exited(_)) => return true,
            Ok(Watch::Closed) => {}
            Err(_) => return false,
        }
    }
}

/// Kills the process the waiter thread waits for. The waiter has not
/// reported, so the process has not been reaped and `pid` is still its id,
/// unless it ended in this very instant; ids are not reused that fast.
#[cfg(unix)]
fn kill(pid: u32) {
    let pid = libc::pid_t::try_from(pid).expect("a process id fits pid_t");
    // SAFETY: kill(2) takes two integers and touches no memory of ours.
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
}

/// Kills the process the waiter thread waits for, and the processes it
/// started. The waiter's `Child` keeps the process handle open, so `pid` is
/// still its id.
#[cfg(windows)]
fn kill(pid: u32) {
    let pid = pid.to_string();
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID", pid.as_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn lock(buffer: &Mutex<Vec<u8>>) -> MutexGuard<'_, Vec<u8>> {
    buffer.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `risso "exec" "--output-format" …`, for failure messages.
fn describe(command: &Command) -> String {
    let arguments: Vec<String> = command
        .get_args()
        .map(|argument| format!("{argument:?}"))
        .collect();
    format!("risso {}", arguments.join(" "))
}

/// The last lines of `text`, each cut to a readable length.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return "(empty)".to_owned();
    }
    let skipped = lines.len().saturating_sub(TAIL);
    let mut tail = if skipped > 0 {
        format!("[{skipped} earlier lines]\n")
    } else {
        String::new()
    };
    for line in &lines[skipped..] {
        match line.char_indices().nth(TAIL_LINE_CHARS) {
            Some((cut, _)) => tail.push_str(&format!("{}…", &line[..cut])),
            None => tail.push_str(line),
        }
        tail.push('\n');
    }
    tail
}
