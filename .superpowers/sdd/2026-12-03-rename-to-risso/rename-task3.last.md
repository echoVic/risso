Task 3 is implemented in `feat/rename-risso` at `7fac3e99`. The mixed-root runtime regression passed. The restarted worker used the original `.orca/workflow-sessions` directory, reused the cached agent result, and released the original task-list claim. The changes are in the worktree, including the new untracked `crates/orca-core/src/project_dirs.rs`. HEAD is unchanged.

### Changes by file

| File | Change |
|---|---|
| `crates/orca-core/src/home.rs` | Added `RISSO_HOME` precedence and `default_home_in`. A set but blank `RISSO_HOME` follows the existing blank-value rule and falls through to the default. Tests cover override precedence and fresh, legacy-only, and mixed account layouts. |
| `crates/orca-core/src/{project_dirs,lib}.rs` | Added and exported the project directory helpers. Reads search existing directories in `.risso`, `.orca` order. New writes use `.orca` when it is the only project state directory. |
| `crates/orca-core/src/{agent_definition,config/file}.rs` | Added `.risso` precedence and `.orca` fallback for agents and config. Preserved folder trust and invalid agent override handling. |
| `crates/orca-provider/examples/{compaction,internal_context_tail,prompt_cache_identity,reasoning_replay,summary_render,update_plan_strict,vision}_realapi.rs`, `crates/orca-runtime/examples/goal_mode_realapi.rs` | Routed credential-file lookup through `auth_path()`. The compaction example still honors `ORCA_AUTH_FILE`. |
| `crates/orca-rewind/src/path.rs`, `crates/orca-runtime/src/workspace_observation.rs` | Excluded both project state directories and tested both exclusions. Rewind uses the platform brand constants. |
| `crates/orca-runtime/src/goal_store.rs` | Routed the relative account-home fallback through `default_home_in(Path::new(""))`. |
| `crates/orca-runtime/src/{instructions,mentions}.rs`, `crates/orca-tools/src/skills.rs` | Added `.risso` precedence and `.orca` fallback for rules, plugins, and skills. |
| `crates/orca-runtime/src/workflow/script.rs`, `crates/orca-tui/src/commands/mod.rs` | Added dual-root discovery for saved workflows and TUI command aliases. |
| `crates/orca-runtime/src/workflow/{command,mod}.rs`, `src/cli.rs` | Added dual-root persisted-run lookup. The launcher passes the selected session directory to the worker for its log, cache, task lists, and launch record. |
| `crates/orca-runtime/src/{tasks,runtime_special,workflow_execution}.rs` | Reused the original directory for existing workflow sessions and draft artifacts. Recorded registry clones share the selected directory and retain verified directory access. Project workflow saves use the write selector. |
| `crates/orca-runtime/src/{shell_session,worktree}.rs` | Applied the write selector to the Windows capability-store workspace fallback and new worktrees. Existing worktree continuation and cleanup use their stored paths. |
| `crates/orca-tools/src/sandbox/{mod,seatbelt}.rs` | Added both account-home names to Linux and Seatbelt denies. Added tests and the P4 symlink rationale. The Windows deny-list search found no corresponding Orca-home entry. |
| `tests/{runtime_lifecycle_contract,subagent_contract,workflow_runtime_contract,workflow_tool_contract}.rs` | Updated fresh-project write assertions for drafts, worktrees, and saved workflows. |
| `tests/{subagent_contract,tool_contract}.rs`, `crates/orca-runtime/tests/runtime_surface_host.rs` | Checked both product directories in assertions that expect no workspace state writes. |
| `tests/workflow_cli_contract.rs` | Extended the CLI integration regression to cover both restart modes with mixed project roots, cache reuse, and task-list recovery. |

### Classification

All 113 matches from `git grep -nE '"\.orca' HEAD -- crates src ':!*/tests/*'` are covered below. Line numbers refer to `7fac3e99`. The tracked working-tree scan returned 104 matches, including new test literals. [Working-tree audit](/tmp/orca-between/task3-final-orca-audit.log)

