# Brief: rename Task 3 (home resolution, project directories and sandbox deny lists)

Repository worktree: `/Users/bytedance/Documents/GitHub/blade-deepseek-rename`, branch `feat/rename-risso`, head `7fac3e99`. Task 2 is committed (`7969c3a8`): `orca_core::brand` / `orca_platform::brand` exist, and you consume them.
Plan: `docs/superpowers/plans/2026-12-03-rename-to-risso.md`. Before you start, read **Global Constraints**, **Rulings** (R3 is the home order), **Task 3** in full, and the **P4** entry under **Probe results**. Also skim the **Interfaces** blocks of Tasks 5 and 6, which consume `default_home_in` and `RISSO_HOME_ENV`.

Do **Task 3 only**: write the failing tests first, then the implementation, then get them passing. Do not start Task 4.

## Machine rules (the user works on this machine)

- Before **every** cargo command, run `uptime`. If the 1-minute load is 8 or more, `sleep 60` and check again. After 30 minutes of waiting, go ahead with `--build-jobs 2` / `-j 2` and say so in the report.
- Limits: `cargo … -j 4`, and for nextest `--build-jobs 4 --test-threads 4` (nextest's `-j` means test threads, so don't use it). No load generators, and don't repeat any test more than 10 times.
- Disk: only about 15 GiB is free. Export `CARGO_PROFILE_DEV_DEBUG=line-tables-only` for every cargo command. Run `df -h ~` before each build, and if less than 8 GiB is free, stop and report `BLOCKED`.
- For `orca-runtime` and `orca-tui`, build only the lib test target (`--lib`), filtered to the modules you touched. Their integration test binaries are large, so don't build them. I run the whole crates before pushing.
- Never read or write `~/.orca` or `~/.risso`. Home tests take the account home as a parameter (`default_home_in`). A test that sets `RISSO_HOME` / `ORCA_HOME` uses the env lock that `home.rs` tests already use (`crate::home::ENV_LOCK`), and restores everything it changes.
- **Do not commit.** Git can't create the worktree's `index.lock` from inside your sandbox. Leave the changes in the working tree; I review and commit them.

## Rulings made in advance

1. The plan's line numbers predate a rebase, so find every site by grep. `git grep -nE '"\.orca' -- crates src ':!*/tests/*'` returns about 110 lines. Sort each one into one of these:
   - **project directory** (`root/cwd/workspace.join(".orca")`): Task 3. Writes go through `project_state_dir`, reads through `project_state_dirs_for_read`, and exclusion lists name both.
   - **account home** (`home_dir().join(".orca")`, or anything that builds the user home path without going through `orca_core::home`): Task 3. Route it through `orca_core::home` / `default_home_in`. If a site can't be routed (for example a crate that must not depend on `orca-core`), use `orca_platform::brand` and say so in the report.
   - **user-visible text** (messages, help, docs strings that mention `.orca/` or `~/.orca`): Task 10. Leave it.
   - **test code** (inside `#[cfg(test)]` modules, fixtures, goldens): leave it.
   
   Put the full classification in the report as a table: file:line, class, and what you did.
2. `crates/orca-runtime/src/tasks.rs` `legacy_project_task_sessions_root` (`cwd.join(".orca").join("task-sessions")`) reads an old Orca layout so it can be moved into the home. No `.risso/task-sessions` ever existed. Leave it as it is.
3. Sandbox: P4 found that Seatbelt matches the path as written, so deny both homes as Task 3 shows, with the comment it asks for. Find the other deny lists with `git grep -n '\.ssh' -- crates/orca-tools/src/sandbox crates/orca-windows-sandbox/src` (Linux/landlock, Windows). Every list that denies the Orca home gets the Risso home too. Don't change the Windows frozen identifiers (see Global Constraints).
4. `home_from_environment`: `RISSO_HOME` wins when it is set, under the same empty-value rule `ORCA_HOME` has today. Find that rule and its error text by reading the function; don't guess. Error messages that name `ORCA_HOME` stay as they are (Task 10).

## Verification (all of it, in this order)

1. `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-core -p orca-rewind -p orca-tools`
2. `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib <filters for touched modules>`, and the same with `-p orca-tui --lib` if you touched it. List the filters you used.
3. `cargo clippy --workspace --all-targets --locked -j 4`, the way CI runs it, **without** `-D warnings` (main already has warnings). Report every warning located in a file changed by this task or by commit `7969c3a8` (`git diff --name-only 83f5efef`). Fix the ones this task introduced.
4. `cargo fmt --all -- --check`
5. The four validators and their `scripts/test-validate-*.mjs` tests, as Global Constraints lists them.

