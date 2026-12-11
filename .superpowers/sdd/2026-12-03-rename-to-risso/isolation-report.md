# Risso test and script home isolation report

## Decision list

Each isolated child that sets `ORCA_HOME` now removes inherited `RISSO_HOME`. Spawned binary children also remove `RISSO_INVOKED_AS` and `RISSO_NPM_BRIDGE`. The home module guard already saved, cleared, and restored both home variables, so it was left unchanged. Container `-e ORCA_HOME=...` sites were left because host variables do not cross the container boundary.

### Changed Rust child-command sites

- `crates/orca-computer-use/tests/live_macos.rs` — 1 `ORCA_HOME` child site
- `crates/orca-runtime/src/controller.rs` — 1 `ORCA_HOME` child site
- `crates/orca-runtime/src/pricing/mod.rs` — 1 `ORCA_HOME` child site
- `crates/orca-runtime/src/runtime_host.rs` — 10 `ORCA_HOME` child site
- `crates/orca-runtime/src/subagent_async_worker.rs` — 1 `ORCA_HOME` child site
- `crates/orca-runtime/src/termination_signals.rs` — 2 `ORCA_HOME` child site
- `crates/orca-runtime/tests/runtime_surface_host.rs` — 1 `ORCA_HOME` child site
- `crates/orca-runtime/tests/runtime_surface_interaction.rs` — 8 `ORCA_HOME` child site
- `crates/orca-runtime/tests/runtime_surface_operation.rs` — 1 `ORCA_HOME` child site
- `crates/orca-tui/src/action_dispatcher.rs` — 1 `ORCA_HOME` child site
- `tests/acp_daemon.rs` — 1 `ORCA_HOME` child site
- `tests/agent_loop_contract.rs` — 4 `ORCA_HOME` child site
- `tests/approval_contract.rs` — 7 `ORCA_HOME` child site
- `tests/computer_use_driver.rs` — 1 `ORCA_HOME` child site
- `tests/doctor_cli_contract.rs` — 1 `ORCA_HOME` child site
- `tests/exec_jsonl.rs` — 32 `ORCA_HOME` child site
- `tests/exec_jsonl_coalescing_contract.rs` — 1 `ORCA_HOME` child site
- `tests/exec_tool_requested_contract.rs` — 1 `ORCA_HOME` child site
- `tests/history_contract.rs` — 28 `ORCA_HOME` child site
- `tests/jsonl_surface_differential.rs` — 1 `ORCA_HOME` child site
- `tests/mcp_cli_contract.rs` — 1 `ORCA_HOME` child site
- `tests/pricing_contract.rs` — 2 `ORCA_HOME` child site
- `tests/session_server_contract.rs` — 57 `ORCA_HOME` child site
- `tests/signal_contract.rs` — 2 `ORCA_HOME` child site
- `tests/subagent_contract.rs` — 6 `ORCA_HOME` child site
- `tests/subagent_recovery_contract.rs` — 1 `ORCA_HOME` child site
- `tests/tool_contract.rs` — 7 `ORCA_HOME` child site
- `tests/tui_pty_contract.rs` — 2 `ORCA_HOME` child site
- `tests/workflow_cli_contract.rs` — 18 `ORCA_HOME` child site

### Changed Python child-environment sites

- `scripts/eval/acp_param_probe.py` — 1 isolated environment map
- `scripts/eval/capability/lib/backend.py` — 1 isolated environment map
- `scripts/eval/code_mode/run.py` — 1 isolated environment map
- `scripts/eval/command_contract.py` — 1 isolated environment map
- `scripts/eval/computer_use/launch.py` — 1 isolated environment map
- `scripts/eval/context_probe.py` — 1 isolated environment map
- `scripts/eval/daemon_probe.py` — 1 isolated environment map
- `scripts/eval/exit_code_probe.py` — 1 isolated environment map
- `scripts/eval/fault_injection.py` — 1 isolated environment map
- `scripts/eval/mcp_probe.py` — 1 isolated environment map
- `scripts/eval/prompt_contract.py` — 1 isolated environment map
- `scripts/eval/server_probe.py` — 1 isolated environment map
- `scripts/eval/server_restart_probe.py` — 1 isolated environment map
- `scripts/eval/session_recovery_probe.py` — 1 isolated environment map
- `scripts/eval/shell_edge_probe.py` — 1 isolated environment map
- `scripts/eval/signal_probe.py` — 1 isolated environment map
- `scripts/eval/storage_retention_probe.py` — 1 isolated environment map
- `scripts/eval/subagent_probe.py` — 1 isolated environment map
- `scripts/eval/task_recovery_probe.py` — 1 isolated environment map
- `scripts/eval/trust_probe.py` — 1 isolated environment map
- `scripts/eval/trust_race_probe.py` — 1 isolated environment map
- `scripts/eval/tui_harness.py` — 2 isolated environment map
- `scripts/eval/wire_param_probe.py` — 1 isolated environment map
- `scripts/eval/workflow_probe.py` — 1 isolated environment map
- `scripts/eval/workspace_lifetime_probe.py` — 1 isolated environment map

