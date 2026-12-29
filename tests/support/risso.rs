#![allow(dead_code)]
//! Isolated runs of the real `risso` binary for the `e2e` and `interface`
//! tests.
//!
//! A [`TestEnv`] is one test's own folder with a Risso home, an account home
//! and a workspace named `work space`, as people's folders have spaces.
//! [`TestEnv::command`] starts the binary there without the caller's Risso,
//! Orca, DeepSeek, Git and proxy settings, so a developer's shell cannot steer a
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

use orca_tools::git_guard::GIT_REPOSITORY_ENV;
use orca_tools::{TEST_BRAVE_ORIGIN, TEST_EXA_ORIGIN};

use crate::scripted_model::ScriptedModel;

/// The API key of every run; the scripted model takes any key.
pub const TEST_KEY: &str = "scripted-model-key";

/// How long one run of the binary may take before it is stopped and its
/// test fails.
const RUN_LIMIT: Duration = Duration::from_secs(60);
/// How long a run that outlived its limit gets to stop after SIGTERM before
/// SIGKILL: time to stop its MCP servers and commands and write its last
/// events.
const STOP_LIMIT: Duration = Duration::from_secs(5);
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
/// Configuration locations that can point Git and grep at the caller's
/// global ignore rules even with the test's own account home.
const GIT_CONFIG_LOCATIONS: [&str; 3] =
    ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM", "XDG_CONFIG_HOME"];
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
    /// `dir`'s path, resolved on every platform and without the `\\?\`
    /// prefix on Windows; see `new`.
    root: PathBuf,
    /// Catches Brave and Exa requests, including unexpected fallbacks.
    pub(crate) search_refuser: ScriptedModel,
}

impl TestEnv {
    /// A new folder whose workspace holds `README.md` = `# Test workspace\n`.
    pub fn new() -> TestEnv {
        // A short name leaves room below Windows' 260-character path limit.
        let dir = tempfile::Builder::new()
            .prefix("risso-")
            .tempdir()
            .expect("create a test folder");
        // Resolved, `workspace()` is the path the product reports. macOS
        // keeps temporary folders behind the /var -> /private/var link, and a
        // process started in one reports the resolved path as its folder.
        // Windows' temporary folder can hold 8.3 short names (`RUNNER~1`);
        // resolved, it has the long ones but starts with \\?\, which git and
        // cmd.exe refuse, so the prefix goes.
        let resolved = dir
            .path()
            .canonicalize()
            .expect("resolve the test folder's path");
        let root = if cfg!(windows) {
            let verbatim = resolved.to_str().expect("a UTF-8 test folder path");
            let ordinary = orca_platform::fs::ordinary_windows_path(verbatim)
                .expect("an ordinary spelling of the test folder's path");
            PathBuf::from(ordinary.as_ref())
        } else {
            resolved
        };
        let env = TestEnv {
            dir,
            root,
            search_refuser: ScriptedModel::unavailable(),
        };
        for folder in [env.home(), env.account(), env.workspace()] {
            fs::create_dir(&folder)
                .unwrap_or_else(|error| panic!("create {}: {error}", folder.display()));
        }
        // Answer global_excludes_path's first lookup. On Windows its next
        // choice is the real profile's .gitconfig even with HOME redirected.
        let account = env.account();
        let git = account.join(".config").join("git");
        fs::create_dir_all(&git).expect("create fixture Git config folder");
        let ignore = git.join("ignore");
        fs::write(&ignore, "").expect("create empty global ignore file");
        fs::write(account.join("gitconfig-system"), "").expect("create empty system Git config");
        // Quote spaces and comment characters, and escape Windows backslashes.
        let quoted = serde_json::to_string(&ignore).expect("quote fixture ignore path");
        fs::write(
            account.join(".gitconfig"),
            format!("[core]\nexcludesFile = {quoted}\n"),
        )
        .expect("set fixture global ignore file");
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
        self.write_bytes(relative, contents.as_bytes());
    }

