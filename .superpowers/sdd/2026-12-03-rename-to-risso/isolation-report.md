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

- `test: keep an exported RISSO_HOME away from isolated test homes`
- `test: keep inherited launch markers away from spawned binaries`