### Changed shell child-command sites

- `scripts/cache-eval-real-api.sh` — 2 `ORCA_HOME` launch site
- `scripts/subagent-runtime-real-model-benchmark.sh` — 1 `ORCA_HOME` launch site
- `tests/tui-e2e/orca-extended.sh` — 2 `ORCA_HOME` launch site
- `tests/tui-e2e/orca-smoke.sh` — 1 `ORCA_HOME` launch site

### Left sites

These files only name or read the variable, use in-process guards, configure a container, or already set both `RISSO_HOME` and `ORCA_HOME` to the same isolated path. Counts are occurrences of `ORCA_HOME`.

- `crates/orca-core/src/config/file.rs` — 18
- `crates/orca-core/src/config/folder_trust.rs` — 1
- `crates/orca-core/src/config/mcp_credentials.rs` — 2
- `crates/orca-core/src/config/mod.rs` — 1
- `crates/orca-core/src/home.rs` — 26
- `crates/orca-mcp/src/oauth.rs` — 1
- `crates/orca-provider/examples/compaction_realapi.rs` — 4
- `crates/orca-provider/src/summary_cache.rs` — 5
- `crates/orca-rewind/src/lib.rs` — 1
- `crates/orca-rewind/src/store.rs` — 1
- `crates/orca-runtime/examples/goal_mode_realapi.rs` — 1
- `crates/orca-runtime/src/acp/agent.rs` — 1
- `crates/orca-runtime/src/acp/daemon.rs` — 1
- `crates/orca-runtime/src/acp/supervisor.rs` — 1
- `crates/orca-runtime/src/agent_loop.rs` — 2
- `crates/orca-runtime/src/command/config.rs` — 1
- `crates/orca-runtime/src/command/migrate.rs` — 2
- `crates/orca-runtime/src/command/rewind.rs` — 1
- `crates/orca-runtime/src/computer_use/mod.rs` — 4
- `crates/orca-runtime/src/computer_use/prepare.rs` — 2
- `crates/orca-runtime/src/diagnostics.rs` — 2
- `crates/orca-runtime/src/history.rs` — 16
- `crates/orca-runtime/src/home_migration.rs` — 2
- `crates/orca-runtime/src/memory.rs` — 3
- `crates/orca-runtime/src/onboarding.rs` — 4
- `crates/orca-runtime/src/operation_context.rs` — 4
- `crates/orca-runtime/src/pricing/book.rs` — 1
- `crates/orca-runtime/src/rewind.rs` — 1
- `crates/orca-runtime/src/rewind_tests.rs` — 1
- `crates/orca-runtime/src/server/surface_adapter.rs` — 1
- `crates/orca-runtime/src/server.rs` — 5
- `crates/orca-runtime/src/session.rs` — 1
- `crates/orca-runtime/src/tasks.rs` — 1
- `crates/orca-runtime/src/thread.rs` — 2
- `crates/orca-runtime/src/thread_store/types.rs` — 1
- `crates/orca-runtime/src/thread_store.rs` — 1
- `crates/orca-runtime/src/update_check.rs` — 1
- `crates/orca-runtime/src/workflow/runner.rs` — 1
- `crates/orca-runtime/src/workflow_execution.rs` — 1
- `crates/orca-runtime/tests/acp_agent.rs` — 7
- `crates/orca-runtime/tests/home_migration.rs` — 1
- `crates/orca-runtime/tests/runtime_host.rs` — 7
- `crates/orca-runtime/tests/runtime_surface_domain.rs` — 31
- `crates/orca-tools/src/external.rs` — 1
- `crates/orca-tools/src/ocr_disk_cache.rs` — 1
- `crates/orca-tools/src/registry.rs` — 3
- `crates/orca-tools/src/sandbox/mod.rs` — 2
- `crates/orca-tui/src/goal_materialization.rs` — 4
- `crates/orca-tui/src/lib.rs` — 5
- `crates/orca-tui/src/operation_controller.rs` — 16
- `crates/orca-tui/src/surface_client.rs` — 89
- `crates/orca-tui/src/test_support/hosted_tui.rs` — 1
- `scripts/eval/capability/README.md` — 4
- `scripts/eval/capability/lib/goal_episode.py` — 1
- `scripts/eval/capability/scenarios/C-real-deep-compaction/prepare.py` — 2
- `scripts/eval/capability/scenarios/I-1-rewind-code-restore/fixture/verify.py` — 1
- `scripts/eval/capability/scenarios/I-2-rewind-conversation/fixture/verify.py` — 1
- `scripts/eval/capability/scenarios/I-3-rewind-dry-run/fixture/verify.py` — 1
- `scripts/eval/capability/scenarios/I-4-rewind-cli-contract/fixture/verify.py` — 3
- `scripts/eval/capability/scenarios/K-3-read-document-ocr/fixture/verify.py` — 1
- `scripts/eval/capability/scenarios/K-4-doctor-online/fixture/verify.py` — 1
- `scripts/eval/capability/tests/test_deep_compaction.py` — 1
- `scripts/eval/capability/tests/test_review.py` — 2
- `scripts/eval/computer_use/README.md` — 1
- `scripts/eval/goal_probe.py` — 1
- `scripts/eval/linux_shell_probe.py` — 1
- `scripts/eval/permission_probe.py` — 1
- `scripts/eval/repo_task.py` — 1
- `scripts/eval/sandbox_enforcement_probe.py` — 1
- `scripts/release/real-api-acp-daemon.mjs` — 1
- `scripts/release/real-api-acp-surface.mjs` — 1
- `scripts/release/real-api-custom-agent.mjs` — 1
- `scripts/release/real-api-e2e.mjs` — 5
- `scripts/release/real-api-server-approval-recovery.mjs` — 1
- `scripts/release/real-api-tui-approval-recovery.mjs` — 1
- `scripts/release/source-home.mjs` — 1
- `scripts/release/test-real-api-e2e.mjs` — 4
- `terminal_bench/orca_agent.py` — 1
- `tests/server_runtime_contract.rs` — 4
- `tests/shell_session_contract.rs` — 7
- `tests/thread_store_contract.rs` — 4
- `tests/tui-e2e/README.md` — 3

