Implemented Part A and Task 4 on `feat/rename-risso`. The patch is uncommitted, and `HEAD` is still `241eb828`. The new Task 4 regression tests passed. Live Seatbelt enforcement and four process-inspection cases still need an unrestricted macOS run.

### Changed files

| File and site | Change |
|---|---|
| [hooks.rs:168](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/hooks.rs:168) | Sets both prefixes for `HOOK_EVENT`, `CWD`, `SESSION_STATUS`, `TOOL_NAME`, `TOOL_TARGET`, `TOOL_STATUS`, `COMPACT_BEFORE_MESSAGES`, `COMPACT_AFTER_MESSAGES`, `USAGE_INPUT_TOKENS`, `USAGE_OUTPUT_TOKENS`, and `USAGE_CACHE_TOKENS`. |
| [external.rs:199](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-tools/src/external.rs:199), [202](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-tools/src/external.rs:202), [205](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-tools/src/external.rs:205) | Sets both prefixes for `TOOL_NAME`, `TOOL_TARGET`, and `TOOL_ARGS`. Removes both argument variables when the payload exceeds the environment size limit. |
| [seatbelt.rs:174](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-tools/src/sandbox/seatbelt.rs:174), [227](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-tools/src/sandbox/seatbelt.rs:227), [924](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-tools/src/sandbox/seatbelt.rs:924) | Sets both sandbox markers in workspace-write and read-only commands. Adds the live symlink-denial test with a canonicalized temporary root and one explicit denied directory. |
| [shell_session.rs:603](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/shell_session.rs:603) | Restores both sandbox markers after caller environment overrides. |
| [process.rs:139](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-platform/src/process.rs:139) | Adds `RISSO_API_KEY` to the central credential scrub and case-insensitive matcher. |
| [subagent_async_worker.rs:1740](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/subagent_async_worker.rs:1740), [1799](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/subagent_async_worker.rs:1799) | Removes `RISSO_API_KEY` at both subagent worker launch sites. |
| [workflow/command.rs:782](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/workflow/command.rs:782) | Removes `RISSO_API_KEY` at workflow worker launch. |
| [update_check.rs:12](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/update_check.rs:12) | Uses Risso release, npm, and installer endpoints and the `risso-update-check` User-Agent. Adds `SwitchNpmPackage` for npm-managed bridge installs. Windows waits for the current process to exit, and on both platforms the uninstall runs only after a successful install. |
| [cli.rs:192](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-tui/src/cli.rs:192) | Updates the two requested messages and tests that the prompt displays the switch command. |
| [Windows platform manifest:705](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/docs/superpowers/specs/2026-07-28-native-windows-platform-foundation.manifest.json:705) | Records the symlink fixture’s Unix API use. |

The scrub search found no additional production removal sites. The `ORCA_SANDBOX` reader near the cited location is a test. `UpdateAction` stays in the runtime and TUI, so the new variant required no wire or surface contract change.

### Verification

The test-first run recorded six expected failures and a pass for the legacy npm flag. Nextest stopped after the first three failures, so I ran the remaining three cases directly before implementation. [RED commands and output](/tmp/orca-between/rename-task4.log:4189)

```sh
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-platform -p orca-tools --lib
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib -E 'test(/^(hooks|update_check|subagent_async_worker|workflow::command|shell_session)::/)'
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-tui --lib -E 'test(/^cli::/)'
cargo clippy --workspace --all-targets --locked -j 4
cargo fmt --all -- --check
node scripts/validate-windows-platform-boundaries.mjs
node scripts/validate-runtime-surface-contract.mjs
node scripts/validate-execution-broker-boundary.mjs
node scripts/validate-http-client-boundary.mjs
node scripts/test-validate-windows-platform-boundaries.mjs
node scripts/test-validate-runtime-surface-contract.mjs
node scripts/test-validate-execution-broker-boundary.mjs
node scripts/test-validate-http-client-boundary.mjs
git diff --check
```

- **Platform and tools** exited 100 with 539 passed and 27 failed. Twenty-five Seatbelt cases failed the availability assertion. Two cancellation cases failed to spawn `ps` with `Operation not permitted`. Part A was counted as a pass after its availability guard returned early, so neither live read assertion ran. [All 27 failure names](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/rename-task4-platform-tools.log:1066)
- **Runtime** exited 100 with 63 passed, 2 failed, and 2,729 filtered out. `async_subagent_worker_command_hides_key_and_owns_process_group` and `workflow_worker_receives_key_without_exposing_it_in_argv` both failed to spawn `/bin/ps` with `Operation not permitted`. [Runtime log](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/rename-task4-runtime.log:127)
- **TUI** exited 0 with all three CLI tests passing. A separate PTY and pyte check compiled the actual prompt with injected release metadata, displayed the full switch command, and verified that `j` followed by Enter selected Skip. [TUI log](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/rename-task4-tui.log:25) · [PTY check](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/rename-task4-pty/check.py)
- **Clippy, formatting, all eight validator commands, and `git diff --check`** exited 0. [Clippy log](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/rename-task4-clippy.log) · [Validator log](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/rename-task4-validators.log)

Clippy reported seven existing warnings in changed files, all on code identical to the starting commit.

- `type_complexity` at [shell_session.rs:1956](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/shell_session.rs:1956) and [2119](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/shell_session.rs:2119).
- `collapsible_if` at [subagent_async_worker.rs:670](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/subagent_async_worker.rs:670) and [947](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/subagent_async_worker.rs:947), and `useless_format` at [1641](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/subagent_async_worker.rs:1641).
- `redundant_closure` at [workflow/command.rs:749](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/workflow/command.rs:749) and `obfuscated_if_else` at [840](/Users/bytedance/Documents/GitHub/blade-deepseek-rename/crates/orca-runtime/src/workflow/command.rs:840).

I added `--lib` to the platform/tools command to honor the brief’s restriction on building integration test binaries. The real-terminal check used a scratch prompt executable under `target/`. Total load wait was **6 minutes**, and every build used four jobs.

### Run outside the sandbox

The wrapper checks load and disk space, applies the Cargo profile settings, and uses the throwaway `HOME` under `target/`. The first command runs Part A by itself.

```sh
cd /Users/bytedance/Documents/GitHub/blade-deepseek-rename
sh target/rename-task4-cargo.sh nextest run --build-jobs 4 --test-threads 4 -p orca-tools --lib -E 'test(=sandbox::seatbelt::tests::workspace_write_sandbox_denies_reads_through_legacy_home_symlink)'
sh target/rename-task4-cargo.sh nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-platform -p orca-tools
sh target/rename-task4-cargo.sh nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib -E 'test(=subagent_async_worker::tests::async_subagent_worker_command_hides_key_and_owns_process_group) | test(=workflow::command::tests::workflow_worker_receives_key_without_exposing_it_in_argv)'
```

`DONE_WITH_CONCERNS`