| File and line | Class | Disposition |
|---|---|---|
| `crates/orca-core/src/agent_definition.rs:156` | Project directory | Added Risso precedence and Orca fallback. |
| `crates/orca-core/src/agent_definition.rs:585,634,729,783,784` | Test code | Kept legacy agent fixtures. |
| `crates/orca-core/src/config/file.rs:373,452` | Project directory | Selects the first existing project config, with `.risso/config.toml` as the default. |
| `crates/orca-core/src/config/file.rs:835,838,2269,2285,2320,2327,2348,2349,2435,2456,2488,2500,2523,2541,2594,2609,2668,2669,2716,2717,3136,3148` | Test code | Kept legacy config fixtures. |
| `crates/orca-core/src/home.rs:79` | Account home | Routed through `default_home_in`. |
| `crates/orca-core/src/home.rs:349,406` | Test code | Kept temporary-home isolation at 349. Updated 406 to cover three layouts in a throwaway account. |
| `crates/orca-platform/src/brand.rs:12` | Account home | Kept the legacy home constant. |
| `crates/orca-platform/src/brand.rs:14` | Project directory | Kept the legacy project constant. |
| `crates/orca-platform/src/fs/atomic.rs:279` | Internal identifier | Kept the temporary-file prefix under the first appended ruling. |
| `crates/orca-platform/src/fs/confined.rs:26` | Internal identifier | Kept the temporary-file prefix under the first appended ruling. |
| `crates/orca-provider/examples/compaction_realapi.rs:30`, `internal_context_tail_realapi.rs:29`, `prompt_cache_identity_realapi.rs:19`, `reasoning_replay_realapi.rs:30`, `summary_render_realapi.rs:59`, `update_plan_strict_realapi.rs:42`, `vision_realapi.rs:17` | Account home | Routed auth lookup through the shared resolver. |
| `crates/orca-rewind/src/path.rs:60` | Project directory | Added both names to the exclusion list. |
| `crates/orca-rewind/src/path.rs:459` | Test code | Kept the Orca assertion and added a Risso assertion. |
| `crates/orca-runtime/examples/goal_mode_realapi.rs:199` | Account home | Routed auth lookup through the shared resolver. |
| `crates/orca-runtime/src/controller.rs:2961,3000` | Test code | Kept legacy skill fixtures. |
| `crates/orca-runtime/src/goal_store.rs:5502` | Account home | Used `default_home_in(Path::new(""))`. |
| `crates/orca-runtime/src/instructions.rs:15` | Project directory | Replaced the production constant with directory discovery. The literal serves legacy fixtures. |
| `crates/orca-runtime/src/instructions.rs:1597,1601` | Test code | Kept legacy rule fixtures. |
| `crates/orca-runtime/src/mentions.rs:437,1065` | Project directory | Added both names to discovery and manifest checks. Preserved `.codex` discovery. |
| `crates/orca-runtime/src/mentions.rs:1665,1672,1736,1771,1778` | Test code | Kept legacy skill and plugin fixtures. |
| `crates/orca-runtime/src/runtime_host.rs:30440,31511,31597` | Test code | Kept legacy workflow fixtures. |
| `crates/orca-runtime/src/runtime_special.rs:607` | Project directory | Reuses an existing session directory for draft artifacts and uses the selector for new sessions. |
| `crates/orca-runtime/src/runtime_special.rs:918` | Test code | Extended the process-local assertion to both project names. |
| `crates/orca-runtime/src/shell_session.rs:1257` | Project directory | Applied the write selector to the Windows capability-store fallback. |
| `crates/orca-runtime/src/subagent_async_worker.rs:2960` | Test code | Kept the workspace side-effect assertion. |
| `crates/orca-runtime/src/subagent_execution.rs:5678` | Test code | Kept the legacy agent fixture. |
| `crates/orca-runtime/src/tasks.rs:2032,2068` | Project directory | Reuses the path selected for a recorded workflow session and uses it for verified directory access. |
| `crates/orca-runtime/src/tasks.rs:7910` | Project directory | Kept the legacy-only task-session migration lookup. |
| `crates/orca-runtime/src/tasks.rs:9658,10124,10156` | Test code | Updated 9658 for fresh and legacy-only writes. Kept the migration fixtures at 10124 and 10156. |
| `crates/orca-runtime/src/workflow/command.rs:329,950` | Project directory | Routed the relative fallback and fresh write root through the selector. Existing runs are found across both roots and retain their original session directory. |
| `crates/orca-runtime/src/workflow/runner.rs:3584,3831,3908,4824` | Test code | Kept legacy workflow fixtures. |
| `crates/orca-runtime/src/workflow/script.rs:72,259,343` | Project directory | Routed the relative fallback through the selector and added dual-root saved-workflow reads. |
| `crates/orca-runtime/src/workflow/script.rs:1280,1471,1513` | Test code | Kept legacy workflow fixtures. |
| `crates/orca-runtime/src/workflow_execution.rs:609,611` | Project directory | Applied the selector to project saves and the user-scope workspace fallback. |
| `crates/orca-runtime/src/workflow_execution.rs:1425` | Test code | Updated the save test for fresh and legacy-only workspaces. |
| `crates/orca-runtime/src/workspace_observation.rs:11` | Project directory | Excluded both names. |
| `crates/orca-runtime/src/worktree.rs:26` | Project directory | Applied the selector to new worktrees. Existing worktree paths come from persisted state. |
| `crates/orca-tools/src/list_files.rs:123,128` | Test code | Kept the legacy directory fixture and input. |
| `crates/orca-tools/src/registry.rs:4135` | Test code | Kept the assertion for Task 10 schema copy. |
| `crates/orca-tools/src/sandbox/mod.rs:624` | Account home | Added Risso to the Linux deny list. |
| `crates/orca-tools/src/sandbox/seatbelt.rs:388` | Account home | Added the Risso deny rule beside the Orca rule. |
| `crates/orca-tools/src/skills.rs:154` | Project directory | Added dual-root skill discovery in precedence order. |
| `crates/orca-tools/src/skills.rs:672,695,715,750,838,868` | Test code | Kept legacy skill fixtures. |
| `crates/orca-tui/src/app_integration_tests.rs:1453,1655,2375` | Test code | Kept legacy workflow fixtures. |
| `crates/orca-tui/src/commands/mod.rs:471` | Project directory | Added dual-root workflow discovery with existing deduplication. |
| `crates/orca-tui/src/commands/mod.rs:909,948,977` | Test code | Kept legacy workflow fixtures. |
| `crates/orca-tui/src/renderer_input_router.rs:8228` | Test code | Kept the legacy skill fixture. |
| `crates/orca-tui/src/surface_client.rs:4961,5075` | Test code | Kept legacy workflow fixtures. |

