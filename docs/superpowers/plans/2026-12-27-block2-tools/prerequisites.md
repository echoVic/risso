# Block 2: what must exist before the tests can run

- Date: 2026-12-27. Baseline: the harness in `tests/support/` at `3ab8ddd65` (`scripted_model.rs`, `risso.rs`, `pty.rs`).
- Rows refer to the drafts `02-files.md` (FILE) and `03-commands-web.md` (CMD) in this folder. The G numbers follow `research/promises.md` §0.9.
- "Product code" means anything compiled into a release build. A change behind `cfg(feature = "test-utils")` is product source that only test builds compile; it is marked as such.

## Summary

| Need | Rows | Smallest change | Product code |
|---|---|---|---|
| G1 replies computed from the request | CMD-E-004, -010, -011, -012, -013, -014, -023; CMD-I-006, -007, -009 (10 rows) | A `Reply` variant evaluated when its request arrives, plus helpers to read the last tool result | No |
| G2 `orca-tools/test-utils` in the tested binary | CMD-E-010, -016, -017, -019 (fetch half), -022, -023, -024; CMD-I-010, -011, -012, -017 (11 rows) | One line in the root `[dev-dependencies]` | No |
| G3 a test origin for DeepSeek's search, fetch and OCR APIs | CMD-E-019 (search half), -020 (guard); CMD-I-012, -013, -014, -015, -016 (7 rows) | An origin override read only in `test-utils` builds | Test-only cfg |
| G4 test endpoints for Brave and Exa | CMD-E-019 (search half, if it reaches Exa), -020 (guard); CMD-I-013 (3 rows) | Endpoint overrides read only in `test-utils` builds, and a harness default that points them at a local refuser | Test-only cfg |
| G5 ordering a background command's end before the next request | CMD-E-014 | Confirm the supervisor's order, then wait on a sentinel or poll task_list; or a small product guarantee | Maybe |
| G6 fixtures | most FILE rows; CMD-E-009, -010, -015, CMD-I-016 | Helpers in `tests/support/` | No |
| G7 exact token counts | CMD-I-017 | `tiktoken-rs` as a root dev-dependency (already a workspace dependency) | No |
| G8 interactive programs on Windows | CMD-E-011 (Windows run) | Drive the PTY programs through `node` on Windows | No |
| H1 a key press in the TUI runner | FILE-E-026, CMD-E-019 | `Tui::press_escape()` (or a general key method) in `pty.rs` | No |
| H2 a reply that never answers | CMD-E-019 | `Reply::Hold`, answered never, dropped when the test ends | No |

Without G3 and G4, CMD-I-012 to CMD-I-016 are dropped and their behaviour stays only in CMD-U-005 to CMD-U-007 (owner decision 3 in `decisions.md`); list B then has 45 rows.

## List B rows that need nothing new

CMD-E-001, -002, -003, -005, -006, -007, -008, -009, -015, -018, -021 and CMD-I-001, -002, -003, -004, -005, -008: 17 rows, runnable on today's harness with static scripts. Notes:

