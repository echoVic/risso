# Block 2 (Tools) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:subagent-driven-development. The implementer for every task is the Codex CLI (one `codex exec` per task, fix rounds by `codex exec resume`); task reviews and the final review are Claude subagents. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Flip block 2 ("Tools") to the inverted-triangle test system: two case lists the owner approves, one E2E or interface test per case, the harness pieces list B needs, a break-it check per list, and deletion of the block's old tests except the unit subjects the lists name.

**Architecture:** The pilot's harness and binaries stay: `tests/e2e` and `tests/interface` gain modules `files` (list A, prefix `FILE`) and `commands` (list B, prefix `CMD`); the scripted DeepSeek server, `TestEnv` and the PTY runner gain the pieces in `prerequisites.md`. Block 2 is split into two lists because the area is too large for one (spec: about 50 rows per list); the design's later blocks move down by one. Two pull requests: **2A** (list A: tests, break-it, deletion) first, because it runs on today's harness; **2B** (list B: harness and test-only seams, tests, break-it, deletion, the block report).

**Tech Stack:** Rust, cargo-nextest, the scripted DeepSeek server in `tests/support/scripted_model.rs`, the PTY runner in `tests/support/pty.rs`; Codex CLI 0.172.0 with the user's configured default model (`~/.codex/config.toml`: `auto/gpt-6.3-astra`, reasoning `xhigh`) unless the owner names another.

**Spec:** `docs/superpowers/specs/2026-12-20-inverted-triangle-testing-design.md` (as amended 2026-12-27). The case lists to implement are the approved drafts beside this plan: `2026-12-27-block2-tools/02-files.md` and `03-commands-web.md`; the owner's answers to `decisions.md` amend them before Task A1. `prerequisites.md` and `mapping-summary.md` are this plan's working notes. The research behind them is in the git-ignored `.superpowers/sdd/2026-12-27-block2-tools/research/` (promises, bug history, two old-test inventories).

## Global Constraints