The integration audit retained the config fixture in `tests/exec_jsonl.rs`, rules in `tests/history_contract.rs`, skills and plugins in `tests/session_server_contract.rs`, named and source workflows in `tests/workflow_cli_contract.rs`, and project and account workflows and transcript paths in `tests/workflow_script_contract.rs`. It also retained the workflows and plugin fixtures in `crates/orca-runtime/tests/{runtime_host,runtime_surface_host}.rs`, the two save assertions for workspaces already using `.orca/workflows` in `runtime_surface_host.rs`, and the explicit legacy save destination in `tests/workflow_runtime_contract.rs`. [Integration audit](/tmp/orca-between/task3-integration-audit.log)

### Verification

The two test-first runs reproduced the expected failures.

| Command | Result |
|---|---|
| `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-core -p orca-tools default_home project_ profile_denies_both risso_home_wins` | Exit 101. The tests referenced missing home and project directory helpers and the old test-utils function signature. |
| `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib workflow_restart_worker_reuses_legacy_cache_and_task_lists_in_a_mixed_workspace recorded_workflow_storage_keeps_the_original_root_in_a_mixed_workspace` | Both tests failed because the code selected `.risso` for sessions already under `.orca`. [RED log](/tmp/orca-between/task3-restart-red.log) |
| `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-core -p orca-rewind -p orca-tools` | **1,091 passed, 28 failed.** All new dependency tests passed. Twenty-five failures were Seatbelt cases and two hit denied `/bin/ps` calls. `edit::tests::a_multi_line_edit_matches_a_crlf_file` returned `Failed` where it expected `Completed`. Its baseline status is unverified. [Dependency log](/tmp/orca-between/task3-green-dependencies.log) |
| `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-tui --lib commands::tests::` | **36 passed**, 2,605 skipped. [TUI log](/tmp/orca-between/task3-tui.log) |
| `cargo clippy --workspace --all-targets --locked -j 4` | Passed, including type-checking the integration targets. The report lists all 56 distinct warning locations in the Task 2 and Task 3 file set. None was introduced by Task 3. [Clippy warnings](/tmp/orca-between/task3-clippy-warnings.log) |
| `cargo fmt --all -- --check` and `git diff --check` | Passed. [Formatting log](/tmp/orca-between/task3-fmt.log) |