HOME-only isolation remains a separate pattern. Three test sites set `HOME` alone in `tests/agent_loop_contract.rs`, `tests/provider_contract.rs`, and `tests/workflow_cli_contract.rs`.

## Launch-marker sites

- Every changed Rust child command and Python environment map removes `RISSO_INVOKED_AS` and `RISSO_NPM_BRIDGE` alongside `RISSO_HOME`.
- `tests/exec_jsonl.rs` keeps the deliberate `RISSO_INVOKED_AS=orca` test. It removes only the inherited bridge marker there. The resume assertions at the four requested sites continue to pin `risso exec resume` because the child markers are removed.
- `crates/orca-runtime/src/controller.rs` removes both markers from its process-isolated child. The in-process assertion now uses `exec_resume_command()` so it follows inherited launch state without mutating the process environment.
- `tests/session_server_contract.rs` applies the removals once in its `orca_command()` helper.
- No spawned-binary test asserts an update action. `tests/npm_launcher_contract.test.mjs` checks launcher output for `RISSO_MANAGED_BY_NPM` and `ORCA_MANAGED_BY_NPM` and remains unchanged.

## Proof runs

### Home isolation before the change

- Wrapper `isolation/with-trap-home.sh` exported `RISSO_HOME` to `isolation/trap-home`, which contained `MARKER`.
- `cargo test -p orca-agent --test exec_jsonl exec_completion_exposes_actual_recovery_and_workspace_observation -j 8 -- --exact --nocapture` passed while writing sessions, SQLite, and operation state into the trap home. See `isolation/proof-before-a.log`.
- `cargo test -p orca-agent --test history_contract exec_saves_conversation_transcript -j 8 -- --exact --nocapture` failed because the expected temporary home was empty. The trap home contained the saved session tree. See `isolation/proof-before-b.log`.

### Home isolation after the change

- The same two commands passed with the trap home listing unchanged at `MARKER` only. See `isolation/proof-after-a.log` and `isolation/proof-after-b.log`.

### Launch markers

