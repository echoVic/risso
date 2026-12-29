# Inverted-Triangle Test System Design

- Date: 2026-12-20
- Status: the goal, the method (the inverted triangle), the route
  (approach A) and the rule for new work during the project were chosen by
  the owner in conversation on 2026-12-20. A reviewer read the document as a
  builder would; its four questions are answered in the text. The owner
  approved the written document on 2026-12-20, the list under "Calls made by
  the author" included. Amended the same day while planning the pilot: the
  pilot's case list passed 60 cases and was split in two (blocks 0 and 1, so
  later blocks moved down by one), and two facts about timeouts and retries
  were corrected after reading the code. Amended on 2026-12-27 after the
  pilot, from its report (`docs/testing/pilot-report.md`): measured numbers
  replace the guesses, and the rules gained what the pilot learned. Each
  changed passage carries that date
- Baseline: `main` at `64bcaed3` (v0.6.3)
- Evidence: counts taken from the baseline with scripts (test attributes per
  directory), a reading of the CI workflows, `.config/nextest.toml`,
  `docs/architecture/testing-principles.md`, the root `tests/` directory and
  the issue tracker. No test was run for this document. "Facts the plan must
  confirm first" lists what the design relies on

## Why

The owner cannot tell three things about today's tests: whether they test
what is truly core, whether they would stop the core from breaking, and
whether the cases are well designed. The request to "simplify the test
system" comes from that: the goal is a system small and clear enough for a
person to judge.

What the baseline shows:

| Where the tests are | Count | Share |
|---|---|---|
| Inside source modules (`crates/*/src`, `src/`) | 8,070 | 84.5% |
| A crate's own integration tests (`crates/*/tests`) | 745 | 7.8% |
| Through the real binary (root `tests/`: CLI, JSONL, server, ACP) | 631 | 6.6% |
| The TUI in a real terminal (`tests/tui_pty_contract.rs`) | 103 | 1.1% |

- Outside these there are about 90 shell checks run with `tui-test` on macOS,
  four static validators with their self-tests (about 10,900 lines of
  JavaScript, one of them pinned to a 394 KB manifest), Node tests for the
  installers and the release workflow, Python tests for the eval tooling, and
  six real-API scripts run by hand before a release.
- `.config/nextest.toml` carries 30 overrides, most of them keyed to single
  test names.
