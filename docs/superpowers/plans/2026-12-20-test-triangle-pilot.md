# Inverted-Triangle Test System: Pilot Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Guard blocks 0 (`TURN`, a task runs to the end) and 1 (`MODEL`, talking to the model service) with outside-in tests built from two owner-approved case lists, prove by breaking the product that they catch what matters, then delete the old tests they replace.

**Architecture:** Two new test binaries of the root package, `e2e` and `interface`, run the real `risso` binary in an isolated home against a scripted DeepSeek server on `127.0.0.1` that speaks the real SSE wire format and injects faults. Every E2E and interface case in `docs/testing/cases/00-turn.md` and `01-model.md` maps to exactly one test whose name carries its ID; a check keeps lists and tests in step. Unit tests stay only as the subjects the lists name.

**Tech Stack:** Rust 2024, std `TcpListener` / `std::process`, `serde_json`, `tempfile`, `libc` (PTY, Unix only), cargo-nextest, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-20-inverted-triangle-testing-design.md` (read "The design" and "The pilot" before starting). Case lists: `docs/testing/cases/00-turn.md`, `docs/testing/cases/01-model.md`. Inventory of the old tests: `docs/superpowers/plans/2026-12-20-test-triangle-pilot/old-tests-provider.md`, `old-tests-runtime.md`; the fate of each: `disposition.md` in the same folder.

**Gate:** Task 2 does not start until the owner has approved both case lists and answered the three decisions in Task 1.

## Global Constraints

- Work in the worktree `/Users/qingyun/Documents/GitHub/.orca-fix/test-triangle`, branch `test/triangle-pilot`. No push, pull request or issue without the owner's go-ahead.
- New tests live in `tests/e2e/` and `tests/interface/` (cargo discovers `tests/<name>/main.rs`); shared support lives in `tests/support/` and is included with `#[path = "../support/<file>.rs"] mod <file>;`. Each support file starts with `#![allow(dead_code)]`.
- A test's name is its case ID in lowercase snake form followed by a short description: `turn_e_001_…`, `model_i_013_…`. The only other names allowed in the two binaries start with `harness_`.
- No retries: run the new binaries with `--retries 0` everywhere. No entry in `.config/nextest.toml` for a new test. No fixed sleep in a test. A pause the scripted model plays as part of a scenario (MODEL-E-002) is allowed.
- No test waits out a product timeout longer than about two seconds. Time assertions are lower bounds on measured gaps, or checks of values the product reports (`delay_ms`); never upper bounds on measured time.
- Every test builds its own `TestEnv` and its own `ScriptedModel`, so any two tests can run at the same time.
- The command a test starts removes every variable whose name starts with `RISSO_`, `ORCA_` or `DEEPSEEK_`, and `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` in both cases. It then sets `RISSO_HOME` and `ORCA_HOME` to the test home, `HOME` (and `USERPROFILE` on Windows) to the test's account folder, `NO_PROXY=127.0.0.1,localhost`, `RISSO_API_KEY=scripted-model-key` and `RISSO_PRICING_URL=off`.
- Do not pass `--provider`: users never do, and the default must be DeepSeek. Pass `--mode full-auto` to `exec` unless a case says otherwise. Point the binary at the scripted model with `--base-url`.
- Assert only what a person or client can observe: JSONL events, protocol messages, exit codes, stdout and stderr, files in the workspace, the screen, and the requests the scripted model received. Never read the session store, logs or other files under the test home.
- Any assertion on cost sets a custom price in the user config (`[models."deepseek-flash".pricing]` with `input_cache_miss`, `input_cache_hit`, `output` in US dollars per million tokens), because built-in prices change with the hour.
- Shell commands a scripted model asks for must work on Unix and Windows: build them with `platform_command(unix, windows)` from `tests/support/risso.rs`. Cases marked "仅 Unix" are `#[cfg(unix)]`.
- Case lists are written in Chinese; test names, code and comments in English.
- Run node with `env -u NODE_OPTIONS`. After touching `tests/support/`, a workflow, or deleting tests, run all four validators and their self-tests:
  `node scripts/test-validate-runtime-surface-contract.mjs && node scripts/validate-runtime-surface-contract.mjs && node scripts/test-validate-windows-platform-boundaries.mjs && node scripts/validate-windows-platform-boundaries.mjs && node scripts/test-validate-execution-broker-boundary.mjs && node scripts/validate-execution-broker-boundary.mjs && node scripts/test-validate-http-client-boundary.mjs && node scripts/validate-http-client-boundary.mjs`.
  A drift report from the Windows validator is fixed by updating `docs/superpowers/specs/2026-07-28-native-windows-platform-foundation.manifest.json` in the same commit (owner `windows-test-portability` for test files).
- Before each commit: `cargo fmt` on the touched files and `cargo clippy -p orca-agent --tests --locked` with no new warnings. Before any push: `cargo check --release --workspace --locked`.
- A new test that fails is not adjusted to whatever the product does. Follow the spec's "When a new case fails": a case with no written promise goes back to the owner; a product bug is fixed in its own commit with a line in `docs/releases/unreleased.md`; a fix too large for the pilot becomes an issue (with the owner's go-ahead) and the case is marked `阻塞 #N` with its test `#[ignore = "blocked: #N"]`.
- Commit messages follow Conventional Commits (`test(e2e): …`, `fix(runtime): …`).

## Review Focus

1. **DeepSeek's real stream framing.** DeepSeek sends `: keep-alive` comment lines while a request queues and may use CRLF line ends. A fake that only sends clean LF frames would let parsing bugs through. MODEL-E-001's stream includes both (Task 9).
2. **The developer's environment leaking into a run.** Fourteen of the old black-box tests ran with the developer's home and variables. `harness_runs_ignore_the_callers_risso_environment` checks the command the harness builds (Task 3).
3. **A test that never reaches the scripted model.** A run that fails before its first request could still satisfy loose assertions. `ScriptedModel` panics when dropped with replies left or with requests it had no reply for, unless the thread is already panicking (Task 2).
4. **Spaces in the workspace path.** People's folders have spaces. `TestEnv` names the workspace folder `work space`, so every test runs with one (Task 3).
5. **Chinese text and emoji in many small chunks.** Each chunk is its own JSON string, so the text must join exactly in order. MODEL-E-001 streams Chinese and an emoji in several chunks (Task 9); a character split across two network reads stays a unit subject (MODEL-U-001).

---

### Task 1: Decisions and the approved case lists

**Files:**
- Modify: `docs/testing/cases/00-turn.md`, `docs/testing/cases/01-model.md` (rows TURN-E-012, TURN-E-017, MODEL-E-021 and the status line)
- Commit: the two case lists, `docs/superpowers/plans/2026-12-20-test-triangle-pilot/` (inventories, disposition), this plan, the amended design

**Interfaces:**
- Produces: two case lists with no `待定` row, which every later task implements.

The owner answers three questions. The rest of this plan assumes the recommended answers; the consequence of each alternative is listed so the affected task can be adjusted.

