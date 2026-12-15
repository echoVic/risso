# Recurring Tasks (Stage 3) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Recurring tasks survive the machine's sleep, end what they start, and keep records a person can read, open and clear; the leftovers of v0.5.34 are fixed.

**Architecture:** Three tracks run in parallel on separate clones and branches, each owning its own files: **S** (sleep and background commands) in the schedule pass and the run's end; **R** (records) in the history journal, retention, the storage command and `/schedule`; **L** (leftovers) in a thread's shutdown, the task index and the tests that fail under load. The controller merges L, S, R in that order into `feat/schedule-wrapup`, then the welcome screen's branch, and makes the last proofs on the Mac.

**Tech Stack:** Rust (`orca-runtime`, `orca-tui`, the root `risso` binary in `src/`), `chrono`, `libc` (already a dependency), the existing thread store and task registry.

**Spec:** `docs/superpowers/specs/2026-12-01-alarms-and-recurring-tasks-design.md`, section "Stage 3, decided with the owner (2026-12-15)", B1–B12. That section wins over the text above it. Stage 2's plan (`docs/superpowers/plans/2026-12-03-recurring-tasks-stage-2.md`) holds the rulings S1–S85 that still stand; read the ones this plan cites.

## Global Constraints

- **Where.** Each track works in its own clone on the dev machine (`~/work/risso-s3s`, `~/work/risso-s3r`, `~/work/risso-s3l`), on its own branch (`feat/s3-sleep`, `feat/s3-records`, `feat/s3-leftovers`) cut from `feat/schedule-wrapup` at the commit that adds this plan. New commits only: no amend, no rebase, no merge, no push. Focused conventional commits, test with the code it tests.
- **CPU.** The machine is shared by four agents. `cargo` with `-j 8` at most, tests with `--test-threads 4` at most, one cargo at a time per track. No load generators. Check `uptime` before a whole-crate run and give the load in the report.
- **Homes.** No test or probe writes under the real `~/.risso`, `~/.orca` or `~/.agents`. A throwaway home goes under the clone's `target/s3-homes/<random>` (writable in the agent's sandbox, ignored by git) and is deleted afterwards. A test that fails only because of the agent's sandbox (a nested sandbox, a socket) is named in the report with its error; the controller runs it outside.
- **Time.** Due times are wall-clock instants in milliseconds read through the store's clock (`ScheduleStore::set_clock`); the monotonic clock through `set_monotonic_clock`. Every new clock a track adds can be set the same way in tests. No test sleeps to let time pass.
- **Tests.** "Nothing happened" is asserted by observing a completed actor pass, not by a quiet period. A test that records history takes `with_orca_home`. A test that waits for a subagent gives it 30 seconds on Windows. No test is fixed by a longer timeout alone (B11).
- **Older versions (B12).** Nothing new is written that 0.5.34, 0.6.0 or 0.6.1 would refuse. `RunRecord` and the tasks' snapshot have no `deny_unknown_fields` (checked at `4a9afdae`), so a new field is allowed if it has `#[serde(default)]` and is left out when empty. No new enum value inside a saved type those versions read. The controller proves it with the released binaries at the end.
- **Copy.** Words a person sees are exactly the spec's, or this plan's where the spec gives none. Times as `/schedule` writes them (`display_schedule_time`); sizes with the formatter the tool rows use (`2.1 KiB`, `script_run.rs`).
- **Validators.** Before a track reports `DONE`: `node scripts/validate-runtime-surface-contract.mjs`, `node scripts/validate-windows-platform-boundaries.mjs`, `node scripts/validate-execution-broker-boundary.mjs`, `node scripts/validate-http-client-boundary.mjs`, their `scripts/test-validate-*.mjs`, and `node scripts/test-repository-hygiene.mjs`. A new libc call is entered in the Windows inventory; a new surface export updates the contract inventory and its three digests.
- **Proof per track.** `cargo fmt --all --check` with no hunk beyond the base's (with Rust 1.97.1 the base already has 555 hunks in 23 files; CI does not run fmt); `cargo clippy --workspace --all-targets --locked -j 8` with no diagnostic beyond the base's (693 at the base; CI's clippy does not deny warnings); the whole library of every crate the track touched (`cargo test -p <crate> --lib -j 8 -- --test-threads 4`), plus `--test runtime_host` if `orca-runtime` was touched and `--test tui_pty_contract` if `orca-tui` was; `git diff --check`. Never a filter by module name (a `#[path]` module is missed).
- **Report.** `~/work/logs/s3<track>-report.md`: one section per task with the commits, the tests added (name, failing before, passing after), the commands run with their totals, and the load. It ends with `DONE`, `DONE_WITH_CONCERNS` (each concern on its own line), `NEEDS_CONTEXT` (the question, and what was found) or `BLOCKED`.

## Rulings made while planning (the controller's)

- **C1. Merging.** Tracks do not wait for each other. Where two tracks need the same thing, this plan names the owner, and the other track does not write it. The controller merges L, then S, then R, then the welcome branch, and resolves conflicts.
- **C2. The two rules of a wake.** Each pass keeps the last pass's wall time, monotonic instant and (on macOS and Linux) a sleep-counting instant. A wake is noticed when, since the last pass, (a) the wall clock moved more than 60 seconds further than the monotonic clock, or (b) both clocks moved more than 60 seconds. Both rules hold on every platform, so no platform needs a probe of its own: (b) catches a monotonic clock that runs through sleep and a process that was stopped. The pass runs on the actor's relay tick whether or not a TUI is attached (`runtime_host.rs`, both arms of the actor loop), so a gap of a minute on both clocks means nothing ran; an actor stalled that long is treated as a wake too, which costs at most one run made up. The first pass after the store is attached or restored only takes its readings. The minutes are `N = max(1, round(gap / 60 s))`, where the gap is the wall clock's move less the monotonic clock's in (a), and the wall clock's move in (b).
- **C3. Sleep or a forward jump.** The reason is `The machine slept for N min` for (b), and for (a) when a clock that counts sleep moved with the wall clock (Linux `CLOCK_BOOTTIME`, macOS `CLOCK_MONOTONIC`, read through `libc::clock_gettime`; within 60 seconds of the wall clock's move). It is `The system time jumped forward N min` for (a) when that clock moved with the monotonic one. On Windows, where neither is read, (a) gives `The machine slept or the system time jumped forward N min`. A wall clock that moved backwards is not a wake (stage 2's S20 handles it).
- **C4. A run stopped at a wake.** Its cause is a new `StopCause` variant carrying the reason; it settles `interrupted` with that reason. Its `duration_ms` is the run's waking time (monotonic, from its start to the pass that noticed the wake), so the record does not claim the run went on through the sleep; `ended_at_ms` is the wall time of that pass.
- **C5. The make-up.** The end of a cancelled run reaches the actor later, from the worker. Until it is settled, `take_due` neither records an overlap `skipped` for that task nor starts it. Once settled, the task runs once at the next pass, marked `makes_up`, even when none of its occurrences fell inside the sleep: the run that was stopped is the missed one. Its due time is the time it starts. A task with several occurrences inside the sleep runs once, as `take_due` already does. What is owed is kept in the actor's memory, not saved: after a restart, stage 2's restore path settles what was in flight and the next due time stands.
- **C6. Background commands.** At a run's end, whatever its outcome, every task below the run's agent task in the registry that is not terminal is stopped (the tree `request_stop_tree` walks, without the root). The number stopped is saved in the run's record as `background_stopped: u32` (`#[serde(default, skip_serializing_if = "is_zero")]`), owned by track S. Track R does not show it; the controller adds the line `Background commands stopped: <n>` (only when not zero) to R's run detail at the merge.
- **C7. Who writes `schedules.rs`.** Track S changes `take_due`, `settle_run`, `RunEnd`, `RunRecord` and `run.rs`. Track R adds its store methods in a new file `crates/orca-runtime/src/schedules/history.rs` (an `impl ScheduleStore` block) and changes `files.rs`; it touches `schedules.rs` only to declare the module and re-export. Track L does not change `schedules.rs` unless its Task L2 needs it, and then only the place that answers a failed index write.
- **C8. Reading a run's conversation never writes it.** Opening an ended run's conversation from the runs page takes no owner lease, starts no thread and appends nothing, compressed or not. If the Agents panel's view cannot show a saved conversation without one of those, Track R stops at that step and reports the smallest change that would.
- **C9. What clearing keeps.** A run under way, and the record of a run whose report is not yet delivered (`ScheduleStore::deliverable`), are kept, with its conversation. The confirmation counts only what goes.
- **C10. The B11 shutdown order.** If anything is written by a thread after it answers `shutdown`, Track L stops and lists each write with where it happens; nothing is reordered before the ruling.

---

## Track S: The machine's sleep and a run's background commands

Branch `feat/s3-sleep`, clone `~/work/risso-s3s`. Report `~/work/logs/s3s-report.md`.

**Files:**
- Modify: `crates/orca-runtime/src/runtime_actor/thread_actor_schedules.rs` (`poll_schedules`, `RunningSchedule`, `ScheduleRuns`, `receive_end`, `settle_registry`)
- Modify: `crates/orca-runtime/src/schedules.rs` (`take_due`, `RunEnd`, `RunRecord`, `RunRecord::from_end`, the clocks)
- Modify: `crates/orca-runtime/src/schedules/run.rs` (`StopCause`, `run_end`, the standing instructions)
- Create if it keeps the pass small: `crates/orca-runtime/src/schedules/wake.rs` (the two rules as a pure function over three readings)
- Modify: `scripts/` Windows inventory for the `clock_gettime` call
- Test: beside the existing tests of those files (`schedules.rs` tests module, `thread_actor_schedules` tests, `crates/orca-runtime/tests/runtime_host.rs` for the hosted ones)

**Interfaces:**
- Produces: `RunRecord::background_stopped: u32` (C6); `StopCause::Wake { reason: String }` or an equivalent variant named in the report; the reason strings of C3.

- [ ] **Step S1: Read and confirm.** Read `poll_schedules`, `start_scheduled_run`, `receive_end`, `settle_ends`, `take_due`, `settle_run`, `run_end` and `settle_registry`. In the report, confirm or correct: the time limit is measured from `RunningSchedule::started` on the monotonic clock; a cancelled run's end arrives through `ended_rx` from its worker thread; `take_due` records an overlap `skipped` while `in_flight` is set. Also find how a `bash` that yielded, and any other background task a run's agent starts, is parented in the task registry (is the run's agent task its root for `task_depth_below`?). If a run's background work can escape that tree, stop with `NEEDS_CONTEXT` and name the way.

- [ ] **Step S2: The wake rules as a pure function.** Test first: a table of readings (last and current wall ms, monotonic instant, optional sleep-counting instant) and the expected answer (no wake; wake with reason and minutes), covering: an ordinary 50 ms pass; a 30-minute sleep with the monotonic clock still (rule a, sleep clock moved → `slept for 30 min`); the same with no sleep clock (Windows wording); a 5-minute forward jump (rule a, sleep clock still → `jumped forward 5 min`); a 2-minute sleep where the monotonic clock ran (rule b); a 59-second gap (none); a wall clock moved backwards (none); rounding (`89 s` → 1 min, `91 s` → 2 min, by C2's rule). Then the function, and the sleep-counting clock behind a setter like `set_monotonic_clock` so tests can drive it. Unix only for `clock_gettime`; enter it in the Windows inventory.

- [ ] **Step S3: Stopping and making up at a wake.** Tests first, with the store's clocks set by the test and the fake provider holding a run open:
  1. A run under way at a wake is cancelled at that pass and settles `interrupted` with C3's reason; its `duration_ms` is its waking time (C4); the failure count is unchanged.
  2. Between the wake and the run's settlement, passes record no `skipped` for that task and start nothing for it (observe two completed passes).
  3. After it settles, the next pass starts exactly one run of that task, `makes_up: true`, even when its next due time is after the wake (C5).
  4. A second task whose due times fell inside the sleep and had nothing running runs once, `makes_up: true`, with no `skipped` record per occurrence.
  5. A task with nothing running and no due time inside the sleep does not run.
  6. The row's running time and the time limit agree for a run started after the wake (no run outlives a sleep).
  Then the code: a `StopCause` variant with the reason, `run_end` mapping it to `interrupted`, the pass checking the wake before the time-limit check, the set of task ids owed a make-up in `ScheduleRuns` and the guard in `take_due` (a parameter or a method of its own; no saved field, C5).

- [ ] **Step S4: Background commands end with the run.** Tests first, hosted (`runtime_host.rs`), with the fake provider: a run whose model starts a `bash` with `lifetime: "task"` that yields, then ends its turn; after the run settles, that command's task is terminal, its process is gone, and the record has `background_stopped: 1`. The same for a run stopped by its time limit, by a person, at a wake, and by leaving the conversation (one test each, or one table test if the fixture allows). A run that started nothing has `background_stopped` absent from the saved line. An ordinary (not scheduled) subagent's background command is not stopped by this. Then the code (C6) and one sentence in the run's standing instructions, after the sentence on what a run cannot do: `Anything you start in the background is stopped when you end, so wait for what you need.` S84 stands.

- [ ] **Step S5: Proof and report.** The global proof for `orca-runtime`; four validators and their tests; the report as the global constraints say.

## Track R: A task's records

Branch `feat/s3-records`, clone `~/work/risso-s3r`. Report `~/work/logs/s3r-report.md`.

**Files:**
- Create: `crates/orca-runtime/src/schedules/history.rs` (store methods, C7)
- Modify: `crates/orca-runtime/src/schedules/files.rs` (paging, size, clearing the journal)
- Modify: `crates/orca-runtime/src/schedules.rs` (module declaration and re-exports only)
- Modify: `crates/orca-runtime/src/thread_store/retention.rs`, `src/cli.rs` (B10)
- Modify: `crates/orca-tui/src/surfaces/schedule.rs`, `crates/orca-tui/src/action_dispatcher.rs` (reads off the render thread), the Agents-panel view in `crates/orca-tui/src/hosted_child.rs` (B8)
- Test: beside each; `tests/tui_pty_contract.rs` for one end-to-end path

**Interfaces:**
- Produces (exact names may differ; give them in the report): `ScheduleStore::runs_page(id, before: Option<&str>, limit) -> Result<Vec<RunRecord>, ScheduleError>` newest first, `before` a run id; `ScheduleStore::records_size(id) -> Result<RecordsSize, ScheduleError>` with the run count, the journal's bytes and the conversations' bytes (compressed or not, missing ones counted as none); `ScheduleStore::clear_history(id) -> Result<Cleared, ScheduleError>` with what went (C9).
- Consumes: nothing from S or L. `RunRecord::background_stopped` arrives at the merge (C6); do not add it.

- [ ] **Step R1: Read and confirm.** Read `files.rs`, `ScheduleStore::runs`, `deliverable`, `settle_run`'s write, `retention.rs` (`has_scheduled_run_marker`, `retain_sessions`, the report) and `src/cli.rs`'s storage command. Find: where a run's conversation lives by its `run_session` id (plain and `.zst`, active and archived), and the existing call that resolves a session id to its files. Find what the Agents panel's view needs to show a conversation (stage 2's Task 9 made a live run viewable there) and whether it can show a saved one that has no live thread without taking its owner lease or starting a thread (C8). Report each answer with the code it rests on. If C8 cannot hold, stop here with `NEEDS_CONTEXT` and the smallest change that would let it.

- [ ] **Step R2: The store's history API.** Tests first: paging over a journal of 45 records gives 20, 20, 5, newest first, with no record twice and none missed when a record is appended between pages; an unreadable line is passed over as `runs` does; the size counts the journal and each run's conversation once whether plain or compressed and counts a removed one as none; `clear_history` removes the journal's records and the runs' conversations except what C9 keeps, leaves the task, its notes, its state and its failure count, refuses while the store is read-only, and is safe against a run settling at the same time (the settle's record is not lost). Then the code in `history.rs` and `files.rs`. Conversations are removed through the thread store's own delete path (the one archive deletion and retention use, with its locks), never by `remove_file` on a path the schedule code built.

- [ ] **Step R3: `risso storage --include-scheduled-runs` (B10).** Tests first, in `storage_tests.rs` style: without the flag nothing changes and the kept line reads `Kept <n> conversations of recurring tasks' runs (--include-scheduled-runs to include them).`; with it, runs' conversations are candidates under the same `--max-bytes` and `--older-than-days` policy and go only with `--apply`; a run whose conversation went keeps its history line, and the runs page then says so (R5). Then the flag (a field of `SessionRetentionPolicy`, the CLI argument, its `--help` line: `Include the conversations of recurring tasks' runs`).

- [ ] **Step R4: The detail line and the runs page (B6, B7).** Tests first, reducer and render tests beside the existing ones of `surfaces/schedule.rs`, golden text where the file already uses it:
  1. A task's detail ends with `Records: <n> runs · <size>`.
  2. Enter on a task opens its runs; the heading is `<name> · <n> runs · <size>`.
  3. Rows newest first: due time, outcome, duration, then ` · made up` when `makes_up`, then the reason for `failed`, `skipped` and `interrupted`.
  4. Twenty rows load at a time; the next twenty load when the selection reaches the last row; no read happens on the render thread.
  5. The selected run's detail beside the list, or below it in a narrow pane (the width the console's other surfaces switch at): due, start, end, outcome, reason, duration, tokens and cost, made up or not, the size of its conversation (`removed by risso storage` when it is gone).
  6. Esc returns to the task list with the same task selected.
  7. The hints name only the keys that apply on that page.
  Then the code.

- [ ] **Step R5: Opening a run's conversation and clearing (B8, B9).** Tests first:
  1. Enter on a run opens its conversation in the Agents panel's view; Esc returns to the runs page with the same run selected; the main conversation is not left (its thread and its composer are as before).
  2. An ended run's view is read-only: the composer refuses input with one line that says the run has ended; nothing is written to its files (compare bytes before and after).
  3. A run under way opens as it does from `/agents`, where a message can be sent.
  4. A run whose conversation `risso storage` removed shows one line: `This run's conversation was removed by risso storage.`
  5. `Ctrl+D` on the runs page asks `Clear the history of <name>?` with `<n> run records and <m> conversations, <size>. This cannot be undone.`; Enter clears; Esc does nothing; the page then shows the runs C9 kept, or none.
  Then the code. One PTY test in `tests/tui_pty_contract.rs` goes `/schedule` → Enter on a task → Enter on a run → Esc → Esc, with a run recorded by the mock provider.

- [ ] **Step R6: Proof and report.** The global proof for `orca-runtime`, `orca-tui` and the root crate (`cargo test --bin risso` or the target the storage command's tests live in); four validators and their tests; the report.

## Track L: The leftovers of v0.5.34

Branch `feat/s3-leftovers`, clone `~/work/risso-s3l`. Report `~/work/logs/s3l-report.md`.

**Files:** found in L1; expected `crates/orca-runtime/src/runtime_host.rs` (`RuntimeThreadHandle::shutdown`), the thread actor's end, `crates/orca-runtime/src/tasks.rs` (`write_current_task`, the scheduled child's insertion), and the tests named in L3.

- [ ] **Step L1: A thread answers `shutdown` after its owner lease is released.** First a test that fails every time today: shut a thread down and, at once, take its owner lease with `try_acquire` (as `retention.rs::acquire_idle_owner` does); today it meets `LockContended`. Read what the actor does between its `Complete` answer and the end of its drop, and list every write in that window (C10). If there is none, move the release before the answer, so the test passes 20 of 20. Then remove the lease-waiting helper stage 2's Task 17 added to the two archive tests (`hosted_child::tests::compressed_main_and_agent_resume_with_their_hosted_rows`, `hosted_child::tests::recurring_run_conversations_stay_out_of_tui_lists_and_latest`) and any other user of it, and run each 20 times. If a write is found in the window, stop with `NEEDS_CONTEXT` and the list.

- [ ] **Step L2: A failed index write settles the run at once.** Read `write_current_task` and the scheduled child's insertion (stage 2's review item 3: the record is in the session's file, the index write fails, the insertion answers the error). Test first, with the index write made to fail by the test (an injected failure, or a read-only index path if the code has no hook; say which): the run settles `failed` with the reason `could not write the task index: <error>` at once, its slot is free (a second task can start a run at the next pass), and after a restart the leftover record does not hold the task's one run at a time. Then the code.

- [ ] **Step L3: Tests that fail under load.** For each test below: first check whether `main` already changed it (`git log -S` on its name), and skip it if so, saying which commit. Otherwise show its cause (a run under load, a hold, or reading the code when the platform is not this machine; say which), and make it wait for a state it can observe. A longer timeout alone is not a fix. If a cause cannot be shown, leave the test as it is and say so.
  1. `orca-tui` `app::tests::rejected_active_full_access_keeps_the_pending_approval_answerable` (first 10-second wait, for the approval).
  2. `orca-tui` `app::tests::hosted_tui_projects_provider_usage_into_cumulative_metrics` (`recv_timeout(10s)`; 4.5–7 s alone).
  3. `orca-runtime` `workflow::host::tests::workflow_bootstrap_retries_stdin_and_delivers_agent_results`.
  4. `orca-runtime` `workspace_observation::tests::directory_symlink_swap_never_observes_outside_files`.
  5. `orca-runtime` `scheduler_network::consecutive_web_fetches_run_in_parallel_when_allowed` (an accepted socket inherits non-blocking mode on macOS; `read_line` meets `WouldBlock`).
  6. `tui_pty_contract::a_queued_message_leaves_the_strip_once_it_is_sent` (Linux, 5-second settle).
  7. `orca-tui` `hosted_child::tests::stop_in_a_running_agents_view_stops_that_agent` (Windows: the `Stopping …` notice had not arrived when the barrier action returned).
  8. `orca-runtime` `runtime_host::tests::a_kept_agent_stops_while_main_is_idle` (Windows: reading `tasks.json` while the writer replaces it, os error 32).
  9. `orca-runtime` `terminal_service::tests::a_command_its_deadline_stopped_reports_the_deadline` (Windows: PowerShell took longer than the 1.5-second deadline to start).
  Do not touch `tui_saved_mcp_server_changes_only_the_next_conversations_offered_tools`: the welcome screen's branch changes what it waits for.

- [ ] **Step L4: Proof and report.** The global proof for every crate touched; each changed test 20 times with `--test-threads 4` while the crate's other tests run beside it (a whole-crate run in a second shell is not allowed: one cargo at a time; run the test 20 times inside one `cargo test` with `--test-threads 4` and a filter to its exact name, and once more inside the whole crate); four validators; the report.

## Integration (the controller, on the Mac)

- [ ] **I1.** Fetch the three branches and the welcome branch from the dev machine; read each diff in full against its track; merge L, S, R, welcome into `feat/schedule-wrapup`; add the `Background commands stopped` line (C6).
- [ ] **I2.** Native proof at the merge: the whole workspace with nextest and a home outside `/tmp`, `tui_pty_contract` whole, clippy and fmt against the base as above, validators, hygiene.
- [ ] **I3.** B12: with the released 0.5.34, 0.6.0 and 0.6.1, open a conversation whose task history has records with `background_stopped`, a cleared history, and a run whose conversation was removed; each opens, `/schedule` lists the task, and nothing is rewritten.
- [ ] **I4.** In a real terminal: the runs page at 168×62 and 100×30; opening a run's conversation and back; clearing; `risso storage --include-scheduled-runs` without and with `--apply`; and, with the owner's leave, one real sleep of the Mac with a run under way (`pmset sleepnow`), then the record and the make-up run.
- [ ] **I5.** Documentation: `README.md`, `README.zh-CN.md`, the two `terminal-ui.mdx` pages, `docs/releases/unreleased.md` (or the v0.6.2 note when the owner asks for the release).