- **One test per E/I case**, in the binary of its layer, named with the lowercase case ID as prefix (`file_e_003_…`, `cmd_i_004_…`); harness self-tests start with `harness_`. The case-list check (`harness_e2e_cases_match_the_tests`, `harness_interface_cases_match_the_tests`) must pass after every task. So each task copies the rows it implements, verbatim from the approved draft, into `docs/testing/cases/02-files.md` or `03-commands-web.md` in the same commit as their tests; the list files are complete when the last test task lands.
- **Trust rules** (spec, "Rules that keep it trustworthy"): zero retries; no fixed sleeps in tests; no new nextest overrides; time is asserted only as a lower bound; no product timeout above about 2 s is waited out; no run-time early return to skip a test — platform differences use `cfg` plus 仅 Unix / 仅 Windows in the row.
- **Isolation**: every run uses `TestEnv` (own home, account and workspace) and the env scrub; Task A1 extends the scrub to `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM` and `XDG_CONFIG_HOME` (pilot recommendation; grep reads the global ignore file through them). Never touch the real `~/.orca` or `~/.risso`; never print keys.
- **A case that fails is a found bug**: fix the product in its own commit with a line in `docs/releases/unreleased.md`; if the fix reaches into another block or is too large, file an issue (owner's go-ahead) and mark the row `阻塞 #N` with `#[ignore = "blocked: #N"]` on the test.
- Run cargo and node with `env -u NODE_OPTIONS`. No broad process killers (`pkill -f`, `killall`); kill only PIDs you started.
- After touching `tests/support/`, a workflow, product code under `cfg(unix)`/`cfg(windows)`, or deleting tests: run the four validator pairs (`scripts/test-validate-*.mjs` and `scripts/validate-*.mjs` for runtime-surface-contract, execution-broker-boundary, http-client-boundary, windows-platform-boundaries) and fix a Windows manifest drift in the same commit.
- Commit per task with explicit paths; never push (the controller pushes, and only after the owner's go-ahead).
- **Security**: FILE-E-001 and the advisory it names ship first in a private fix (v0.6.8). This branch is merged with main after that release (Task A0) and is never pushed before the advisory is public. Until then no brief sent to Codex contains FILE-E-001 or the advisory id.

## Review Focus

1. **Windows**: PowerShell commands, CRLF output, `\\?\` and drive-relative paths, junctions — the rows marked 仅 Windows and every command a test runs through `platform_command`.
2. **Non-UTF-8 and odd names**: file names with backslashes, CJK, spaces; binary and BOM-marked content in read/grep; output cut in the middle of a multi-byte character.
3. **Sizes at the edges**: each limit exactly at the value and one over (8 KiB output, 16 MiB edit and grep line, 1 MiB ignore file, 100 patch operations, 500/250 pages, 12,500 tokens for saved results).
4. **Background commands**: notices, cursors and ends under concurrency (two commands ending together, a read after the end, a stop after the end).
5. **Network failures in web tools**: redirects, dropped connections, refused private hosts, a server that never answers (Esc), and no test ever reaching a real search service.

---

## Phase A — pull request 2A: reading, searching and changing files (list A)

### Task A0: Start from the released fix

- [ ] After v0.6.8 is released and the advisory is public: `git merge origin/main` into `test/block2-tools`; `docs/testing/cases/02-files.md` (holding FILE-E-001) and `tests/e2e/files.rs` arrive from main. Gates: e2e + interface pass.

### Task A1: Harness for list A

**Files:** `tests/support/risso.rs`, `tests/support/pty.rs`, `tests/interface/harness.rs`, `tests/e2e/main.rs`, `tests/interface/main.rs`, new `tests/interface/files.rs`, `docs/testing/cases/02-files.md` (header from the approved draft).

- [ ] Extend the env scrub (Global Constraints) and its `harness_` self-test (the fixed-list test of `is_scrubbed` gains the new names; the loop that applies the predicate gets a test built from an injected variable list, the pilot's deferred M6 residual).
- [ ] Fixture helpers on `TestEnv` (G6): create a link (Unix symlink), a hard link, a file with given bytes, a read-only folder, a Git repository with given `.gitignore`/`.ignore` files and commits.
- [ ] `Tui::press_escape()` (H1).
- [ ] Commit: `test(harness): what list A's file-tool cases need`.

### Task A2: Writing and changing files — FILE-E-002 … FILE-E-006
### Task A3: Multi-file patches — FILE-E-007 … FILE-E-011, FILE-I-004
### Task A4: Reading files — FILE-E-012 … FILE-E-016
### Task A5: Finding and searching — FILE-E-017 … FILE-E-024, FILE-I-009 … FILE-I-016
### Task A6: Git status and the output limit — FILE-E-025 … FILE-E-027
### Task A7: Tool list, arguments, events and batches — FILE-I-001 … FILE-I-008

Each of A2–A7:
- [ ] Copy the task's rows from the approved draft into `docs/testing/cases/02-files.md`.
- [ ] Write one test per row in `tests/e2e/files.rs` or `tests/interface/files.rs`, asserting exactly what the row promises (files on disk byte for byte, the tool result in the next request, JSONL events, exit status); every assertion must go red if the promise broke — show it for at least one assertion per test by breaking the product locally and restoring it.
- [ ] A failing case: found bug (Global Constraints).
- [ ] Gates: `env -u NODE_OPTIONS cargo nextest run --locked --test e2e --test interface --retries 0` (all pass, including the case-list checks); `cargo fmt --check` for touched files; validators when the Global Constraints say so.
- [ ] Commit: `test(e2e): <the task's area> (FILE-…)`.

FILE-I-001 (the tool-definition snapshot) checks in a reviewed snapshot file; it changes only together with a reviewed tool change.

### Task A8: Break-it for list A

- [ ] Move the pilot's runner and classifier into `scripts/break-it/` (`run.sh` taking the worktree, the patch folder and the suites as arguments; `classify.py` reading case IDs from the lists), with a short README. Commit: `test(break-it): keep the runner and classifier in the repository`.
- [ ] A fresh Claude agent that has not seen `tests/e2e`, `tests/interface`, `docs/testing/cases` or this plan reads README, the contract and the file tools' code and writes 15–25 breakages for list A (past bugs where it can: v0.5.24, v0.5.25, v0.5.28, #138, v0.2.24, v0.5.23).
- [ ] Apply each alone **in a separate worktree**, run the new tests, the unit subjects FILE-U-001…007 name, and list A's old tests; classify; close gaps with new or extended cases (listed under "Case list changes"); rerun them.
- [ ] Write `docs/testing/cases/02-files.break-it.md` in the pilot's format. Commit: `test(break-it): record what list A's tests catch`.

### Task A9: Delete list A's old tests

- [ ] Refresh the mapping first (spec amendment 5): re-inventory the files list A's old tests live in, so tests added since the research are claimed too; write `2026-12-27-block2-tools/disposition-a.md` (one row per old test: keep with its FILE-U subject, delete with the case that replaces it, or another block).
- [ ] Delete the `delete` rows and what only they used (helpers, fixtures, test-only hooks, nextest overrides, manifest entries); keep every `keep` row. Gates: full workspace suite `cargo nextest run --workspace --all-targets --locked --profile ci --retries 0 --no-fail-fast`, `tui_pty_contract` with `--profile ci-serial`, clippy adds no warning, `cargo check --release --workspace --locked`, validators. PR stays under 150 files.
- [ ] Commit: `test: delete the old tests list A's cases replace`.

### Task A10: Pull request 2A

- [ ] 20 runs in a row of both binaries on the final test code, `--retries 0`, on the Mac.
- [ ] With the owner's go-ahead: push, open the PR (body: what changed, "Case list changes", "Product changes", owner items), wait for Linux, Windows x64/arm64 and macOS to be green, then merge only on the owner's word.

## Phase B — pull request 2B: commands, background tasks, web tools and saved results (list B)

### Task B1: Replies computed from the request, held connections, token counts

**Files:** `tests/support/scripted_model.rs`, `tests/interface/harness.rs`, root `Cargo.toml` (dev-dependency `tiktoken-rs`).

- [ ] G1: a reply built from the request it answers (`Reply::from_request(|request| …)`), with `Request` helpers to read the latest tool result and pull a task id or a saved-result path out of it; self-tests.
- [ ] H2: `Reply::Hold`, which keeps the connection open until the server is dropped; self-test.
- [ ] G7: `tiktoken-rs` as a root dev-dependency for exact token counts.
- [ ] Commit: `test(harness): replies computed from the request, held connections`.

### Task B2: Local pages and test-only service origins

- [ ] G2: root dev-dependency `orca-tools = { path = "crates/orca-tools", features = ["test-utils"] }` so the tested binary fetches `http://127.0.0.1`; a second `ScriptedModel` serves pages.
- [ ] G3 and G4 (only with the owner's yes, decision 3): under `#[cfg(feature = "test-utils")]`, an origin override from an environment variable for DeepSeek's search, fetch and OCR APIs and for Brave and Exa, accepting only a loopback origin; `TestEnv` points Brave and Exa at a local listener that answers 503 by default, so no test can reach a real search service. Product commit with a code comment and no release note (test builds only).
- [ ] Commit(s): `test(harness): local pages for web_fetch`, `feat(tools): test-only service origins for the web tools`.

### Task B3: Running commands — CMD-E-001 … CMD-E-012
### Task B4: Background commands — CMD-E-013 … CMD-E-015, CMD-I-001 … CMD-I-009
### Task B5: Web pages and search — CMD-E-016 … CMD-E-020, CMD-I-010 … CMD-I-016
### Task B6: Documents and saved results — CMD-E-021 … CMD-E-024, CMD-I-017

Each of B3–B6 follows the A2–A7 steps with `docs/testing/cases/03-commands-web.md`, `tests/e2e/commands.rs` and `tests/interface/commands.rs`. B4 settles G5 first (does the supervisor already order a command's end before the next request? if not, the owner's answer to decision 4 decides between a small product guarantee and a unit-only row).

### Task B7: Break-it for list B

- [ ] As Task A8 with the repository scripts, for list B (past bugs: #178, #115, PR #185, #63, v0.5.33/v0.5.18 process-group stops, v0.2.24/v0.5.18 held pipes, v0.6.2, #71, v0.5.20, v0.6.7). Record `03-commands-web.break-it.md`.

### Task B8: Delete list B's old tests

- [ ] As Task A9, with `disposition-b.md`, the run_script placement the owner chose, and the 22 orca-platform shell tests (`resolve.rs`, `command.rs`) the inventories missed.

### Task B9: Report, spec and pull request 2B

- [ ] `docs/testing/block-2-report.md` (Chinese, for the owner): cases per layer per list, run times per binary and platform from CI, the 20-run result, tests and lines deleted, break-it totals and gaps closed, product bugs found and fixed, the count of tests added outside blocks 0 and 1's lists since the pilot merged (spec amendment 7), and what the design should change before block 3.
- [ ] Spec: block table split (02 files, 03 commands and web; later blocks move down by one), measured numbers. Commit: `docs(testing): block 2 report and spec amendments`.
- [ ] 20 runs, then push, PR, CI and merge on the owner's word, as Task A10.

## Execution notes for the controller

- Per task: write a brief from the task text (rows, files, gates) plus `global-constraints`, run `env -u NODE_OPTIONS codex exec -C <worktree> -s danger-full-access -c 'approval_policy="never"' --color never -o <last.md> - < <brief> > <log> 2>&1` in the background through a runner that reports STALLED after 45 quiet minutes; fix rounds resume the same session with its recorded `model_provider` (`~/Library/Caches/risso-verify/codex-resume-loop5.sh` pattern). A provider safety-filter stop is not retried: tell the owner, and a fresh Claude implementer finishes that task.
- Task review: a Claude subagent (opus) with the brief, Codex's final message and the review package.
- Final review after each PR's last task: a Claude subagent (opus) on the whole branch; one fix wave; a scoped re-review.