When a test fails with `sandbox_apply: Operation not permitted` or because `/bin/ps` is denied, the cause is your sandbox, not the code. Put the exact command under "Run outside the sandbox" and carry on. The Seatbelt profile tests are expected to land there.

## Stop and ask (report `NEEDS_CONTEXT`) if

- a `.orca` site doesn't fit the four classes above;
- following `project_state_dir`'s rule ("`.orca` while only it exists") would split one project's state across both directories at a site you found;
- a change would make `orca-platform` depend on `orca-core`;
- an existing test deliberately asserts the old single-name behaviour.

## Report

End with a final message containing:
- what changed, by file;
- the classification table from ruling 1;
- the exact verification commands and their trimmed results;
- any departure from the plan, and why;
- load wait time;
- "Run outside the sandbox" (or "none");
- one status line: `DONE`, `DONE_WITH_CONCERNS`, `NEEDS_CONTEXT` or `BLOCKED`.

## Rulings (2026-12-05, after your first NEEDS_CONTEXT)

Your classification table is accepted. Apply the dispositions it lists, with these decisions:

1. **Temporary-file prefixes** `.orca-<pid>-<seq>.tmp` (`orca-platform/src/fs/atomic.rs`, `fs/confined.rs`): keep them. They're internal identifiers that users never handle, and `orca-platform/tests/atomic_file_contract.rs` matches on them. No task renames them.
2. **The three tests that assume the old default:** your proposal is accepted.
   - `home.rs` `orca_home_in_a_test_utils_build_keeps_the_user_default_outside_cargo`: don't stat the real account home in a test. Give the code under test an account-home parameter, or route it through `default_home_in`, and assert against a throwaway account directory. Cover three states: neither home exists (`.risso`), only `.orca` exists (`.orca`), and both exist (`.risso`).
   - `tasks.rs` (around line 9658) and `workflow_execution.rs` (around line 1425): a fresh project expects `.risso/…`. Add one case per site where the project already has `.orca/` and the write lands in `.orca/…`.
3. **`goal_store.rs` `orca_home()` fallback** (`PathBuf::from(".orca")` when the home can't be resolved): this is an account-home fallback, not a project directory. Use `orca_core::home::default_home_in(Path::new(""))`. It yields the relative `.risso`, or `.orca` when only that exists in the cwd, which keeps the state a 0.5.x run left there.
4. **The realapi examples**: route them through `orca_core::home` as you proposed. They're developer tools, so a resolver call is enough; don't add tests for them.

Carry on with Task 3 from Step 1. Commit nothing.

## Rulings (2026-12-05, after your second NEEDS_CONTEXT)

1. **Workflow sessions stay where they are.** Your proposal is accepted. A session's directory is fixed when the session is created.
   - Anything that finds an existing session (restart, resume, listing, the worker it starts, the verified directory access in `tasks.rs` around line 2051) uses the root the session was found under. It must not recompute that root with `project_state_dir`.
   - Only a brand-new session uses `project_state_dir`.
   - Add a regression test: with both `.orca/` and `.risso/` present, restarting a run found under `.orca/workflow-sessions` starts its worker against `.orca/workflow-sessions`, and that worker finds the original run's cache and task-list state.
   - Apply the same rule to any other per-session state you find in this task (drafts, worktrees). If a site can't follow it, list it in the report.
2. **The integration assertions are approved.** Update `tests/subagent_contract.rs`, `tests/workflow_runtime_contract.rs` and `tests/runtime_lifecycle_contract.rs` to expect `.risso` in fresh projects.
   - Also run `git grep -nE '\.orca' -- tests crates/*/tests` and update any other assertion about where a fresh project writes.
   - Keep fixtures that deliberately test reading a legacy `.orca/` layout, and list them.
   - **Don't build or run the root-package integration binaries.** Disk is short, so I run them outside.
3. I'm running the Seatbelt, `ps` and `edit::tests::a_multi_line_edit_matches_a_crlf_file` cases outside the sandbox myself. Don't wait for them.

Then finish the remaining verification from the brief: runtime and TUI lib tests filtered to the touched modules, workspace clippy without `-D warnings`, fmt, and the validators with their test scripts. Commit nothing.
