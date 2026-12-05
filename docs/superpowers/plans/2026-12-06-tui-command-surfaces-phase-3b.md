# TUI Command Surfaces, Phase 3b (Terminal Drawer) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In the console, a drawer at the bottom of the center column shows the live output of the main conversation's background commands, while they run and after they end, and can stop one.

**Architecture:**
- Today a command that outlives its `bash` call is invisible to the TUI until it ends, and its later output reaches only the model's `task_read_output`.
- 3b adds a small read path from the TUI to each thread's existing `TerminalService`: list the background commands, read a page of output at an offset, stop one.
- These are `RuntimeThread` methods outside the typed surface modules. The TUI calls them through the action dispatcher, off the UI thread, the way `ReadTaskTranscript` works.
- The drawer polls while it is open and keeps a bounded copy of each command's output.

**Tech Stack:** Rust, ratatui. Crates `orca-runtime` (Task 1) and `orca-tui`.

**Spec:** `docs/superpowers/specs/2026-11-29-tui-command-surfaces-design.md`.
- Read §7.3 (console, center column, "终端抽屉"), §8 phase 3, §9, §10 (the 2026-12-03 Overview decision) and §11.
- The phase-3 code map is at `/Users/qingyun/Documents/GitHub/.orca-fix/dispatch-flaky/phase3-code-map.md`, section 3. Line numbers there are from b22858e3 and have moved.

**Phase 3:**
- 3a (Review actions) shipped in v0.5.33.
- This plan is 3b.
- 3c, the work-location switch, comes next.

## Decisions this plan makes

1. **What the drawer lists.**
   - The main conversation's background commands: those the model started with `bash` that were still running when the call returned, which `TerminalService` marks with `MarkBackground`.
   - They are listed while they run, and after they end for as long as the service keeps them (10 minutes, at most 256).
   - Commands that finished inside their call are already in the transcript and are not listed.
   - Not in 3b: subagents' and side conversations' commands, and the drawer outside the console.
2. **Read only, plus stop.**
   - The drawer shows output. `x` stops the selected running command after a centered confirmation:
     - title `Stop <command>`;
     - body `The process is ended. The model sees the command as stopped.`;
     - confirm label `Stop`.
   - Spec §11 allows a centered confirmation for an action that cannot be undone, and ending a process is one.
   - No typing into the process in 3b. That needs a terminal emulator and its own focus rules.