- In a detached copy of the original commit, `cargo test -p orca-agent --test exec_jsonl -j 8 -- --nocapture` failed four resume assertions under `RISSO_INVOKED_AS=orca` and `RISSO_NPM_BRIDGE=1`. See `isolation/marker-before-exec-jsonl.log`.
- The original controller test `a_run_signalled_before_its_turn_says_how_to_continue_its_session` failed with an `orca exec resume` hint. See `isolation/marker-before-controller.log`.
- On the fixed branch the full `exec_jsonl` target passed 40/40 and the controller test passed under the same marker wrapper. See `isolation/marker-after-exec-jsonl.log` and `isolation/marker-after-controller.log`.

## Verification

- Full suite `isolation/full-suite.log` — 8,902 tests run, 8,901 passed, 131 skipped, one failure. The failure was `orca-agent::tui_pty_contract::tui_review_o_opens_the_editor_and_returns`, which expected `input for editor` and received an empty string. The two tests reported slow were `orca-agent::subagent_recovery_contract::custom_agent_exec_continue_recovers_original_owner_and_rejects_other_sessions` and `orca-agent::subagent_recovery_contract::detached_custom_agent_recovers_across_modes_and_rejects_other_sessions`.
- The failed PTY test passed when rerun alone through `with-test-home.sh`. See `isolation/recheck-tui-review.log`.
- No home leak was reported by the suite. The suite ran through `with-test-home.sh` with `RISSO_HOME` and `ORCA_HOME` unset.
- `cargo clippy --workspace --all-targets --locked -j 8` passed. Existing warnings appeared in touched files including `controller.rs`, `runtime_host.rs`, `subagent_async_worker.rs`, `runtime_surface_host.rs`, `runtime_surface_operation.rs`, `action_dispatcher.rs`, `jsonl_surface_differential.rs`, `pricing_contract.rs`, and `tui_pty_contract.rs`. See `isolation/clippy.log`.
- `cargo fmt --all -- --check` passed. See `isolation/fmt-check.log`.
- `python3 -m py_compile` passed for all 25 changed Python files. See `isolation/py-compile.log`.
- `bash -n` passed for all four changed shell scripts. See `isolation/bash-n.log`.

## Commits

- `e53f88af` — `test: keep an exported RISSO_HOME away from isolated test homes`. This commit contains the 55-file, +177/-6 `RISSO_HOME` isolation sweep. The committed diff has 172 added `RISSO_HOME` removal lines and no added launch-marker lines.
- `c6357968` — `test: keep inherited launch markers away from spawned binaries`. This commit contains the 59-file, +555/-7 launch-marker sweep, the 179 `RISSO_INVOKED_AS` removals, the 179 `RISSO_NPM_BRIDGE` removals, the `exec_resume_command()` assertion, and the tracked report file.
- The first suite in `isolation/full-suite.log` started with `HEAD=32d4f6de` and therefore ran on the uncommitted pre-fix working tree. Its source changes matched the content later committed by `e53f88af` and `c6357968`, but the suite was not run from either commit checkout.

## Fix round 1

### F1 Python child-spawn fixtures

The five missed Python fixtures were all capability scenario verifiers that passed a copied environment to the Risso binary. Each now removes `RISSO_HOME`, `RISSO_INVOKED_AS`, and `RISSO_NPM_BRIDGE` from the child map.

- `scripts/eval/capability/scenarios/I-1-rewind-code-restore/fixture/verify.py` in `run_rewind()`.
- `scripts/eval/capability/scenarios/I-2-rewind-conversation/fixture/verify.py` in `run_rewind()`.
- `scripts/eval/capability/scenarios/I-3-rewind-dry-run/fixture/verify.py` in `run_rewind()`.
- `scripts/eval/capability/scenarios/I-4-rewind-cli-contract/fixture/verify.py` in `run_rewind()` and the `empty_home` subprocess map.
- `scripts/eval/capability/scenarios/K-4-doctor-online/fixture/verify.py` in the `doctor --online` subprocess map.

### F2 in-process home guards

The new `orca_core::home::TestRissoHomeGuard` saves and clears `RISSO_HOME`, then restores it on drop. It is wired into these environment-based guards and helpers.

