# Brief: rename Task 6 (`risso migrate` and the doctor check)

Repository: `/Users/bytedance/Documents/GitHub/blade-deepseek` (main checkout), branch `feat/rename-risso`. Task 5 is committed (`743175d7`), and so is a repo-name fix (`55fcfdf5`: the GitHub repo is `echoVic/risso`). Start from the current HEAD; the working tree is clean.
Plan: `docs/superpowers/plans/2026-12-03-rename-to-risso.md`. Before you start, read **Global Constraints**, **Rulings** (R2, R4, R11, R12), **Task 6** in full, the **Interfaces** block of Task 5 and Task 7, and **Probe results** P4.

Do **Task 6 only**. Do not start Task 7.

## Task 5's API as built (read `crates/orca-runtime/src/home_migration.rs`)

- `migration_status_in(account_home, env) -> MigrationStatus` with `NotNeeded`, `Pending(paths)`, `Dismissed(paths)`, `Incomplete { paths, direction }` and `Conflict(paths)`. It returns `NotNeeded` whenever `RISSO_HOME` or `ORCA_HOME` is set and non-empty. `migration_status()` is the production wrapper; in `orca-runtime`'s own test builds it always returns `NotNeeded`.
- `plan(&paths)` is read-only and works before and after a migration (it reads whichever home holds the data). Use it for every count, including the doctor row "N sessions were recorded through ~/.orca". Don't write your own SQL.
- `migrate` (also finishes an `Incomplete` run in its recorded direction), `rollback(account_home, …)`, `repair(&paths, …)`, `dismiss`, `list_system_processes`, `MARKER_FILE`, `DISMISSED_FILE`, `MigrationEvent`, `MigrationStep`, `MigrationError` (`Running`, `Conflict`, `NotMigrated`, `Io { step, error }`).
- `ProcessLister` is a plain `fn` pointer, so tests pass named functions.

## Rulings made in advance

1. **Testable core.** The plan's `run_in` needs an input reader for the `Proceed? [y/N]` prompt. Use `run_in(account_home: &Path, env: &dyn Fn(&str) -> Option<OsString>, request: MigrateRequest, list: ProcessLister, stdin_is_terminal: bool, input: &mut dyn BufRead, out: &mut dyn Write) -> i32`. `run(request)` is the thin production wrapper (real account home, real env, real stdin, stdout). **No test calls `run`, `migration_status()` or `check_home_migration()` without `_in`.** The root package (`orca-agent`) compiles `orca-runtime` without `cfg(test)`, so those would read the real `~/.orca`.
2. **Step lines.** Number the steps the operation actually runs: forward migration has 6 (CheckProcesses, MoveHome, LinkLegacy, RewriteSessionIndex, RewriteTaskSessions, Finish), rollback 5 (no LinkLegacy), repair 4 (CheckProcesses, LinkLegacy, RewriteSessionIndex, RewriteTaskSessions). Print `[k/N] <step>… ok` and, for the two rewrite steps, `done/total` progress. Warnings (`MigrationEvent::Warning`) are printed on their own line and don't fail the run.
3. **The repair run** (`NotNeeded` and `<resolved home>/migrated-from-orca.json` exists):
   - If `plan` finds nothing to rewrite and the link is in place, print the "Nothing to migrate" line plus `Migrated from ~/.orca on <date>.` and exit 0 without asking.
   - Otherwise print what it will do and follow the same confirmation rules as a migration (`--yes`, or a terminal prompt; no terminal and no `--yes` → exit 2). Then call `repair` and report what changed.