3. **Opening it.**
   - Clicking, or pressing `Enter` on, a background command in the Overview's **Background tasks** opens the drawer on that command and focuses it.
   - This replaces today's full-center shell output view (`overview::render_shell_output`).
   - No new global key: the free `Ctrl` letters are unreliable in terminals, and ``Ctrl+` `` arrives as NUL in tmux.
4. **Size and place.**
   - Under the option row, across the full center width.
   - Its height is a third of the center column, at least 6 rows and at most 16, header included.
   - When the center is shorter than 16 rows, only the header row is drawn.
5. **The header row.**
   - `▾ Terminal`, then one tab per listed command. Each tab has a status marker and the command, truncated. The selected tab is highlighted, and the tabs that don't fit collapse into `+N`.
   - At the right, the selected command's state: `running · 12s`, `exit 0`, `exit 2`, `stopped` or `timed out`.
6. **Keys while the drawer has focus.**
   - `↑`/`↓` and `PgUp`/`PgDn` scroll, `Home` goes to the top, and `End` follows new output again.
   - `←`/`→` switch command.
   - `x` stops the command.
   - `Esc` closes the drawer and focuses the composer.
   - The focus order becomes Threads → Center → Drawer (when open) → Overview.
   - The mouse: clicking a tab selects it, the wheel scrolls, and a click in the body focuses the drawer.
7. **Following.** The body follows new output unless the user has scrolled up. While it isn't following, the hint shows `End to follow`.
8. **Text.**
   - Output goes through `terminal_output::printable_output`, which applies `\r`, backspace and tabs and drops escape sequences. Colours are not shown, as in tool rows.
   - The TUI keeps at most the last 256 KiB of each command, trimmed at a line break. A line `… earlier output not kept` sits above what is kept.
9. **Polling.**
   - While the console is open, it asks for the list every 1 s, so the Overview shows running commands.
   - While the drawer is open on a running command, it asks for new output every 250 ms.
   - At most one read is in flight, and each read is at most 64 KiB.
   - A command that has ended is read to EOF, then not asked again.
10. **The Overview.** Background tasks merges the listed running commands with today's ended shell tasks (`command_tasks`), keyed by task id, in the existing order.
11. **When the output is gone.** If the service no longer has the command (it was dropped after 10 minutes, or the session was resumed), the drawer shows the command's transcript output, as today's view does, under the line `Live output is no longer kept. Showing what the conversation recorded.`
12. **Conversation changes.** A new thread, a resume or a session switch closes the drawer and drops its buffers. A late read result is dropped by its token.

## Global Constraints

- **Untouched:**
  - the typed surface modules under `crates/orca-runtime/src/runtime_surface/` and their contract manifest and digest;
  - ACP, JSONL and the app server;
  - the model's tools and their schemas;
  - the live-subagent entry points.
- **Visual language:** chrome tokens only. The new render module joins `ui_sources_do_not_hardcode_ansi_colors`. Clickable areas are cleared in `clear_painted_hit_targets`.
- **The UI thread never blocks.** The renderer only schedules reads, and the action dispatcher serves them with tokens.
- **Terminals (spec §5):**
  - tmux, Ghostty, iTerm and Windows Terminal;
  - CJK text is two columns wide, so truncate by display width.
- **Process:**
  - Commit after each task. Never push or rebase.
  - Do not override `TMPDIR` or `HOME`, and never touch `~/.orca`.
  - Use `env -u NODE_OPTIONS` for node and for workspace-wide cargo tests.
  - Generate goldens with `ORCA_UPDATE_GOLDEN=1`, then read every frame for meaning.
  - Run `git fetch origin && git merge --no-ff origin/main` before Task 6's checks.

## Review Focus

- **A command that prints fast and never stops** (`yes`, a noisy build).
  - Typing in the composer stays responsive, each read stays within 64 KiB, and the kept output stays within 256 KiB.
  - Test: `a_noisy_command_keeps_the_buffer_bounded_and_reads_small` (Task 3).
- **Progress bars and coloured output.**
  - `\r` redraws show only the final text of the line, and no escape code reaches the frame.
  - Test: `carriage_returns_and_escape_sequences_render_as_plain_text` (Task 3).
- **A UTF-8 character split across two pages.**
  - It shows as the character, never as U+FFFD.
  - Test: `a_page_never_splits_a_character` (Task 1).
- **The command ends, or is dropped, while the drawer shows it.**
  - The last output appears, the state reads `exit <n>`, and polling stops. After the service drops it, the transcript fallback shows.
  - Tests: `an_ended_command_is_read_to_eof_then_left_alone` and `dropped_output_falls_back_to_the_transcript` (Task 3).
- **Switching conversation while the drawer is open.**
  - The drawer closes, and a read result from the old conversation is ignored.
  - Test: `a_new_thread_closes_the_drawer_and_ignores_late_reads` (Task 3).

---

### Task 1: Runtime: list, page and stop background commands

**Files:**
- `crates/orca-runtime/src/terminal_service.rs`: a `ListBackground` command and `background_tasks()`
- `crates/orca-runtime/src/runtime_host.rs`: the `RuntimeThread` methods and the public types, re-exported from `lib.rs`

**Interfaces:**
```rust
// terminal_service.rs
pub(crate) struct TerminalTaskSummary { pub(crate) task_id: String, pub(crate) description: String, pub(crate) started_at_ms: i64, pub(crate) status: TaskStatus, pub(crate) exit_code: Option<i32>, pub(crate) output_bytes_total: usize }
pub(crate) fn background_tasks(&self) -> io::Result<Vec<TerminalTaskSummary>>;