- The issue tracker holds 45 reports titled `[Bug]`. Most were found by eval
  runs or real use after a release, on core paths: `exec` did not stop child
  commands on SIGINT (#72), a cut stream ended the session (#62), a duplicate
  tool-call id ended the session (#67), rewind lost its checkpoints (#163), a
  vague cleanup deleted a notes file (#228).
- Nothing measures what the tests catch. There is no coverage tooling and no
  record of breaking core code on purpose to see which test goes red.

So the tests sit next to the implementation, the bugs that reached people
were on the seams between parts, and nobody knows what the 9,500 tests would
catch.

## What the owner decided

1. **The goal** is to see and trust that the tests guard the core: what is
   tested, whether it holds, whether the cases are sound.
2. **Every feature area is core**, subagents, workflows and Goal included.
   The work does not sort features into core and peripheral.
3. **The method is the inverted triangle**: E2E tests are the widest layer,
   interface tests the middle, unit tests the narrowest.
4. **The route is approach A** (see Approaches): one functional block at a
   time, each with a case list the owner reads, new tests for the upper two
   layers, a check that breaking the block's code turns those tests red, and
   then deletion of the block's old tests.
5. **Once the pilot lands, new work follows the new way in every block**,
   flipped or not (see "While blocks are still unflipped").

## Goals

- Each block has a case list a person can read in about ten minutes. Each E2E
  and interface case in it has exactly one automated test.
- Product behaviour is guarded first by E2E tests, then by interface tests.
  Unit tests remain only for pure logic and for faults nothing outside can
  trigger.
- For each block there is a record showing that deliberate breakages of its
  core code are caught by the upper two layers.
- When a block is done, its old tests are gone. Over the whole project the
  number of tests, the lines of test code and the kinds of checks all go
  down.
- The new tests are deterministic: they pass without retries and do not
  depend on timing.

## Non-goals

- A coverage percentage.
- Continuous mutation testing in CI. The break-it check runs once per block,
  when the block is flipped.
- Changing the real-API scripts or the Terminal-Bench evals. They stay as
  they are, above the triangle (see "Live checks").
- Changing the tests of the eval tooling (`terminal_bench/`, `scripts/eval/`).
  They test tools, not the product.
- A TUI harness for Windows in the pilot. The TUI block decides it.
- Doing every block in one go. The pilot comes first and its results may
  change this design.

## Anti-goals

These would make the work a failure even if every test passed:

- A case list nobody reads: too long, written in code terms, or shaped like
  the source tree.
- New tests that need a retry, a sleep or a scheduling override to pass.
- Old tests deleted before the block's break-it check has passed.
- Two systems living side by side for good: the old tests of a finished block
  still in the tree.
- E2E tests that look at internals (state files, the session database, log
  lines). They would be pinned to the implementation again.

## Constraints

- Three platforms: Linux, Windows (x64 and arm64) and macOS. Today the PTY
  suite is Unix-only (`#![cfg(unix)]`) and the `tui-test` scripts run on macOS
  only. CI runs cargo tests on Linux and Windows, not on macOS.
- `release.yml` requires the checks named `linux-full`, `native-x64` and
  `native-arm64` on the tagged commit. These names must keep working.
- `windows-ci.yml` fails when a listed test name is missing (23 names for
  x64, 15 for arm64). Deleting or renaming one of them needs the list changed
  in the same commit.
- The static validators pin baselines and run in CI. A deletion that moves a
  baseline updates it in the same commit.
- CI fails if a test writes to the real `~/.risso` or `~/.orca`.
- Normal tests never need a real API key.
- `cargo nextest` is the runner.
- CodeRabbit skips pull requests of more than 150 files. A block whose
  deletions pass that number puts them in a second pull request.

## Approaches

**A. Flip one block at a time (chosen).** For each block: write the case
list and have the owner read it, add the E2E and interface tests, break the
block's core code on purpose and confirm the new tests go red, then delete
the block's old tests. There is never a gap in protection, and each block
ends with a list and a record the owner can check. The cost is that the test
count rises before it falls, and about a dozen blocks take many rounds.

**B. Cut first, fill later.** Delete most unit tests by rule in one step,
then add the upper layers. The repository and CI shrink at once, but until
the upper layers exist there is a gap in protection while features and
releases continue. Rejected for that gap.

**C. Add the upper layers and let the old tests die off.** The new tests
become the only gate; old tests are neither deleted nor maintained and are
removed whenever one breaks. Least work, but the tree keeps thousands of
tests nobody trusts for a long time, which is the opposite of the goal.
Rejected for that.

The owner chose A. The author recommended running one block as a pilot first.

## The design

### The three layers

**E2E.** Something happens to a person's task or conversation. A case starts
from a user action (a prompt, a key, a client request that starts work) and
ends at a result the person cares about: the files, the answer, the exit
status, what is on the screen. Failures the person lives through are E2E
cases too: the network drops, the model returns nonsense, a command hangs.

- It runs the real `risso` binary with a real temporary home and workspace,
  real shell commands, the real sandbox and the real session store.
- It enters through a shipped entry point: `risso exec`, the TUI in a
  terminal, or a client session over the app-server protocol or ACP.
- It asserts only on what a person or client can observe: JSONL events,
  protocol messages, files in the workspace, the exit code, the screen, and
  the requests the fake model received.
- State that lasts is checked through the product (resume the conversation
  and look), never by reading the store.

**Interface.** A party that programs against Risso sends X and must get
exactly Y. A case starts from a written contract and checks it precisely:
field names, schemas, error codes, order, limits. The parties and their
contracts:

- scripts and CI: the CLI flags, exit codes and JSONL events
  (`docs/harness-contract.md`);
- editors and clients: app-server JSON-RPC and ACP methods;
- the model: tool schemas and tool results;
- DeepSeek: the HTTP requests Risso sends and how it treats each kind of
  response;
- MCP servers, hooks, plugins and skills: their protocols and file formats;
- older versions of Risso: session and config files they wrote.

Interface tests go through the real binary or the real wire, the same as E2E.
The difference is the subject: a contract, not a person's task.

**Unit.** Pure logic with many input combinations: parsers, state machines,
path handling, redaction, pricing arithmetic, text layout and rendering of a
given state. A unit test has no process, no network and no clock.

The unit layer also holds the few **fault cases** nothing outside can
trigger, such as a full disk, a busy database or a crash between two writes.
Each one is listed in the block's case list with the reason it cannot be an
E2E or interface case.

**The shape.** In a block, E2E cases are the most numerous, interface cases
fewer, unit subjects fewest. This is a guide. A block that departs from it
says why in its case list (the TUI's rendering logic is the expected
example).

**Live checks** sit above the triangle. Some core risks are about the
model's judgment (#228 is one), and a scripted model cannot show them. They
stay with the real-API scripts and evals run before a release. A case list
may name such a case and the script that covers it. This project adds no new
live infrastructure.

### Real on this machine, fake across the network

Everything on the machine is real: the binary, files, commands, sandbox,
database, terminal. Everything across the network is a local fake that
speaks the real wire protocol:

- **The model**: a scripted DeepSeek server on `127.0.0.1`. A test gives it
  the replies to play (reasoning, text, tool calls, usage) and the faults to
  inject (429, 5xx, a cut stream, a dropped connection, a slow reply). The
  binary runs with its default provider, as people run it, and `--base-url`
  pointed at the fake, so the real request building, streaming and retry
  code runs (2026-12-27: tests never pass `--provider`, because the default
  must be DeepSeek). The fake records every request. A test fails if the
  binary asks for more replies than the script holds or leaves replies
  unplayed.
- **Web search, fetch and OCR backends**: local fake HTTP servers.
- **MCP servers**: local fixture servers.

The in-product `mock` and `deepseek-fixture` providers are not used by new
tests.

### Case lists

- One file per block: `docs/testing/cases/<nn>-<block>.md`, written in
  Chinese, in the words a user of the product would use.
- Each case has an ID, one sentence of scenario and expected result, its
  layer and its entry point. A case that exists because of a past bug names
  the issue.
- IDs look like `TURN-E-003`: block, layer (`E` E2E, `I` interface, `U` unit,
  `L` live), number. IDs are never reused.
- E2E and interface cases map one to one to tests. The test's name carries
  the ID, so a failing run names the case.
- The unit section lists subjects, not single tests: the module, the logic
  it covers and why it is pure logic or an unreachable fault.
- A list holds at most about 60 rows, every layer counted. The pilot's lists
  came to just over 50 rows each; plan a list at about 50, so the cases the
  break-it check and later work add still fit (2026-12-27). A block that
  needs more is split.
- A check fails when a case has no test or a test in the two new binaries
  has no case. The list cannot drift from the tests. Each binary checks its
  own layer against the tests it was compiled with, on the machine that runs
  it (2026-12-27). So a `cfg` gate that removes a test on one platform only
  is noticed only by a run on that platform, and a test that skips itself at
  run time cannot be seen: a test never returns early to skip, and a
  platform limit is a `cfg` gate with a note in its row.
- **The owner approves a block's list before its tests are written.** This is
  where "is it testing the core" and "are the cases sound" get answered.

### How cases are designed

Cases for a block come from five sources, in this order:

1. **Promises**: each sentence about the block in the README and in
   `docs/harness-contract.md` gives the normal paths.
2. **What goes wrong for the person**: cancel, error, timeout, denial, crash
   and restart, for each normal path where it applies.
3. **Edges**: sizes and limits, each at its exact value and one past it;
   every exit code the contract lists; a claim that nothing happened (no
   writes, no change), checked after a failed attempt too; each output
   format a promise covers (JSONL and text); paths with spaces and symlinks;
   platform differences. (2026-12-27: the four additions are the four kinds
   of case the pilot's break-it check found missing.)
4. **History**: every bug in this block that reached a release (issues and
   release notes) becomes a case.
5. **The old tests**: the block's existing tests are read for behaviours
   worth keeping that the first four sources missed.

Before the list goes to the owner, a reviewer who did not write it checks it
against sources 1 and 4 for gaps.

### When a new case fails

A case states what the product promises, not what it does today.

- **Nothing written promises the behaviour.** The list marks the case "to
  decide". The owner decides the behaviour when approving the list, or drops
  the case. A new test is never bent to match whatever the product happens to
  do.
- **The product is wrong.** That is a found bug. It is fixed in the block's
  pull request as a commit of its own, gets a line in
  `docs/releases/unreleased.md`, and is listed in the pull request under
  "product changes".
- **The fix is too large for the block** (it reaches into another block's
  code or needs a design of its own). It becomes an issue. The case stays in
  the list, marked blocked with the issue number, and its test is ignored
  until the fix lands. The block's report counts these.
- **A new test fails now and then because of a race in the product.** Same
  as above: a found bug, fixed at the cause.

### The break-it check

This answers "would it stop the core from breaking". It runs once per block,
after the new tests exist and before any old test is deleted.

1. A fresh agent that has **not seen the new tests** reads the block's
   promises and product code and writes 15 to 25 breakages: small, realistic
   bugs such as a dropped retry, a skipped checkpoint, a swapped condition, a
   missing event or an ignored cancel. Bugs from the block's history are
   reintroduced where possible. It breaks what the code does, not the wording
   of prompts: behaviour that depends on the model reading a prompt belongs
   to live cases and is outside this check.
2. Each breakage is applied alone in a scratch worktree. The block's E2E and
   interface tests run, the unit subjects named in the case list run, and so
   do the block's old tests.
3. The result is a table: breakage, the cases that caught it and their
   layer, whether the old tests caught it.
4. **Pass bar**: every breakage is caught by a case in the block's list: an
   E2E case, an interface case, or a named unit subject. An uncaught breakage
   means a missing case: the case is added to the list (the owner sees the
   change) and the check reruns for it. A breakage only the old tests caught
   is a gap to close the same way. When two blocks are flipped together, a
   case in either list counts. A breakage of behaviour another block owns is
   recorded as outside the block; it passes when a test that stays catches
   it, and that block turns it into a case when it is flipped (2026-12-27).
5. **How much rests on the unit layer is shown.** If more than about a
   quarter of a block's breakages are caught only by unit subjects, the
   block's report says so, and the owner decides whether a fixed duration
   should become configurable or the block's cases need another look.
6. The table is saved as `docs/testing/cases/<nn>-<block>.break-it.md`. The
   breakages themselves are not committed.
7. What the pilot learned about running the check (2026-12-27). It applied
   the breakages with a shell runner and sorted the results with a Python
   classifier. Both now live in `scripts/break-it/` (2026-12-28).
   During the pilot one breakage took about two minutes of
   machine time (a build and four suites). The runner patched the shared
   worktree instead of a scratch one; no commit was contaminated, but
   later blocks keep to step 2. A breakage the agent cannot write is
   recorded as not tried, and its case as not yet shown red: the pilot's
   attempt at #114 was stopped by a safety check, so TURN-E-010 has never
   gone red. Breakages about security may need a person to write them.

### Deleting old tests

After the break-it check passes:

- Every old test of the block is deleted except the unit subjects named in
  the case list.
- What only those tests needed goes with them: helpers, fixtures, test-only
  hooks in product code, nextest overrides, entries in the Windows name list
  and validator baselines.
- **Which tests belong to a block**: each block's plan names its source
  modules and root test files. Tests in files shared by several blocks (for
  example `runtime_host_tests.rs`) are assigned by what they test and
  recorded in a mapping the plan produces. A test no block claims stays until
  the final sweep. The mapping is refreshed just before deletion, so tests
  added to the block's files after the plan was written are claimed too
  (2026-12-27: the pilot's mapping predates the tests v0.6.5 to v0.6.7
  added, except the two #230 contract tests, which were deleted; the rest
  stay until the final sweep).
- Old root test files (`cli_contracts`, `runtime_contracts`,
  `workflow_contracts`, `session_server_contract`, `subagent_contract`,
  `subagent_recovery_contract`, `workflow_cli_contract`,
  `tui_pty_contract`) shrink block by block. A test in them that matches a
  case is moved into the new binaries under the case's ID; the rest are
  deleted with their block.

### Where the tests live

- `tests/e2e/main.rs` with one module per block: the binary `e2e`.
- `tests/interface/main.rs` with one module per block: the binary
  `interface`.
- Unit tests stay next to the code they test.
- Shared support for both binaries lives in `tests/support/`.

Running a layer is one command: `cargo nextest run --test e2e` or
`cargo nextest run --test interface`.

### What the harness must do

- **The scripted model** described above, as one shared piece. The three
  copies of a fake DeepSeek server in today's tests
  (`exec_tool_requested_contract.rs`, `exec_jsonl_coalescing_contract.rs`,
  `subagent_recovery_contract.rs`) show the pattern.
- **An isolated run**: each test gets its own home, workspace and ports, and
  an environment cleaned of brand variables and keys. Any two tests can run
  at the same time.
- **Runners** for the entry points: `exec` (returns events, exit code and
  output), the TUI in a PTY (type keys, wait for a screen), and a protocol
  client for app-server and ACP (`tests/support/server_test_client.rs` is the
  starting point).
- **Waiting by event only**: a test waits for an event, a screen or a
  process exit with a generous limit. Reaching the limit fails the test and
  prints the transcript. No test sleeps for a fixed time.
- **Windows from the start** for the `exec` and protocol runners.

### Rules that keep it trustworthy

- **No retries.** The two new binaries run with zero retries everywhere.
- **No overrides.** A new test never gets an entry in `.config/nextest.toml`.
  If it needs one, its isolation is fixed instead.
- **A test that fails now and then is a defect.** It is fixed at the cause
  or removed with its case, and the case list shows the removal.
- **No long waits.** An E2E case never waits out a product timeout longer
  than about two seconds. If the person can configure the duration, the test
  sets it short. If the protocol lets the other side set it (a `Retry-After`
  header from the fake model), the fake sets it short. If neither, the
  behaviour is a unit subject with time injected and is listed as such; a
  narrow seam for time may be added to product code for it.
- **Time only as a lower bound.** A test asserts that a measured gap is at
  least some duration, or checks a value the product reports; it never
  asserts that something finished within a duration. The harness's generous
  limit, which only catches hangs, is not such an assertion (2026-12-27: a
  review in the pilot found a hidden upper bound, which fails a correct
  product on a slow machine).
- **A case skipped on a platform says so** in the case list.

### While blocks are still unflipped

Flipping every block takes many rounds, and features keep being built
meanwhile. The owner chose that new work follows the new way everywhere, so
that the old tests stop growing. From the day the pilot lands:

- **New features and new behaviour, in any block**: the case goes into the
  block's case list first, then its E2E or interface test is written. Unit
  tests are written only for pure logic and for listed fault or timed
  subjects. A bug fix follows the same rule: its regression test is a case.
- **A block that has not been flipped** gets its case list file with the
  first such case. The list starts with just those cases and is completed
  when the block's turn comes.
- **Approval.** The owner approves a block's full list when the block is
  flipped. Later changes to any list ride in the pull request that needs
  them and are listed in its description under "case list changes". They
  need no separate approval.
- **Where the harness cannot express a case yet** (after the pilot the TUI
  and protocol runners cover only a few scenarios), the test is written the
  old way and the pull request says so. Such tests are picked up when their
  block is flipped.
- **In a flipped block** no test is added outside its case list.
- **Old tests in unflipped blocks** are kept working as before until their
  block's turn.

The pilot builds no CI check for these rules beyond the case-to-test check;
review carries them. The pilot's report says whether a check is needed. Its
answer (2026-12-27): not yet. The rules start when the pilot merges, so the
pilot could not watch them work. Block 2's report counts the tests added
outside the case lists in blocks 0 and 1 since the merge; if there are any,
a check is added.

### Checks outside the triangle

Each is judged by one question when its block is flipped: does it protect
something an outside observer could never see go wrong?

- **The four static validators.** One that protects a security or
  architecture boundary no test can observe stays (the command-execution
  boundary and the HTTP-client boundary are the likely ones). One whose
  promise is observable behaviour is replaced by cases and deleted with its
  self-test and manifest. The owner confirms each verdict in the block that
  covers it; whatever is left is settled in the final sweep.
- **Node tests for the installers and the npm launcher** are E2E and
  interface tests of the install block. They get case IDs there and stay in
  Node. `release_workflow_contract.test.mjs` and
  `pages_workflow_contract.test.mjs` check the text of workflow files and are
  judged by the same question.
- **The `tui-test` shell scripts** do the same job as the PTY harness. The
  TUI block folds the two into one harness.
- **The in-product `mock` and `deepseek-fixture` providers** are removed in
  the final sweep if nothing but old tests used them.
- **The 30 nextest overrides** go away with the tests they name.

### CI

- **During the project** the two new binaries are test targets of the root
  package (`orca-agent`), so the existing Linux and Windows jobs run them
  with no workflow change.
- **macOS.** The only macOS job is `macos-tui-e2e` in `tui-e2e.yml`. It does
  not install nextest, and its path filter skips `tests/**` outside
  `tests/tui-e2e/`. The pilot installs nextest there, widens the filter to
  the new test directories and `tests/support/`, and adds a step that runs
  both binaries. The job stays outside the release gate, as it is today.
  Whether macOS becomes a required check is decided with the owner in the
  final sweep.
- **Deleting tests** updates the Windows name list and validator baselines
  in the same commit.
- **The final sweep** reshapes each platform's jobs by layer (unit,
  interface, E2E) behind the three check names the release gate requires.

### Documents

- `docs/architecture/testing-principles.md` is replaced in the pilot by a
  one-page statement of this design's rules: the layers, the fakes, case
  lists, the break-it check, deletion, the trust rules and the rules for new
  work while blocks are still unflipped. Its present first principle (unit
  tests own logic, black-box tests own wiring) is the opposite of the
  inverted triangle.
- `CONTRIBUTING.md` names the contribution gate as
  `cargo test --workspace --all-targets -- --test-threads=1`, which is not
  what CI runs. The pilot corrects it.

## Blocks and order

Every block is core. The order follows what the harness can do at each step
and where bugs have escaped before. Each block is its own plan and pull
request and follows the recipe above.

| # | Block | Covers |
|---|---|---|
| 0 | A task runs to the end (pilot, `TURN`) | the turn loop, malformed model output, budgets, the blocked status, exit codes, the verification command, the JSONL contract |
| 1 | Talking to the model service (pilot, `MODEL`) | the stream, retries, provider errors, the request sent to DeepSeek, the responses it sends back |
| 2 | Files (`FILE`) | reading, `glob`, `grep`, `git_status`, `edit`, `write_file`, `apply_patch`, the tool output limit, the tool definitions sent to the model |
| 3 | Commands and web tools (`CMD`) | `bash` and the `task_*` tools, `web_fetch`, `web_search`, `read_document`, saved (spilled) results |
| 4 | Scripts that call tools (code mode) | `run_script`: its own list `04-code-mode.md`, written and flipped in a round of its own after blocks 2 and 3; mostly unit subjects for the script engine, which the list explains |
| 5 | Permissions and safety | the four modes, approvals, the sandbox on each platform, folder trust, secrets, workspace boundaries, the rules of the external-content markers (ids, source encoding, forged markers, parallel fetches) |
| 6 | Stopping | Esc, Ctrl+C, signals, timeouts, stopping a tree of work |
| 7 | Conversations on disk | save, resume, fork, search, rename, archive, compaction, rewind, files from older versions |
| 8 | The TUI | composer, transcript, panels, console, review, work location, terminal drawer, the plan panel (`update_plan`) |
| 9 | Subagents | sync and async, nesting, steering, stopping, recovery, capacity |
| 10 | Workflows, Goal, alarms and recurring tasks | |
| 11 | Extensions | MCP, plugins, skills, hooks, custom tools, project instructions |
| 12 | Protocols | app-server JSON-RPC, ACP, the JSONL schema in detail, `ask_user_question` answers |
| 13 | Memory | |
| 14 | Computer use | |
| 15 | Install, update, migrate, packaging | |
| 16 | Usage and cost | token usage, prices, peak hours and holidays, price refresh, custom prices, per-use fees of DeepSeek's web tools and OCR |
| 17 | Final sweep | unclaimed tests, validators, CI by layer, overrides, in-product fake providers, product code only tests reach |

Blocks 0 and 1 were one block until its case list was written: it came to
more than 60 cases, so it was split by the rule above. The pilot does both.
Block 16 was added when the pilot's case lists were reviewed: no block owned
the cost estimate, and its tests (`tests/cli_contracts/pricing_contract.rs`)
sit in the pilot's files. They stay until block 16.

A block larger than about 60 rows is split when its list is written; an
area as large as the pilot's comes to about 100 rows, two lists
(2026-12-27). The TUI is the next likely one. Block 2 (tools) came to
about 100 rows and was split the same way into blocks 2 and 3 (2026-12-27);
`run_script` became block 4.

## The pilot: "a task runs to the end" and "talking to the model service"

**Scope.** The promise in the README's opening: given a task, Risso reads,
edits, runs commands, checks the result and keeps going until it is done or
needs a decision. In the pilot this means:

- request, streamed reply, tool call, tool result back to the model, repeat,
  final answer, the run ends with the right status and exit code;
- reasoning and text deltas, several tool calls in one reply, reasoning sent
  back on tool-call turns;
- retry after 429, 5xx, a cut stream and a dropped connection; an error that
  cannot be retried ends the run with the right status;
- malformed model output: an unknown tool, bad arguments, a duplicate
  tool-call id;
- a tool call the model writes as plain text. Nothing promises what the main
  loop does with it: today the text becomes the final answer and the run
  ends as completed, and only the Goal verifier rejects such replies. The
  case list raises it as "to decide";
- budgets (`--max-turns`, `--max-tool-calls`, `--max-cost-usd`,
  `--max-wall-time-secs`): the run settles the current tool and ends with
  exit code 4 and the typed terminal object;
- the verification command at the end of a run;
- the same turn through the TUI and through a protocol client, two or three
  cases each, to prove those runners.

What each tool does, permissions, stopping and what is saved on disk belong
to blocks 2 to 7, not the pilot.

**Fixed durations in the pilot's code.** None of these can be set by a
config key or a flag today:

- `crates/orca-provider/src/http_client.rs`: connect timeout 30 s, idle
  timeout on a stream 300 s, up to 3 HTTP retries with a backoff that starts
  at 1 s (a `Retry-After` header replaces the backoff). The 120 s request
  timeout applied only to single-attempt requests such as summaries, so a
  streaming turn whose server never sent response headers waited forever
  unless `--max-wall-time-secs` gave it a deadline. The pilot fixed this
  (MODEL-U-010): a streamed request now gives up on the headers after 120 s
  and retries; the whole body still has no total timeout;
- `crates/orca-runtime/src/provider_retry.rs`: up to 5 attempts (2 for a
  closed stream) with a backoff from 250 ms to 8 s;
- `crates/orca-runtime/src/provider_turn.rs`: one turn may send at most 5
  requests in all, a limit the HTTP retries and the runtime retries share.

So a case such as "one 429, then the run completes" is an E2E case with the
fake sending `Retry-After: 0`, and "a cut stream is retried once" costs about
250 ms. Running out of retries is an E2E case too: with `Retry-After: 0` the
five sends take well under a second. The idle timeout and the arithmetic of
the backoff cannot be waited out; they are unit subjects.

**Old tests in scope.** Planning read every test in 24 files, 367 in all:
in `crates/orca-runtime/src`, `agent_loop.rs`, `provider_turn.rs`,
`provider_retry.rs`, `runtime_turn_loop.rs`, `budget_controller.rs` and
`budget_soft_landing.rs`; in `crates/orca-core/src`, `budget.rs` and
`verification.rs`; in `crates/orca-provider`, `lib.rs`, `deepseek_http.rs`,
`http_client.rs`, `streaming.rs`, `tool_schema.rs`, `key_check.rs`,
`prompt_cache.rs` and its two files under `tests/`; in `tests/cli_contracts`,
`agent_loop_contract.rs`, `exec_jsonl.rs`, `exec_jsonl_coalescing_contract.rs`,
`exec_tool_requested_contract.rs`, `provider_contract.rs`,
`pricing_contract.rs` and `verification_contract.rs`. Of the 367, 217 test
behaviour of blocks 0 and 1: 60 stay as the unit subjects the case lists
name and 157 are deleted. The other 150 sit in the same files but belong to
later blocks and stay where they are. The plan carries the row-by-row
inventory and the fate of each test. `crates/orca-provider/src/context.rs` and `context_tests.rs`
(142 more tests) are about context management and belong to block 7. Two
tests main added for #230 during the pilot
(`tests/cli_contracts/exec_text_tool_call_contract.rs`) joined the delete
list on 2026-12-21, making 159 rows. The deletion removed 158 tests, 2 files
and 5,344 lines; the 159th, `jitter_value_is_in_range`, had already given
way to the jitter tests MODEL-U-002 keeps (2026-12-27).

**What the pilot delivers.**

1. The harness: the scripted model, the isolated run, the `exec` runner, and
   TUI and protocol runners sufficient for the pilot's cases.
2. The case lists `docs/testing/cases/00-turn.md` and `01-model.md`,
   approved by the owner before tests are written.
3. The tests in `tests/e2e` and `tests/interface`, and the check that ties
   cases to tests.
4. The break-it record.
5. The deletion of the pilot's old tests.
6. The new `testing-principles.md` and the corrected `CONTRIBUTING.md`.
7. A short report with measured numbers: cases per layer, run time of each
   new binary on each platform, the result of 20 repeated runs, tests and
   lines deleted, and what the break-it check found.

**The pilot is accepted when:**

- the owner has approved the case list;
- every E2E and interface case has exactly one test and the check passes;
- the two new binaries pass 20 runs in a row on a Mac with zero retries;
- on the pull request, no failure of a new test in any CI run is left
  unexplained, and none is answered with a retry or an override;
- the pilot's E2E and interface tests together finish in under 3 minutes on
  the Linux CI runner;
- the break-it check has at least 15 breakages written by an agent that had
  not seen the tests, and every one meets the pass bar;
- the pilot's old tests are deleted and the Linux, Windows and macOS checks
  are green.

**After the pilot** the owner reads the report. Its numbers replace the
guesses in this design (run time per case, cases per block, how many old
tests a block removes), and this document is amended before block 2 starts
(2026-12-27: the block numbers moved down by one when the pilot was split
and by two more when block 2 was split and `run_script` got a block of its own).

**Measured by the pilot** (2026-12-27; details in
`docs/testing/pilot-report.md`):

- **Cases per block**: just over 50 rows each, about 40 to 50 of them E2E
  and interface cases with one test each; the counts by layer are in the
  report. An area as large as the pilot's needed two blocks.
- **Run time per test**: about one second of test time per test on the CI
  runners, about 1 to 1.6 seconds per E2E test and 0.6 to 1 second per
  interface test: 89 to 137 seconds summed for the tests the pilot had then
  (109 on Linux and macOS, 105 on Windows, which lacks the four Unix-only
  ones); 30 seconds of wall time on the macOS runner, about 15.6 seconds
  for the final 113 tests on a developer's Mac. If later blocks are like
  these, all blocks together come to about 700 tests and ten to fifteen
  minutes of summed test time per platform.
- **Old tests per block**: the pilot claimed 219 old tests, kept 60 as unit
  subjects and deleted 158 (one more had already been replaced by new unit
  tests): under 2% of the repository's tests. Most old tests sit in blocks
  still to come; `orca-tui` alone has about 2,700 unit tests.
- **Break-it**: 47 breakages. The 44 inside the two blocks were all caught
  by cases (by unit subjects alone: 1 of 23 and 3 of 24); the blocks' old
  tests caught 27 of the 47. The check found 4 missing cases, all in
  block 0.

**Measured in block 2 of the plan, list B** (2026-12-28, now block 3 in
the table above). See [the report](../../testing/block-2-report.md).

- **Cases**. The 51 rows comprise 25 E2E cases, 17 interface cases, 8 unit
  subjects and 1 live check. Seven E2E cases run only on Unix and one
  interface case runs only on Windows. [List A](../../testing/block-2a-report.md)
  has 52 rows with 28 E2E cases, 16 interface cases, 7 unit subjects and
  1 live check. Five E2E cases and one interface case run only on Unix
  and one interface case runs only on Windows.
- **Run time**. The table sums individual nextest durations in seconds for
  each binary, including earlier cases and harness tests, as in the pilot.
  The last column sums only list B's cases across the two binaries.

  | CI runner | Commit | Tests | `e2e` | `interface` | Both | List B |
  |---|---|---:|---:|---:|---:|---:|
  | Linux | `f80707fe1` | 166 | 117.594 | 64.733 | 182.327 | 65.735 |
  | Windows x64 | `f80707fe1` | 155 | 143.784 | 97.912 | 241.696 | 93.252 |
  | Windows arm64 | `f80707fe1` | 155 | 123.953 | 97.406 | 221.359 | 86.661 |
  | macOS | `e6249677a` | 164 | 139.752 | 59.297 | 199.049 | 84.562 |

  The Linux sum exceeded three minutes. The tests ran in parallel over
  about 91.4 seconds by the job timestamps. The macOS job took 61.223
  seconds of wall time for all 166 tests at `d4b9fe03a`. On a
  developer's Mac all 166 tests at the final test code (`69eda6997`)
  passed 20 times in a row with zero retries, averaging 21.087 seconds per
  run (19.504 to 21.924); eight runs reported a total of ten leaky passes.
  (An earlier series at `f80707fe1`, before the last test changes,
  averaged 21.095 seconds.)
- **Old tests** (updated 2026-12-29). Of 1,523 tests reviewed, 1,192 belong
  to other blocks, 177 stay under list B's unit subjects (including ten new
  regression tests) and 154 were deleted. The deletion and restorations
  removed 5,082 lines and added 150 in 33 files, a net reduction of 4,932 lines.
- **Break-it** (updated 2026-12-29). With `--save-history`, CMD-E-015 caught
  the lost workspace lifetime on reload and replaced the disk refresh unit
  test. E2E cases caught 22 of 26 breakages and interface cases caught the
  other four. No tests were added outside the lists for blocks 0 and 1
  since the pilot merged at `3ab8ddd65`.

**Measured in block 2, list A** (2026-12-30). See [the file tools
report](../../testing/block-2a-report.md) for the times by binary and platform.

- **Run time**. On Linux at `61b062ecb`, the 214 tests summed to 241.903
  seconds, including 63.937 for the 43 file cases. They ran in parallel
  over about 121.2 seconds. After the last interface assertions were added,
  all 214 tests at `5ef12cf46` passed 20 times in a row on a developer's Mac
  with zero retries, averaging 25.947 seconds (23.921 to 28.339). Six runs
  reported seven leaky passes in total.
- **Old tests**. Of 1,386 tests reviewed, 1,109 belong to other blocks,
  133 stay under list A's unit subjects and 144 were deleted. The deletion
  and restorations removed a net 3,601 lines.
- **Break-it**. Of 25 breakages, list A's E2E and interface cases caught
  20 and list B's CMD-I-011 caught one more. Two were caught only by unit
  subjects and two by retained tests in other blocks. Six cases were extended.

## Facts the plan must confirm first

- How `risso exec`, the TUI and the protocol servers take a base URL for
  DeepSeek, and that `--provider deepseek` with a local URL needs nothing
  else (`exec_tool_requested_contract.rs` does this for `exec`).
- How long the debug binary takes to start, and so what one E2E case costs.
- Why the PTY suite runs one test at a time today, and whether tests with
  their own home can run together.
- Which entries of the Windows name list and which validator baselines refer
  to tests in the pilot's files.
- Whether the root package's test targets are picked up by the Linux job
  `linux-tui-and-root` and the Windows suite jobs as assumed.
- Whether anything outside tests uses the `mock` and `deepseek-fixture`
  providers (docs, demos, the TUI's own defaults).

## Left to the builder

- The harness's API and the file layout inside `tests/e2e`, `tests/interface`
  and `tests/support`.
- How a test carries its case ID and how the case-to-test check is built.
- How the mapping from old tests to blocks is produced.
- The breakages themselves, and whether a mutation tool adds to the
  hand-written list.
- The wording of the new `testing-principles.md`.

## Calls made by the author

The author made these calls; the owner did not raise them. The owner read
the list and approved the document with it on 2026-12-20. Each can still be
overridden.

1. The pilot comes first and its block is "a task runs to the end".
2. The definitions of the three layers for this product, and live checks as
   a level above them.
3. E2E uses a scripted model over the real wire, never the real API.
4. Case lists are written in Chinese; test names and code stay in English.
5. The five sources for designing cases and the limit of about 60 cases per
   list.
6. The break-it check: 15 to 25 breakages per block, written by an agent
   that has not seen the tests, and the pass bar.
7. The trust rules: no retries, no overrides, no sleeps, no long waits.
8. Two new binaries, `e2e` and `interface`, in the root package.
9. The block list and its order.
10. The pilot's acceptance numbers: 20 runs in a row, under 3 minutes, at
    least 15 breakages.
11. The validators and the other checks outside the triangle are judged one
    by one, by the question given above, in the block that covers each.
12. The pilot adds the two new binaries to the macOS CI job, which stays
    outside the release gate until the final sweep.
13. A bug that a new case finds is fixed in the block's pull request as its
    own commit with a release note; a fix too large for the block becomes an
    issue and its case is marked blocked.
14. A behaviour nothing promises is put to the owner as "to decide" when the
    case list is approved.
15. The break-it check counts a catch by a named unit subject, shows the
    layer of every catch, and leaves prompt wording to live cases.
16. Under the owner's rule for new work: later changes to a case list need
    no separate approval, a case the harness cannot express yet is tested
    the old way, and no CI check enforces the rule in the pilot.