    /// Writes exact bytes, including invalid UTF-8 and NULs.
    pub fn write_bytes(&self, relative: &str, contents: &[u8]) {
        let path = self.workspace().join(relative);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)
                .unwrap_or_else(|error| panic!("create {}: {error}", folder.display()));
        }
        fs::write(&path, contents)
            .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    }

    /// A symlink in the workspace. Keep the target as given, including
    /// relative paths (from the link's parent) and dangling links.
    #[cfg(unix)]
    pub fn link(&self, target: impl AsRef<Path>, relative: &str) {
        std::os::unix::fs::symlink(target, self.workspace().join(relative))
            .unwrap_or_else(|error| panic!("symlink {relative}: {error}"));
    }

    /// Use a junction for an existing folder. A folder target that does not
    /// exist yet gets a file symlink, just like a file target. File symlinks
    /// require Developer Mode or the create-symbolic-links privilege.
    #[cfg(windows)]
    pub fn link(&self, target: impl AsRef<Path>, relative: &str) {
        let link = self.workspace().join(relative);
        let resolved = link.parent().unwrap().join(&target);
        if resolved.is_dir() {
            let output = Command::new("cmd.exe")
                .args(["/D", "/S", "/C", "mklink", "/J"])
                .arg(link)
                .arg(resolved)
                .output()
                .expect("invoke mklink /J");
            assert!(
                output.status.success(),
                "mklink /J for {relative} failed ({}):\nstdout:\n{}\nstderr:\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        } else {
            std::os::windows::fs::symlink_file(target, link).unwrap_or_else(|error| {
                panic!(
                    "file symlink {relative}: {error}. Windows requires Developer Mode or the \
                     create-symbolic-links privilege"
                )
            });
        }
    }

    /// Both names are relative to the workspace.
    pub fn hard_link(&self, original: &str, relative: &str) {
        fs::hard_link(
            self.workspace().join(original),
            self.workspace().join(relative),
        )
        .unwrap_or_else(|error| panic!("hard link {relative} to {original}: {error}"));
    }

    #[cfg(unix)]
    fn expect_denied<T>(probe: io::Result<T>, operation: &str) -> io::Error {
        let Err(error) = probe else {
            panic!(
                "{operation} succeeded despite fixture permissions. These tests require a user without DAC override (for example, not root)."
            );
        };
        assert_eq!(
            error.kind(),
            ErrorKind::PermissionDenied,
            "{operation}: {error}"
        );
        error
    }

    /// Return the OS error the tool should report for this file.
    #[cfg(unix)]
    pub fn make_unreadable(&self, relative: &str) -> io::Error {
        use std::os::unix::fs::PermissionsExt;

        let path = self.workspace().join(relative);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000))
            .expect("make fixture unreadable");
        Self::expect_denied(fs::File::open(path), "opening the unreadable file")
    }

    /// Keep the guard alive through the run. Restore the original permissions
    /// before the temporary workspace is removed, including on a test panic.
    #[cfg(unix)]
    #[must_use]
    pub fn read_only_dir(&self, relative: &str) -> impl Drop + '_ {
        struct Restore {
            folder: fs::File,
            original: fs::Permissions,
        }

        impl Drop for Restore {
            fn drop(&mut self) {
                self.folder
                    .set_permissions(self.original.clone())
                    .expect("restore folder permissions");
            }
        }

        let path = self.workspace().join(relative);
        fs::create_dir_all(&path).expect("create read-only fixture folder");
        let folder = fs::File::open(&path).expect("open fixture folder");
        let original = folder.metadata().unwrap().permissions();
        let mut permissions = original.clone();
        permissions.set_readonly(true);
        folder
            .set_permissions(permissions)
            .expect("make folder read-only");
        let restore = Restore { folder, original };
        Self::expect_denied(
            tempfile::NamedTempFile::new_in(&path),
            "creating a file in the read-only folder",
        );
        restore
    }

    /// Initialize the workspace and commit its files, including any supplied
    /// ignore rules. Tests can run from a subdirectory of this repository.
    pub fn git_repo(&self, gitignore: Option<&str>, ignore: Option<&str>) {
        self.git(&["init", "-q"]);
        // A commit can leave detached maintenance updating .git while a test
        // snapshots the workspace. Disable it locally for every fixture commit.
        self.git(&["config", "--local", "maintenance.auto", "false"]);
        self.git(&["config", "--local", "gc.auto", "0"]);
        self.git(&["config", "--local", "user.name", "Fixture"]);
        self.git(&["config", "--local", "user.email", "fixture@example.org"]);
        if let Some(rules) = gitignore {
            self.write(".gitignore", rules);
        }
        if let Some(rules) = ignore {
            self.write(".ignore", rules);
        }
        self.git_commit("initial");
    }

    /// Commit all changes, including new files and deletions.
    pub fn git_commit(&self, message: &str) {
        self.git(&["add", "--", ":/"]);
        self.git(&["commit", "-qm", message]);
    }

    /// Git with the fixture's own configuration and repository-local identity.
    pub(crate) fn git_command(&self) -> Command {
        let mut command = self.workspace_command("git", std::env::vars_os());
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        // These override the local identity or install the caller's hooks.
        for name in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "GIT_TEMPLATE_DIR",
        ] {
            command.env_remove(name);
        }
        command
    }

    /// Run Git in the same isolated workspace as Risso.
    pub fn git(&self, args: &[&str]) -> String {
        let mut command = self.git_command();
        command.args(args);
        let description = format!("git {args:?}");
        let finished = run_to_end(command, &description, None, RUN_LIMIT, None);
        assert_eq!(
            finished.code,
            Some(0),
            "{description} failed: {}",
            String::from_utf8_lossy(&finished.stderr)
        );
        String::from_utf8(finished.stdout).expect("UTF-8 Git output")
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
        let finished = run_to_end(command, &description, None, RUN_LIMIT, None);
        assert_eq!(
            finished.code,
            Some(0),
            "{description} failed\nstdout:\n{}\nstderr:\n{}",
            tail(&String::from_utf8_lossy(&finished.stdout)),
            tail(&String::from_utf8_lossy(&finished.stderr))
        );
    }

    /// Keep the caller's platform environment (SystemRoot and friends) and
    /// remove settings that could steer Risso or Git outside the fixture.
    pub(crate) fn workspace_command(
        &self,
        program: &str,
        variables: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Command {
        let mut command = Command::new(program);
        // `CARGO_MANIFEST_DIR`, which cargo sets for the tests, passes through
        // on purpose. The binary built for the tests has the `test-utils`
        // features, and the variable switches its test-home fallbacks on:
        // user-level skills then come from a fresh temporary folder. Without
        // it Windows would read the real profile, since `dirs::home_dir()`
        // ignores `HOME` and `USERPROFILE` there.
        for (name, _) in variables {
            if is_scrubbed(&name) {
                command.env_remove(name);
            }
        }
        command
            .env("HOME", self.account())
            .env("GIT_CONFIG_GLOBAL", self.account().join(".gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.account().join("gitconfig-system"))
            .env("XDG_CONFIG_HOME", self.account().join(".config"))
            .current_dir(self.workspace());
        if cfg!(windows) {
            command.env("USERPROFILE", self.account());
        }
        command
    }

    /// The binary, to start in the workspace with this test's home and account.
    pub fn command(&self) -> Command {
        let mut command = self.workspace_command(env!("CARGO_BIN_EXE_risso"), std::env::vars_os());
        // Set after the removals: on Windows, `no_proxy` and `NO_PROXY` are
        // one variable.
        command
            .env("RISSO_HOME", self.home())
            .env("ORCA_HOME", self.home())
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("RISSO_API_KEY", TEST_KEY)
            .env("RISSO_PRICING_URL", "off")
            .env(TEST_BRAVE_ORIGIN, self.search_refuser.url())
            .env(TEST_EXA_ORIGIN, self.search_refuser.url());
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
            send_base_url: true,
            limit: RUN_LIMIT,
        }
    }
}

/// Whether a caller's variable is kept from every run. Names compare in any
/// case, as Windows compares them.
pub(crate) fn is_scrubbed(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    SCRUBBED_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || PROXY_VARIABLES.contains(&name.as_str())
        || name == WEB_SEARCH_KEY
        || GIT_REPOSITORY_ENV.contains(&name.as_str())
        || GIT_CONFIG_LOCATIONS.contains(&name.as_str())
}

/// One `risso exec` run, set up before it starts:
/// `risso exec --output-format jsonl --mode full-auto --base-url <url>`, then
/// the added arguments, then the prompt. Stdin is null unless the test gives
/// bytes. A run still going after 60 s is stopped and fails its test.
pub struct Exec {
    command: Command,
    base_url: String,
    args: Vec<OsString>,
    prompt: Option<String>,
    stdin: Option<Vec<u8>>,
    jsonl: bool,
    full_auto: bool,
    send_base_url: bool,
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

    /// Leaves out `--base-url`, which outranks every configuration layer, so
    /// that the run takes its address from the config files. The user's
    /// config must then have a `base_url`: the run would otherwise go to the
    /// real DeepSeek API. The model given to [`TestEnv::exec`] is no longer
    /// named on the command line; when the config names another one, a
    /// request that reaches this one shows that the flag is still there.
    pub fn without_base_url(mut self) -> Self {
        self.send_base_url = false;
        self
    }

    /// Runs `risso exec` to its end. Panics when it is still going after
    /// 60 s, after stopping it, and when a line of its JSONL output is not
    /// an event.
    pub fn run(self) -> ExecRun {
        self.run_streaming(None)
    }

    /// Also send stdout as it arrives, so a test can release a command
    /// after its first output has reached the client.
    pub fn run_streaming(self, stdout_tx: Option<Sender<Vec<u8>>>) -> ExecRun {
        let Exec {
            mut command,
            base_url,
            args,
            prompt,
            stdin,
            jsonl,
            full_auto,
            send_base_url,
            limit,
        } = self;
        command.arg("exec");
        if jsonl {
            command.args(["--output-format", "jsonl"]);
        }
        if full_auto {
            command.args(["--mode", "full-auto"]);
        }
        if send_base_url {
            command.arg("--base-url").arg(base_url);
        }
        command.args(args);
        if let Some(prompt) = prompt {
            command.arg(prompt);
        }
        let description = describe(&command);
        let finished = run_to_end(command, &description, stdin, limit, stdout_tx);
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

/// Every line of JSONL output as an event. The contract is one event per
/// line, a JSON object with a string `type`, so any other line fails the run.
pub(crate) fn parse_events(description: &str, stdout: &str, stderr: &str) -> Vec<Value> {
    stdout
        .lines()
        .enumerate()
        .map(|(index, line)| {
            serde_json::from_str::<Value>(line)
                .map_err(|error| format!("invalid JSON: {error}"))
                .and_then(|event| {
                    if event.is_object() && event["type"].is_string() {
                        Ok(event)
                    } else {
                        Err("not an object with a string `type`".to_owned())
                    }
                })
                .unwrap_or_else(|problem| {
                    panic!(
                        "{description}: stdout line {} is not a JSONL event ({problem}):\n{line}\nstderr:\n{}",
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

    /// The `payload.message` of every `error` event, in order. Panics when an
    /// `error` event has no such string, as `message_text` does for a delta
    /// without text.
    pub fn error_messages(&self) -> Vec<&str> {
        self.events_of("error")
            .into_iter()
            .map(|event| {
                event["payload"]["message"]
                    .as_str()
                    .unwrap_or_else(|| panic!("error without a payload.message string: {event}"))
            })
            .collect()
    }

    /// The payload of every `provider.retry` event, in order.
    pub fn retries(&self) -> Vec<&Value> {
        self.events_of("provider.retry")
            .into_iter()
            .map(|event| &event["payload"])
            .collect()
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

/// What the threads watching a process have reported so far.
struct Progress {
    status: Option<ExitStatus>,
    /// How many of stdout and stderr have not reached their end.
    open_pipes: usize,
}

impl Progress {
    /// Takes reports until the process has exited and stdout and stderr have
    /// reached their end, or until `deadline`. True when all three happened.
    fn wait(&mut self, watch: &Receiver<Watch>, deadline: Instant, description: &str) -> bool {
        while self.status.is_none() || self.open_pipes > 0 {
            match watch.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Watch::Exited(result)) => {
                    self.status = Some(
                        result.unwrap_or_else(|error| panic!("wait for {description}: {error}")),
                    );
                }
                Ok(Watch::Closed) => self.open_pipes -= 1,
                Err(RecvTimeoutError::Timeout) => return false,
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("a thread watching {description} ended without reporting")
                }
            }
        }
        true
    }

    /// How a stopped process ended, `how` being what was done to it.
    fn ending(&self, how: &str) -> String {
        match self.status {
            Some(status) if self.open_pipes == 0 => format!("it exited ({status}) {how}"),
            Some(status) => format!(
                "it exited ({status}) {how}, but a process it started still holds its stdout \
                 or stderr"
            ),
            None => format!("it was still running {KILL_LIMIT:?} {how}"),
        }
    }
}

/// Starts `command` with `stdin` (null when `None`) and waits until it has
/// exited and closed stdout and stderr, at most `limit`. When the limit
/// passes, stops it if it still runs (see `stop`) and panics with the end of
/// its output.
fn run_to_end(
    mut command: Command,
    description: &str,
    stdin: Option<Vec<u8>>,
    limit: Duration,
    stdout_tx: Option<Sender<Vec<u8>>>,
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
    let stdout = capture(
        child.stdout.take().expect("piped stdout"),
        report.clone(),
        stdout_tx,
    );
    let stderr = capture(
        child.stderr.take().expect("piped stderr"),
        report.clone(),
        None,
    );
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

    let mut progress = Progress {
        status: None,
        open_pipes: 2,
    };
    if !progress.wait(&watch, deadline, description) {
        let problem = match progress.status {
            Some(status) => format!(
                "exited ({status}), but its stdout or stderr was still open {limit:?} after \
                 the start: a process it started holds them"
            ),
            None => format!(
                "was still running {limit:?} after the start; {}",
                stop(pid, &watch, &mut progress, description)
            ),
        };
        panic!(
            "{description} {problem}\nstdout:\n{}\nstderr:\n{}",
            tail(&String::from_utf8_lossy(&lock(&stdout))),
            tail(&String::from_utf8_lossy(&lock(&stderr)))
        );
    }
    drop(waiter.join().expect("the waiter thread"));
    let status = progress
        .status
        .expect("a finished wait has the exit status");
    Finished {
        code: status.code(),
        stdout: std::mem::take(&mut *lock(&stdout)),
        stderr: std::mem::take(&mut *lock(&stderr)),
    }
}

/// Reads `pipe` to its end on a thread of its own, so a full pipe never
/// blocks the process, and reports `Closed` then. The buffer holds what was
/// read so far at any time, for a failure message.
fn capture(
    mut pipe: impl Read + Send + 'static,
    report: Sender<Watch>,
    stream: Option<Sender<Vec<u8>>>,
) -> Arc<Mutex<Vec<u8>>> {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    thread::spawn({
        let buffer = Arc::clone(&buffer);
        move || {
            let mut chunk = [0; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => {
                        lock(&buffer).extend_from_slice(&chunk[..read]);
                        if let Some(stream) = &stream {
                            let _ = stream.send(chunk[..read].to_vec());
                        }
                    }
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

/// Stops a process that outlived its limit and says how it ended. First it
/// gets SIGTERM, as a service manager sends it: the product then stops its
/// MCP servers and shell commands, which run in sessions of their own that no
/// signal to it reaches, and writes its last events. SIGKILL follows if it
/// is still running `STOP_LIMIT` later.
#[cfg(unix)]
fn stop(pid: u32, watch: &Receiver<Watch>, progress: &mut Progress, description: &str) -> String {
    signal(pid, libc::SIGTERM);
    progress.wait(watch, Instant::now() + STOP_LIMIT, description);
    if progress.status.is_some() {
        return progress.ending("after SIGTERM");
    }
    signal(pid, libc::SIGKILL);
    progress.wait(watch, Instant::now() + KILL_LIMIT, description);
    progress.ending(&format!("after SIGKILL, sent {STOP_LIMIT:?} after SIGTERM"))
}

/// Stops a process that outlived its limit and says how it ended:
/// `taskkill /F /T` ends it and the processes it started.
#[cfg(windows)]
fn stop(pid: u32, watch: &Receiver<Watch>, progress: &mut Progress, description: &str) -> String {
    kill_tree(pid);
    progress.wait(watch, Instant::now() + KILL_LIMIT, description);
    progress.ending("after taskkill /F /T")
}

/// Sends `signal` to the process the waiter thread waits for. The waiter has
/// not reported, so the process has not been reaped and `pid` is still its
/// id, unless it ended in this very instant; ids are not reused that fast.
#[cfg(unix)]
fn signal(pid: u32, signal: libc::c_int) {
    let pid = libc::pid_t::try_from(pid).expect("a process id fits pid_t");
    // SAFETY: kill(2) takes two integers and touches no memory of ours.
    unsafe {
        libc::kill(pid, signal);
    }
}

/// Ends the process the waiter thread waits for, and the processes it
/// started. The waiter's `Child` keeps the process handle open, so `pid` is
/// still its id.
#[cfg(windows)]
fn kill_tree(pid: u32) {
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