The first runtime build caught a partial move of `args.api_key`. Taking the value before borrowing the request fixed the build. The next run passed 342 of 346 tests. I canonicalized the temporary workspace in the fresh-write regression to account for macOS’s `/var` alias, then excluded the three confirmed `/bin/ps` failures from the final run. The final command passed **343 tests**, with 2,444 skipped. Both runtime and TUI links reported that `__eh_frame` exceeded the macOS compact-unwind limit. [Runtime retry](/tmp/orca-between/task3-runtime-retry.log) · [Passing runtime run](/tmp/orca-between/task3-runtime-final.log)

```sh
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib \
  -E '(test(workflow::) | test(workflow_execution::tests::) | test(runtime_special::tests::) | test(tasks::tests::) | test(instructions::tests::) | test(mentions::tests::) | test(goal_store::tests::) | test(shell_session::tests::) | test(workspace_observation::tests::) | test(worktree::tests::)) - (test(workflow_worker_receives_key_without_exposing_it_in_argv) | test(request_stop_does_not_signal_reused_worker_pid) | test(request_stop_terminates_verified_recovered_worker_group))'
```

The preceding runtime build and retry used the same command with only the first parenthesized expression. All eight validator commands exited 0. The execution-broker self-test passed 2 cases and the HTTP client self-test passed 78. [Validator log](/tmp/orca-between/task3-validators.log)

```sh
node scripts/validate-windows-platform-boundaries.mjs
node scripts/test-validate-windows-platform-boundaries.mjs
node scripts/validate-runtime-surface-contract.mjs
node scripts/test-validate-runtime-surface-contract.mjs
node scripts/validate-execution-broker-boundary.mjs
node scripts/test-validate-execution-broker-boundary.mjs
node scripts/validate-http-client-boundary.mjs
node scripts/test-validate-http-client-boundary.mjs
```

### Departures and machine limits

The appended rulings governed session pinning, integration assertion updates, and verification. The root integration regression was type-checked by Clippy and is reserved for your execution. The throwaway account lived under the worktree’s `target/` after automatic approval to create it under `~/Library/Caches` returned `approval request failed`. Every Cargo command used `CARGO_PROFILE_DEV_DEBUG=line-tables-only`. Cumulative load wait was **1,380 seconds (23 minutes)**, including 180 seconds before Clippy. Every build used four jobs.

### Run outside the sandbox

The first command covers the dependency cases you’re already running. The second covers the three additional runtime cases that hit denied `/bin/ps` calls. The third runs the reserved CLI regression. Run them from the rename worktree. The wrapper applies the brief’s load and disk checks and sets the throwaway account.

```sh
zsh /tmp/orca-between/task3-cargo.sh outside-dependencies nextest \
  --no-fail-fast -p orca-tools \
  -E 'test(sandbox::seatbelt::tests::) | test(process::cancellation_tests::deadlines_and_cancellation_stop_descendants_after_the_leader_exits) | test(process::cancellation_tests::ordinary_child_exit_leaves_a_descendant_that_ignores_term_running) | test(edit::tests::a_multi_line_edit_matches_a_crlf_file)'

zsh /tmp/orca-between/task3-cargo.sh outside-runtime nextest \
  --no-fail-fast -p orca-runtime --lib \
  -E 'test(tasks::tests::request_stop_does_not_signal_reused_worker_pid) | test(tasks::tests::request_stop_terminates_verified_recovered_worker_group) | test(workflow::command::tests::workflow_worker_receives_key_without_exposing_it_in_argv)'

zsh /tmp/orca-between/task3-cargo.sh outside-cli nextest \
  --no-fail-fast -p orca-agent --test workflow_cli_contract \
  workflow_restart_commands_launch_from_persisted_run_record
```

`DONE_WITH_CONCERNS`