- `crates/orca-core/src/config/file.rs` through `EffectiveConfigEnvGuard` and all ten tests that mutate `ORCA_HOME` under the shared config lock.
- `crates/orca-provider/src/summary_cache.rs` through `HomeGuard`.
- `crates/orca-provider/examples/compaction_realapi.rs` through `IsolatedCache`.
- `crates/orca-runtime/tests/acp_agent.rs` through `OrcaHomeGuard`.
- `crates/orca-runtime/tests/runtime_surface_host.rs` through `OrcaHomeGuard` and the typed workflow crash fixture.
- `crates/orca-runtime/tests/runtime_surface_domain.rs` through the new `OrcaHomeGuard` used by all six goal tests.
- `tests/history_contract.rs`, `tests/thread_store_contract.rs`, `tests/server_runtime_contract.rs`, and `tests/session_server_contract.rs` through their closure helpers.
- `tests/exec_tool_requested_contract.rs` and `tests/shell_session_contract.rs` through their direct process-home guards.
- `crates/orca-tui/src/lib.rs` through `test_support::ProcessEnvGuard`, which covers `lock_process_env()` and `OrcaHomeGuard` used by the TUI tests and their manual `ORCA_HOME` scopes.
- `crates/orca-runtime/src/history.rs::isolated_test_orca_home()` and `crates/orca-runtime/tests/runtime_host.rs::isolated_orca_home()` retain a process-lifetime RISSO guard for the process-wide test fallback.

Thread-local overrides in `orca_core::home`, `orca-runtime::history::with_test_orca_home`, `redirect_test_orca_home`, and `with_redirected_orca_home` already take precedence over environment resolution and were left unchanged. The existing `orca_core::home::HomeScope` already handled `RISSO_HOME` and was left unchanged.

#### F2 proof commands

All commands used the copied trap wrapper at `isolation/with-trap-home.sh`, with `RISSO_HOME` set to `isolation/trap-home` containing `MARKER`.

- Before, `cargo test -p orca-agent --test history_contract session_archive_and_delete_update_the_durable_catalog -j 8 -- --exact --nocapture` exited 101. The helper looked in the temporary home while the trap gained `sessions-index.sqlite3`. After the fix, the same command exited 0 and the trap listing remained `MARKER`. Logs are `isolation/f2-before-history.log` and `isolation/f2-after-history.log`.
- Before, `cargo test -p orca-runtime --test acp_agent acp_initialize_returns_exact_session_and_mcp_capabilities -j 8 -- --exact --nocapture` exited 0 but wrote `agent-events.jsonl` into the trap. After the fix it exited 0 with `MARKER` only. Logs are `isolation/f2-before-acp.log` and `isolation/f2-after-acp.log`.
- Before, `cargo test -p orca-tui --lib action_dispatcher::tests::full_event_mailbox_retains_dispatcher_outcome_until_drain -j 8 -- --exact --nocapture` exited 0 and populated the trap with runtime state. After the fix it exited 0 with `MARKER` only. Logs are `isolation/f2-before-tui.log` and `isolation/f2-after-tui.log`.
- Before, `cargo test -p orca-runtime --test runtime_surface_domain goal_create_is_durable_before_the_facade_replies_and_restores_into_snapshot -j 8 -- --exact --nocapture` exited 0 and populated the trap with goals, sessions, and task state. After the fix it exited 0 with `MARKER` only. Logs are `isolation/f2-before-domain.log` and `isolation/f2-after-domain.log`.
- `cargo test -p orca-core --lib config::file::tests::effective_config_applies_file_environment_and_cli_in_order -j 8 -- --exact --nocapture` exited 0 before the fix and left the trap unchanged because the test passes an explicit config path. It is covered by the same guard and is listed as a no-leak guard case in `isolation/f2-before-config.log`.

### Fix-round commits and tested tree

- `1b66cef7` — `test: close missed Python child-home isolation`. This commit contains only the five Python fixture environment-map changes.
- `5da9c7b8` — `test: keep RISSO_HOME out of in-process test guards`. This commit contains the shared RISSO guard and all in-process guard wiring.
- The final suite ran after both commits. `isolation/full-suite-fix1.log` starts with `HEAD=5da9c7b8`, so the tested tree is the committed fix tree. The report append in this section remains intentionally uncommitted.

### Fix-round verification