// runtime_host.rs (public)
pub enum TerminalTaskState { Running, Exited { code: Option<i32> }, Failed { code: Option<i32> }, Stopped, TimedOut }
pub struct TerminalTaskView { pub task_id: String, pub description: String, pub started_at_ms: i64, pub state: TerminalTaskState, pub output_bytes: usize }
pub struct TerminalOutputPage { pub task_id: String, pub text: String, pub offset: usize, pub next_offset: usize, pub omitted_before: usize, pub eof: bool, pub state: TerminalTaskState }
impl RuntimeThread {
    pub fn terminal_tasks(&self) -> Result<Vec<TerminalTaskView>, RuntimeHostError>;
    pub fn read_terminal_output(&self, task_id: &str, offset: usize, max_bytes: usize) -> Result<Option<TerminalOutputPage>, RuntimeHostError>;
    pub fn stop_terminal_task(&self, task_id: &str) -> Result<bool, RuntimeHostError>;
}
```
- These methods get the service with `thread_extensions_handle().get::<TerminalService>()`. With no service yet, they return an empty list, `None` and `false`. They never create one.
- `background_tasks` returns the sessions with `background_notifiable` set, with their state from the service's existing status mapping.
- `read_terminal_output` wraps `read_output_at`. `omitted_before` comes from `omitted_prefix_bytes`, and `None` means the task is unknown or no longer kept.
- `stop_terminal_task` wraps `stop_task`.
- Service errors become a new `RuntimeHostError::TerminalReadFailed { message }`.

- [ ] **Step 1:** Failing tests, using the existing `TerminalService` test helpers so they run on Unix and Windows:
  - `background_tasks_lists_commands_that_outlive_their_call`: a command that ends inside its call is not listed;
  - `read_terminal_output_pages_by_offset`: `next_offset` chains pages, `eof` comes after the end, and `omitted_before` is set once the prefix has been dropped;
  - `a_page_never_splits_a_character` (Review Focus): a 4-byte character straddles the page size;
  - `stop_terminal_task_stops_a_running_command`: the task then settles as `Stopped` through the existing `ShellTaskEnd` path;
  - `terminal_tasks_are_empty_before_any_command`.
- [ ] **Step 2:** Implement.
- [ ] **Step 3:** Run `cargo nextest run -p orca-runtime --lib terminal --locked`, and check the Windows build with `cargo check --target x86_64-pc-windows-msvc --locked -p orca-runtime`, or note that its C dependencies stop it.
- [ ] **Step 4:** Commit `feat(runtime): let the terminal UI list, read and stop background commands`.

### Task 2: TUI requests and results

**Files:** `crates/orca-tui/src/protocol.rs`, `action_dispatcher.rs`, `operation_controller.rs`, `hosted_controller.rs`

**Interfaces:**
```rust
pub struct TerminalReadRequest { pub token: u64, pub task_id: Option<String>, pub offset: usize }
pub struct TerminalReadResult { pub tasks: Vec<TerminalTaskView>, pub page: Option<TerminalOutputPage> }
UserAction::ReadTerminal(TerminalReadRequest)
UserAction::StopTerminalTask { task_id: String }
TuiEvent::TerminalRead { request: TerminalReadRequest, result: Result<TerminalReadResult, String> }
TuiEvent::TerminalStopped { task_id: String, result: Result<bool, String> }
// operation_controller.rs, on TuiSurfaceTaskControl
pub(crate) fn read_terminal(&self, request: &TerminalReadRequest) -> Option<Result<TerminalReadResult, String>>;
pub(crate) fn stop_terminal_task(&self, task_id: &str) -> Option<Result<bool, String>>;
```
- Both use `main_runtime()`. They are served like `ReadTaskTranscript`: directly in the dispatcher when the controller answers, or queued otherwise.
- A page is at most 64 KiB, and `task_id: None` reads only the list.

- [ ] **Step 1:** Failing tests:
  - `read_terminal_is_answered_off_the_ui_thread`, with the list and a page;
  - `stop_terminal_task_reports_whether_it_stopped`;
  - `terminal_actions_before_a_session_exist_report_unavailable`.
- [ ] **Step 2:** Implement. Add the new actions to every exhaustive `match`, including `reject_action`: a full queue for `ReadTerminal` is dropped silently, because the next poll repeats it, and for `StopTerminalTask` it reports the refusal.
- [ ] **Step 3:** Commit `feat(tui): request background command output from the runtime`.

### Task 3: Drawer state, polling and buffers

**Files:**
- Create `crates/orca-tui/src/console/terminal.rs`.
- Modify `console/mod.rs` (`ConsoleState.terminal`), `console/overview.rs` (merge the list into Background tasks), `state_reducer.rs` (route the two events), and the renderer's per-frame update, next to where `state.tick` advances (call `terminal::tick`).

**Interfaces:**
```rust
pub(crate) struct TerminalDrawer { /* open, selected task id, listed tasks, per-task buffers, follow flag, scroll, in-flight token, next list/page instants */ }
pub(crate) fn open_on(state: &mut AppState, task_id: &str);
pub(crate) fn close(state: &mut AppState);
pub(crate) fn tick(state: &mut AppState, now: Instant, action_tx: &Sender<UserAction>);
pub(crate) fn apply_read(state: &mut AppState, request: TerminalReadRequest, result: Result<TerminalReadResult, String>);
pub(crate) fn visible_lines(state: &AppState, width: u16) -> Vec<Line<'static>>;
```
Each buffer keeps the raw text it has been given, at most 256 KiB, trimmed at a line break, plus `next_offset`, `eof` and whether anything was dropped. Drawing runs `printable_output` over the whole kept text, so `\r` and escape sequences split across pages come out right.

- [ ] **Step 1:** Failing tests:
  - `a_running_background_command_appears_in_the_overview`;
  - `polling_reads_only_while_needed`: list every 1 s with the console open, a page every 250 ms only while the drawer shows a running command, nothing with the console closed, and one read in flight at most;
  - `a_noisy_command_keeps_the_buffer_bounded_and_reads_small` (Review Focus);
  - `carriage_returns_and_escape_sequences_render_as_plain_text` (Review Focus);
  - `an_ended_command_is_read_to_eof_then_left_alone` (Review Focus);
  - `dropped_output_falls_back_to_the_transcript` (Review Focus);
  - `a_new_thread_closes_the_drawer_and_ignores_late_reads` (Review Focus).
- [ ] **Step 2:** Implement.
- [ ] **Step 3:** Commit `feat(tui): keep background command output for the console`.

### Task 4: Drawing the drawer

**Files:** `console/terminal.rs`, `console/view.rs` (split the center before `render_conversation_stack`), and `console/overview.rs` (remove `render_shell_output` and its full-center branch).

**Interfaces:**
```rust
pub(crate) fn drawer_height(center_height: u16) -> u16; // 1/3, clamped to 6..=16; 1 when center_height < 16
pub(crate) fn render_drawer(frame: &mut Frame, area: Rect, state: &mut AppState, theme: &Theme);
```

- [ ] **Step 1:** Failing tests:
  - `drawer_height_follows_the_center`, covering 23, 33 and 39 rows, and a 15-row center that gives the header only;
  - `the_header_lists_commands_and_the_selected_state`, covering `running · 12s`, `exit 2`, `stopped` and the `+N` overflow;
  - `the_conversation_keeps_the_rows_above_the_drawer`.
- [ ] **Step 2:** Implement with chrome tokens.
- [ ] **Step 3:** Goldens, read for meaning:
  - `console-terminal-drawer-160x40`: three columns, a running command with output, and a second ended command;
  - `console-terminal-drawer-120x34`: two columns;
  - `console-terminal-drawer-100x24`.

  Re-read any existing console golden that changes.
- [ ] **Step 4:** Commit `feat(tui): draw the terminal drawer under the console's center`.