| Row | Question | Recommended answer | Effect on the plan | Alternatives |
|---|---|---|---|---|
| TURN-E-012 | Where does the verification command run when `--cwd` names the workspace? | In the workspace. | Task 12 changes the product. | Keep the launch folder: Task 12 only pins it and adds a sentence to `docs/harness-contract.md`. |
| TURN-E-017 | A tool call written as plain text ends the run as success today. What should happen? | Detect it, ask the model once to call the tool properly, then fail with a clear error if it happens again (like an empty reply). This needs its own small design, so it becomes a follow-up issue: the case is marked `阻塞 #N` and its test is written and ignored. | Task 5 files the issue (go-ahead needed) and writes the ignored test. | Keep it as the answer: Task 5 pins it and adds a sentence to the contract. Fail at once: Task 5 adds a small product change. |
| MODEL-E-021 | A server that accepts the connection and never answers keeps a streaming turn waiting forever (seen on the debug build: still waiting after 171 s). | Wait at most 120 s for the response headers (the contract's number), then treat it as a retryable timeout. | Task 13 changes the product; the case moves to the unit layer as MODEL-U-010 and MODEL-E-021 is removed. | Keep waiting: the contract is corrected and MODEL-E-021 becomes an E2E case that ends through `--max-wall-time-secs 1`. |

- [ ] **Step 1:** Record the answers in the three rows (expected result, empty `状态`, or `阻塞 #N`), and set each list's status line to `已确认（2026-12-xx）`.
- [ ] **Step 2:** Check that no row is left `待定`: `grep -n "待定" docs/testing/cases/*.md` prints only the legend lines.
- [ ] **Step 3:** Commit: `docs(testing): record the owner's decisions on the pilot's case lists`.

---

### Task 2: The scripted model

**Files:**
- Create: `tests/support/scripted_model.rs`
- Create: `tests/interface/main.rs`, `tests/interface/harness.rs`

**Interfaces:**
- Produces (in `tests/support/scripted_model.rs`):

```rust
pub struct ScriptedModel { /* listener thread, shared state */ }
impl ScriptedModel {
    pub fn start(replies: impl IntoIterator<Item = Reply>) -> ScriptedModel;
    pub fn url(&self) -> String;                  // "http://127.0.0.1:<port>"
    pub fn requests(&self) -> Vec<Request>;       // received so far, in order
    pub fn finish(self) -> Vec<Request>;          // stop; panic if a reply is unplayed or a request found no reply
}
impl Drop for ScriptedModel { /* same checks as finish() unless std::thread::panicking() */ }

pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,           // names lowercased
    pub body: Option<serde_json::Value>,
    pub received: std::time::Instant,
    pub received_unix_ms: u128,                   // compares with JSONL timestamp_ms
}
impl Request {
    pub fn header(&self, name: &str) -> Option<&str>;
    pub fn json(&self) -> &serde_json::Value;     // panics without a JSON body
}

pub enum Reply { Stream(Stream), Status(StatusReply), Drop, Redirect { status: u16, location: String } }
impl From<Stream> for Reply;
impl From<StatusReply> for Reply;
impl Reply { pub fn status(code: u16) -> StatusReply; }

pub struct Stream { /* ordered frames */ }
impl Stream {
    pub fn new() -> Stream;
    pub fn reasoning(self, text: &str) -> Self;              // one chunk, delta.reasoning_content
    pub fn text(self, text: &str) -> Self;                   // one chunk, delta.content
    pub fn tool_call(self, id: &str, name: &str, arguments: &str) -> Self;   // next index, one chunk
    pub fn tool_call_in_pieces(self, id: &str, name: &str, pieces: &[&str]) -> Self; // id+name first, then pieces
    pub fn usage(self, prompt: u64, completion: u64, cache_hit: u64) -> Self;
    pub fn finish(self, reason: &str) -> Self;               // finish_reason on an empty-delta chunk
    pub fn done(self) -> Self;                               // `data: [DONE]`
    pub fn pause(self, duration: std::time::Duration) -> Self;
    pub fn raw(self, line: &str) -> Self;                    // written as is, then "\n\n"
    pub fn keep_alive(self) -> Self;                         // ": keep-alive\n\n"
    pub fn crlf(self) -> Self;                               // later frames end with "\r\n\r\n"
    pub fn error_chunk(self, kind: &str, message: &str) -> Self; // {"error":{"type":kind,"message":message}}
    pub fn with_empty_error_fields(self) -> Self;            // every later chunk carries "error": ""
    pub fn cut(self) -> Self;                                // break the body here: close without the final empty chunk
}
pub struct StatusReply { /* status, headers, body, stall */ }
impl StatusReply {
    pub fn header(self, name: &str, value: &str) -> Self;
    pub fn body(self, body: impl Into<Vec<u8>>) -> Self;
    pub fn stall_after(self, bytes: usize) -> Self;          // send this many body bytes, then hold the connection open
}

pub fn answer(text: &str) -> Reply;                          // text, finish("stop"), usage(100, 10, 0), done
pub fn calls(calls: &[(&str, &str, &str)]) -> Reply;         // (id, name, arguments); reasoning "Calling tools.", the calls, finish("tool_calls"), usage, done
```

- [ ] **Step 1: Write the harness self-tests** in `tests/interface/harness.rs` (they talk to the server over a raw `TcpStream`):
  - `harness_scripted_model_plays_replies_in_order_and_records_requests`: two `answer` replies; two POSTs to `/chat/completions` with JSON bodies; each response is `200` with `Content-Type: text/event-stream`, its body contains the scripted text, and ends with `data: [DONE]`; `finish()` returns both requests with method, path, lowercased headers and parsed bodies.
  - `harness_scripted_model_panics_on_an_unplayed_reply`: `std::panic::catch_unwind` around `finish()` with one reply never requested panics with a message naming the unplayed reply.
  - `harness_scripted_model_panics_on_a_request_it_has_no_reply_for`: the extra request gets `500` with a body naming the request number, and `finish()` panics.
  - `harness_scripted_model_cuts_and_drops_as_scripted`: `Stream::new().text("a").cut()` ends the body after the text frame with no `[DONE]`; `Reply::Drop` closes the socket without writing a status line.
- [ ] **Step 2:** Run `cargo nextest run --test interface --locked --retries 0 -E 'test(/(^|::)harness_/)'`. Expected: compile errors (no `scripted_model` yet).
- [ ] **Step 3: Implement** `tests/support/scripted_model.rs` and `tests/interface/main.rs` (`#[path]` the support module; `mod harness;`). One accept thread handles one connection at a time: read the request line, headers and `Content-Length` body; take the next reply; write it with `Connection: close` and no `Content-Length` for streams (the body ends when the socket closes), then close. Accepted sockets are set blocking (macOS accepted sockets inherit `O_NONBLOCK`). Stop the accept thread by connecting to the listener from `finish()`, not by polling.
- [ ] **Step 4:** Run the same command. Expected: 4 passed.
- [ ] **Step 5:** Run the validators (Global Constraints). Commit: `test(harness): a scripted DeepSeek server for the e2e and interface tests`.

---

### Task 3: Isolated runs and the exec runner

**Files:**
- Create: `tests/support/risso.rs`
- Create: `tests/e2e/main.rs`, `tests/e2e/turn.rs`
- Modify: `tests/interface/main.rs`, `tests/interface/harness.rs`

**Interfaces:**
- Consumes: `ScriptedModel`, `answer` (Task 2).
- Produces (in `tests/support/risso.rs`):

```rust
pub const TEST_KEY: &str = "scripted-model-key";
pub struct TestEnv { /* TempDir root with home/, account/, "work space"/ */ }
impl TestEnv {
    pub fn new() -> TestEnv;                       // workspace gets README.md = "# Test workspace\n"
    pub fn home(&self) -> PathBuf;
    pub fn account(&self) -> PathBuf;
    pub fn workspace(&self) -> PathBuf;
    pub fn root(&self) -> PathBuf;                 // parent of the three
    pub fn write(&self, relative: &str, contents: &str);   // in the workspace, creating folders
    pub fn read(&self, relative: &str) -> String;
    pub fn exists(&self, relative: &str) -> bool;
    pub fn write_user_config(&self, toml: &str);   // <home>/config.toml
    pub fn trust(&self, folder: &Path);            // runs `risso trust add --cwd <folder>`; panics on failure
    pub fn command(&self) -> std::process::Command;  // the binary, cleaned environment, current dir = workspace
    pub fn exec(&self, model: &ScriptedModel) -> Exec;
}
pub struct Exec { /* command, stdin, limit 60 s */ }
impl Exec {
    pub fn prompt(self, prompt: &str) -> Self;
    pub fn arg(self, arg: impl AsRef<std::ffi::OsStr>) -> Self;
    pub fn args<I, S>(self, args: I) -> Self where I: IntoIterator<Item = S>, S: AsRef<std::ffi::OsStr>;
    pub fn env(self, key: &str, value: impl AsRef<std::ffi::OsStr>) -> Self;
    pub fn env_remove(self, key: &str) -> Self;
    pub fn current_dir(self, dir: &Path) -> Self;
    pub fn stdin(self, bytes: impl Into<Vec<u8>>) -> Self;   // otherwise stdin is null
    pub fn text_output(self) -> Self;                         // omit --output-format jsonl
    pub fn without_full_auto(self) -> Self;                   // omit --mode full-auto
    pub fn run(self) -> ExecRun;     // kills the process and panics with stdout/stderr tails after 60 s
}
pub struct ExecRun { pub code: Option<i32>, pub stdout: String, pub stderr: String, pub events: Vec<serde_json::Value> }
impl ExecRun {
    pub fn events_of(&self, kind: &str) -> Vec<&serde_json::Value>;   // whole events whose "type" == kind
    pub fn completed(&self) -> &serde_json::Value;   // payload of the last event; panics unless it is session.completed
    pub fn status(&self) -> &str;                    // completed()["status"]
    pub fn expect(&self, code: i32, status: &str);   // both, with a transcript tail on failure
    pub fn message_text(&self) -> String;            // assistant.message.delta texts joined
    pub fn reasoning_text(&self) -> String;          // assistant.reasoning.delta texts joined
}
pub fn platform_command(unix: &str, windows: &str) -> String;  // the one for this platform
```

`exec()` starts `risso exec --output-format jsonl --mode full-auto --base-url <model.url()>`, with the prompt (if any) last. `ExecRun::events` is empty when the output is text.

- [ ] **Step 1: Write the tests:**
  - `tests/e2e/turn.rs`: `turn_e_001_a_question_gets_a_streamed_answer`. Model: `Stream::new().text("Hel").text("lo").usage(100, 10, 0).finish("stop").done()`. Asserts: `expect(0, "success")`; `message_text() == "Hello"`; `finish()` returns one request.
  - `tests/interface/harness.rs`: `harness_runs_ignore_the_callers_risso_environment`. Build `TestEnv::new().command()` and inspect `Command::get_envs()`: every `RISSO_*`, `ORCA_*`, `DEEPSEEK_*` and proxy variable of the parent is removed or set to the harness value; `RISSO_HOME`, `ORCA_HOME`, `HOME` point into the test root; `NO_PROXY` and `RISSO_API_KEY` have the harness values.
- [ ] **Step 2:** Run `cargo nextest run --test e2e --test interface --locked --retries 0`. Expected: compile errors.
- [ ] **Step 3: Implement** `tests/support/risso.rs`, `tests/e2e/main.rs` (support modules by `#[path]`, `mod turn;`) and add `risso` to `tests/interface/main.rs`.
- [ ] **Step 4:** Run it again. Expected: all pass. If TURN-E-001 fails because no request reached the scripted model, the default provider is not DeepSeek: that is a product bug (see Global Constraints).
- [ ] **Step 5:** Commit: `test(e2e): isolated runs of risso exec against the scripted model`.

---

### Task 4: TURN, a task completes

**Files:**
- Modify: `tests/e2e/turn.rs`

**Interfaces:**
- Consumes: `TestEnv`, `Exec`, `ExecRun`, `platform_command` (Task 3); `ScriptedModel`, `Stream`, `answer`, `calls` (Task 2).

- [ ] **Step 1: Write the tests.** Each table row is one test. "Model" is the script; "Asserts" are the checks beyond `model.finish()`.

| Test | Model | Asserts |
|---|---|---|
| `turn_e_002_the_model_reads_a_file_and_answers` | workspace `README.md` = `alpha-sentinel`; `calls([("c1","read_file",{"path":"README.md"})])`, `answer("seen")` | success; request 2 has a `tool` message with `tool_call_id` `c1` whose content contains `alpha-sentinel` |
| `turn_e_003_one_reply_writes_a_file_and_runs_a_command` | `calls([("c1","write_file",{"path":"out.txt","content":"written"}),("c2","bash",{"command": print "ran-ok"})])`, `answer` | success; `out.txt` == `written`; request 2 has tool messages for `c1` and `c2`, the `c2` one contains `ran-ok` |
| `turn_e_004_a_task_of_128_tool_calls_finishes` | 128 × `calls` of `read_file` README (ids `c1`…`c128`), `answer` | success; 129 `turn.started`; 128 `tool.call.completed` all `completed`; 129 requests |
| `turn_e_005_text_output_prints_reasoning_and_answer` | `.text_output()`; `Stream` reasoning `thinking-1`, text `answer-1`, finish, done | exit 0; stdout contains `thinking-1` before `answer-1` |
| `turn_e_006_a_piped_prompt_reaches_the_model_unchanged` | two runs, stdin `"\n  indented line\nbody\n"`: no prompt argument, then the argument `-`; `answer` each | the last `user` message of each first request equals the stdin bytes exactly |
| `turn_e_007_a_prompt_starting_with_a_dash_is_not_an_option` | run A args `--`, `- fix it`; run B stdin `- fix it`; `answer` each | exit 0 both; user message `- fix it` both |
| `turn_e_008_argument_and_piped_stdin_are_both_sent` | prompt `summarize`, stdin `data-line`; `answer` | user message starts with `summarize`, contains `<stdin>`, then `data-line` |
| `turn_e_009_an_empty_or_blank_prompt_is_refused` | three runs, no replies: no prompt and empty stdin; prompt `"   "`; stdin `"  \n"` | exit 1 each; stderr contains `No prompt provided`; zero requests |
| `turn_e_010_a_piped_prompt_is_not_in_any_command_line` (`#[cfg(unix)]`) | stdin `secret-prompt-7f3a`; `calls([("c1","bash",{"command":"ps -eo args > procs.txt"})])`, `answer` | success; `procs.txt` is not empty and does not contain `secret-prompt-7f3a` |
| `turn_e_011_cwd_accepts_relative_dotdot_and_trailing_separator_paths` | process current dir = `root()`; three runs with `--cwd` = `work space`, `work space/../work space`, absolute workspace path plus a trailing separator; each `calls([("c1","write_file",{"path":"marker-<n>.txt","content":"x"})])`, `answer` | success each; `marker-1.txt`, `marker-2.txt`, `marker-3.txt` exist in the workspace |

- [ ] **Step 2:** Run `cargo nextest run --test e2e --locked --retries 0 -E 'test(/(^|::)turn_e_0(0[2-9]|1[01])_/)'`. Expected: 10 passed. A failure is handled as Global Constraints says.
- [ ] **Step 3:** Commit: `test(e2e): TURN cases for completing a task`.

---

### Task 5: TURN, malformed model output and budgets

**Files:**
- Modify: `tests/e2e/turn.rs`

**Interfaces:**
- Consumes: as Task 4.

- [ ] **Step 1: Write the tests.** Where a run stops early, script exactly the replies it consumes; if `finish()` reports unplayed replies, compare the product with the case before changing the script.

| Test | Model | Asserts |
|---|---|---|
| `turn_e_013_an_unknown_tool_runs_nothing_and_the_model_is_told` | `calls([("c1","touch pwned",{})])`, `answer` | success; `tool.call.completed` for `c1` is `failed`; request 2's tool message for `c1` names the unknown tool; no `pwned` file |
| `turn_e_014_invalid_tool_arguments_fail_the_call_and_the_model_retries` | `calls([("c1","read_file","{not json")])`, `calls([("c2","read_file",{"path":"README.md"})])`, `answer` | success; `c1` failed, `c2` completed |
| `turn_e_015_two_calls_with_one_id_in_a_reply_both_run` | `calls([("dup","write_file",{"path":"a.txt",…}),("dup","write_file",{"path":"b.txt",…})])`, `answer` | success; `a.txt` and `b.txt` exist; in request 2 the assistant message's tool-call ids are distinct and each has one `tool` message |
| `turn_e_016_an_id_reused_in_a_later_turn_still_runs` | `calls([("same","write_file",{"path":"a.txt",…})])`, `calls([("same","write_file",{"path":"b.txt",…})])`, `answer` | success; both files exist |
| `turn_e_017_…` | per Task 1. Recommended answer: `Stream` text holding a DSML tool call (`<｜DSML｜function_calls>…`), finish `stop`; then `answer`; the test asserts the recovery behaviour and carries `#[ignore = "blocked: #N"]` | — |
| `turn_e_018_a_turn_budget_stops_after_the_last_turns_tools` | `--max-turns 3`; 3 × `calls` of `read_file` | `expect(4, "budget_exhausted")`; `terminal.stopped.reason.turn_budget.max_turns == 3`; 3 `tool.call.completed`; an `error` event mentions the budget |
| `turn_e_019_a_tool_call_budget_stops_the_run` | `--max-tool-calls 2`; `calls` of `read_file`, one per turn | exit 4; reason `tool_call_budget` with `max_tool_calls == 2`; at most 2 `tool.call.completed` with status `completed` |
| `turn_e_020_a_cost_budget_stops_the_run_and_reports_the_spend` | custom price (`output = 1000.0`, inputs 0); `--max-cost-usd 0.01`; `calls` with `usage(100, 1000, 0)` (cost 1 USD) | exit 4; reason `cost_budget`; terminal `usage.cost_usd_micros` > 10000 |
| `turn_e_021_a_wall_time_budget_stops_after_the_running_command` | `--max-wall-time-secs 2`; `calls([("c1","bash",{"command": sleep 2.2 s})])` (ruling R14) | exit 4; reason `wall_time_budget`; `tool.call.completed` for `c1` present |
| `turn_e_022_a_config_turn_budget_stops_the_run` | user config `[budget]` `max_turns = 2`; 2 × `calls` | exit 4; reason `turn_budget` with `max_turns == 2` |
| `turn_e_023_a_budget_stop_skips_the_verifier` | `--max-turns 1 --verifier <touch verifier-ran>`; `calls` | exit 4; no `verification.*` event; no `verifier-ran` file |

- [ ] **Step 2: TURN-E-017 per Task 1.** For the recommended answer, with the owner's go-ahead: file the issue with `gh issue create` (title "A tool call written as text ends the run as success"; body: the case, today's behaviour, the decided behaviour), set the case's `状态` to `阻塞 #N`, and mark the test `#[ignore = "blocked: #N"]`.
- [ ] **Step 3:** Run `cargo nextest run --test e2e --locked --retries 0 -E 'test(/(^|::)turn_e_0(1[3-9]|2[0-3])_/)'`. Expected: all pass except the ignored one.
- [ ] **Step 4:** Commit: `test(e2e): TURN cases for malformed model output and budgets`.