- `python3 -m py_compile` on the five changed Python files exited 0. Output is `isolation/py-fix1.log`.
- `/bin/bash /Users/qingyun/Library/Caches/risso-verify/full-suite.sh` ran on `HEAD=5da9c7b8` and exited 100 after 537.481 seconds. Summary was 8,902 tests, 8,901 passed, 131 skipped, 1 failed, 2 slow, and 2 leaky.
- The only failure was the known load-sensitive `orca-agent::tui_pty_contract::tui_review_o_opens_the_editor_and_returns`. Its first isolated retry passed. Log is `isolation/fix1-tui-retry-1.log`.
- Slow tests were `orca-agent::subagent_recovery_contract::custom_agent_exec_continue_recovers_original_owner_and_rejects_other_sessions` and `orca-agent::subagent_recovery_contract::detached_custom_agent_recovers_across_modes_and_rejects_other_sessions`.
- Leaky tests were `orca-tui ui::tests::scrolling_back_to_bottom_mid_stream_re_arms_follow` and `orca-windows-runner::bin/risso-windows-runner tests::bounded_frame_rejects_oversized_input_before_buffering_more`.
- `cargo clippy --workspace --all-targets --locked -j 8` exited 0. The new `TestRissoHomeGuard::new` has a `new_without_default` suggestion at `crates/orca-core/src/home.rs:140`; other warnings in touched files were existing warnings in `config/file.rs`, `summary_cache.rs`, `history.rs`, `runtime_host.rs`, and `runtime_surface_host.rs`. Full output is `isolation/clippy-fix1.log`.
- `cargo fmt --all -- --check` exited 0.

## Fix round 2

### N1 guard-order fix

`EffectiveConfigEnvGuard` and `ProcessEnvGuard` now declare `_risso_home` before `_lock`, with comments explaining that fields drop in declaration order and RISSO must be restored before releasing the mutex.

The complete order audit for round-1 guards is below.

- `crates/orca-core/src/config/file.rs::EffectiveConfigEnvGuard` — `_risso_home`, then `_lock`.
- `crates/orca-tui/src/lib.rs::ProcessEnvGuard` — `_risso_home`, then `_lock`. `OrcaHomeGuard` owns this composite guard.
- `tests/history_contract.rs::ProcessOrcaHomeGuard` — `_risso_home`, then `_lock`.
- `tests/thread_store_contract.rs::ProcessOrcaHomeGuard` — `_risso_home`, then `_lock`.
- `tests/server_runtime_contract.rs::ProcessOrcaHomeGuard` — `_risso_home`, then `_lock`.
- `tests/session_server_contract.rs::ProcessOrcaHomeGuard` — `_risso_home`, then `_lock`.
- `tests/shell_session_contract.rs::WindowsSandboxTestHome` — `_risso_home` is declared before `_lock`.
- `crates/orca-runtime/tests/acp_agent.rs::OrcaHomeGuard` — `_risso_home` is declared before `_lock`.
- `crates/orca-runtime/tests/runtime_surface_domain.rs::OrcaHomeGuard` — `_risso_home` is declared before `_lock`.
- `crates/orca-runtime/tests/runtime_surface_host.rs::OrcaHomeGuard` — `_risso_home` is declared before `_lock`.
- `crates/orca-provider/src/summary_cache.rs::HomeGuard` and `crates/orca-provider/examples/compaction_realapi.rs::IsolatedCache` have no mutex field, so no lock-order hazard applies.
- `crates/orca-runtime/src/history.rs::isolated_test_orca_home()` and `crates/orca-runtime/tests/runtime_host.rs::isolated_orca_home()` use process-lifetime guards with no mutex field.
- `orca_core::home::HomeScope` predates round 1 and restores both environment variables explicitly inside `Drop::drop` while its lock is held.

### N2 clippy fix

`TestRissoHomeGuard::new()` was renamed to `TestRissoHomeGuard::clear()` at every caller. This removes the `clippy::new_without_default` warning without introducing a side-effecting `Default` implementation.

### Fix-round commands and trimmed output