### Task 5: Focus, keys, mouse and stop

**Files:**
- `console/mod.rs`: `ConsoleFocus::Drawer`
- `console/actions.rs`: Tab order, keys, clicks, wheel, and the `Esc` layer
- `console/terminal.rs`
- `command_surface.rs`: `ConfirmAction::StopTerminalTask { task_id: String }`
- `command_surface_actions.rs`
- `shortcuts.rs` and the Help page: list the drawer keys

- [ ] **Step 1:** Failing tests:
  - `opening_a_background_command_focuses_the_drawer`, from both a click and `Enter` in the Overview;
  - `the_drawer_follows_new_output_until_scrolled_up`, and `end_resumes_following`;
  - `left_and_right_switch_commands`;
  - `x_asks_before_stopping_and_confirming_sends_the_stop`, which keeps the fresh-key rule;
  - `x_on_an_ended_command_says_it_has_ended`, with the notice `This command has ended.`;
  - `esc_closes_the_drawer_and_focuses_the_composer`;
  - `tab_moves_through_the_drawer`;
  - `clicking_a_drawer_tab_selects_it`, and `wheel_scrolls_the_drawer`;
  - the key-conflict test `known_cross_context_collisions_are_explicitly_classified` still passes.
- [ ] **Step 2:** Implement. `TuiEvent::TerminalStopped` shows `Stopped <command>.` when it stopped, `<command> had already ended.` when it had ended, or the error.
- [ ] **Step 3:** Commit `feat(tui): move through, scroll and stop commands in the terminal drawer`.

### Task 6: PTY test, real terminal, docs and checks

- [ ] **Merge main.**
- [ ] **PTY test** `tui_terminal_drawer_streams_a_background_command`, in `tests/tui_pty_contract.rs`:
  1. The mock provider runs `bash` with a command that prints `start`, waits, prints `done`, and keeps running past its yield.
  2. Open the console, open the command from the Overview, and wait for `start`, then for `done`.
  3. Press `x`, wait for the confirmation to draw, then press `Enter`. The state reads `stopped`.
  - Wait for each prompt before pressing a key.
- [ ] **Real terminal, tmux and Ghostty.** Use a background `for i in $(seq 1 50); do echo line $i; sleep 0.2; done` and a `\r` progress loop. Open, follow, scroll up, press `End`, switch commands, stop one, and read every capture.
- [ ] **Docs.** Add the drawer to the English and Chinese Terminal UI pages, saying the same thing in both, and to `docs/releases/unreleased.md`.
- [ ] **Checks:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets --locked -j 4`, with no warnings on added lines
  - `cargo check --release --workspace --locked`
  - `env -u NODE_OPTIONS cargo nextest run -p orca-tui --lib --locked --profile ci-serial --retries 0`
  - `env -u NODE_OPTIONS cargo nextest run -p orca-runtime --lib --locked terminal`
  - `env -u NODE_OPTIONS cargo test --test tui_pty_contract -- --test-threads=1`
  - both TUI end-to-end suites, one at a time
  - every validator and its test script
  - the site build and `check:seo`
- [ ] **Commit** `docs(tui): describe the terminal drawer`.