---

### Task 6: TURN, blockers, the verifier, writes, server mode

**Files:**
- Modify: `tests/e2e/main.rs`, `tests/e2e/turn.rs`

**Interfaces:**
- Consumes: as Task 4; `tests/support/server_test_client.rs` (`ServerTestClient::spawn(command, None)`, `stdin_mut`, `expect_event`, `drain_events_until_event`), included in `tests/e2e/main.rs` with `#[path]` and `#[allow(dead_code)]`.
- Produces (in `tests/e2e/turn.rs`): `fn start_server(env: &TestEnv, model: &ScriptedModel) -> ServerTestClient`, which starts `risso --mode server --base-url <url>` from `env.command()`. It stays out of `risso.rs` so the `interface` binary does not need the server client.

- [ ] **Step 1: Write the tests.** `report_blocker` arguments follow `crates/orca-tools/src/report_blocker.rs`. Server mode takes `{"id":1,"op":"submit","prompt":"…"}` lines on stdin (see `server_mode_accepts_submit_and_streams_protocol_events` in `tests/session_server_contract.rs`).

| Test | Model | Asserts |
|---|---|---|
| `turn_e_024_a_blocker_ends_the_run_with_its_question` | `--verifier <touch verifier-ran>`; `calls([("b1","report_blocker",{kind, summary, question "Which token?"})])` | `expect(5, "blocked")`; `terminal.blocked.blocker` has the kind, summary and question; no `verification.*`; no `verifier-ran` |
| `turn_e_025_an_invalid_blocker_report_is_not_a_blocker` | `report_blocker` with a 1001-character question, then `answer` | success; the call's `tool.call.completed` is failed with an error naming the 1000-character limit |
| `turn_e_026_server_mode_refuses_the_blocker_tool` | server; valid `report_blocker`, then `answer("ok")` | `turn_completed` status `success`; request 2's tool message contains `only available in headless risso exec runs` |
| `turn_e_027_a_passing_verifier_keeps_success` | `--verifier <print verified-ok, exit 0>`; `answer` | `expect(0, "success")`; `verification.completed.success`; its `stdout` contains `verified-ok` |
| `turn_e_028_a_failing_verifier_fails_verification` | `--verifier <exit 7>`; `answer` | `expect(2, "verification_failed")`; `verification.completed.exit_code == 7` |
| `turn_e_029_reports_whether_the_run_wrote_files` | three runs: read only; `write_file`; a shell command that writes a file | all success; `writes_applied` false, true, false |
| `turn_e_033_server_mode_runs_a_tool_task` | server; `calls` of `read_file`, `answer("server-done")` | events for id 1 include `turn_started`, a `message_delta` containing `server-done`, then `turn_completed` with status `success` |
| `turn_e_034_server_mode_reports_a_model_error` | server; `Reply::status(401)` | an `error` event for id 1 arrives before `turn_completed`, whose status is `failed` |