- `cargo test -p orca-core --lib config::file -j 8` exited 0 with 89 passed and 424 filtered out. Log `isolation/fix2-orca-core-config.log`.
- `cargo test -p orca-tui --lib action_dispatcher -j 8 -- --test-threads=1` exited 0 with 27 passed. Log `isolation/fix2-tui-action.log`.
- The TUI trap proof command `cargo test -p orca-tui --lib action_dispatcher::tests::full_event_mailbox_retains_dispatcher_outcome_until_drain -j 8 -- --exact --nocapture` exited 0. The trap listing after the run was only `isolation/trap-home/MARKER`. Log `isolation/fix2-tui-trap.log`.
- `cargo test -p orca-provider --lib -j 8` exited 0 with 336 passed. Log `isolation/fix2-orca-provider.log`.
- `cargo test -p orca-runtime --lib history:: -j 8` exited 0 with 22 passed. Log `isolation/fix2-runtime-history.log`.
- Focused root-package caller tests all exited 0: `history_contract::session_archive_and_delete_update_the_durable_catalog`, `thread_store_contract::session_store_thread_store_appends_live_thread_items`, `server_runtime_contract::server_thread_owns_live_session_projection_and_turns`, `session_server_contract::server_mode_clean_eof_waits_for_slow_stateless_submit_terminal`, and `exec_tool_requested_contract::server_deepseek_requested_events_report_canonical_action_and_target`. Logs are `isolation/fix2-agent-history.log`, `fix2-agent-thread-store.log`, `fix2-agent-server-runtime.log`, `fix2-agent-session-server.log`, and `fix2-agent-exec-tool.log`.
- `cargo test -p orca-runtime --tests -j 8` exited 101 with seven unrelated existing runtime/workflow failures: `goal_actor::tests::goal_actor_request_times_out_with_typed_error`, `workflow::command::tests::workflow_restart_worker_reuses_legacy_cache_and_task_lists_in_a_mixed_workspace`, `workflow::host::tests::workflow_task_list_call_completes_with_an_agent_backlog`, `workflow::host::tests::workflow_task_list_call_waits_for_the_reply_file`, `workflow::host::tests::workflow_task_list_reports_oversized_requests_to_the_script`, `workflow::runner::tests::workflow_checkpointed_retry_keeps_its_claim`, and `workflow::runner::tests::workflow_resume_releases_dead_claims_and_reruns_mutating_calls`. Log `isolation/fix2-orca-runtime-tests.log`.
- `cargo clippy --workspace --all-targets --locked -j 8` exited 0. A warning-pair comparison against `isolation/clippy.log` at `c6357968` found 357 warning pairs before and after, with zero added or removed pairs by kind, message, and file. In particular, no warning was added in a touched file. Log `isolation/clippy-fix2.log`.
- `cargo fmt --all -- --check` exited 0.
- `036f4a04` — `test: restore RISSO_HOME before releasing the env lock` contains the N1 guard-order and composite-guard changes.
- `c0135828` — `test: avoid clippy warnings from the RISSO guard` contains the N2 constructor rename and caller updates.
- This report append remains intentionally uncommitted.

## Fix round 3

`lock_effective_config_env()` acquires `EFFECTIVE_CONFIG_ENV_LOCK` in a local binding, clears `RISSO_HOME` in a second binding, then constructs `EffectiveConfigEnvGuard`. Its fields still drop in declaration order, so `RISSO_HOME` is restored before the lock is released. The constructor comment records both requirements.

### Guard acquisition and restoration order