- CMD-E-018 needs a local listener only to show that no request arrived; the refusals happen before the http-to-https upgrade (`crates/orca-tools/src/web_fetch.rs:383-403`), so G2 is not needed.
- CMD-E-008 sets `ORCA_API_KEY`, `DEEPSEEK_API_KEY`, `BRAVE_SEARCH_API_KEY` and the npm launcher's markers with `Exec::env`; the runner scrubs them from the caller's environment first (`tests/support/risso.rs:169-195`), so only the test's values reach the run. No web_search call may happen in that test, since the Brave key is set.
- CMD-E-010 and CMD-E-015 override `RISSO_HOME` and `ORCA_HOME` with `Exec::env` (later `env` calls win over the runner's defaults). CMD-E-015 must kill the surviving workspace-lifetime process in a drop guard, so a failing test leaks nothing.
- CMD-E-020 is runnable today only if a regression cannot reach the real Exa. Today a web_search with no DeepSeek access and no Brave key goes to `https://mcp.exa.ai/mcp` (`web_search.rs:59`). Until G4 lands, the test must make such a request fail locally; pointing the proxy variables at a closed local port works only if the search client honours them, which the plan must check (the web_fetch client calls `no_proxy()` in test builds, `web_fetch.rs:533-534`).

## G1: replies computed from the request

- **Why**: `task_id`s are random UUIDs (`crates/orca-runtime/src/tasks.rs:7879-7881`, `shell_session.rs:400`) and a saved result's path contains the session id (`crates/orca-runtime/src/thread_store/spill.rs:4-25`). A static script cannot call task_wait, task_read_output, task_send_input or task_stop on a command it started, or read a saved result back.
- **Rows**: CMD-E-004, -010, -011, -012 (the continuation read), -013, -014, -023; CMD-I-006, -007, -009.
- **Smallest change**: in `tests/support/scripted_model.rs`, a reply variant built from the request it answers, for example `Reply::from_request(|request| -> Reply)`, evaluated when that request arrives. Add helpers on `Request` to read the last tool message as JSON (the bash envelope's `task_id`, `next_cursor`) and to find a saved path in a tool result (`The full result is saved at <path>;`). The script keeps a fixed number of replies, so the existing checks for too many or unplayed replies are unchanged.
- **CMD-E-024** needs no G1: it runs twice, and the second run's static script uses the path taken from the first run's recorded request.
- **Product code**: none.

## G2: `orca-tools/test-utils` in the tested binary

- **Why**: web_fetch fetches `http://127.0.0.1:<port>` only when orca-tools is built with `test-utils` (`web_fetch.rs:390-392`, `:405-413`); otherwise the URL is upgraded to https and fails. The root package's dev-dependency on orca-tools has no features (`Cargo.toml:92`), so `cargo nextest run --test e2e` alone builds a binary without it; whether another crate's dev-dependency turns it on depends on the cargo invocation.
- **Rows**: CMD-E-010, -016, -017, -019 (the web_fetch half), -022, -023, -024; CMD-I-010, -011, -012 (the direct pages), -017.
- **Smallest change**: `orca-tools = { path = "crates/orca-tools", features = ["test-utils"] }` in the root `[dev-dependencies]`. Cargo then builds the `risso` binary for the integration tests with the feature, as `tests/support/risso.rs:170-176` already relies on for orca-core's. Add a `harness_` self-test that fetches a local page, so a lost feature fails loudly instead of failing eleven cases.
- **Page server**: a second `ScriptedModel` already serves pages (status, headers, body, redirects, a dropped connection) and records each request's headers. Tests use `127.0.0.1`, never `localhost`: a one-label host is refused (`web_fetch.rs:398-401`). The cross-port redirect in CMD-E-017 needs a second server; "no server on the port" needs a port with no listener (bind, read the port, drop the listener; a just-freed port can stay taken briefly on macOS while other threads spawn, so the plan should pick it once and assert the error kind, not retry).
- **Product code**: none; the feature also compiles the in-process Exa override and a registry build counter, which the binary never calls.

## G3: a test origin for DeepSeek's search, fetch and OCR APIs

- **Why**: `DeepSeekWebAccess::for_provider` grants access only for `https://api.deepseek.com` on the default port, and requests go to that hard-coded origin (`crates/orca-tools/src/deepseek_web.rs:15-79`); the local origin used by unit tests is `#[cfg(test)]` (`:63-70`). Every E2E run uses `--base-url http://127.0.0.1:…`, so it has no DeepSeek web access.
- **Rows**: CMD-I-012, -013 (the DeepSeek parts), -014, -015, -016; CMD-E-019 (the web_search half: with access, the search goes to a local DeepSeek that never answers); CMD-E-020 (a regression would then reach the local fake, not the network).
- **Smallest change**: under `#[cfg(feature = "test-utils")]` in `deepseek_web.rs`, read an origin override from an environment variable (name left to the plan; accept only a loopback `http://127.0.0.1:<port>` origin) and, when it is set, grant access with that origin whatever the base URL. The fetch fallback is tried only for public hosts (`web_fetch.rs:237-370`, `is_public_host`), so:
  - "direct request failed" can use a host under `.invalid`, which counts as public and never resolves (no traffic beyond a DNS lookup that fails);
  - "the page has no readable text" needs a direct fetch that succeeds from a public host, so the same cfg must also let a loopback page host count as public while the override is set. Without that, drop this variant from CMD-I-012.
- **Product code**: yes, behind the test-only cfg; release builds do not compile it. Needs the owner's yes (decision 3).

## G4: test endpoints for Brave and Exa

- **Why**: with `BRAVE_SEARCH_API_KEY` set, web_search calls `api.search.brave.com` (`web_search.rs:347`); with no key and no DeepSeek access it calls Exa (`:59`). The only override is an in-process static (`answer_searches_at`, `:63-85`) that the binary cannot set.
- **Rows**: CMD-I-013 (Brave, Exa and the DeepSeek-to-Exa fallback); CMD-E-019 and CMD-E-020 as guards.
- **Smallest change**: under the same cfg, `exa_endpoint()` also reads an environment variable, and the Brave base URL gets the same treatment. The harness then sets both to a local listener that answers 503 by default, so no test can reach the real services even when a regression would call them; a test that needs a search backend replaces it with its own fake.
- **Product code**: yes, behind the test-only cfg.

## G5: ordering a background command's end before the next request

- **Why**: CMD-E-014 needs the notices for A and B in a request sent after the supervisor has settled both commands. The supervisor polls every 25 ms (`crates/orca-runtime/src/terminal_service.rs:24`) and queues a notice when it settles a command (`:246-271`); the runtime adds queued notices before the next model request (`runtime_turn_loop.rs:755-764`). Nothing outside can see "settled" happen, and the absence checks (C, D and E get no notice) and the closing task_list check (v0.5.8) depend on the same point.
- **Options, in order of preference**:
  1. A sentinel command S that exits only after A's and B's processes are gone (it polls their PIDs); the model task_waits on S (never on A or B, since a task_wait that returns their final status suppresses their notices), then sends its next request. Sound only if the supervisor settles exits in exit order and queues A's and B's notices no later than it reports S terminal to task_wait. The plan must confirm both in `terminal_service.rs`.
  2. Poll task_list until A and B show finished, then expect the notices in the following request. Needs a bounded "repeat this reply until" construct in G1 (the number of replies varies), and is sound only if the supervisor queues a notice no later than it marks the task finished in the registry.
  3. Make option 2 sound by construction: queue the notice before marking the task finished (decision 4b). A small product change.
  4. Keep the behaviour in CMD-U-003 only and drop CMD-E-014 (decision 4a).
- **Product code**: none for options 1 and 2 if the order already holds; option 3 changes `terminal_service.rs`.

## G6: fixtures

Test-side helpers in `tests/support/`; no product code.

- Git: `git init`, commits, a repository whose workspace is a subdirectory (FILE-E-024 runs with `--cwd sub`), hundreds of untracked files with Chinese names (FILE-E-025). Git is on every CI runner.
- Files of exact sizes: 16 MiB and 16 MiB + 1 (FILE-E-006, FILE-I-014), 1 MiB and 1 MiB + 1 (FILE-E-011 patches, FILE-I-015 ignore files), 8192 and 8193 (FILE-E-013), 2000 and 2001 (FILE-E-027), 100 MiB and 100 MiB + 1 documents (CMD-I-016; sparse zero-filled files are enough, since the cache keys on content and the two sizes hash differently). Command outputs of 8000, 8001 and 10000 bytes and 8 KiB and 8 KiB + 1 are produced by the commands themselves.
- Encodings and names: UTF-16LE with a BOM, UTF-8 with a BOM, CRLF files, files with NUL bytes, a file named `-`, a file name with a backslash (Unix only).
- Permissions (Unix only): a `chmod 000` file (FILE-I-013) and a read-only directory (FILE-E-009). Restore the permissions before the temporary folder is removed. These fail if the tests run as root; GitHub's hosted runners do not.
- Links (Unix only): symlinks into and out of the workspace and a hard link (FILE-E-001, FILE-E-002), a Risso home behind a symlink (CMD-E-010).
- Fake programs: a `git` that writes its PID and never exits, in a folder outside the workspace first on PATH (FILE-E-026); a `bin/sh` inside the workspace that leaves a marker (CMD-E-009). A PATH hit inside the workspace is never used as an argv program, so FILE-E-026's fake must live outside it.

## G7: exact token counts

- **Rows**: CMD-I-017 (12,500 and 12,501 tokens). The other saved-result rows only need a page well above the threshold.
- **Smallest change**: `tiktoken-rs = { workspace = true }` in the root `[dev-dependencies]`; orca-tools and orca-provider already depend on it, so the lockfile does not grow. Serve the page as `text/plain`, so web_fetch adds no `# title` line. The plan must confirm which text is counted: the rendered page after redaction, before the external-data marker is added (`crates/orca-tools/src/spill.rs`, `web_fetch.rs:111-126`).
- **Product code**: none.

## G8: interactive programs on Windows

CMD-E-011 runs on Windows too. The old Windows tests drove interactive programs through `node` rather than PowerShell (`tests/runtime_contracts/shell_session_contract.rs:84-102`); the CI runners have node. The Ctrl+U line kill is a POSIX terminal feature, so the row runs that part on Unix only, as it says.

## H1 and H2: small runner additions

- **H1**: `Tui` has `type_line`, `wait_for` and `wait_until` but no way to press a single key (`tests/support/pty.rs:94-133`). Add `press_escape()`, writing `\x1b` through the existing `PtyProcess::write`. Rows: FILE-E-026, CMD-E-019.
- **H2**: CMD-E-019 needs a page server and a search server that accept a request and never answer, so only the user's Esc can end the call. A `Reply::Hold` that keeps the connection open until the scripted server is dropped is enough; a scripted pause is not a sleep.
- Both rows assert that the screen shows the call as cancelled. A tool that ignores the cancel ends later as a failure (web_fetch after 60 s, web_search after 25 s) or not at all (the fake git), and the harness's generous limit catches it; no upper bound on time is asserted.

## List A: rows that need anything beyond today's harness

- **FILE-E-001** lands separately, ahead of block 2; it needs nothing from this file beyond the symlink fixtures (G6).
- **FILE-E-026** needs H1 and a fake `git` (G6). It runs in the TUI runner, Unix only.
- **FILE-I-001** needs a snapshot file in the repository (for example `tests/interface/snapshots/tool-definitions.json`) and a deliberate way to rewrite it (an environment variable the test reads), plus a helper that renders the `tools` array from the recorded request. Test-side only.
- **G6 fixtures** for FILE-E-002, -005, -006, -009, -011, -013, -014, -016, -018, -022, -023, -024, -025, -027 and FILE-I-002, -012, -013, -014, -015. Test-side helpers only; no new runner API.
- Everything else in list A runs on today's harness with static scripts: `calls`, `write`, `write_user_config`, `exec`, `requests()`.