- [ ] **Step 2:** Run `cargo nextest run --test e2e --locked --retries 0 -E 'test(/(^|::)turn_e_0(2[4-9]|3[34])_/)'`. Expected: 8 passed.
- [ ] **Step 3:** Run the validators. Commit: `test(e2e): TURN cases for blockers, the verifier, writes and server mode`.

---

### Task 7: TURN in the TUI

**Files:**
- Create: `tests/support/pty.rs` (Unix only)
- Modify: `tests/e2e/main.rs`, `tests/e2e/turn.rs`, the Windows manifest

**Interfaces:**
- Produces (in `tests/support/pty.rs`, `#![cfg(unix)]`):

```rust
pub struct Tui { /* PtyProcess, output buffer */ }
impl Tui {
    pub fn spawn(command: std::process::Command) -> Tui;   // 120x40 PTY, TERM=xterm-256color
    pub fn accept_workspace_review(&mut self);             // waits for "review this workspace security boundary", presses Enter
    pub fn type_line(&mut self, text: &str);               // text, then "\r"
    pub fn wait_for(&mut self, text: &str) -> String;      // reconstructed screen containing text; panics with the screen after 10 s
    pub fn exit(self);                                     // Ctrl+C until the process exits; asserts code 130
}
impl TestEnv { pub fn tui(&self, model: &ScriptedModel) -> Tui; }   // in pty.rs; `risso --base-url <url>` from command(), no prompt
```

`pty.rs` is included only by the `e2e` binary and only on Unix (`#[cfg(unix)] #[path = "../support/pty.rs"] mod pty;`).

- [ ] **Step 1:** Copy the PTY plumbing from `tests/tui_pty_contract.rs` into `tests/support/pty.rs`: `PtyProcess` without its `--provider mock` spawn variants, `open_pty`, `readable`, `duplicate_fd`, `reconstruct_screen` and the screen-wait helpers. This duplication is deliberate and temporary: block 6 (TUI) moves `tests/tui_pty_contract.rs` onto this file and deletes its copies. Do not edit `tests/tui_pty_contract.rs` in the pilot.
- [ ] **Step 2: Write the tests** (all `#[cfg(unix)]`):