| Guard or caller | Acquisition and clear order | Restoration and release order |
| --- | --- | --- |
| `orca-core/config/file.rs` `EffectiveConfigEnvGuard` | Acquire the shared home environment lock, then call `clear()` | `_risso_home` drops before `_lock` |
| `orca-tui/lib.rs` `ProcessEnvGuard` | Acquire `PROCESS_ENV_LOCK`, then call `clear()` | `_risso_home` drops before `_lock` |
| `orca-tui/lib.rs` `OrcaHomeGuard` | Call `lock_process_env()` before setting `ORCA_HOME` | Restore `ORCA_HOME` in `Drop`, then the nested `ProcessEnvGuard` restores `RISSO_HOME` and unlocks |
| `tests/history_contract.rs` `ProcessOrcaHomeGuard` | Acquire `ORCA_HOME_LOCK`, then call `clear()` | `_risso_home` drops before `_lock` |
| `tests/thread_store_contract.rs` `ProcessOrcaHomeGuard` | Acquire `ENV_LOCK`, then call `clear()` | `_risso_home` drops before `_lock` |
| `tests/server_runtime_contract.rs` `ProcessOrcaHomeGuard` | Acquire `ENV_LOCK`, then call `clear()` | `_risso_home` drops before `_lock` |
| `tests/session_server_contract.rs` `ProcessOrcaHomeGuard` | Acquire the mutex through `lock_env()`, then call `clear()` | `_risso_home` drops before `_lock` |
| `tests/shell_session_contract.rs` `WindowsSandboxTestHome` | Acquire `ORCA_HOME_TEST_LOCK`, create the temp directory, then call `clear()` | Restore `ORCA_HOME` in `Drop`, then restore `RISSO_HOME` before dropping `_lock` |
| `orca-runtime/tests/acp_agent.rs` `OrcaHomeGuard` | Acquire `ORCA_HOME_TEST_LOCK`, create the temp directory, then call `clear()` | Restore `ORCA_HOME` in `Drop`, then restore `RISSO_HOME` before dropping `_lock` |
| `orca-runtime/tests/runtime_surface_domain.rs` `OrcaHomeGuard` | Acquire `ORCA_HOME_TEST_LOCK`, then call `clear()` | Restore `ORCA_HOME` in `Drop`, then restore `RISSO_HOME` before dropping `_lock` |
| `orca-runtime/tests/runtime_surface_host.rs` `OrcaHomeGuard` | Acquire `ORCA_HOME_TEST_LOCK` in `at()`, then call `clear()` | Restore `ORCA_HOME` in `Drop`, then restore `RISSO_HOME` before dropping `_lock` |
| `orca-provider/summary_cache.rs` `HomeGuard` | Both callers acquire `ENV_LOCK` before `HomeGuard::set()` calls `clear()` | The local home guard restores both variables before the earlier lock binding drops |
| `orca-provider/examples/compaction_realapi.rs` `IsolatedCache` | Calls `clear()` before starting provider workers, with no environment mutex | Restores `ORCA_HOME` in `Drop`, then `RISSO_HOME` through the field |
| `tests/exec_tool_requested_contract.rs` in-process server fixture | Local `clear()` before setting `ORCA_HOME`, with no environment mutex | Explicitly restores `ORCA_HOME` after runtime shutdown. The local guard restores `RISSO_HOME` on scope exit |
| `orca-runtime/tests/runtime_surface_host.rs` `typed_workflow_crash_fixture` | Local `clear()` in a dedicated fixture process, with no environment mutex | When the scope exits normally the local guard restores `RISSO_HOME`. The crash path ends the process |
| `orca-runtime/src/history.rs` `isolated_test_orca_home()` | `OnceLock::get_or_init` serializes the one-time call to `clear()` | Static guard lasts for the process |
| `orca-runtime/tests/runtime_host.rs` `isolated_orca_home()` | `OnceLock::get_or_init` serializes the one-time call to `clear()` | Static guard lasts for the process |
| `orca-core/home.rs` `HomeScope` | Acquires `ENV_LOCK` before saving and clearing `RISSO_HOME` | Restores both variables in `Drop::drop` while the lock is held |

`TestRissoHomeGuard::clear()` itself has no mutex. The table covers all 16 calls or function references to it, the wrapping TUI guard, and the existing `HomeScope` for comparison.

### Verification

Logs are under `/Users/qingyun/Library/Caches/risso-verify/isolation/fix3.FkFQ70/`. The 1-minute load was below 12 at each Cargo invocation. The build checks showed at least 111 GiB free.

- `cargo fmt --all` exited 0 through `with-test-home.sh`.
- The copied reviewer `with-trap.sh` ran `cargo test -p orca-core --lib config::file -j 8` 20 times. Every run reported `89 passed; 0 failed`, and the loop reported `runs=20 failed=0`. The listing before and after was `.` and `./MARKER` only. See `repeat.log` and `config-1.log` through `config-20.log`.
- `cargo test -p orca-runtime -j 8 --test acp_agent --test runtime_host --test runtime_surface_domain --test runtime_surface_host` exited 0 through `with-test-home.sh`. See `runtime-integration.log`.

  | Test binary | Passed | Failed | Time |
  | --- | ---: | ---: | ---: |
  | `acp_agent` | 24 | 0 | 6.19 s |
  | `runtime_host` | 143 | 0 | 242.82 s |
  | `runtime_surface_domain` | 6 | 0 | 2.87 s |
  | `runtime_surface_host` | 25 | 0 | 6.61 s |

- `cargo clippy -p orca-core --all-targets --locked -j 8` exited 0 through `with-test-home.sh`. Compared with `isolation/clippy.log` by lint kind, diagnostic message, and file, `config/file.rs` had the same six diagnostics in both logs. There were four `collapsible_if`, one `err_expect`, and one `needless_borrows_for_generic_args`. The comparison reported `baseline=6 current=6 added=0 removed=0`. See `clippy.log` and `clippy-comparison.log` within the round-3 log directory.
- `cargo fmt --all -- --check` exited 0 through `with-test-home.sh` with empty output. See `fmt-check.log`.

Commit `a66d2167` (`test: take the config env lock before clearing RISSO_HOME`) changes only `crates/orca-core/src/config/file.rs`. This report append is uncommitted.
