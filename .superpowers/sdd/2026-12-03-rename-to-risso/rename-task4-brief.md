# Brief: rename Task 4 (child environment, secret scrub and update channel), plus one Task 3 follow-up test

Repository worktree: `/Users/bytedance/Documents/GitHub/blade-deepseek-rename`, branch `feat/rename-risso`. Tasks 2 and 3 are committed. Start from the current HEAD; the working tree is clean.
Plan: `docs/superpowers/plans/2026-12-03-rename-to-risso.md`. Read **Global Constraints**, **Rulings** (R5 on the npm bridge, R6 on environment variables), **Task 4** in full, and the **P1** and **P4** entries under **Probe results**. Also skim the **Interfaces** blocks of Tasks 7 and 9, which use `UpdateAction::SwitchNpmPackage` and `RISSO_NPM_BRIDGE`.

Do part A first, then Task 4. Do not start Task 5.

## Part A: a live Seatbelt test for the P4 rationale (Task 3 follow-up)

Task 3 added `RISSO_DENY` beside `ORCA_DENY`. The test `profile_denies_both_product_homes` only checks the profile text. Add one live test in the `seatbelt.rs` test module, shaped like the existing `workspace_write_sandbox_*` tests, that shows a deny rule on the real directory also blocks reads through a symlink to it:
- Create a temp root and **canonicalize it**. On macOS `/var` is a link to `/private/var`, and the rule has to name the real path.
- Under it, create `risso/secret.txt` and a symlink `orca -> risso`.
- Build a workspace-write sandbox whose denied roots contain only `<root>/risso`. Use the test helpers the neighbouring tests use, not the account home.
- Assert that `cat <root>/orca/secret.txt` and `cat <root>/risso/secret.txt` both fail with `Operation not permitted`.
- Return early when `available()` is false, like the other live tests.

You can't run it, because nested Seatbelt fails in your sandbox. List it under "Run outside the sandbox".

## Machine rules (the user works on this machine)

- Before **every** cargo command, run `uptime`. If the 1-minute load is 8 or more, `sleep 60` and check again. After 30 minutes, go ahead with 2 jobs and say so in the report.
- Limits: `cargo … -j 4`, and for nextest `--build-jobs 4 --test-threads 4` (nextest's `-j` means test threads). No load generators, and don't repeat any test more than 10 times.
- Disk is short. Export `CARGO_PROFILE_DEV_DEBUG=line-tables-only` **and** `CARGO_INCREMENTAL=0` for every cargo command. Run `df -h ~` before each build, and if less than 8 GiB is free, stop and report `BLOCKED`.
- For `orca-runtime` and `orca-tui`, build only the lib test target (`--lib`), filtered to the modules you touched. Don't build root-package or crate integration test binaries; I run them outside.
- A throwaway `HOME` for tests goes under `<worktree>/target/` (outside `/tmp`). Never read or write `~/.orca` or `~/.risso`.
- **Do not commit.** Leave the changes in the working tree; I review and commit them.

## Task 4 scope notes (checked on 2026-12-05)

Production sites that set or remove `ORCA_` variables in child processes:
- `crates/orca-runtime/src/hooks.rs` (about lines 135-193, every `ORCA_*` the hook gets): both names, via `child_env_names`.
- `crates/orca-tools/src/external.rs` (about lines 197-207): `ORCA_TOOL_NAME`, `ORCA_TOOL_TARGET` and `ORCA_TOOL_ARGS` get both names. The `env_remove("ORCA_TOOL_ARGS")` branch removes both names.
- `ORCA_SANDBOX=seatbelt`: `crates/orca-tools/src/sandbox/seatbelt.rs` (about lines 174 and 225) and `crates/orca-runtime/src/shell_session.rs` (about line 603) set both names. If a production check reads `ORCA_SANDBOX` (look near `seatbelt.rs:670`), it accepts either name.
- Secret scrub: `crates/orca-platform/src/process.rs` (the list near line 140) gains `RISSO_API_KEY`. So do the production `env_remove("ORCA_API_KEY")` calls in `crates/orca-runtime/src/subagent_async_worker.rs` (about lines 1740 and 1798) and `crates/orca-runtime/src/workflow/command.rs` (about line 782). Re-run `git grep -nE 'env_remove\("ORCA_|"ORCA_API_KEY"' -- crates src` to catch others, and list what you changed.

Leave these alone:
- `ORCA_SANDBOX_ERROR` in `crates/orca-tools/src/sandbox/linux.rs`. It is internal; only the shell snippet beside it reads it.
- `ORCA_HOME` writes, which appear only in tests and test-child spawns.
- The realapi examples.
- Every user-visible "orca:" message prefix (Task 10).

Update channel (`crates/orca-runtime/src/update_check.rs`), as Task 4 Step 3 says:
- `RELEASES_URL` points to `echoVic/risso-agent`, `NPM_REGISTRY_URL` to `@blade-ai/risso`, and the User-Agent is `risso-update-check`.
- The new `UpdateAction::SwitchNpmPackage` applies when `brand::env_var_os_with("NPM_BRIDGE", &get_env)` is `"1"` and the install is npm-managed. Keep the injected getter, so the tests inject.
- On Windows, the switch uses the same deferred `Wait-Process` wrapper as `NpmGlobalLatest`, and the uninstall runs only when the install exited 0. Cover the Windows command text with a test that runs on every platform, as the existing Windows-command tests do.
- Find every `match` on `UpdateAction` (`git grep -n 'UpdateAction::' -- crates src`) and handle the new variant in each, including the TUI's update prompt and any surface or protocol mapping. If a protocol or surface enum has to gain a variant, update the surface contract manifest and digest the way `scripts/validate-runtime-surface-contract.mjs` explains.
- The TUI copy in `crates/orca-tui/src/cli.rs` changes as the plan says. Any golden or snapshot that shows that copy is updated in the same change.

## Verification (all of it, in this order)

1. `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-platform -p orca-tools`. Seatbelt and `ps` cases fail in your sandbox; list them.
2. `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib <filters>` for `hooks::`, `update_check::`, `subagent_async_worker::`, `workflow::command::`, `shell_session::` and any other module you touched. Then the same for `-p orca-tui --lib` (`cli::` and whatever else you touched).
3. `cargo clippy --workspace --all-targets --locked -j 4`, without `-D warnings`. Report every warning in a file this task changed, and fix the ones it introduced.
4. `cargo fmt --all -- --check`
5. The four validators and each `scripts/test-validate-*.mjs`.

## Stop and ask (report `NEEDS_CONTEXT`) if

- a production child-env site sets an `ORCA_` variable that isn't covered above and isn't clearly internal;
- adding the `UpdateAction` variant forces a wire or protocol change that a 0.5.x client would see;
- an existing test deliberately asserts a single child env name.

## Report

End with a final message containing:
- what changed, by file;
- every child-env and scrub site you changed, as file:line;
- the exact verification commands and their trimmed results;
- any departure from the plan, and why;
- load wait time;
- "Run outside the sandbox", with exact commands (include Part A's test);
- one status line: `DONE`, `DONE_WITH_CONCERNS`, `NEEDS_CONTEXT` or `BLOCKED`.