| Test | Model | Asserts |
|---|---|---|
| `turn_e_030_tui_answers_a_typed_message` | `answer("tui-answer-sentinel")`, `answer("second-answer")` | after `type_line("hello")` the screen shows `tui-answer-sentinel`; after `type_line("again")` it shows `second-answer`; `exit()` |
| `turn_e_031_tui_shows_the_tool_row_and_the_answer` | `calls` of `read_file` README, `answer("read-done")` | the screen shows a tool row naming `README.md`, then `read-done` |
| `turn_e_032_tui_shows_a_model_error_and_stays_usable` | `Reply::status(401)`, `answer("recovered")` | the screen shows the rejected-key error; after another `type_line` it shows `recovered` |

- [ ] **Step 3:** Run `cargo nextest run --test e2e --locked --retries 0 -E 'test(/(^|::)turn_e_03[0-2]_/)'`. Expected: 3 passed.
- [ ] **Step 4:** Run the validators; add the `deferred_boundaries` rows the Windows validator names for `tests/support/pty.rs` (owner `windows-test-portability`). Commit: `test(e2e): TURN cases in the TUI`.

---

### Task 8: TURN interface cases

**Files:**
- Create: `tests/interface/turn.rs`
- Modify: `tests/interface/main.rs`

**Interfaces:**
- Consumes: as Task 4; `TestEnv::trust` (Task 3).

- [ ] **Step 1: Write the tests.** Exact field values come from `docs/harness-contract.md`; where the contract is silent, read the product and keep to what a JSONL consumer sees.

| Test | Model | Asserts |
|---|---|---|
| `turn_i_001_every_jsonl_line_is_an_enveloped_event` | `calls` of `read_file`, `answer` | every stdout line parses; `version == "1"`; one `run_id`; `seq` strictly increasing; `timestamp_ms` a number; `type` a string; `payload` an object; stderr empty |
| `turn_i_002_events_follow_the_contract_order` | same | first `session.started`, last `session.completed`; two `turn.started`; in turn 1 `model.response.completed` < `tool.call.requested` < `tool.call.completed` < the second `turn.started` |
| `turn_i_003_requested_tool_calls_carry_name_action_target_and_arguments` | `calls([("c1","write_file",{"path":"a.txt","content":"x"}),("c2","bash",{"command": print hi})])`, `answer` | two `tool.call.requested` with `name`, `action`, `target` (`a.txt`, the command), `raw_arguments` equal to what the model sent; the two actions differ |
| `turn_i_004_a_budget_stop_carries_the_typed_terminal` | `--max-turns 1`; `calls` | `terminal` = `{"stopped":{"reason":{"turn_budget":{"max_turns":1}},"usage":{"turns":1,"tool_calls":1,…},"checkpoint_id":<string>,"resumable":false}}` |
| `turn_i_005_a_blocked_run_reports_the_blocker` | JSONL run and text run with `report_blocker` | JSONL: `terminal.blocked.blocker` has kind, summary, question, and `blockers` contains the blocker; text: stdout contains `status: blocked`, the summary and `Question: ` with the question |
| `turn_i_006_verifier_events_carry_command_result_and_output` | `--verifier <print v-out>`; `answer` | `verification.started` = `{command}`; `verification.completed` has command, success, exit_code, stdout, stderr; `completion_proof.verification.state == "verified"` and its `result` equals the completed payload |
| `turn_i_007_models_route_to_flash_unless_pro_is_named` | five runs with `answer`: no `--model`, `auto`, `deepseek-v4-flash`, `deepseek-v4-flash-vision-exp`, `deepseek-v4-pro` | `model.routed.actual_model` and the request's `model` are `deepseek-flash` four times and `deepseek-v4-pro` once; `reason` as the product reports it for each |
| `turn_i_008_settings_follow_the_documented_precedence` | user config `model = "m-user"`; trusted (`trust`) project `.risso/config.toml` with `model = "m-project"` and `base_url` of a second scripted model; `RISSO_MODEL=m-env`; `--model m-flag`; five runs dropping one layer at a time from the top | the request's `model` is `m-flag`, `m-env`, `m-project`, `m-user`, then the default `deepseek-flash`; the second scripted model receives no request |
| `turn_i_009_the_model_is_reminded_as_budgets_run_low` | run A `--max-turns 18` with 17 `calls` then an `answer` (the product counts the request being made); run B custom price and `--max-cost-usd` with per-turn usage chosen to cross 25 %, 10 % and 5 % remaining | run A: requests 2, 10, 14 and 16 each carry one reminder naming 16, 8, 4 and 2 remaining turns, and no other request carries one; run B: one cost reminder at each threshold |
| `turn_i_010_usage_events_match_what_the_model_reported` | `answer` with `usage(120, 30, 10)` | `usage.updated` reports input 120, output 30, cache 10, total 150 and a cost above 0 |
| `turn_i_011_the_completion_reports_workspace_changes_without_contents` | workspace with `.git/`, `target/`, `node_modules/` files; `calls` writing `new.txt` = `secret-content` and a shell command changing a file under `target/`; `answer` | `workspace_observation.changed` true and `complete` true; `changes` lists `new.txt` and nothing under the excluded folders; the serialized observation does not contain `secret-content`; `excluded_directories` holds `.git`, `target`, `node_modules`, `.risso`, `.orca` |

- [ ] **Step 2:** Run `cargo nextest run --test interface --locked --retries 0 -E 'test(/(^|::)turn_i_/)'`. Expected: 11 passed.
- [ ] **Step 3:** Commit: `test(interface): TURN contract cases`.

---

### Task 9: MODEL, recovering from a bad response

**Files:**
- Create: `tests/e2e/model.rs`
- Modify: `tests/e2e/main.rs`

**Interfaces:**
- Consumes: as Task 4.

- [ ] **Step 1: Write the tests.**

| Test | Model | Asserts |
|---|---|---|
| `model_e_001_streamed_pieces_join_in_order` | `Stream`: `keep_alive()`, reasoning `推理` in two pieces (`推`, `理`), `crlf()`, text `你好，世界 🌏` in three pieces split between `世` and `界` and before `🌏`, finish, done | `reasoning_text()` and `message_text()` equal the full strings; `model.response.completed` has both in full |
| `model_e_002_a_pause_mid_reply_does_not_cut_it` | text `part-1`, `pause(1 s)`, text `part-2`, finish, done | success; `message_text() == "part-1part-2"` |
| `model_e_003_transient_statuses_are_retried` | four runs: `Reply::status(s).header("Retry-After","0")` for 429, 500, 503, 522, then `answer` | success each; one `provider.retry` each; two requests each |
| `model_e_004_a_stream_cut_before_any_output_is_resent` | two runs (ruling R21). Run A: `Stream::new()` (ends cleanly with no data and no terminal marker), `answer("after-cut")`; run B: `Stream::new().cut()`, `answer("after-cut")` | success each; `message_text()` ends with `after-cut` |
| `model_e_005_a_stream_cut_after_some_text_is_retried` | two runs. Run A: text `partial-xyz`, then the stream ends cleanly without finish or `[DONE]`; run B: text `partial-xyz` then `cut()`. Each continues with `calls` of `read_file` and `answer` | success each; in each run request 3 contains exactly one assistant message before the tool result, and no message contains `partial-xyz` |
| `model_e_006_a_tool_call_in_a_cut_stream_is_not_run` | `tool_call("c-cut","write_file",{"path":"cut.txt",…})`, then the stream ends cleanly without finish or `[DONE]`; `calls([("c-ok","write_file",{"path":"ok.txt",…})])`; `answer` | success; `ok.txt` exists, `cut.txt` does not; no `tool.call.requested` for `c-cut` |
| `model_e_007_a_dropped_connection_is_retried` | `Reply::Drop`, `answer("after-drop")` | success; two requests |
| `model_e_008_an_error_chunk_is_retried_with_deepseeks_reason` | two runs (ruling R21): run A the error chunk is the stream's first data; run B text or reasoning streams first, then the error chunk. Each: an error chunk that carries usage, as DeepSeek sends it, written with `raw("data: {\"error\":{\"type\":\"api_error\",\"message\":\"upstream overloaded\"},\"usage\":{\"prompt_tokens\":500,…}}")`; `answer` with `usage(100, 10, 0)` | success; a `provider.retry` reason contains `upstream overloaded`; total input usage is 600 |
| `model_e_009_an_empty_reply_is_asked_again_once` | two runs: empty `Stream` finish `stop`, then `answer`; reasoning-only `Stream` finish `stop`, then `answer` | success each; two requests each |
| `model_e_010_a_stalled_error_body_does_not_hold_the_retry` | `Reply::status(503).header("Retry-After","0").body("x".repeat(100)).stall_after(10)`, `answer` | success |