4. **Paths in text** show the account home as `~` (`~/.orca`, `~/.risso`) when they lie under it, and the full path otherwise.
5. **Doctor** (`check_home_migration_in(account_home, env)` in `diagnostics.rs`, pushed right after `check_folder_trust`). It must not write anything: `plan` and `migration_status_in` are read-only, so use only those plus metadata reads. When `RISSO_HOME` or `ORCA_HOME` is set, the row is ok `home <path> (set by <VAR>)`. The date in `migrated from ~/.orca on <date>` comes from the marker's `migratedAtMs`, formatted as a local `YYYY-MM-DD`.
6. **Dismissed file after a forward migration.** `dismiss` writes `~/.orca/.risso-migration-dismissed`, and the move carries it into `~/.risso`. In `home_migration.rs`'s forward `finish`, remove `to/DISMISSED_FILE` if present (rollback writes its own). Add one assertion for it to the integration test. That is the only change to Task 5's code in this task.
7. **`--rollback`** when there is no marker: exit 1 with `Nothing to roll back: <home> was not migrated from ~/.orca.` When an `Incomplete` forward journal exists, `--rollback` says to run `risso migrate` first and exits 1.
8. The binary is still called `orca` until Task 8. Use the plan's text (`risso migrate`) in messages anyway; Task 8 makes `risso` the command and keeps `orca` as an alias.
9. **Docs.** Update `docs/public-cli-manifest.json` and both `site/src/docs/md/en/cli-reference.mdx` and `site/src/docs/md/zh/cli-reference.mdx`. Find whatever test or script checks the manifest against clap (`git grep -n public-cli-manifest`) and run it. The Chinese section matches the English one in content; keep the tone of the page's existing Chinese.

## Machine rules (the user works on this machine)

- Before **every** cargo command, run `uptime`. If the 1-minute load is 8 or more, `sleep 60` and check again. After 30 minutes, go ahead with 2 jobs and say so in the report.
- Limits: `cargo … -j 4`, and for nextest `--build-jobs 4 --test-threads 4`. No load generators, and don't repeat any test more than 10 times.
- This checkout's `target/` holds a build with the **default** profile. Don't set `CARGO_PROFILE_DEV_DEBUG` or `CARGO_INCREMENTAL`.
- Disk: about 23 GiB is free. Run `df -h ~` before each build; if less than 8 GiB is free, stop and report `BLOCKED`.
- Builds: `orca-runtime --lib` filtered to `command::migrate` and `diagnostics`; `--test home_migration`; and in the root package only the target that holds `src/cli.rs`'s tests (`-p orca-agent --bin orca`, filtered to `migrate` and the CLI parse tests). If a root-package integration test pins the doctor's output or the CLI help (look for `doctor_cli_contract`, help goldens), update it and build that one test binary only; list any other ones I should run.
- A throwaway `HOME` for tests goes under `target/` (outside `/tmp`). Never read or write the real `~/.orca` or `~/.risso`. You may reuse `/tmp/orca-between/task5-guard.Px3e5q/cargo-guard`.
- **Do not commit.** Leave the changes in the working tree; I review and commit them.

## Verification (all of it, in this order)

1. `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib -E 'test(command::migrate) | test(diagnostics)'`
2. `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --test home_migration` (the process-listing test stays ignored in your sandbox)
3. The root-package target(s) from the machine rules.
4. `cargo clippy --workspace --all-targets --locked -j 4`, without `-D warnings`. Report every warning in the files this task changed, and fix the ones it introduced.
5. `cargo fmt --all -- --check`
6. The four validators and each `scripts/test-validate-*.mjs`, plus the manifest check from ruling 9.
7. One manual run outside tests is not possible in your sandbox (it would touch the real home). Instead, list under "Run outside the sandbox" the exact commands I should run with a throwaway `HOME` to see `orca migrate --dry-run`, `orca migrate --yes`, `orca migrate` again (nothing to do), `orca doctor`, and `orca migrate --rollback --yes`.

## Stop and ask (report `NEEDS_CONTEXT`) if

- the doctor's output is part of a protocol or surface contract that a 0.5.x client reads;
- a status from Task 5 can't be mapped to the plan's doctor table or exit codes without inventing a new rule;
- you need to change Task 5's behaviour beyond ruling 6.

## Report

End with a final message containing:
- what changed, by file, with the public API as built;
- the exact verification commands and their trimmed results;
- sample output of the command for: dry run, success, nothing to do, running processes, rollback (from the tests);
- any departure from the plan, and why;
- load wait time;
- "Run outside the sandbox", with exact commands;
- one status line: `DONE`, `DONE_WITH_CONCERNS`, `NEEDS_CONTEXT` or `BLOCKED`.
