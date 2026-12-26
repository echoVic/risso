# Risso Testing Principles

Risso's tests form an inverted triangle: end-to-end (E2E) tests widest,
interface tests in the middle, unit tests narrowest. These rules bind every
new test. The reasons and the procedure for flipping a block are in the
[design](../superpowers/specs/2026-12-20-inverted-triangle-testing-design.md),
the cases in [`docs/testing/cases/`](../testing/cases/), the numbers in the
[pilot report](../testing/pilot-report.md).

## Layers

- **E2E: a person's task**, from what they do (a prompt, a key, a client
  request) to what they get (the files, the answer, the exit status, the
  screen), failures they live through included.
- **Interface: a written contract** with a party that programs against
  Risso: CLI flags, exit codes and JSONL events
  ([harness contract](../harness-contract.md)), protocol messages, tool
  schemas, MCP, hook, plugin and skill formats, DeepSeek requests and
  responses, files older versions wrote.
- **Unit: pure logic** (parsers, state machines, arithmetic, rendering),
  faults nothing outside can trigger, and durations too long to wait out.
  No process, no network, no real clock.
- **Live checks** above the triangle: the real-API scripts and evals run
  before a release cover the model's judgment.
- In a block, E2E cases outnumber interface cases, which outnumber unit
  subjects, unless its list says why not.

## Real on this machine, fake across the network

- Tests run the real `risso` binary with real files, commands, sandbox and
  session store, through `risso exec`, the TUI, or an app-server or ACP
  client.
- Everything across the network is a local fake speaking the real wire
  (not the in-product `mock` or `deepseek-fixture` providers). The model is
  a scripted DeepSeek server on `127.0.0.1` that also plays faults; the
  binary runs with its default provider and `--base-url` pointed at it.
- A test asserts only what a person or client can observe (events,
  messages, exit codes, output, workspace files, the screen, the fake's
  requests), never the session store, logs or test home; saved state is
  checked by resuming through the product.

## Case lists and IDs

- Each block has one list, `docs/testing/cases/<nn>-<block>.md`, in Chinese
  a user would understand: at most about 60 rows, every layer counted, or
  the block is split.
- A row has an ID such as `TURN-E-003` (block, layer `E`, `I`, `U` or `L`,
  number; never reused), one sentence of scenario and expected result, the
  entry point and the source (a promise, or a past bug's issue).
- Each E case has exactly one test in `tests/e2e` and each I case one in
  `tests/interface`, named with the ID in snake case (`turn_e_003_…`); every
  other test there is a `harness_` self-test. A `U` row names a subject (the
  module, the logic, why it stays a unit), not a test.
- A `阻塞 #N` row's test is `#[ignore = "blocked: #N"]`. A `待定` row fails
  the case-list check, so the owner decides it, or drops the case, before
  the pull request merges.
- A platform limit is noted in the row (`仅 Unix`, `仅 Windows`) and made
  with a `cfg` gate covering everything only that test uses, never by
  returning early, which the check cannot see.

## Designing cases

Cases come from five sources, in this order:

1. **Promises** in the README and the harness contract.
2. **What goes wrong**: cancel, error, timeout, denial, crash, restart.
3. **Edges**: each limit at its exact value and one past it; every exit code
   the contract lists; a claim that nothing happened ("no writes"), checked
   after a failed attempt too; each output format a promise covers; paths
   with spaces and symlinks; platform differences.
4. **History**: every released bug in the block, naming its issue.
5. **The old tests**: behaviour worth keeping that the others missed.

A reviewer who did not write the list checks it against sources 1 and 4;
the owner approves a block's full list before its tests are written.

## When a new case fails

A case states the promise, not today's behaviour; a test is never bent to
match the product.

- Nothing promises the behaviour: the owner decides it or drops the case.
- The product is wrong: fix it in the same pull request, in its own commit,
  with a line in `docs/releases/unreleased.md` and an entry under "Product
  changes".
- The fix is too large: open an issue and mark the row `阻塞 #N`.
- The test fails now and then: a product race or an isolation hole. Fix the
  cause, or remove the test with its case.

## Flipping a block

- **Break-it check.** Before old tests go, a fresh agent that has not seen
  the new tests writes 15 to 25 realistic breakages, each applied alone in
  its own worktree. Each must be caught by a case of the block or of a block
  flipped with it; one caught by nothing, or only by old tests, gets a new
  case, which the owner sees. A breakage of another block's behaviour passes
  only if a test that stays catches it. One the agent cannot write is
  recorded as not tried. If more than about a quarter are caught only by
  unit subjects, the report says so. The record goes in
  `docs/testing/cases/<nn>-<block>.break-it.md`.
- **Deleting.** After refreshing the mapping of old tests to blocks, delete
  the block's old tests except its named unit subjects, with everything only
  they used, in one commit; unclaimed tests stay until the final sweep.

## Trust rules

- **No retries.** The `e2e` and `interface` binaries run with `--retries 0`
  everywhere.
- **No overrides.** A new test never gets a `.config/nextest.toml` entry;
  its isolation is fixed instead.
- **No sleeps.** Wait for an event, a screen or an exit, under a generous
  limit that fails with the transcript; a pause the scripted model plays is
  not a sleep.
- **No long waits.** Never wait out a product timeout over about two
  seconds: set a configurable duration short, let the fake send a short
  `Retry-After`, or make it a unit subject with time injected.
- **Time only as a lower bound.** Assert that a measured gap is at least
  some duration, or check a value the product reports; never that something
  finished within a duration (the generous limit only catches hangs).
- **Isolation.** Every test builds its own environment and scripted model,
  so any two tests can run at once.

## New work in any block

- New behaviour and bug fixes start as a case in their block's list, then
  get their test.
- A block without a list gets its file with its first case; the owner
  approves the full list when the block is flipped. List changes ride in the
  pull request that needs them, under "Case list changes".
- Where the harness cannot express a case yet, write the test the old way,
  say so in the pull request, and add the case when the harness can run it.
- In a flipped block, no test is added outside its list.