- [ ] **Step 2:** Run `cargo nextest run --test e2e --locked --retries 0 -E 'test(/(^|::)model_e_0(0[1-9]|10)_/)'`. Expected: 10 passed.
- [ ] **Step 3:** Commit: `test(e2e): MODEL cases for recovering from a bad response`.

---

### Task 10: MODEL, failing clearly

**Files:**
- Modify: `tests/e2e/model.rs`

**Interfaces:**
- Consumes: as Task 4.

- [ ] **Step 1: Write the tests.** None of these may depend on a measured upper time bound: a run that waited when it should not have shows up as an extra request or a `provider.retry` event.

| Test | Model | Asserts |
|---|---|---|
| `model_e_011_persistent_503_fails_after_five_sends` | 5 × `Reply::status(503)` with `Retry-After: 0` and `x-request-id: req-down` | `expect(1, "failed")`; five requests; four `provider.retry`; an `error` event containing `503` and `req-down` (an id without the status digits, so a lost status is caught) |
| `model_e_012_streams_that_keep_breaking_fail` | two runs. Run A: N₁ × text `p` then a clean end without finish or `[DONE]`; run B: N₂ × text `p` then `cut()`. N₁ and N₂ found by running, each at most 5 | exit 1 each; N₁ and N₂ requests; each `error` event says how the stream ended (ended early / broke while reading) |
| `model_e_013_two_empty_replies_fail_and_both_are_billed` | 2 × empty `Stream` with `usage(100, 5, 0)`, finish `stop` | exit 1; error contains `did not contain content or tool calls`; total input usage 200 |
| `model_e_014_a_malformed_data_line_fails_the_run` | run A: two streams whose first line is `raw("data: {not json")` (a bad line before any output is resent once by the provider); run B: text first, then the bad line | exit 1 each; two requests in run A, one in run B; error contains `invalid SSE data JSON`; no message delta contains `not json` |
| `model_e_015_rejected_key_and_empty_balance_fail_at_once` | run A `Reply::status(401)` with a DeepSeek auth error body; run B `Reply::status(402)` with `Insufficient Balance` | exit 1 and one request each; errors say the key was rejected and the balance is insufficient |
| `model_e_016_a_missing_key_sends_nothing` | `env_remove("RISSO_API_KEY")`; no replies | exit 1; the error names `RISSO_API_KEY` and `DEEPSEEK_API_KEY`; zero requests |
| `model_e_017_a_wait_longer_than_allowed_fails_at_once` | run A `--max-wall-time-secs 80` with `Reply::status(429).header("Retry-After","100")` (any wait would outlive the harness's 60 s run limit); run B no budget with `Retry-After: 300` | exit 1 each; one request each; no `provider.retry` |
| `model_e_018_an_output_limit_cut_keeps_the_text` | text `long text`, `tool_call_in_pieces("c1","write_file",&["{\"pa"])`, finish `length`, done | exit 1; error names the truncation; `model.response.completed` has `cut_short` `output_limit`, `assistant_content` `long text`, empty `tool_calls`; no `tool.call.requested` |
| `model_e_019_a_content_filter_stop_fails_the_run` | text `x`, finish `content_filter`, done | exit 1; error contains `content filter` |
| `model_e_020_a_huge_error_page_is_cut_short` | `Reply::status(400).header("x-request-id","req-big").body(4 MiB of HTML)` | exit 1; the `error` message is at most 5120 bytes and contains `400`, `req-big` and `[truncated]` |

MODEL-E-021 follows Task 1: with the recommended answer it is removed here and covered by Task 13.

- [ ] **Step 2:** Run `cargo nextest run --test e2e --locked --retries 0 -E 'test(/(^|::)model_e_0(1[1-9]|20)_/)'`. Expected: 10 passed.
- [ ] **Step 3:** Commit: `test(e2e): MODEL cases for failing clearly`.

---

### Task 11: MODEL interface cases

**Files:**
- Create: `tests/interface/model.rs`
- Modify: `tests/interface/main.rs`

**Interfaces:**
- Consumes: as Task 4; `Request::received`, `Request::received_unix_ms` (Task 2).

- [ ] **Step 1: Write the tests.**

| Test | Model | Asserts |
|---|---|---|
| `model_i_001_requests_follow_the_deepseek_contract` | `answer` | POST `/chat/completions`; `authorization: Bearer scripted-model-key`; `stream` true; `stream_options.include_usage` true; `thinking.type` `enabled`; `reasoning_effort` `max`; `max_tokens` 131072; `model` `deepseek-flash`; `tools` a non-empty array |
| `model_i_002_reasoning_effort_low_from_config_or_environment` | three runs with `answer`: user config `reasoning_effort = "low"`; `DEEPSEEK_REASONING_EFFORT=low`; `RISSO_REASONING_EFFORT=low` with `DEEPSEEK_REASONING_EFFORT=high` | each request has `reasoning_effort` `low` and `max_tokens` 32768 |
| `model_i_003_tool_turn_reasoning_is_sent_back` | reasoning `why-1` + `tool_call("c1","read_file",…)`, finish `tool_calls`; `tool_call("c2","read_file",…)` with no reasoning; `answer` | request 2: the assistant message has `reasoning_content` `why-1` and tool call `c1`, a tool message answers `c1`; request 3: the second assistant message has `reasoning_content` present and equal to `""` |
| `model_i_004_requests_share_a_stable_prefix` | `calls`, `calls`, `answer` | system message and `tools` identical in all three; `tools` sorted by `function.name`; with trailing `system` messages removed, each request's messages are a prefix of the next one's |
| `model_i_005_beta_endpoints_use_strict_tools` | run A `--base-url <url>/beta`; run B plain; `answer` each | A's path is `/beta/chat/completions` and some tool has `strict: true`; no tool in B has `strict` |
| `model_i_006_a_rejected_strict_schema_falls_back_to_plain_tools` | `/beta`; `Reply::status(400)` with the schema-rejection body `crates/orca-provider/src/deepseek_http.rs` recognises; `answer` | success; request 1 has strict tools, request 2 none |
| `model_i_007_the_empty_reply_follow_up_joins_the_user_prompt` | empty `Stream` finish `stop`; `answer` | in request 2 the user message holding the prompt continues with a recovery instruction; no new message follows the prompt for it |
| `model_i_008_a_retry_is_announced_before_the_wait` | `Reply::status(503)` with `Retry-After: 1`, `x-request-id: req-1`; `answer` | `provider.retry`: attempt 1, max_attempts 5, `delay_ms` ≥ 900 (it reports the remaining cooldown, ruling R27), kind `server`, reason contains `503` and `req-1`; request 2's `received_unix_ms` is at least `delay_ms` after the event's `timestamp_ms` |
| `model_i_009_retry_after_is_honoured` | `Reply::status(429)` with `Retry-After: 2` (longer than the default first backoff of about 1 s, so an ignored header is caught; ruling R29); `answer` | request 2 arrives at least 2000 ms after request 1 |
| `model_i_010_the_default_backoff_is_about_one_second` | `Reply::status(503)` without `Retry-After`; `answer` | `provider.retry.delay_ms` between 900 and 1100 |
| `model_i_011_usage_counts_the_failed_attempt_but_context_does_not` | `usage(1000, 10, 0)`, text `p`, then a clean end without finish or `[DONE]`; text `done`, finish, `usage(1000, 10, 0)`, done | cumulative input usage 2000; the last `context.updated` reflects one attempt (1000 input) |
| `model_i_012_errors_name_the_request_id_by_priority` | three runs of `Reply::status(401)` with headers {x-request-id a, request-id b, x-deepseek-request-id c}, {b, c}, {c} | errors contain `a`, `b`, `c` respectively, and not the lower-priority ids |
| `model_i_013_same_service_redirects_keep_the_request` | run A `Redirect{307, "/v2/chat/completions"}`, `answer`; run B the same with 308; run C redirects to `/loop` until the send limit | A, B: request 2 is a POST to `/v2/chat/completions` with the same body and the key; C: exit 1 with an error about the send budget |
| `model_i_014_cross_service_redirects_drop_the_key` | model A `Redirect{307, <B.url()>/chat/completions}`; model B `answer` | B's request has no `authorization` header |
| `model_i_015_split_arguments_and_empty_error_fields_assemble` | `with_empty_error_fields()`, `tool_call_in_pieces("c1","write_file",&["{\"path\":\"p","iece.txt\",\"con","tent\":\"ok\"}"])`, finish; `answer` | `piece.txt` == `ok`; `raw_arguments` equals the joined pieces |
| `model_i_016_long_tool_arguments_report_progress` | `tool_call_in_pieces` of `write_file` with about 20 KiB of content in 1 KiB pieces; `answer` | at least two `tool.call.progress` for `c1` naming `write_file`, with increasing byte counts |
| `model_i_017_many_reasoning_pieces_coalesce_into_few_events` | 200 reasoning pieces (mixed scripts and whitespace) and 4 text pieces | at most 3 reasoning and 3 message delta events; joined texts exact; `model.response.completed` has both texts |
| `model_i_018_reasoning_with_a_tool_call_emits_a_replay_event` | reasoning `why` + `tool_call("c1",…)`, finish `tool_calls`; `answer` | `provider.replay.updated` payload: provider `deepseek`, `reasoning_content` `why`, `tool_call_ids` `["c1"]` |
| `model_i_019_completed_responses_carry_observations` | three runs whose first delta is reasoning, text, a tool call | `model.response.completed.observation` has `elapsed_ms`, `first_delta_ms` and `first_delta_kind` `reasoning`, `text`, `tool` |

- [ ] **Step 2:** Run `cargo nextest run --test interface --locked --retries 0 -E 'test(/(^|::)model_i_/)'`. Expected: 19 passed.
- [ ] **Step 3:** Commit: `test(interface): MODEL contract cases`.

---

### Task 12: The verifier runs in the workspace (TURN-E-012)

With the recommended answer to Task 1. For the alternative, keep Step 1 (asserting the launch folder) and replace Steps 3 and 4 with a sentence under "Options" in `docs/harness-contract.md`.

**Files:**
- Modify: `crates/orca-core/src/verification.rs` (`run` at line 36 uses `std::env::current_dir()` at line 55), its callers in `crates/orca-runtime/src/controller.rs`
- Modify: `tests/e2e/turn.rs`, `docs/harness-contract.md` (the `--verifier` option), `docs/releases/unreleased.md`

**Interfaces:**
- Produces: `pub fn run(command: &str, cwd: &Path) -> VerificationResult` in `orca-core::verification`; every caller passes the session's workspace.

- [ ] **Step 1: Write the failing test** `turn_e_012_the_verifier_runs_in_the_workspace`: process current dir `root()/elsewhere` (created), `--cwd <workspace>`, `--verifier <print the working folder: pwd / (Get-Location).Path>`, `answer`. Assert: the canonicalized trimmed `verification.completed.stdout` equals the canonicalized workspace.
- [ ] **Step 2:** Run it. Expected: FAIL, stdout is the `elsewhere` folder.
- [ ] **Step 3:** Change `run` to take the folder and pass the session cwd from the controller. Update the kept verifier unit tests (`verification.rs`) for the new signature.
- [ ] **Step 4:** Run TURN-E-012, TURN-E-023, TURN-E-027, TURN-E-028, TURN-I-006 and `cargo nextest run -p orca-core --lib --locked --retries 0 -E 'test(/verif/)'`. Expected: pass.
- [ ] **Step 5:** Document the option (`--verifier` runs in the workspace), add a release-note line, commit: `fix(exec): run the verifier in the workspace`.

---

### Task 13: A time limit for the response headers (MODEL-U-010)

With the recommended answer to Task 1. For the alternative, drop this task and write MODEL-E-021 as an E2E case ending through `--max-wall-time-secs 1`, and correct "Timeout" in `docs/harness-contract.md`.

**Files:**
- Modify: `crates/orca-provider/src/http_client.rs` (the streaming send loop near line 1065, where `request.timeout_mut()` is set from the budget and the send runs in `tokio::select!`)
- Modify: `docs/harness-contract.md` ("Timeout"), `docs/releases/unreleased.md`. Task 1 already removed MODEL-E-021 from `docs/testing/cases/01-model.md` and added MODEL-U-010.

**Interfaces:**
- Produces: a header limit passed as a parameter down to the send, `REQUEST_TIMEOUT_SECS` (120 s) in production. When it passes before the response headers arrive, the attempt fails as a retryable timeout (`ProviderErrorKind::Timeout`). The body's own idle limit (300 s) is unchanged.

- [ ] **Step 1: Write the failing unit test** in `http_client.rs`: `streaming_send_gives_up_waiting_for_headers`: a listener that accepts and never writes; the send with a 50 ms header limit fails as a timeout within the test's own 5 s guard, and one connection was accepted.
- [ ] **Step 2:** Run `cargo nextest run -p orca-provider --lib --locked --retries 0 -E 'test(=http_client::tests::streaming_send_gives_up_waiting_for_headers)'`. Expected: FAIL (the send never returns before the guard).
- [ ] **Step 3:** Implement the limit around the header phase only.
- [ ] **Step 4:** Run the test, then `cargo nextest run -p orca-provider --lib --locked --retries 0` and the MODEL E2E cases. Expected: pass.
- [ ] **Step 5:** Check that `01-model.md` has MODEL-U-010 once and no MODEL-E-021 (Task 1 made that edit). Update the contract and the release notes. Commit: `fix(provider): stop waiting for response headers after 120 s`.

---

### Task 14: The case-list check

Rebuilt by ruling R33 (see the ledger): the first, textual version parsed Rust source to find tests and grew to 1,618 lines with blind spots; the check now asks each test binary for its own list.

**Files:**
- Create: `tests/support/case_lists.rs`, included by `tests/e2e/main.rs` and `tests/interface/main.rs`

**Interfaces:**
- Consumes: `docs/testing/cases/NN-*.md` (not `*.break-it.md`), read from `env!("CARGO_MANIFEST_DIR")`; the binary's own test list from `std::env::current_exe()` with `--list --format terse` (and `--ignored`).
- Produces: `harness_e2e_cases_match_the_tests` (E cases) and `harness_interface_cases_match_the_tests` (I cases).

- [x] **Step 1:** Each binary checks its own layer: every listed test starts with a listed ID of its layer or `harness_`; every case has exactly one test, unless its row excludes this platform (`仅 Unix`, `仅 Windows`: present iff the platform matches); a `阻塞 #N` row's test is ignored with the reason `blocked: #N` (read from the attribute above `fn <name>(`), and an ignored test needs such a row. List-level rules run in both: duplicate IDs, `待定`, unknown 状态 values, rows whose first cell is not an ID, open code fences. One line per problem.
- [x] **Step 2:** `cargo nextest run --test e2e --test interface --locked --retries 0 -E 'test(/(^|::)harness_(e2e|interface)_cases_match_the_tests$/)'` passes; scratch controls for each rule fail with one line and are restored.
- [x] **Step 3:** Commit.

### Task 15: CI and stability

**Files:**
- Modify: `.github/workflows/tui-e2e.yml`, `.github/workflows/runtime-contract.yml`, `.github/workflows/windows-ci.yml`

- [ ] **Step 1:** In `tui-e2e.yml`, install nextest with the same pinned `taiki-e/install-action` as the Linux workflow, add a step `cargo nextest run --test e2e --test interface --locked --retries 0` before the `tui-test` suites, and add `tests/e2e/**`, `tests/interface/**`, `tests/support/**` and `docs/testing/**` to both path filters. The job stays outside the release gate.
- [ ] **Step 2:** Add `docs/testing/**` to the path filters of `runtime-contract.yml` and `windows-ci.yml`, so a case-list change runs the check. The existing jobs already run the two binaries (`linux-tui-and-root` runs `-p orca-agent --all-targets`; the Windows suite jobs run the workspace).
- [ ] **Step 3:** Run the validators.
- [ ] **Step 4: 20 runs in a row on the Mac.**

```bash
for i in $(seq 1 20); do
  env -u NODE_OPTIONS cargo nextest run --test e2e --test interface --locked --retries 0 --no-fail-fast || { echo "run $i failed"; break; }
done
```

Expected: 20 green runs. A failure is a defect: find its cause and fix the isolation or the product; never add a retry, a sleep or an override. Restart the count after a fix.
- [ ] **Step 5:** `cargo check --release --workspace --locked`. Commit: `ci: run the e2e and interface tests on macOS`.
- [ ] **Step 6:** With the owner's go-ahead, push `test/triangle-pilot` and open a draft pull request. Every failure of a new test in any CI run is explained in the pull request and fixed at its cause. Expected: `linux-full`, `native-x64`, `native-arm64` and `macos-tui-e2e` green. Record from the Linux log the summed duration of the `e2e` and `interface` tests (must be under 3 minutes).

---

### Task 16: The break-it check

**Files:**
- Create: `docs/testing/cases/00-turn.break-it.md`, `docs/testing/cases/01-model.break-it.md`
- Scratch (git-ignored): `.superpowers/sdd/2026-12-20-test-triangle-pilot/break-it/`

- [ ] **Step 1:** Dispatch a fresh agent that has not seen `tests/e2e`, `tests/interface`, `docs/testing/cases` or this plan. It reads `README.md`, `docs/harness-contract.md` and the product code of the two blocks (`crates/orca-runtime/src/{agent_loop,provider_turn,provider_retry,runtime_turn_loop,budget_controller,controller}.rs`, `crates/orca-runtime/src/command/exec.rs`, `crates/orca-core/src/{budget,verification}.rs`, `crates/orca-provider/src/{deepseek_http,http_client,streaming,tool_schema}.rs`, `crates/orca-tools/src/report_blocker.rs`, `src/cli.rs`), and writes 15 to 25 breakages per block as patch files `turn-NN.patch` and `model-NN.patch` with one line each saying what it breaks. It reintroduces past bugs where it can (#61, #62, #66, #67, #68, #114, #156, the v0.5.23 reasoning replay). It does not touch prompt wording.
- [ ] **Step 2:** For each patch, from a clean tree (`git status --porcelain` empty): `git apply`, then run the block's new tests, the unit subjects its list names (the `keep:` rows of `disposition.md` for that block, plus TURN-U-005's `workspace_observation` tests and MODEL-U-010) and the old tests marked `delete` for that block; record which failed; `git checkout -- .`.
- [ ] **Step 3:** Write the two tables: breakage, the cases that caught it and their layer, whether the old tests caught it.
- [ ] **Step 4: Pass bar.** Every breakage is caught by a case in its block's list. An uncaught breakage, or one only the old tests caught, gets a new case (added to the list; the pull request lists it under "case list changes") and a test; rerun that breakage. If more than about a quarter of a block's breakages are caught only by unit subjects, say so in the report (Task 18).
- [ ] **Step 5:** Commit: `test(break-it): record what the pilot's tests catch`.

---

### Task 17: Delete the old tests

**Files:**
- Modify: every file named in `disposition.md`; `tests/cli_contracts/main.rs`; `.config/nextest.toml`; the Windows manifest if it reports drift
- Delete: `tests/cli_contracts/exec_jsonl_coalescing_contract.rs`, `tests/cli_contracts/verification_contract.rs` (all their tests are `delete` rows)

- [ ] **Step 1:** Delete every test whose row in `disposition.md` says `delete` (157). Keep every `keep:` row (60). Rows of other blocks are not touched.
- [ ] **Step 2:** Delete what only the deleted tests used: helpers, fixtures, `#[cfg(test)]` functions in product code. Product code that only tests reach (the non-streaming DeepSeek path, the in-product `mock` and `deepseek-fixture` providers) stays for the final sweep (design block 15).
- [ ] **Step 3:** In `.config/nextest.toml`, delete the overrides naming `agent_loop_contract::headless_unlimited_run_completes_128_tool_cycles` and `agent_loop_contract::headless_max_inner_turns_preserve_trajectory_truth` (the second names a test that no longer exists).
- [ ] **Step 4: Verify.**
  - Every `keep:` name still exists exactly once: compare the 60 names with `cargo nextest list --workspace --all-targets --locked`.
  - `cargo clippy --workspace --all-targets --locked` adds no warning; `cargo check --release --workspace --locked` passes.
  - `env -u NODE_OPTIONS cargo nextest run --workspace --all-targets --locked --profile ci --no-fail-fast --retries 0` passes, plus `cargo nextest run --test tui_pty_contract --locked --profile ci-serial --retries 0` on the Mac.
  - The validators pass.
- [ ] **Step 5:** Record `git diff --stat` totals (tests and lines removed). If the pull request would pass 150 files, move the deletion to a second pull request. Commit: `test: delete the old tests the pilot's cases replace`.
- [ ] **Step 6:** Push. Expected: `linux-full`, `native-x64`, `native-arm64` and `macos-tui-e2e` green on the pull request.

---

### Task 18: Principles, contribution gate and the pilot report

**Files:**
- Rewrite: `docs/architecture/testing-principles.md`
- Modify: `CONTRIBUTING.md` ("Verification")
- Create: `docs/testing/pilot-report.md`
- Modify: `docs/superpowers/specs/2026-12-20-inverted-triangle-testing-design.md` (amendments the report calls for)

- [ ] **Step 1:** Replace `testing-principles.md` with one page stating the spec's rules: the three layers and live checks, real locally and fake across the network, case lists and IDs, how cases are designed, when a new case fails, the break-it check, deleting old tests, the trust rules, and the rules for new work while blocks are unflipped. Link the case lists and the spec.
- [ ] **Step 2:** In `CONTRIBUTING.md`, replace `cargo test --workspace --all-targets -- --test-threads=1` with what CI runs: `cargo nextest run --workspace --all-targets --locked --profile ci --retries 0`, plus `cargo nextest run --test tui_pty_contract --locked --profile ci-serial --retries 0` on Unix; say that new behaviour starts as a case in `docs/testing/cases/`.
- [ ] **Step 3:** Write `pilot-report.md` with measured numbers: cases per layer per block; run time of each new binary on Linux, Windows x64, Windows arm64 and macOS (from CI); the 20-run result; tests and lines deleted; the break-it tables' totals (caught per layer, gaps found and closed); product bugs found and fixed; what the design should change before block 2.
- [ ] **Step 4:** Amend the spec where the report shows a guess was wrong (cases per block, cost per case, the 60-case limit). Commit: `docs(testing): principles, contribution gate and the pilot report`.
