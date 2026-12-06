# Brief: rename Task 5 (migration engine)

Repository: `/Users/bytedance/Documents/GitHub/blade-deepseek` (the main checkout, not the old worktree), branch `feat/rename-risso`. Tasks 2-4 are committed, and the branch sits on `origin/main` (v0.5.34). Start from the current HEAD; the working tree is clean.
Plan: `docs/superpowers/plans/2026-12-03-rename-to-risso.md`. Before you start, read **Global Constraints**, **Rulings** (R4 on the migration, R11 on `storageIdentity`), **Task 5** in full, the **Interfaces** blocks of Tasks 6 and 7 (which consume this API), and **Probe results** P2, P3, P4 and P5.

Do **Task 5 only**. Do not start Task 6.

## One addition to Task 5's interface: `repair`

Task 6 (line ~1177 of the plan) needs a repair run. After a migration, a 0.5.x binary still in use writes new session and task records through the `~/.orca` link, so their paths start with `~/.orca/…` (P4). Add the following to `home_migration.rs`, and test it in the integration test file:

```rust
/// After a finished migration (`to/MARKER_FILE` exists): recreate the legacy
/// link if it is missing, then run RewriteSessionIndex and RewriteTaskSessions
/// again for anything still recorded under `from`.
pub fn repair(paths: &MigrationPaths, list: ProcessLister, on_event: &mut dyn FnMut(MigrationEvent)) -> Result<MigrationReport, MigrationError>;
```

- It runs CheckProcesses first, the same way `migrate` does.
- It returns `Err(MigrationError::NotMigrated)` when the marker is absent.
- It's idempotent. A second run finds nothing to change and reports zero.
- `plan(paths)` must also work after a migration, so Task 6's doctor row can count rows still under `from`. Read the index and task files from whichever home holds them now: `from` while it is a real directory, `to` otherwise.
- Integration test: migrate, then append a row and a `tasks.json` entry recorded under `<account>/.orca/…` (the link form). `plan` counts them, `repair` moves them, and a second `repair` reports zero.

Record the addition in the plan's Task 5 **Interfaces** block. That's the one plan edit allowed in this task.

## Machine rules (the user works on this machine)

- Before **every** cargo command, run `uptime`. If the 1-minute load is 8 or more, `sleep 60` and check again. After 30 minutes, go ahead with 2 jobs and say so in the report.
- Limits: `cargo … -j 4`, and for nextest `--build-jobs 4 --test-threads 4` (nextest's `-j` means test threads). No load generators, and don't repeat any test more than 10 times.
- This checkout's `target/` already holds a full build with the **default** profile. Don't set `CARGO_PROFILE_DEV_DEBUG` or `CARGO_INCREMENTAL`; a different profile would rebuild everything beside it and double the disk use.
- Disk: run `df -h ~` before each build, and if less than 8 GiB is free, stop and report `BLOCKED`.
- Tests: build `orca-runtime --lib` and the new `--test home_migration` only. I run the whole crate outside the sandbox.
- A throwaway `HOME` for tests goes under `target/` (outside `/tmp`). Never read or write the real `~/.orca` or `~/.risso`. Every test takes the account home as a parameter, and `migration_status()` returns `NotNeeded` in this crate's test builds, as the plan says.
- **Do not commit.** Leave the changes in the working tree; I review and commit them.

## Notes checked before this brief (2026-12-06)

- The session index schema is in `crates/orca-runtime/src/thread_store/session_index.rs`. Build test databases with the crate's own initialise or open function, not a copied `CREATE TABLE`, so a later schema change can't silently skip a column. If that function is private, add a `pub(crate)` test-only constructor and say so.
- `storage_identity_for_path` lives in `thread_store/local.rs`. Confirm its visibility; make it `pub(crate)` if needed.
- Atomic writes: `orca_platform::fs::atomic` (`atomic_write_private`, `AtomicWritePolicy::ReplaceDestination`).
- The platform calls you add (`std::os::unix::fs::symlink`, `/proc/<pid>/exe`, `ps`, `cmd /C mklink /J`, `tasklist`) go into `docs/superpowers/specs/2026-07-28-native-windows-platform-foundation.manifest.json`. Follow the existing entries, then run `node scripts/validate-windows-platform-boundaries.mjs` and its test script.
- `ps` and `/bin/ps` are denied in your sandbox. Unit-test the parsers and the name filter with the plan's fixtures. The one test that runs the real `list_system_processes` goes under "Run outside the sandbox".
- Windows: the code has to compile for Windows. Gate the Unix-only and Windows-only calls with `cfg`. Then run `cargo check -j 4 -p orca-runtime --target x86_64-pc-windows-msvc` if that target is installed (`rustup target list --installed`). If it isn't, say so; don't install it.

## Verification (all of it, in this order)

1. `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib home_migration`
2. `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --test home_migration`
3. `cargo clippy --workspace --all-targets --locked -j 4`, without `-D warnings`. Report every warning in the files this task changed, and fix the ones it introduced.
4. `cargo fmt --all -- --check`
5. The four validators and each `scripts/test-validate-*.mjs`.

## Stop and ask (report `NEEDS_CONTEXT`) if

- the session index has a column or a `summary_json` field holding an absolute home path that P3 didn't list;
- `tasks.json` holds a home path under a key other than `path` that is used as a reference, not as history text;
- following a status rule from the plan would leave a user with no way forward (for example a state that is neither migratable nor `NotNeeded`).

## Report

End with a final message containing:
- what changed, by file, with the public API as built;
- the exact verification commands and their trimmed results;
- any departure from the plan, and why;
- load wait time;
- "Run outside the sandbox", with exact commands;
- one status line: `DONE`, `DONE_WITH_CONCERNS`, `NEEDS_CONTEXT` or `BLOCKED`.

## Rulings (2026-12-06, after your NEEDS_CONTEXT)

1. **Leave both `cwd` fields unchanged.** The plan now has ruling **R12**; read it. The migration and `repair` rewrite only what R11 names: the `path` column and `summary_json.path`, `storage_identity` (column and JSON), `session_id` when it equals the old identity (column and JSON), and the `path` key in `tasks.json`. `summary_json.cwd`, `runtime_workspace_roots`, `additional_working_directories` and `tasks.json` `subagent_launch_intent.cwd` keep their recorded values, even when they lie under the old home.
2. **Make that deliberate in the tests.** In the integration test, give one session row a `summary_json.cwd` under `<account>/.orca/…` and one `tasks.json` entry a `subagent_launch_intent.cwd` under it. Assert that after `migrate` (and after `repair`) both still hold the old value, and that `plan` doesn't count them as rows to rewrite.
3. Put a one-line comment at the rewrite site naming R12, so nobody "fixes" it later.
4. The rest of the brief stands. Your audit is accepted; you don't need to repeat it. Start with the failing tests. Commit nothing.
