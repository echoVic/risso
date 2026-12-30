# List B disposition of old tests

At `c2f615dd4` on 2026-12-28, the source scan counted test functions before platform filtering. It covers every test in the 48 files represented by the 652 provisional rows, plus `orca-tools/src/lib.rs` and `update_plan.rs` for decision 14. The shell inventory has 19 resolution tests and three command tests, including the Windows-only cmd.exe quoting test. Of the eleven Windows-only tests missing from the macOS listing, five are unit tests (three resolution, one quoting and one archive-lock test), three belong to permissions and safety, and three belong to stopping (including `drop_process_tree_fixture_accepts_available_native_windows_shells`).

The release supplement counts only tests added in other Rust files by the main-line changes from `3ab8ddd65` through `8eb119123`. The security tests cover protected folders, repository trust, worktrees, workspace identity, links and credentials. Block names follow the design before renumbering. The 93 `run_script` rows belong to its future list. The 15 update_plan and two ask_user_question decisions go to the TUI and protocols respectively.

Each row gives the owning block, the retained unit subject, or the primary replacement in [the case list](../../../testing/cases/03-commands-web.md). `X` covers implementation details and the three prompt wording checks in decision 13. The shared cases take the six tests from decision 10. CMD-E-025 exercises the persisted command archive through a symlinked home. The parallel fetch and marker rules stay with permissions and safety.

## Totals

| Scope | Delete | Keep | Other | Total |
|---|---:|---:|---:|---:|
| Provisional rows after review | 154 | 162 | 336 | 652 |
| Remaining tests in the same scan | 0 | 15 | 742 | 757 |
| Release supplement | 0 | 0 | 114 | 114 |
| All rows | 154 | 177 | 1192 | 1523 |

129 deletions have an E2E or interface case ID, two cite surviving tests directly and 23 have `X`. The unit rows include ten regression tests added while implementing list B and six restored after review.

## Changes to provisional deletions

CMD-E-015 now uses `--save-history` to exercise the persistent registry. On 2026-12-29 it caught [cmd-26](../../../testing/cases/03-commands-web.break-it.md) on `5795c1e08` when the service stopped ticking after exec exited. It replaces the disk refresh test.

- **keep: CMD-U-002 (output, cursors and task archives)** — The terminal service reads by task ID after session expiry and replays explicit pages across a restart. The output store reopens 9 MiB of live output and chooses between two archive roots with the same session ID. CMD-I-006 reads from one live service. This covers `persistent_shell_archives_large_live_output_and_reopens_after_completion`, `shell_task_registry_override_owns_archive_even_with_same_session_id`, `archived_output_is_readable_by_task_id_after_the_session_expires`, `explicit_pages_replay_after_eof_and_service_restart`.
- **keep: CMD-U-003 (completion notice ordering and failures)** — These tests place an exit just before a tool boundary, stop an already finished command before its notice arrives, or read a cursor before the turn commits. CMD-E-014 exercises ordinary delivery and suppression. This covers `stopping_an_already_finished_command_withdraws_its_notice`, `a_command_that_exited_before_the_boundary_is_delivered_there`, `reading_at_an_explicit_cursor_leaves_the_notice_for_the_commit`.
- **keep: CMD-U-004 (shell selection and process I/O)** — The children call `setsid()`. The streaming and process readers handle an escaped holder, including a continuous writer. CMD-E-007 uses a child in the original process group. Two helper tests run as those children. This covers `escaped_session_descendant_cannot_deadlock_stream_shutdown`, `escaped_stream_pipe_holder_helper`, `escaped_descendant_writing_to_the_pipe_cannot_outlive_the_drain_timeout`, `escaped_pipe_holder_helper`, `escaped_session_descendant_cannot_extend_wait_past_deadline`.
- **keep: CMD-U-008 (spill previews and storage failures)** — Redaction itself moves the result below the save threshold. CMD-I-017 tests exact token counts and CMD-E-023 reads a result still large enough to spill. This covers `a_redacted_result_that_fits_stays_inline`.
- **other: stopping** — The open-stdin probe exercises the shared host fixture used by the surviving cancellation tests. This covers `host_bash_fixture_does_not_inherit_open_stdin`.
- **other: protocols** — The initial PTY size is configurable through the shell session API. CMD-E-011 checks terminal input and line editing with the model’s fixed dimensions. This covers `shell_session_pty_starts_with_configured_window_size`.

## Additional coverage retained after review

- **CMD-U-002** checks that the background list excludes commands that finished during their call, keeps stopped entries and reports their status. It also checks that a workspace service survives shutdown on Windows, where CMD-E-015 does not run.
- **CMD-U-005** checks that an unreadable page comes back with the reason the DeepSeek retry failed.
- **CMD-U-006** checks that blank Fetch content fails, OCR pages follow index order, a `length` finish marks the page incomplete, and the document text identifies empty and cut-short pages.
- **Permissions and safety** owns the MCP spill test that checks Unix file mode `0o600`.
- **Stopping** owns the Windows test that runs the four terminal drawer fixtures directly under `cmd.exe`.

## Per-file totals

| File | Delete | Keep | Other | Total |
|---|---:|---:|---:|---:|
| `crates/orca-core/src/config/file.rs` | 0 | 1 | 96 | 97 |
| `crates/orca-core/src/tool_types.rs` | 0 | 0 | 17 | 17 |
| `crates/orca-platform/src/shell/command.rs` | 0 | 3 | 0 | 3 |
| `crates/orca-platform/src/shell/resolve.rs` | 0 | 19 | 0 | 19 |
| `crates/orca-runtime/src/agent_common.rs` | 2 | 0 | 12 | 14 |
| `crates/orca-runtime/src/controller_tests.rs` | 4 | 9 | 117 | 130 |
| `crates/orca-runtime/src/runtime_actor/thread_actor_shell_tasks.rs` | 0 | 1 | 0 | 1 |
| `crates/orca-runtime/src/runtime_normal_tool.rs` | 13 | 0 | 11 | 24 |
| `crates/orca-runtime/src/runtime_tool_call.rs` | 0 | 1 | 16 | 17 |
| `crates/orca-runtime/src/script/calls.rs` | 0 | 0 | 27 | 27 |
| `crates/orca-runtime/src/script/engine.rs` | 0 | 0 | 4 | 4 |
| `crates/orca-runtime/src/script/mod.rs` | 0 | 0 | 8 | 8 |
| `crates/orca-runtime/src/shell_session.rs` | 2 | 4 | 6 | 12 |
| `crates/orca-runtime/src/system_prompt.rs` | 3 | 0 | 16 | 19 |
| `crates/orca-runtime/src/task_output.rs` | 0 | 5 | 0 | 5 |
| `crates/orca-runtime/src/task_output/owner_tests.rs` | 0 | 6 | 0 | 6 |
| `crates/orca-runtime/src/task_output/persistence.rs` | 1 | 14 | 1 | 16 |
| `crates/orca-runtime/src/task_owner.rs` | 0 | 1 | 0 | 1 |
| `crates/orca-runtime/src/task_view.rs` | 2 | 1 | 10 | 13 |
| `crates/orca-runtime/src/tasks_tests.rs` | 7 | 1 | 133 | 141 |
| `crates/orca-runtime/src/terminal_service.rs` | 23 | 30 | 11 | 64 |
| `crates/orca-runtime/src/tool_invocation.rs` | 0 | 0 | 42 | 42 |
| `crates/orca-runtime/src/tool_router.rs` | 1 | 3 | 19 | 23 |
| `crates/orca-runtime/src/tool_turn_tests.rs` | 1 | 0 | 52 | 53 |
| `crates/orca-runtime/tests/runtime_contracts/shell_session_credentials.rs` | 1 | 0 | 0 | 1 |
| `crates/orca-runtime/tests/runtime_contracts/task_registry_owner.rs` | 0 | 2 | 3 | 5 |
| `crates/orca-runtime/tests/runtime_host.rs` | 1 | 0 | 169 | 170 |
| `crates/orca-runtime/tests/task_output_store.rs` | 6 | 9 | 0 | 15 |
| `crates/orca-tools/src/bash.rs` | 6 | 4 | 9 | 19 |
| `crates/orca-tools/src/deepseek_web.rs` | 9 | 8 | 4 | 21 |
| `crates/orca-tools/src/external_source.rs` | 3 | 0 | 2 | 5 |
| `crates/orca-tools/src/lib.rs` | 0 | 0 | 49 | 49 |
| `crates/orca-tools/src/ocr_disk_cache.rs` | 0 | 8 | 0 | 8 |
| `crates/orca-tools/src/process.rs` | 1 | 6 | 9 | 16 |
| `crates/orca-tools/src/read_document.rs` | 9 | 8 | 7 | 24 |
| `crates/orca-tools/src/registry_tests.rs` | 8 | 1 | 44 | 53 |
| `crates/orca-tools/src/schema.rs` | 1 | 0 | 7 | 8 |
| `crates/orca-tools/src/spill.rs` | 1 | 1 | 1 | 3 |
| `crates/orca-tools/src/update_plan.rs` | 0 | 0 | 13 | 13 |
| `crates/orca-tools/src/web_fetch.rs` | 13 | 15 | 5 | 33 |
| `crates/orca-tools/src/web_search.rs` | 12 | 15 | 5 | 32 |
| `tests/cli_contracts/acp_daemon.rs` | 0 | 0 | 9 | 9 |
| `tests/cli_contracts/exec_jsonl.rs` | 0 | 0 | 24 | 24 |
| `tests/cli_contracts/exec_tool_requested_contract.rs` | 0 | 0 | 1 | 1 |
| `tests/cli_contracts/provider_contract.rs` | 0 | 0 | 1 | 1 |
| `tests/cli_contracts/signal_contract.rs` | 0 | 0 | 6 | 6 |
| `tests/runtime_contracts/runtime_lifecycle_contract.rs` | 14 | 1 | 41 | 56 |
| `tests/runtime_contracts/shell_session_contract.rs` | 7 | 0 | 5 | 12 |
| `tests/runtime_contracts/tool_contract.rs` | 3 | 0 | 14 | 17 |
| `tests/workflow_contracts/script_engine_contract.rs` | 0 | 0 | 52 | 52 |
| **Full files** | 154 | 177 | 1078 | 1409 |
| `crates/orca-mcp/src/http.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-mcp/src/oauth.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/child_agent_tests.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/command/config.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/command/launch.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/git_status_tool.rs` | 0 | 0 | 10 | 10 |
| `crates/orca-runtime/src/irreversible_command.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/runtime_host_tests.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/runtime_readonly_tool_turn.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/server/command_exec_sandbox.rs` | 0 | 0 | 5 | 5 |
| `crates/orca-runtime/src/subagent_async_worker.rs` | 0 | 0 | 2 | 2 |
| `crates/orca-runtime/src/tool_execution.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/worktree.rs` | 0 | 0 | 15 | 15 |
| `crates/orca-tools/src/edit.rs` | 0 | 0 | 8 | 8 |
| `crates/orca-tools/src/git.rs` | 0 | 0 | 4 | 4 |
| `crates/orca-tools/src/git_guard.rs` | 0 | 0 | 25 | 25 |
| `crates/orca-tools/src/protected_metadata.rs` | 0 | 0 | 14 | 14 |
| `crates/orca-tools/src/sandbox/mod.rs` | 0 | 0 | 2 | 2 |
| `crates/orca-tools/src/sandbox/seatbelt.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-tools/src/write_file.rs` | 0 | 0 | 16 | 16 |
| `crates/orca-tui/src/git_command.rs` | 0 | 0 | 3 | 3 |
| **Release additions only** | 0 | 0 | 114 | 114 |

## Full files

### `crates/orca-core/src/config/file.rs`

| Test | Disposition |
|---|---|
| `effective_config_env_lock_recovers_from_poison` | other: final sweep |
| `computer_use_foreground_fallback_defaults_on_and_reads_from_the_file` | other: computer use |
| `rewind_defaults_on_and_reads_from_the_file` | other: conversations on disk |
| `project_config_prefers_risso_with_orca_fallback` | other: final sweep |
| `a_project_config_cannot_turn_off_the_foreground_fallback` | other: computer use |
| `computer_use_foreground_config_never_persists_interactive` | other: computer use |
| `effective_config_applies_file_environment_and_cli_in_order` | other: final sweep |
| `risso_env_overrides_win_over_orca_and_deepseek` | other: final sweep |
| `empty_risso_api_key_still_wins_over_orca_and_deepseek` | other: permissions and safety |
| `effective_config_rejects_invalid_environment_mode` | other: permissions and safety |
| `environment_base_url_is_trimmed_and_empty_means_default` | other: final sweep |
| `checked_api_key_save_returns_only_after_the_file_is_written` | other: permissions and safety |
| `the_saved_api_key_is_readable_by_its_owner_only` | other: permissions and safety |
| `omitted_and_explicit_auto_theme_parse_as_auto` | other: TUI |
| `parse_full_config` | other: final sweep |
| `parse_budget_section_defaults_to_unlimited` | other: turn |
| `parse_budget_section_carries_explicit_dimensions` | other: turn |
| `parse_permission_rules` | other: permissions and safety |
| `parse_permission_profiles` | other: permissions and safety |
| `parse_permission_profile_filesystem_entries` | other: permissions and safety |
| `parse_permission_profile_trailing_globstar_filesystem_entries_as_subtree_roots` | other: permissions and safety |
| `parse_permission_profile_scoped_filesystem_entries` | other: permissions and safety |
| `parse_permission_profile_filesystem_glob_scan_max_depth` | other: permissions and safety |
| `parse_permission_profile_filesystem_glob_scan_max_depth_alias` | other: permissions and safety |
| `parse_permission_profile_network_enabled` | other: permissions and safety |
| `parse_permission_profile_network_domain_policy` | other: permissions and safety |
| `parse_permission_profile_network_unix_socket_policy` | other: permissions and safety |
| `parse_partial_config` | other: final sweep |
| `parse_empty_config` | other: final sweep |
| `parse_mcp_servers` | other: extensions |
| `parse_hooks` | other: extensions |
| `a_config_in_the_v0_5_7_format_still_parses` | other: final sweep |
| `the_multi_line_strings_of_a_crlf_config_read_with_lf` | other: final sweep |
| `parse_subagent_config` | other: subagents |
| `subagent_limits_use_the_documented_defaults_when_omitted` | other: subagents |
| `subagent_limits_reject_non_positive_values` | other: subagents |
| `max_parallel_is_gone_without_an_alias` | other: subagents |
| `parse_subagent_delegation_policy` | other: subagents |
| `parse_tool_config` | other: files |
| `parse_tool_config_normalizes_output_truncation_limit` | other: files |
| `shell_timeout_secs_is_an_explicit_administrator_cap` | keep: CMD-U-001 (command deadlines) |
| `parse_model_runtime_config` | other: model |
| `parse_per_model_capabilities` | other: model |
| `parse_reasoning_effort_config` | other: model |
| `parse_low_reasoning_effort_config` | other: model |
| `env_reasoning_effort_overrides_file_config` | other: model |
| `parse_workflow_config` | other: workflows, Goal and schedules |
| `parse_workflow_team_policies` | other: workflows, Goal and schedules |
| `parse_workflow_enable_disable_aliases` | other: workflows, Goal and schedules |
| `parse_top_level_workflow_legacy_aliases` | other: workflows, Goal and schedules |
| `nested_workflow_values_override_top_level_legacy_aliases_in_same_file` | other: workflows, Goal and schedules |
| `parse_workflow_config_clamps_numeric_values_to_runtime_caps` | other: workflows, Goal and schedules |
| `parse_experience_config` | other: memory |
| `auto_memory_defaults_to_enabled` | other: memory |
| `agent_memory_defaults_to_enabled` | other: memory |
| `agent_memory_can_be_disabled_independently` | other: memory |
| `trusted_project_can_disable_agent_memory` | other: memory |
| `vim_insert_escape_defaults_to_none_and_parses_valid_sequence` | other: TUI |
| `vim_insert_escape_rejects_invalid_effective_value` | other: TUI |
| `invalid_layered_vim_insert_escape_uses_existing_default_fallback` | other: TUI |
| `terminal_notifications_default_on_and_parse_explicit_values` | other: TUI |
| `load_nonexistent_returns_default` | other: final sweep |
| `load_invalid_toml_returns_default` | other: final sweep |
| `load_auth_key_from_json` | other: final sweep |
| `load_auth_key_missing_file` | other: final sweep |
| `layered_config_broken_project_models_preserves_user_config` | other: final sweep |
| `layered_config_broken_project_theme_preserves_user_config` | other: final sweep |
| `layered_config_invalid_user_still_falls_back_to_defaults` | other: final sweep |
| `layered_config_merges_user_and_project_with_project_security_deny_list` | other: permissions and safety |
| `script_tool_is_off_with_its_documented_limits_by_default` | other: run_script |
| `tools_script_table_is_read_from_the_config_file` | other: final sweep |
| `a_scripts_memory_limit_is_read_from_the_config_file` | other: final sweep |
| `a_scripts_memory_limit_is_never_under_the_least_the_engine_needs` | other: final sweep |
| `tools_deepseek_web_defaults_on_and_parses_off` | other: files |
| `trusted_project_config_cannot_change_execution_capabilities` | other: permissions and safety |
| `layered_config_ignores_untrusted_project_config` | other: permissions and safety |
| `env_and_cli_layers_override_files_in_priority_order` | other: final sweep |
| `layered_config_concatenates_permission_rules_from_both_layers` | other: permissions and safety |
| `layered_config_applies_top_level_workflow_legacy_aliases_with_project_precedence` | other: workflows, Goal and schedules |
| `persist_user_model_settings_writes_values_preserving_other_keys` | other: model |
| `persist_user_model_settings_preserves_comments_and_formatting` | other: model |
| `persist_user_model_settings_creates_config_when_missing` | other: model |
| `a_config_that_does_not_load_is_reported_without_its_values` | other: permissions and safety |
| `a_config_with_a_syntax_error_is_reported_by_line_and_never_quoted` | other: permissions and safety |
| `a_crlf_config_with_a_syntax_error_is_reported_at_the_same_line_and_column` | other: final sweep |
| `a_config_that_is_not_utf8_is_reported_and_never_quoted` | other: permissions and safety |
| `persist_user_model_settings_rejects_unparseable_existing_config` | other: model |
| `persist_user_model_settings_leaves_fields_untouched_when_none` | other: model |
| `persist_user_model_settings_does_not_create_a_missing_file_for_noop` | other: model |
| `model_pricing_overrides_parse_and_reject_invalid_prices` | other: usage and cost |
| `model_context_window_and_max_output_tokens_parse_per_model` | other: model |
| `model_context_window_and_max_output_tokens_reject_unusable_values` | other: model |
| `project_layer_keeps_model_context_settings` | other: model |
| `pricing_refresh_defaults_on_and_can_be_disabled` | other: usage and cost |
| `project_layer_drops_array_models_and_keeps_table_keys` | other: model |
| `project_layer_drops_pricing_settings` | other: usage and cost |
| `project_pricing_only_alias_does_not_conflict_with_user_prices` | other: usage and cost |

### `crates/orca-core/src/tool_types.rs`

| Test | Disposition |
|---|---|
| `an_error_note_is_appended_only_to_failed_results` | other: turn |
| `service_usage_never_enters_a_transcript` | other: usage and cost |
| `computer_actions_have_a_builtin_name_and_take_capability_precedence` | other: computer use |
| `tool_name_round_trips_plain_names` | other: files |
| `history_search_is_a_read_only_builtin_name` | other: memory |
| `file_change_preview_is_internal_and_not_serialized` | other: files |
| `a_tool_result_without_images_serializes_as_before` | other: protocols |
| `tool_name_preserves_mcp_namespace` | other: extensions |
| `tool_name_helpers_support_non_legacy_namespaced_tools` | other: extensions |
| `capability_set_derives_action_kind` | other: permissions and safety |
| `empty_capability_set_is_not_read_only` | other: permissions and safety |
| `completed_result_kinds_remain_completed_status` | other: files |
| `tool_terminal_constructors_distinguish_cancelled_and_indeterminate` | other: files |
| `tool_terminal_metadata_serializes_with_stable_snake_case_names` | other: files |
| `completed_kind_rejects_non_completion_kinds` | other: files |
| `truncation_policy_bytes_keeps_existing_middle_compaction_marker` | other: files |
| `truncation_policy_tokens_reports_original_size_and_line_count` | other: files |

### `crates/orca-platform/src/shell/command.rs`

| Test | Disposition |
|---|---|
| `a_cmd_script_is_the_argument_after_s_and_c` | keep: CMD-U-004 (shell selection and process I/O) |
| `other_command_lines_are_not_cmd_scripts` | keep: CMD-U-004 (shell selection and process I/O) |
| `a_cmd_script_runs_with_its_own_quotes` | keep: CMD-U-004 (shell selection and process I/O) |

### `crates/orca-platform/src/shell/resolve.rs`

| Test | Disposition |
|---|---|
| `symlinked_shell_keeps_its_invoked_name` | keep: CMD-U-004 (shell selection and process I/O) |
| `workspace_executable_is_not_resolved_even_when_the_process_cwd_differs` | keep: CMD-U-004 (shell selection and process I/O) |
| `shell_lookup_rejects_current_directory_and_descendants` | keep: CMD-U-004 (shell selection and process I/O) |
| `bare_windows_launcher_can_be_resolved_without_touching_absolute_paths` | keep: CMD-U-004 (shell selection and process I/O) |
| `native_shell_fallbacks_use_standard_windows_install_roots` | keep: CMD-U-004 (shell selection and process I/O) |
| `bare_program_resolves_to_an_absolute_path_for_cleared_child_environments` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_dotted_name_tries_pathext` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_skips_shell_associations` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_bare_name_prefers_launchable_suffixes_and_keeps_path_guards` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_falls_back_to_an_extensionless_file` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_falls_back_to_a_name_with_another_suffix` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_prefers_a_later_executable_to_an_early_extensionless_file` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_misses_when_only_as_written_match_is_a_script` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_skips_an_early_as_written_script_for_a_later_pe` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_skips_as_written_files_shorter_than_a_header` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_guards_a_later_as_written_pe_after_a_script` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_keeps_an_as_written_file_that_cannot_be_read` | keep: CMD-U-004 (shell selection and process I/O) |
| `windows_path_guards_the_as_written_fallback` | keep: CMD-U-004 (shell selection and process I/O) |
| `path_lookup_requires_an_executable_risso` | keep: CMD-U-004 (shell selection and process I/O) |

### `crates/orca-runtime/src/agent_common.rs`

| Test | Disposition |
|---|---|
| `only_the_span_from_outside_is_marked` | other: permissions and safety |
| `spill_like_tool_text_keeps_the_truncation_notice` | delete: CMD-E-022 |
| `a_spilled_result_ends_with_the_file_notice` | delete: CMD-E-022 |
| `external_text_is_marked_and_risso_framing_stays_outside_the_marker` | other: permissions and safety |
| `computer_actions_require_approval` | other: permissions and safety |
| `plan_mode_requires_one_complete_proposed_plan_and_no_execution_prompt` | other: permissions and safety |
| `explorer_prompt_does_not_advertise_forbidden_shell_tool` | other: subagents |
| `adaptive_guidance_sizes_children_without_treating_capacity_as_a_target` | other: subagents |
| `delegation_guidance_allows_ending_a_reply_while_subagents_run` | other: subagents |
| `read_only_child_contract_has_a_convergence_budget` | other: subagents |
| `mode_context_combines_plan_and_shell_unavailability` | other: permissions and safety |
| `goal_mode_instructions_name_objective_and_update_tool` | other: workflows, Goal and schedules |
| `goal_mode_instructions_require_evidence_audit_before_completion` | other: workflows, Goal and schedules |
| `goal_mode_instructions_soft_land_when_token_budget_is_nearly_exhausted` | other: workflows, Goal and schedules |

### `crates/orca-runtime/src/controller_tests.rs`

| Test | Disposition |
|---|---|
| `child_write_survives_resumed_generations_in_the_same_turn` | other: turn |
| `writes_applied_requires_a_successful_matching_file_tool_result` | other: turn |
| `the_skill_catalog_lists_each_skill_sorted` | other: extensions |
| `skill_descriptions_are_rendered_as_data` | other: extensions |
| `the_catalog_is_capped_with_a_count_of_the_rest` | other: extensions |
| `a_mentioned_skill_body_survives_the_next_prompt` | other: extensions |
| `a_new_turn_starts_without_the_external_content_the_last_one_read` | other: permissions and safety |
| `a_turn_risso_starts_keeps_what_the_last_one_read` | other: permissions and safety |
| `the_turn_the_terminal_ui_starts_for_a_workflow_result_keeps_what_the_last_one_read` | other: permissions and safety |
| `an_mcp_resource_a_person_mentions_is_read_by_their_turn_and_after_a_reload` | other: extensions |
| `a_skill_invoked_with_an_argument_is_saved_as_risso_wrote_it` | other: extensions |
| `only_what_a_person_typed_invokes_a_skill_not_what_a_mention_pulled_in` | other: permissions and safety |
| `a_skill_named_in_marked_text_is_not_invoked_for_an_agent_either` | other: permissions and safety |
| `a_skill_typed_after_text_that_looks_like_an_attachment_is_invoked` | other: extensions |
| `a_recurring_tasks_notes_neither_switch_off_its_skill_nor_invoke_one` | other: extensions |
| `marked_text_risso_wrote_into_a_prompt_is_counted_where_it_was_written` | other: permissions and safety |
| `context_pinned_after_an_answer_does_not_start_a_turn_after_a_reload` | other: conversations on disk |
| `a_resource_in_a_steer_is_read_by_the_turn_live_and_after_a_reload` | other: extensions |
| `a_steer_after_a_reply_with_no_tool_call_does_not_start_a_turn_after_a_reload` | other: conversations on disk |
| `a_turn_continued_after_a_reload_still_asks_before_it_writes_memory` | other: permissions and safety |
| `a_child_report_delivered_as_a_turn_starts_counts_for_that_turn` | other: permissions and safety |
| `a_report_delivered_as_a_turn_starts_counts_for_that_turn` | other: permissions and safety |
| `an_alarm_set_after_a_read_reaches_its_turn_marked` | other: permissions and safety |
| `a_skill_argument_never_becomes_system_text` | other: permissions and safety |
| `a_revoked_project_skill_is_not_replayed` | other: permissions and safety |
| `resuming_from_an_untrusted_subfolder_omits_project_skill_mentions` | other: permissions and safety |
| `a_skill_body_is_restored_with_the_session` | other: extensions |
| `a_skill_body_is_rewound_with_its_prompt` | other: extensions |
| `saved_rewind_ordinals_count_only_submitted_prompts` | other: conversations on disk |
| `a_long_skill_body_says_where_the_rest_is` | other: extensions |
| `a_server_that_finishes_starting_late_has_its_instructions_in_the_first_request` | other: extensions |
| `a_child_turn_gets_the_mcp_instructions` | other: extensions |
| `the_runtime_warns_with_the_tools_a_request_left_out` | other: extensions |
| `an_eager_server_is_unchanged` | other: extensions |
| `an_on_demand_server_offers_only_load_tools_and_a_catalog` | other: extensions |
| `load_tools_validates_every_name_first` | other: extensions |
| `loaded_tools_appear_in_the_next_request` | other: extensions |
| `loaded_tools_survive_resume` | other: extensions |
| `resume_at_an_earlier_message_drops_later_loads` | other: extensions |
| `a_custom_agent_can_use_an_explicit_mcp_tool_without_its_loader` | other: extensions |
| `subagents_start_with_nothing_loaded` | other: extensions |
| `reconnect_keeps_only_offered_loaded_tools` | other: extensions |
| `a_child_mcp_request_refreshes_after_loading_tools` | other: extensions |
| `a_large_mcp_catalog_explains_how_to_list_omitted_tools` | other: extensions |
| `loaded_tools_respect_the_tool_limit` | other: extensions |
| `completion_history_write_failure_never_advertises_resume` | other: conversations on disk |
| `completion_history_append_failure_retains_recording_intent` | other: conversations on disk |
| `public_session_turns_keep_the_first_advertised_agent_catalog` | other: subagents |
| `exec_jsonl_delta_coalescing_is_explicit_and_preserves_observer_deltas` | other: turn |
| `terminal_completion_is_injected_once_before_the_next_turn` | delete: CMD-E-014 |
| `turn_start_does_not_deliver_while_a_tool_call_is_open` | delete: CMD-E-014 |
| `turn_keeps_notices_pending_when_a_recorded_session_loses_its_writer` | keep: CMD-U-003 (completion notice ordering and failures) |
| `child_results_come_before_shell_completions_at_both_boundaries` | keep: CMD-U-003 (completion notice ordering and failures) |
| `an_in_band_child_cannot_call_alarm_from_the_parent_config` | other: subagents |
| `a_redacted_prompt_is_sent_without_a_saved_cache_digest` | other: permissions and safety |
| `runtime_capture_preserves_tool_groups_and_restores_current_fragments` | other: conversations on disk |
| `a_steer_during_task_wait_is_answered_before_the_child_finishes` | other: subagents |
| `a_steer_during_the_end_of_turn_child_wait_is_answered` | other: subagents |
| `two_steers_during_a_wait_are_answered_in_order` | other: subagents |
| `an_alarm_ends_the_parent_child_wait_after_the_last_answer` | other: workflows, Goal and schedules |
| `an_interrupted_alarm_stays_pending_while_the_parent_waits_for_a_child` | other: workflows, Goal and schedules |
| `an_alarm_at_the_limit_leaves_the_parent_waiting_for_a_child` | other: workflows, Goal and schedules |
| `an_alarm_ends_the_parent_task_wait_before_its_notice_is_delivered` | other: workflows, Goal and schedules |
| `a_steer_outside_a_wait_is_unchanged` | other: subagents |
| `an_ended_reply_receives_each_child_result_as_it_arrives` | other: subagents |
| `a_completion_during_a_turn_reaches_the_next_model_request` | delete: CMD-E-014 |
| `an_alarm_and_shell_completion_follow_the_saved_tool_result_in_one_request` | keep: CMD-U-003 (completion notice ordering and failures) |
| `a_failed_tool_result_commit_keeps_the_notice` | keep: CMD-U-003 (completion notice ordering and failures) |
| `stopping_an_already_finished_command_withdraws_its_notice` | keep: CMD-U-003 (completion notice ordering and failures) |
| `a_completion_during_the_final_answer_does_not_extend_the_turn` | keep: CMD-U-003 (completion notice ordering and failures) |
| `a_completion_during_the_final_answer_with_budget_left_does_not_add_a_request` | keep: CMD-U-003 (completion notice ordering and failures) |
| `two_completions_are_delivered_at_the_next_boundary_in_order` | keep: CMD-U-003 (completion notice ordering and failures) |
| `a_delivered_notice_is_not_repeated_after_resume` | other: conversations on disk |
| `shell_completions_retry_in_order_after_a_transcript_write_failure` | keep: CMD-U-003 (completion notice ordering and failures) |
| `compressed_archive_resumes_through_headless_controller` | other: conversations on disk |
| `headless_controller_propagates_borrowed_writer_failure` | other: turn |
| `headless_controller_hides_unanswerable_questions` | other: protocols |
| `headless_controller_keeps_questions_with_an_input_transport` | other: protocols |
| `headless_run_to_writer_preserves_individual_deltas` | other: turn |
| `headless_controller_emits_one_contiguous_session_lifecycle` | other: turn |
| `the_signal_handler_is_in_effect_once_install_returns` | other: stopping |
| `a_signal_before_attach_stops_the_run_when_it_is_attached` | other: stopping |
| `a_turn_stops_once_whether_the_signal_comes_before_it_starts_or_after` | other: stopping |
| `a_run_signalled_before_its_thread_starts_never_sends_its_prompt` | other: stopping |
| `a_resumed_run_signalled_before_its_turn_continues_its_event_sequence` | other: stopping |
| `a_run_signalled_before_its_turn_says_how_to_continue_its_session` | other: stopping |
| `root_turn_refreshes_plan_mode_context_after_runtime_mode_changes` | other: permissions and safety |
| `a_switch_into_or_out_of_plan_mode_is_noted_where_it_happens` | other: permissions and safety |
| `controller_default_path_persists_redacted_provider_error` | other: permissions and safety |
| `controller_event_factory_path_persists_redacted_provider_error` | other: permissions and safety |
| `hosted_turn_persists_one_user_record_for_one_admitted_prompt` | other: conversations on disk |
| `completed_persistent_root_turn_records_automatic_memory_with_provenance` | other: memory |
| `a_turn_that_read_external_content_records_no_automatic_memory` | other: memory |
| `verification_failed_turn_does_not_record_automatic_memory` | other: memory |
| `history_disabled_turn_neither_recalls_nor_writes_automatic_memory` | other: memory |
| `hosted_turn_does_not_commit_user_prompt_when_history_append_fails` | other: conversations on disk |
| `hosted_goal_tool_rejects_unverified_terminal_update_through_runtime_context` | other: workflows, Goal and schedules |
| `hosted_goal_tool_without_persistent_context_stops_failed_turn` | other: workflows, Goal and schedules |
| `hosted_goal_tool_invalid_update_remains_model_recoverable` | other: workflows, Goal and schedules |
| `hosted_goal_tool_store_failure_stops_failed_turn` | other: workflows, Goal and schedules |
| `thread_turn_request_routes_user_input_handler_through_agent_loop` | other: protocols |
| `thread_turn_request_continuation_does_not_append_user_prompt` | other: conversations on disk |
| `existing_turn_request_does_not_append_user_prompt_again` | other: conversations on disk |
| `workflow_ipc_tool_requires_workflow_child_context` | other: workflows, Goal and schedules |
| `subagent_batch_respects_parallel_limit` | other: subagents |
| `async_subagent_skips_sync_batch_path` | other: subagents |
| `max_parallel_one_uses_sequential_subagent_path` | other: subagents |
| `subagent_batch_stops_at_first_non_subagent_tool` | other: subagents |
| `subagent_batch_stops_at_first_async_subagent` | other: subagents |
| `task_read_output_serves_a_child_agent_result` | other: subagents |
| `a_call_risso_denied_is_not_marked_and_leaves_the_turn_unmarked` | other: permissions and safety |
| `a_child_result_read_through_a_task_tool_is_external_when_the_child_read_a_page` | other: permissions and safety |
| `task_read_output_pages_a_child_result_on_character_boundaries` | other: subagents |
| `task_read_output_rejects_an_unknown_task` | delete: CMD-I-008 |
| `readonly_batch_respects_parallel_limit` | other: files |
| `readonly_batch_stops_at_first_mutating_tool` | other: files |
| `readonly_batch_uses_spec_not_request_action` | other: files |
| `readonly_batch_rejects_shell_by_capability` | other: files |
| `approval_action_rejects_caller_supplied_read_for_shell` | other: permissions and safety |
| `readonly_batch_skips_network_actions` | other: files |
| `readonly_batch_executes_results_in_request_order` | other: files |
| `pre_model_hook_context_is_added_as_pinned_system_message` | other: extensions |
| `agent_tool_policy_context_groups_child_tool_policy` | other: subagents |
| `tool_execution_context_groups_tool_services` | other: final sweep |
| `tool_execution_context_groups_runtime_state` | other: final sweep |
| `tool_execution_actor_owns_runtime_tool_actor_state` | other: final sweep |
| `tool_execution_actor_executes_normal_tool_from_context` | other: files |
| `tool_execution_actor_approval_allows_read_tool_to_continue` | other: permissions and safety |
| `runtime_tool_router_dispatches_normal_tool` | other: files |
| `runtime_tool_router_merges_normal_permission_delta_before_next_call` | other: permissions and safety |

### `crates/orca-runtime/src/runtime_actor/thread_actor_shell_tasks.rs`

| Test | Disposition |
|---|---|
| `the_actor_keeps_the_newest_ends_up_to_the_supervisors_capacity` | keep: CMD-U-003 (completion notice ordering and failures) |

### `crates/orca-runtime/src/runtime_normal_tool.rs`

| Test | Disposition |
|---|---|
| `a_command_is_refused_when_the_workspace_was_replaced_by_a_link` | other: permissions and safety |
| `a_command_runs_in_the_accepted_workspace_and_its_folders` | other: permissions and safety |
| `git_status_is_refused_when_the_workspace_was_replaced_by_a_link` | other: permissions and safety |
| `a_child_agent_runs_commands_in_its_own_workspace` | other: permissions and safety |
| `protected_folders_stay_read_only_where_commands_run_in_the_sandbox` | other: permissions and safety |
| `protected_folders_are_written_where_commands_run_without_the_sandbox` | other: permissions and safety |
| `a_turn_grant_opens_a_protected_folder_for_the_write_tools` | other: permissions and safety |
| `a_running_command_is_never_reported_as_completed_or_successful` | delete: CMD-E-004 |
| `a_finished_command_reports_its_exit_code_and_termination` | delete: CMD-I-001 |
| `a_deadline_stop_is_distinguishable_from_a_normal_exit` | delete: CMD-E-005 |
| `a_cancelled_command_is_not_reported_as_completed` | delete: CMD-E-013 |
| `a_failed_command_is_not_reported_as_completed` | delete: CMD-E-001 |
| `an_unknown_task_is_an_explicit_error_not_empty_output` | delete: CMD-I-008 |
| `rejects_absolute_workdir_outside_base_workspace` | delete: CMD-E-002 |
| `a_workspace_service_cannot_inherit_a_temporary_permission_grant` | other: permissions and safety |
| `bash_defaults_leave_the_process_without_an_extra_deadline` | delete: CMD-I-002 |
| `bash_accepts_the_documented_arguments` | delete: CMD-I-002 |
| `bash_rejects_a_zero_deadline_as_ambiguous` | delete: CMD-I-002 |
| `task_wait_parses_multiple_targets_and_rejects_negative_wait` | delete: CMD-I-007 |
| `task_wait_in_a_child_still_schedules_at_the_tool_boundary` | other: subagents |
| `task_wait_observes_completed_agents_without_a_terminal_service` | other: subagents |
| `task_wait_reports_missing_ids_and_actual_timeout` | delete: CMD-I-007 |
| `an_overlay_granted_git_dir_is_not_applicable_and_never_prompts` | other: permissions and safety |
| `deepseek_web_access_follows_provider_and_switch` | delete: CMD-I-013 |

### `crates/orca-runtime/src/runtime_tool_call.rs`

| Test | Disposition |
|---|---|
| `in_flight_readonly_invocation_observes_cancellation_before_return` | other: stopping |
| `readonly_results_preserve_provider_order_when_tasks_finish_out_of_order` | other: files |
| `cancellation_before_permit_never_starts_waiting_invocation` | other: stopping |
| `observed_completion_wins_cancellation_race` | other: stopping |
| `batch_returns_only_after_every_worker_is_joined` | other: files |
| `readonly_worker_panic_is_indeterminate_after_start` | other: files |
| `runtime_tool_terminal_accepts_only_one_result` | other: files |
| `normal_cancellation_before_admission_never_invokes_handler` | other: stopping |
| `cooperative_normal_cancellation_joins_cleanup_before_return` | other: stopping |
| `wait_for_terminal_normal_tool_is_not_cancelled_after_start` | other: stopping |
| `normal_observed_completion_wins_cancellation_race` | other: stopping |
| `normal_worker_panic_is_indeterminate_after_start` | other: files |
| `normal_output_failure_cancels_and_joins_worker_before_return` | other: files |
| `normal_parent_output_panic_still_cancels_and_joins_worker` | other: files |
| `zero_shell_timeout_uses_the_hard_cap_instead_of_running_forever` | keep: CMD-U-001 (command deadlines) |
| `normal_permission_bridge_returns_typed_overlay_delta` | other: permissions and safety |
| `detach_and_observe_normal_tool_is_rejected_before_start` | other: files |

### `crates/orca-runtime/src/script/calls.rs`

| Test | Disposition |
|---|---|
| `a_listed_tool_runs_with_the_scripts_arguments_and_a_numbered_id` | other: run_script |
| `a_tool_outside_the_list_is_refused_without_running` | other: run_script |
| `arguments_the_tool_does_not_accept_are_refused_without_running` | other: run_script |
| `a_pre_tool_hook_sees_each_script_call_and_can_block_it` | other: extensions |
| `a_pre_tool_hook_that_changes_the_target_cannot_hide_a_denied_path` | other: permissions and safety |
| `calls_past_the_limit_are_refused` | other: run_script |
| `a_failed_tool_rejects_with_its_error` | other: run_script |
| `a_result_cut_short_is_an_error_not_a_partial_answer` | other: run_script |
| `each_call_is_reported_once_with_how_it_ended` | other: run_script |
| `a_call_that_ran_says_how_long_it_took_and_how_much_came_back` | other: run_script |
| `calls_of_one_batch_are_joined_and_a_lone_call_is_not` | other: run_script |
| `a_batch_cut_by_the_call_limit_joins_only_the_calls_it_counted` | other: run_script |
| `long_arguments_are_cut` | other: run_script |
| `a_result_is_previewed_within_its_three_limits` | other: run_script |
| `a_failed_or_refused_call_is_previewed_by_its_error_and_has_no_size` | other: run_script |
| `no_preview_line_can_be_taken_for_a_summary_line` | other: run_script |
| `control_characters_in_a_preview_are_replaced` | other: run_script |
| `a_preview_line_is_cut_on_what_is_written` | other: run_script |
| `control_characters_in_arguments_are_replaced` | other: run_script |
| `calls_started_together_run_at_the_same_time` | other: run_script |
| `answers_and_report_follow_the_order_the_calls_were_started_in` | other: run_script |
| `no_more_calls_run_at_once_than_the_limit` | other: run_script |
| `a_refused_call_does_not_stop_the_others_of_its_batch` | other: run_script |
| `calls_of_a_batch_that_have_not_started_when_the_script_stops_do_not_start` | other: run_script |
| `a_tool_that_panics_in_a_batch_panics_the_batch` | other: run_script |
| `a_tool_that_panics_in_a_batch_fails_the_script_and_the_next_one_runs` | other: run_script |
| `the_call_limit_is_counted_across_a_batch_that_crosses_it` | other: run_script |

### `crates/orca-runtime/src/script/engine.rs`

| Test | Disposition |
|---|---|
| `a_second_report_of_how_the_script_ended_is_ignored` | other: run_script |
| `a_refused_call_leaves_what_waits_as_it_was` | other: run_script |
| `the_engine_says_how_the_script_ended_before_it_drops_the_runtime` | other: run_script |
| `the_allocator_refuses_past_its_limit_and_records_it` | other: run_script |

### `crates/orca-runtime/src/script/mod.rs`

| Test | Disposition |
|---|---|
| `the_stopped_log_uses_the_output_policy_budget` | other: run_script |
| `a_script_s_git_status_is_refused_when_the_workspace_was_replaced` | other: permissions and safety |
| `a_shown_line_has_no_control_character_and_keeps_every_other` | other: run_script |
| `the_calls_kept_with_a_result_are_bounded_and_end_with_the_summary` | other: run_script |
| `a_run_that_made_no_calls_says_so` | other: run_script |
| `no_script_starts_while_two_stopped_ones_are_still_running` | other: run_script |
| `a_tab_in_a_shown_line_reaches_the_next_tab_stop` | other: run_script |
| `a_scripts_wall_clock_is_at_least_a_second_and_at_most_a_day` | other: run_script |

### `crates/orca-runtime/src/shell_session.rs`

| Test | Disposition |
|---|---|
| `shell_spawn_surface_requires_execution_broker` | delete: X |
| `unavailable_shell_launch_error_keeps_probe_evidence` | other: permissions and safety |
| `read_only_profile_can_carry_only_explicit_write_roots` | other: permissions and safety |
| `native_pty_capabilities_match_supported_hosts` | delete: X |
| `pty_eof_flushes_a_partial_line_and_respects_terminal_settings` | keep: CMD-U-004 (shell selection and process I/O) |
| `native_windows_shells_accept_capability_sandbox_modes` | other: permissions and safety |
| `windows_powershell_5_rejects_appcontainer_sandbox_modes` | other: permissions and safety |
| `restricted_windows_pty_session_keeps_terminal_and_resizes` | other: permissions and safety |
| `terminal_support_resolution_rejects_pty_without_support` | keep: CMD-U-004 (shell selection and process I/O) |
| `registration_failure_reaps_spawned_shell_process_group` | other: stopping |
| `escaped_session_descendant_cannot_block_terminal_shell_read` | keep: CMD-U-004 (shell selection and process I/O) |
| `escaped_shell_pipe_holder_helper` | keep: CMD-U-004 (shell selection and process I/O) |

### `crates/orca-runtime/src/system_prompt.rs`

| Test | Disposition |
|---|---|
| `non_repo_prompt_hides_git_status_and_reports_environment` | other: files |
| `repo_prompt_preserves_existing_text_except_non_repo_git_context` | other: files |
| `prompt_recommends_glob_without_repeating_the_tool_catalog` | other: files |
| `prompt_does_not_inline_full_tool_json_schemas` | other: model |
| `prompt_asks_for_a_plan_update_as_each_step_finishes` | other: TUI |
| `prompt_names_bash_as_the_single_command_entry_point` | delete: X |
| `prompt_explains_when_a_background_command_is_reported` | delete: X |
| `restricted_prompt_preserves_no_shell_guidance_without_tool_listing` | other: permissions and safety |
| `prompt_separates_waiting_from_the_execution_deadline` | other: model |
| `prompt_names_powershell_7_as_the_active_shell_dialect` | other: model |
| `prompt_warns_against_powershell_7_operators_on_windows_powershell` | other: model |
| `prompt_names_cmd_as_the_active_shell_dialect` | other: model |
| `system_prompt_has_no_date` | other: model |
| `prompt_requires_fresh_days_for_recent_web_searches` | delete: X |
| `every_prompt_variant_names_what_a_cleanup_may_delete` | other: permissions and safety |
| `prompt_requires_honest_reporting_and_treats_outside_text_as_data` | other: permissions and safety |
| `default_request_prefix_stays_within_the_reviewed_character_budget` | other: model |
| `prompt_routes_dynamic_workflows_through_preview_drafts` | other: workflows, Goal and schedules |
| `prompt_hides_goal_only_tool_from_base_prompt` | other: workflows, Goal and schedules |

### `crates/orca-runtime/src/task_output.rs`

| Test | Disposition |
|---|---|
| `combined_delta_preserves_observed_chunk_order` | keep: CMD-U-002 (output, cursors and task archives) |
| `persistent_store_keeps_output_before_memory_eviction_and_after_reopen` | keep: CMD-U-002 (output, cursors and task archives) |
| `stores_are_session_scoped_and_live_storage_tampering_is_safe` | keep: CMD-U-002 (output, cursors and task archives) |
| `store_reopening_in_process_does_not_interrupt_live_owner` | keep: CMD-U-002 (output, cursors and task archives) |
| `output_storage_rejects_ambiguous_raw_session_ids` | keep: CMD-U-002 (output, cursors and task archives) |

### `crates/orca-runtime/src/task_output/owner_tests.rs`

| Test | Disposition |
|---|---|
| `unavailable_owner_disables_archiving_but_keeps_task_persistence` | keep: CMD-U-002 (output, cursors and task archives) |
| `legacy_read_ignores_held_owner_lock_and_never_updates_database_or_cursor` | keep: CMD-U-002 (output, cursors and task archives) |
| `failed_sweep_preserves_dead_archive_and_does_not_block_new_shell` | keep: CMD-U-002 (output, cursors and task archives) |
| `sweep_caps_only_dead_archives_in_newest_task_sequence_order` | keep: CMD-U-002 (output, cursors and task archives) |
| `registry_archives_are_lazy_isolated_and_recovered_after_owner_death` | keep: CMD-U-002 (output, cursors and task archives) |
| `reading_dead_archive_does_not_require_sweep_metadata` | keep: CMD-U-002 (output, cursors and task archives) |

### `crates/orca-runtime/src/task_output/persistence.rs`

| Test | Disposition |
|---|---|
| `archive_pages_match_memory_utf8_contract_and_replay` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_caps_trim_utf8_and_keep_absolute_stream_prefixes` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_bounds_session_bytes_chunk_rows_and_task_metadata` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_page_allocation_and_chunk_sizes_are_bounded` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_reopen_preserves_mapping_cursor_and_completed_status` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_owner_lock_and_process_restart_recovery` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_process_fixture` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_missing_database_is_not_an_empty_success` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_database_cannot_be_removed_while_open` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_rejects_corruption_and_non_file_database` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_rejects_inconsistent_totals_and_missing_chunk_ranges` | keep: CMD-U-002 (output, cursors and task archives) |
| `archive_write_failure_blocks_successful_partial_replay` | keep: CMD-U-002 (output, cursors and task archives) |
| `shell_output_persists_through_a_symlinked_home_path` | delete: CMD-E-025 |
| `archive_rejects_links_nonprivate_paths_and_scope_collisions` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_v0_5_7_task_output_database_still_reads_and_writes` | other: conversations on disk |
| `unsigned_values_are_stored_as_integers_and_overflow_is_an_error` | keep: CMD-U-002 (output, cursors and task archives) |

### `crates/orca-runtime/src/task_owner.rs`

| Test | Disposition |
|---|---|
| `probe_distinguishes_self_live_released_and_missing_without_creating` | keep: CMD-U-002 (output, cursors and task archives) |

### `crates/orca-runtime/src/task_view.rs`

| Test | Disposition |
|---|---|
| `a_queued_child_reports_its_wait_reason_and_holds_no_lease` | other: subagents |
| `a_running_child_holds_a_lease_and_has_no_wait_reason` | other: subagents |
| `a_stopping_task_still_holds_its_lease` | other: subagents |
| `a_settled_child_is_terminal_and_reports_delivery` | other: subagents |
| `agent_results_page_on_character_boundaries` | other: subagents |
| `an_expired_deadline_is_reported_and_stops_a_queued_task` | other: stopping |
| `a_tighter_deadline_wins_and_a_looser_one_never_extends_it` | other: stopping |
| `a_descendant_can_never_outlive_its_ancestor` | other: stopping |
| `timing_keeps_queueing_and_running_apart` | other: subagents |
| `a_command_view_never_invents_an_exit_code` | delete: CMD-E-004 |
| `a_shell_end_detail_reads_back_exactly_what_it_writes` | keep: CMD-U-002 (output, cursors and task archives) |
| `an_unknown_task_has_no_view` | delete: X |
| `scope_views_are_stable_and_cover_every_task` | other: subagents |

### `crates/orca-runtime/src/tasks_tests.rs`

| Test | Disposition |
|---|---|
| `scheduled_records_refuse_guidance_and_continuation` | other: workflows, Goal and schedules |
| `the_notice_of_a_subagent_a_person_stopped_is_the_runtimes_own` | other: stopping |
| `a_persons_stop_is_not_marked_after_the_child_read_outside` | other: permissions and safety |
| `a_persons_stop_notice_survives_resume_for_both_origins` | other: stopping |
| `a_persons_stop_origin_is_omitted_when_the_stop_does_not_settle_the_child` | other: stopping |
| `a_persons_stop_origin_defaults_to_unmarked_for_legacy_and_unknown_values` | other: stopping |
| `concurrent_sibling_waits_cannot_create_a_cycle` | other: subagents |
| `persisted_blocker_redacts_all_text_fields` | other: permissions and safety |
| `blocked_child_notification_preserves_question` | other: subagents |
| `current_blockers_survive_reload_exclude_other_roots_and_clear_on_completion` | other: subagents |
| `task_tree_write_receipts_survive_worker_settlement_without_leaking_to_other_roots` | other: subagents |
| `an_external_read_below_a_child_marks_that_child_and_survives_settlement` | other: permissions and safety |
| `a_report_from_a_child_that_read_a_page_is_marked_the_same_on_every_delivery` | other: permissions and safety |
| `output_probe_uses_the_physical_session_component` | delete: X |
| `safe_path_component_never_returns_dot_path_components` | keep: CMD-U-002 (output, cursors and task archives) |
| `process_local_registry_has_no_persistent_output_route` | delete: X |
| `detached_binding_round_trips_parent_operation_fence` | other: subagents |
| `detached_binding_accepts_pre_generation_parent_fence` | other: subagents |
| `persistent_detached_permission_ack_clears_process_cache` | other: permissions and safety |
| `detached_permission_digests_are_stable_for_hash_map_profiles` | other: permissions and safety |
| `detached_permission_mailbox_rejects_a_map_key_alias` | other: permissions and safety |
| `detached_permission_interaction_identity_is_binding_derived` | other: permissions and safety |
| `detached_permission_prunes_terminal_denial_tombstones` | other: permissions and safety |
| `detached_permission_schema_rejects_unknown_fields` | other: permissions and safety |
| `detached_permission_digest_rejects_non_utf8_paths_without_panicking` | other: permissions and safety |
| `detached_permission_mailbox_fails_closed_when_persistence_is_unavailable` | other: permissions and safety |
| `detached_permission_mailbox_rejects_an_oversized_record` | other: permissions and safety |
| `persistent_detached_permission_mailbox_rejects_a_symlinked_file` | other: permissions and safety |
| `persistent_detached_permission_mailbox_rejects_a_dangling_symlink` | other: permissions and safety |
| `persistent_terminal_reconciliation_receipt_filters_and_sorts_records` | other: conversations on disk |
| `persistent_active_main_session_adoption_receipt_filters_and_sorts_records` | other: conversations on disk |
| `persistent_typed_provider_outcome_round_trips_budget_terminal` | other: conversations on disk |
| `concurrent_persistent_sessions_merge_task_index_updates` | other: conversations on disk |
| `process_local_workflow_storage_is_shared_and_explicitly_released` | other: workflows, Goal and schedules |
| `recorded_workflow_storage_preserves_workspace_path` | other: workflows, Goal and schedules |
| `recorded_workflow_storage_keeps_the_original_root_in_a_mixed_workspace` | other: workflows, Goal and schedules |
| `legacy_pending_provider_response_gets_one_typed_migration_identity` | other: conversations on disk |
| `degraded_registry_still_admits_children_and_records_applied_writes` | other: subagents |
| `registry_attach_with_unreadable_continuation_keeps_the_persistent_tasks` | other: conversations on disk |
| `registry_attach_without_resume_leaves_a_dead_owner_alone` | other: conversations on disk |
| `fresh_open_still_recovers_a_dead_owner_with_a_task_lease` | other: conversations on disk |
| `registry_attach_recovers_only_stamped_orphans_without_a_lease` | other: conversations on disk |
| `persistent_registry_recovers_interrupted_subagent_task_by_id` | other: conversations on disk |
| `persistent_registry_recovers_active_task_with_unmatched_partial_continuation` | other: conversations on disk |
| `persistent_registry_keeps_worker_owned_subagent_active` | other: conversations on disk |
| `persistent_task_lease_rejects_second_live_owner_and_publishes_revision` | other: conversations on disk |
| `relay_append_is_lease_and_attempt_fenced_before_updating_task_mirror` | other: conversations on disk |
| `stale_task_lease_cannot_publish_terminal_state_after_takeover` | other: conversations on disk |
| `same_owner_reacquire_after_expiry_fences_its_old_lease` | other: conversations on disk |
| `stop_request_revokes_the_current_task_lease_epoch` | other: stopping |
| `refreshed_durable_stop_cancels_the_existing_local_control_token` | other: stopping |
| `cached_lookup_does_not_load_a_record_from_disk` | other: conversations on disk |
| `persistent_list_refreshes_tasks_published_by_attached_registry` | other: conversations on disk |
| `persistent_summary_refreshes_a_terminal_update_from_another_registry` | other: conversations on disk |
| `cwd_constructor_migrates_legacy_project_task_sessions_to_orca_home` | other: conversations on disk |
| `cwd_constructor_persists_new_tasks_under_orca_home_without_project_storage` | other: conversations on disk |
| `registry_creates_and_lists_workflow_tasks` | other: workflows, Goal and schedules |
| `registry_creates_and_lists_subagent_tasks` | other: subagents |
| `registry_creates_and_lists_main_session_tasks` | other: conversations on disk |
| `registry_marks_running_main_session_backgrounded` | other: conversations on disk |
| `registry_activity_converges_active_and_attention_states` | other: conversations on disk |
| `registry_marks_backgrounded_main_session_approval_required` | other: permissions and safety |
| `registry_lists_approval_required_tool_name` | other: permissions and safety |
| `registry_records_pending_tool_approval_response_once` | other: permissions and safety |
| `registry_records_pending_tool_approval_response_by_request_id` | other: permissions and safety |
| `registry_finishes_denied_pending_tool_approval` | other: permissions and safety |
| `registry_takes_approved_pending_provider_response` | other: permissions and safety |
| `runtime_continuation_takes_approved_provider_response_with_preapproved_tool_id` | other: permissions and safety |
| `persistent_registry_restores_pending_provider_response_for_background_continuation` | other: permissions and safety |
| `persistent_registry_fails_closed_invalid_pending_provider_response` | other: permissions and safety |
| `registry_rejects_approval_response_without_pending_tool` | other: permissions and safety |
| `registry_tracks_task_lifecycle_timestamps` | other: conversations on disk |
| `registry_lists_workflow_progress` | other: workflows, Goal and schedules |
| `registry_lists_workflow_phase_details` | other: workflows, Goal and schedules |
| `stop_sets_cancel_flag_and_status` | other: stopping |
| `request_stop_tree_stops_active_descendants_and_leaves_detached_tasks_running` | other: stopping |
| `persistent_stop_tree_discovers_descendants_created_by_attached_worker` | other: stopping |
| `a_rejected_stop_leaves_the_owner_seeing_the_task_another_instance_finished` | other: stopping |
| `signalling_a_stop_tree_skips_a_task_another_instance_finished` | other: stopping |
| `persistent_child_creation_refreshes_cancelled_parent_state` | other: stopping |
| `request_stop_does_not_signal_reused_worker_pid` | other: stopping |
| `recovered_worker_identity_accepts_current_and_legacy_launch_shapes` | other: conversations on disk |
| `request_stop_terminates_verified_recovered_worker_group` | other: stopping |
| `request_stop_terminates_worker_through_reopened_named_job` | other: stopping |
| `a_stop_during_worker_launch_waits_for_the_worker_and_stops_it` | other: stopping |
| `a_detached_stop_before_the_launch_records_a_worker_waits_for_it` | other: stopping |
| `adopted_worker_is_reaped_after_natural_exit` | other: subagents |
| `reaper_fails_current_worker_that_exits_without_terminal_publication` | other: subagents |
| `stale_worker_exit_fence_cannot_overwrite_takeover_terminal` | other: subagents |
| `takeover_lease_cannot_be_mistaken_for_exited_worker_lease` | other: subagents |
| `adopting_subagent_worker_persists_running_state_with_real_pid` | other: subagents |
| `adopting_worker_cannot_overwrite_fast_terminal_state` | other: subagents |
| `parent_reaper_refreshes_async_terminal_state_from_persistence` | other: subagents |
| `complete_stores_result` | other: conversations on disk |
| `complete_with_usage_stores_task_usage` | other: usage and cost |
| `subagent_activity_updates_live_task_summary` | other: subagents |
| `subagent_activity_history_is_bounded_ordered_and_persistent` | other: subagents |
| `stopped_subagent_relay_is_not_replayable` | other: subagents |
| `missing_subagent_relay_task_is_a_lifecycle_error` | other: subagents |
| `persistent_relay_replay_gate_observes_external_stop_request` | other: stopping |
| `a_sessions_own_task_is_read_without_the_global_index` | other: conversations on disk |
| `only_a_settled_subagent_has_a_settled_record` | other: subagents |
| `a_workspace_service_survives_cancelling_the_task_that_started_it` | delete: CMD-E-015 |
| `a_task_lifetime_child_is_still_cancelled_with_its_starter` | delete: CMD-E-015 |
| `guidance_reaches_a_running_child_and_is_read_exactly_once` | other: subagents |
| `guidance_is_queued_from_any_accepting_state_including_a_full_scope` | other: subagents |
| `a_finished_child_is_not_steerable_and_says_what_to_do_instead` | other: subagents |
| `an_empty_message_and_an_unknown_task_are_refused` | other: subagents |
| `a_child_that_never_reads_its_queue_is_bounded` | other: subagents |
| `a_workspace_lifetime_survives_a_refresh_from_disk` | delete: CMD-E-015 |
| `reading_a_lifetime_never_panics` | delete: X |
| `a_terminal_task_cannot_change_its_lifetime` | delete: X |
| `task_summary_reports_ownership` | other: conversations on disk |
| `task_summary_preserves_retry_and_truncation_visibility_after_reload` | other: conversations on disk |
| `pause_and_resume_toggle_state` | other: subagents |
| `direct_subagent_pause_and_resume_cannot_bypass_scope` | other: subagents |
| `independent_registries_preserve_fair_branch_rotation` | other: subagents |
| `registry_marks_backgrounded_main_session_foregrounded` | other: conversations on disk |
| `main_session_terminal_update_reports_background_state_and_rejects_late_foreground` | other: conversations on disk |
| `main_session_stop_request_wins_atomic_terminal_settlement` | other: stopping |
| `foreground_and_terminal_update_observe_one_atomic_order` | other: conversations on disk |
| `mark_running_updates_status` | other: conversations on disk |
| `fail_stores_error` | other: conversations on disk |
| `in_band_results_are_never_claimed_as_background_notifications` | other: subagents |
| `child_delivery_is_owned_by_the_immediate_parent` | other: subagents |
| `new_child_inherits_deadline_without_an_explicit_child_limit` | other: subagents |
| `submission_order_survives_independent_registry_instances` | other: subagents |
| `persistent_admission_serializes_independent_registry_instances` | other: subagents |
| `result_revision_changes_with_result_but_not_delivery_claims` | other: subagents |
| `result_outbox_survives_owner_loss_between_claim_and_ack` | other: subagents |
| `a_turns_unended_subagents_in_this_process_are_found_below_it` | other: subagents |
| `only_a_subagent_on_a_thread_of_its_own_in_this_process_counts` | other: subagents |
| `restart_requeues_an_admitted_launch_that_never_started` | other: subagents |
| `a_launch_saved_with_the_effort_inside_its_frozen_definition_reads_with_it_beside` | other: subagents |
| `restart_never_replays_a_launch_after_execution_started` | other: subagents |
| `task_tree_blockers_successful_resume_resolves_only_its_predecessor` | other: subagents |
| `task_tree_blockers_unsuccessful_resume_keeps_predecessor` | other: subagents |
| `task_tree_blockers_successful_retry_resolves_all_earlier_blocked_attempts` | other: subagents |
| `task_tree_blockers_unrelated_parent_resume_cannot_resolve_predecessor` | other: subagents |
| `task_tree_blockers_completed_task_without_successful_continuation_keeps_predecessor` | other: subagents |
| `task_tree_blockers_same_attempt_mirror_is_not_a_successful_supersession` | other: subagents |

### `crates/orca-runtime/src/terminal_service.rs`

| Test | Disposition |
|---|---|
| `a_git_metadata_grant_opens_git_for_one_command_and_keeps_its_code_paths_read_only` | other: permissions and safety |
| `a_git_metadata_grant_is_ignored_outside_the_workspace_sandbox` | other: permissions and safety |
| `a_command_is_refused_at_launch_when_its_folder_left_the_accepted_workspace` | other: permissions and safety |
| `a_command_in_the_accepted_workspace_passes_the_launch_check` | other: permissions and safety |
| `without_a_git_metadata_grant_nothing_is_opened_or_narrowed` | other: permissions and safety |
| `exec_returns_completed_output` | delete: CMD-E-001 |
| `exec_returns_structured_network_block_receipt` | other: permissions and safety |
| `model_pty_input_sends_one_enter_per_line_across_writes` | keep: CMD-U-004 (shell selection and process I/O) |
| `only_model_writes_to_an_effective_pty_translate_newlines` | keep: CMD-U-004 (shell selection and process I/O) |
| `only_the_model_pipe_starts_with_stdin_closed` | keep: CMD-U-004 (shell selection and process I/O) |
| `eof_on_an_already_finished_command_returns_its_final_state` | keep: CMD-U-004 (shell selection and process I/O) |
| `closing_a_disconnected_pty_tolerates_eio_but_reports_unsupported_eof` | keep: CMD-U-004 (shell selection and process I/O) |
| `running_session_accepts_stdin` | delete: CMD-E-011 |
| `pty_session_applies_ctrl_u_line_kill` | delete: CMD-E-011 |
| `stop_task_terminates_the_owned_process` | delete: CMD-E-013 |
| `exec_cancellation_stops_the_running_process_before_returning` | other: stopping |
| `background_command_settles_without_poll` | delete: CMD-E-014 |
| `task_registry_stop_is_reaped_without_terminal_poll` | delete: CMD-E-013 |
| `completion_is_queued_once` | delete: CMD-E-014 |
| `the_notice_holds_the_tail_of_long_output` | delete: CMD-E-014 |
| `the_notice_gives_the_first_retained_cursor_after_eviction` | keep: CMD-U-003 (completion notice ordering and failures) |
| `archived_output_is_readable_by_task_id_after_the_session_expires` | keep: CMD-U-002 (output, cursors and task archives) |
| `short_output_is_delivered_whole` | delete: CMD-E-014 |
| `the_tail_starts_on_a_character_boundary` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_command_task_shows_the_first_line_of_its_command` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_command_that_outlives_its_call_reports_its_end_once` | delete: CMD-E-014 |
| `a_command_that_ends_inside_its_call_reports_nothing` | delete: CMD-E-014 |
| `a_stopped_command_reports_stopped` | delete: CMD-E-013 |
| `a_command_its_deadline_stopped_reports_the_deadline` | delete: CMD-E-005 |
| `a_background_finish_failure_reports_the_cause_once` | keep: CMD-U-003 (completion notice ordering and failures) |
| `a_command_that_exited_before_the_boundary_is_delivered_there` | keep: CMD-U-003 (completion notice ordering and failures) |
| `reading_completions_reports_an_overdue_exit_as_a_deadline_stop` | keep: CMD-U-003 (completion notice ordering and failures) |
| `exits_found_in_one_reap_are_delivered_in_a_stable_order` | keep: CMD-U-003 (completion notice ordering and failures) |
| `an_end_recorded_before_its_call_yields_is_reported_when_it_does` | keep: CMD-U-003 (completion notice ordering and failures) |
| `a_command_still_running_after_a_network_decision_reports_its_end` | other: permissions and safety |
| `an_end_sink_leaves_the_model_notification_as_it_was` | delete: X |
| `polling_terminal_suppresses_completion_notification` | delete: CMD-E-014 |
| `task_wait_reports_which_shell_completion_was_observed` | delete: CMD-I-007 |
| `reading_at_an_explicit_cursor_leaves_the_notice_for_the_commit` | keep: CMD-U-003 (completion notice ordering and failures) |
| `a_command_the_model_stopped_is_not_announced` | delete: CMD-E-014 |
| `multiple_background_sessions_keep_outputs_separate` | delete: CMD-I-006 |
| `drop_joins_supervisor_and_kills_process_tree` | other: stopping |
| `drop_process_tree_fixture_accepts_available_native_windows_shells` | other: stopping |
| `drop_leaves_workspace_service_running` | keep: CMD-U-002 (output, cursors and task archives) |
| `explicit_pages_replay_after_eof_and_service_restart` | keep: CMD-U-002 (output, cursors and task archives) |
| `live_offset_reads_cannot_write_or_advance_stdin_cursor` | delete: CMD-I-006 |
| `recovered_running_output_is_interrupted_and_storage_tampering_is_safe` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_command_that_ended_before_its_deadline_is_not_timed_out_when_read_after_it` | delete: CMD-I-009 |
| `merging_a_timeout_after_a_running_poll_reports_the_deadline` | keep: CMD-U-001 (command deadlines) |
| `execution_deadline_terminates_the_process_tree_and_reports_timed_out` | delete: CMD-E-006 |
| `no_deadline_leaves_the_process_running_past_the_yield` | delete: CMD-E-004 |
| `cursor_reads_are_per_caller_and_idempotent` | keep: CMD-U-002 (output, cursors and task archives) |
| `terminal_state_is_not_reopened_by_late_output` | keep: CMD-U-003 (completion notice ordering and failures) |
| `background_tasks_lists_commands_that_outlive_their_call` | keep: CMD-U-002 (output, cursors and task archives) |
| `read_terminal_output_pages_by_offset` | delete: CMD-I-006 |
| `a_quiet_full_pipe_page_waits_for_the_yield` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_full_page_waits_for_exit_or_more_output_without_consuming_the_next_byte` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_dropped_prefix_is_reported_as_omitted` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_page_never_splits_a_character` | keep: CMD-U-002 (output, cursors and task archives) |
| `every_status_label_reads_back_as_its_status` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_user_stop_queues_a_notice_for_the_model` | keep: CMD-U-003 (completion notice ordering and failures) |
| `a_user_stop_of_an_ended_command_keeps_its_notice` | keep: CMD-U-003 (completion notice ordering and failures) |
| `terminal_drawer_fixtures_run_in_cmd_exe` | other: stopping |
| `a_listed_command_survives_an_output_read_error` | keep: CMD-U-003 (completion notice ordering and failures) |

### `crates/orca-runtime/src/tool_invocation.rs`

| Test | Disposition |
|---|---|
| `provider_tools_omit_computer_outside_the_tui` | other: computer use |
| `provider_keeps_computer_for_an_interactive_root` | other: computer use |
| `invalid_memory_values_use_the_memory_write_error_at_admission` | other: memory |
| `agent_memory_tools_follow_the_conversation_scope_and_setting` | other: memory |
| `alarm_and_schedule_are_offered_only_to_the_tui_main_conversation` | other: workflows, Goal and schedules |
| `a_disabled_schedule_builtin_leaves_other_tools_resolvable` | other: workflows, Goal and schedules |
| `provider_git_status_exposure_matches_prompt_and_stays_fixed_for_cwd` | other: files |
| `apply_patch_flag_off_preserves_the_serialized_provider_prefix` | other: files |
| `apply_patch_flag_off_dispatches_the_external_tool` | other: extensions |
| `alarm_flag_off_dispatches_the_external_tool` | other: workflows, Goal and schedules |
| `alarm_is_allowed_in_every_mode_unless_a_user_rule_denies_it` | other: workflows, Goal and schedules |
| `apply_patch_is_absent_unless_enabled` | other: files |
| `apply_patch_needs_the_same_approval_as_edit` | other: permissions and safety |
| `mock_provider_keeps_all_130_tools` | other: extensions |
| `run_script_is_advertised_exactly_when_it_is_enabled` | other: run_script |
| `provider_hides_workflow_ipc_outside_workflow_children` | other: workflows, Goal and schedules |
| `provider_mcp_resource_tools_require_an_enabled_server` | other: extensions |
| `provider_ask_user_question_follows_headless_exec_signal` | other: protocols |
| `an_approval_request_carries_the_invocation_preview` | other: permissions and safety |
| `custom_agent_catalog_is_model_visible_and_policy_rejects_mutations` | other: subagents |
| `provider_tool_schema_override_exposes_root_agent_tools` | other: subagents |
| `provider_tool_schema_override_exposes_report_blocker_to_headless_trees` | other: turn |
| `provider_tool_schema_override_respects_custom_agent_report_blocker_policy` | other: subagents |
| `provider_tool_schema_override_preserves_headless_with_allowed_tools` | other: subagents |
| `unavailable_shell_omits_only_new_process_tools_from_provider_catalog` | other: permissions and safety |
| `unavailable_shell_rejects_a_stale_launch_request_before_dispatch` | other: permissions and safety |
| `provider_tool_schema_override_exposes_goal_tools_only_in_goal_mode` | other: workflows, Goal and schedules |
| `provider_tool_schema_override_limits_child_agent_to_allowed_tools` | other: subagents |
| `provider_tool_schema_override_limits_root_agent_to_allowed_tools` | other: subagents |
| `agent_tool_policy_context_replaces_allowed_tools_for_runtime_directive` | other: workflows, Goal and schedules |
| `provider_tool_schema_override_uses_child_subagent_type_policy` | other: subagents |
| `provider_config_for_agent_loop_builds_schema_limited_provider_config` | other: subagents |
| `scheduled_provider_catalog_is_exact_in_both_modes` | other: workflows, Goal and schedules |
| `full_auto_provider_catalog_restores_new_shell_process_tools` | other: permissions and safety |
| `tool_requests_from_provider_steps_extracts_tool_calls_in_order` | other: turn |
| `invocation_uses_registry_action_instead_of_caller_supplied_action` | other: permissions and safety |
| `approval_names_the_effective_tool_after_rewrite` | other: extensions |
| `invocation_uses_external_tool_action_kind` | other: extensions |
| `invocation_uses_mcp_tool_action_kind` | other: extensions |
| `subagent_max_depth_blocks_approval_request` | other: subagents |
| `invalid_external_arguments_report_shared_validation_error` | other: extensions |
| `hook_modified_target_keeps_shared_validation_path` | other: extensions |

### `crates/orca-runtime/src/tool_router.rs`

| Test | Disposition |
|---|---|
| `a_running_tools_output_is_recorded_at_once_and_then_in_gathered_pieces` | keep: CMD-U-002 (output, cursors and task archives) |
| `a_running_tools_output_past_the_limit_is_cut_once_at_a_character` | keep: CMD-U-002 (output, cursors and task archives) |
| `output_that_ends_exactly_at_the_limit_is_not_said_to_go_on` | keep: CMD-U-002 (output, cursors and task archives) |
| `nothing_is_gathered_when_no_one_records` | delete: X |
| `computer_dispatch_checks_the_routers_subagent_depth_before_launch` | other: computer use |
| `scheduled_tools_require_a_run_at_dispatch` | other: workflows, Goal and schedules |
| `agent_memory_tools_read_write_and_compare_the_digest_seen_by_each_thread` | other: memory |
| `a_deny_rule_refuses_a_memory_change_without_outside_content` | other: memory |
| `memory_read_bounds_utf8_output_and_marks_only_fully_returned_entries_seen` | other: memory |
| `memory_write_distinguishes_an_oversized_entry_from_a_combined_read_cut` | other: memory |
| `agent_memory_tools_refuse_writes_from_a_replayable_fork_before_opening_the_store` | other: memory |
| `alarm_router_sets_lists_and_cancels_alarms` | other: workflows, Goal and schedules |
| `an_alarm_set_after_a_read_keeps_it_and_is_listed_marked` | other: workflows, Goal and schedules |
| `schedule_router_validates_arguments_before_opening_a_card` | other: workflows, Goal and schedules |
| `schedule_router_treats_null_as_absent_except_to_unpin_a_model` | other: workflows, Goal and schedules |
| `schedule_router_lists_on_a_read_only_store` | other: workflows, Goal and schedules |
| `schedule_router_lists_and_controls_tasks` | other: workflows, Goal and schedules |
| `schedule_router_returns_store_refusals_before_confirmation` | other: workflows, Goal and schedules |
| `custom_agent_launch_uses_advertised_session_definition_after_file_edit` | other: subagents |
| `report_blocker_dispatch_ends_turn_with_blocked_status` | other: turn |
| `report_blocker_dispatch_allows_headless_child_and_refuses_interactive_child` | other: turn |
| `report_blocker_dispatch_continues_on_invalid_question` | other: turn |
| `report_blocker_dispatch_continues_on_invalid_args` | other: turn |

### `crates/orca-runtime/src/tool_turn_tests.rs`

| Test | Disposition |
|---|---|
| `semantic_commit_failure_precedes_closed_sibling_history_recording` | other: conversations on disk |
| `closing_zero_siblings_skips_semantic_commit` | other: conversations on disk |
| `truncated_tool_output_marks_root_task_and_emits_visible_summary` | other: files |
| `tool_service_usage_is_charged_to_tracker_budget_and_usage_stream` | other: usage and cost |
| `the_usage_stream_lists_tool_fees_apart_from_the_total` | other: usage and cost |
| `empty_service_usage_charges_nothing` | other: usage and cost |
| `a_service_fee_over_the_budget_stops_the_next_tool_admission` | other: usage and cost |
| `consecutive_web_fetches_run_in_parallel_when_allowed` | other: files |
| `network_reads_that_need_approval_run_one_by_one` | other: files |
| `a_failing_fetch_does_not_disturb_the_others_order` | other: files |
| `an_indeterminate_fetch_settles_the_batch_before_stopping_later_tools` | other: files |
| `a_write_ends_the_network_batch` | other: files |
| `the_batch_respects_max_read_parallel` | other: files |
| `network_reads_run_in_parallel_under_a_tool_call_budget_that_covers_them` | other: files |
| `a_network_batch_never_starts_a_call_past_the_tool_call_budget` | other: files |
| `a_cost_budget_runs_together_only_the_fetches_whose_fees_fit` | other: usage and cost |
| `fetches_in_a_parallel_batch_are_marked_like_fetches_run_one_by_one` | other: permissions and safety |
| `a_budgeted_network_batch_settles_like_fetches_run_one_by_one` | other: usage and cost |
| `run_tool_turns_charges_a_billed_tool_call` | other: usage and cost |
| `run_tool_turns_closes_unstarted_siblings_when_a_fee_cannot_be_reported` | other: usage and cost |
| `sampling_request_state_advances_over_single_and_batch_tool_requests` | other: files |
| `sampling_request_state_builds_and_advances_dispatch_windows` | other: files |
| `sampling_request_state_records_approval_required_normal_tool_result` | other: permissions and safety |
| `sampling_request_state_returns_subagent_failure_to_the_model` | other: subagents |
| `sampling_request_state_terminalizes_continuation_ownership_violation` | other: permissions and safety |
| `sampling_request_state_records_cancelled_normal_tool_result_as_terminal` | other: stopping |
| `sampling_request_state_returns_for_indeterminate_normal_tool_result` | other: files |
| `record_readonly_batch_results_records_each_tool_message_in_order` | other: files |
| `record_readonly_batch_results_keeps_live_terminals_after_history_failure` | other: conversations on disk |
| `run_normal_tool_turn_executes_and_records_tool_result` | other: turn |
| `run_script_reads_a_real_file_and_returns_only_what_the_script_computed` | other: run_script |
| `a_commands_output_is_recorded_while_it_runs` | delete: CMD-I-004 |
| `run_script_records_each_batch_of_calls_as_it_ends` | other: run_script |
| `run_script_says_when_it_is_turned_off` | other: run_script |
| `a_script_cannot_write_or_read_outside_the_workspace` | other: permissions and safety |
| `a_long_script_result_is_cut_like_any_tool_output` | other: run_script |
| `a_script_stops_at_its_tool_call_limit_and_can_still_answer` | other: run_script |
| `run_normal_tool_turn_preserves_root_task_cancellation_scope` | other: stopping |
| `readonly_tool_batch_uses_the_workspace_path_selected_at_acceptance` | other: permissions and safety |
| `run_readonly_tool_turn_executes_and_records_batch_results` | other: files |
| `run_readonly_tool_turn_returns_cancelled_after_closing_batch` | other: stopping |
| `run_readonly_tool_turn_records_pre_hook_failures_without_panicking` | other: extensions |
| `run_readonly_tool_turn_cancels_blocked_pre_hook_before_tool_start` | other: stopping |
| `child_policy_failure_cancels_unstarted_siblings_and_ends_the_turn` | other: subagents |
| `run_tool_turns_closes_requests_after_subagent_batch_event_io_error` | other: subagents |
| `run_tool_turns_preserves_known_current_result_after_event_io_error` | other: files |
| `run_tool_turns_preserves_invalid_input_after_pre_dispatch_event_io_error` | other: files |
| `run_tool_turns_preserves_readonly_batch_results_after_event_io_error` | other: files |
| `run_tool_turns_degrades_history_and_keeps_sibling_running` | other: conversations on disk |
| `tool_turn_closes_unstarted_siblings_on_cancel` | other: stopping |
| `tool_turn_closes_all_pending_calls_when_cancelled_before_dispatch` | other: stopping |
| `sequential_subagents_stop_after_first_child_crosses_budget` | other: subagents |
| `terminal_tool_turn_carries_status_and_optional_error` | other: turn |

### `crates/orca-runtime/tests/runtime_contracts/shell_session_credentials.rs`

| Test | Disposition |
|---|---|
| `shell_sessions_do_not_inherit_orca_credentials` | delete: CMD-E-008 |

### `crates/orca-runtime/tests/runtime_contracts/task_registry_owner.rs`

| Test | Disposition |
|---|---|
| `resumed_task_is_protected_by_the_resuming_registry` | other: conversations on disk |
| `cross_session_runner_protects_both_running_transitions_until_it_dies` | other: conversations on disk |
| `live_shell_survives_foreign_read_and_second_open_without_a_write` | keep: CMD-U-002 (output, cursors and task archives) |
| `ownerless_record_and_unknown_fields_remain_compatible` | other: conversations on disk |
| `crashed_owner_process_is_recovered_on_next_open` | keep: CMD-U-002 (output, cursors and task archives) |

### `crates/orca-runtime/tests/runtime_host.rs`

| Test | Disposition |
|---|---|
| `actor_owned_events_keep_one_contiguous_sequence_across_operations` | other: protocols |
| `recorded_event_sequence_is_reserved_once_and_restored_across_resume` | other: conversations on disk |
| `recorded_semantic_envelope_is_durable_before_output_delivery` | other: conversations on disk |
| `recorded_transient_deltas_do_not_enter_the_semantic_journal` | other: protocols |
| `forked_event_sequence_resets_for_the_new_thread_identity` | other: conversations on disk |
| `legacy_recorded_thread_without_reservation_starts_at_zero` | other: conversations on disk |
| `headless_session_envelope_owns_events_and_hooks_once_in_order` | other: protocols |
| `headless_session_writer_failure_is_typed_before_turn_execution` | other: protocols |
| `goal_tools_require_persistent_session_before_turn_execution` | other: workflows, Goal and schedules |
| `host_shutdown_joins_headless_session_before_terminal_completion` | other: stopping |
| `operation_completion_is_independent_of_handle_lifetime` | other: protocols |
| `concurrent_start_is_rejected_without_replacing_active_operation` | other: protocols |
| `stale_interrupt_cannot_cancel_a_newer_operation` | other: stopping |
| `interrupt_waits_for_sync_subagent_cleanup_before_accepting_next_turn` | other: stopping |
| `parent_waits_for_async_agent_while_child_thread_remains_addressable` | other: subagents |
| `an_agent_launched_after_a_finished_turn_starts_its_child_thread` | other: subagents |
| `foreground_interrupt_does_not_stop_registered_async_subagent_worker` | other: stopping |
| `hosted_turn_selects_its_own_workspace_for_reads` | other: TUI |
| `hosted_turn_uses_per_turn_config_task_id_and_idle_snapshot` | other: protocols |
| `actor_owned_start_preserves_preloaded_session_usage_and_injected_mcp_registry` | other: extensions |
| `typed_idle_session_commands_mutate_only_actor_owned_state` | other: protocols |
| `idle_session_commands_are_rejected_while_operation_owns_thread` | other: protocols |
| `logical_turn_resume_waits_for_join_and_publishes_one_terminal` | other: conversations on disk |
| `actor_owned_steer_is_operation_fenced_and_drained_once` | other: subagents |
| `a_finished_background_agent_wakes_the_idle_main_thread` | other: subagents |
| `a_due_alarm_wakes_the_idle_main_thread` | other: workflows, Goal and schedules |
| `an_alarm_due_during_a_turn_is_delivered_at_its_next_boundary` | other: workflows, Goal and schedules |
| `alarms_and_finished_agents_share_one_turn` | other: workflows, Goal and schedules |
| `several_due_alarms_arrive_in_due_order_in_one_turn` | other: workflows, Goal and schedules |
| `an_alarm_waits_for_each_gate` | other: workflows, Goal and schedules |
| `continue_releases_an_interrupted_alarm` | other: workflows, Goal and schedules |
| `an_alarm_waits_for_a_pending_approval_and_joins_the_next_request` | other: workflows, Goal and schedules |
| `an_agents_thread_has_no_alarms` | other: workflows, Goal and schedules |
| `the_twenty_first_unattended_wake_is_held` | other: workflows, Goal and schedules |
| `a_held_alarm_is_not_delivered_by_a_wake_for_finished_agents` | other: workflows, Goal and schedules |
| `a_wake_that_cannot_start_is_not_retried_for_the_same_alarms` | other: workflows, Goal and schedules |
| `overdue_alarms_fire_once_a_surface_attaches_after_resume` | other: workflows, Goal and schedules |
| `no_store_means_no_alarms` | other: workflows, Goal and schedules |
| `a_fork_starts_with_no_alarms_and_a_rewind_keeps_them` | other: workflows, Goal and schedules |
| `the_follow_names_the_wakes_reason` | other: workflows, Goal and schedules |
| `an_alarm_due_during_the_last_answer_wakes_after_the_turn` | other: workflows, Goal and schedules |
| `an_alarm_notice_stays_in_the_models_history_after_a_resume` | other: workflows, Goal and schedules |
| `a_turn_that_stops_before_its_request_keeps_the_notice_for_the_next_one` | other: workflows, Goal and schedules |
| `scheduled_background_stops_after_success` | other: workflows, Goal and schedules |
| `scheduled_background_stops_after_provider_failure` | other: workflows, Goal and schedules |
| `scheduled_background_stops_at_time_limit` | other: workflows, Goal and schedules |
| `scheduled_background_stops_on_person_stop` | other: workflows, Goal and schedules |
| `scheduled_background_stops_on_refusal` | other: workflows, Goal and schedules |
| `scheduled_background_stops_on_wake` | other: workflows, Goal and schedules |
| `scheduled_background_stops_on_leaving` | other: workflows, Goal and schedules |
| `scheduled_background_count_is_absent_when_there_is_nothing_to_stop` | other: workflows, Goal and schedules |
| `scheduled_background_cleanup_leaves_ordinary_agents_commands_running` | other: workflows, Goal and schedules |
| `scheduled_run_rejects_workspace_lifetime_before_starting_bash` | other: workflows, Goal and schedules |
| `s80_manual_compaction_text_usage` | other: conversations on disk |
| `s80_manual_compaction_keeps_one_result` | other: conversations on disk |
| `s80_manual_compaction_keeps_multiple_results` | other: conversations on disk |
| `s80_manual_compaction_keeps_failed_result` | other: conversations on disk |
| `s80_manual_compaction_keeps_refused_result` | other: conversations on disk |
| `s80_manual_compaction_keeps_schedule_card` | other: conversations on disk |
| `s80_manual_compaction_keeps_pending_alarm` | other: conversations on disk |
| `s80_manual_compaction_keeps_agent_result` | other: conversations on disk |
| `s80_legacy_completed_manual_can_take_usage_and_compact_again` | other: conversations on disk |
| `schedule_card_saves_committed_call_when_confirmed` | other: workflows, Goal and schedules |
| `schedule_card_saves_committed_call_when_refused` | other: workflows, Goal and schedules |
| `schedule_card_saves_committed_call_when_closed_unanswered` | other: workflows, Goal and schedules |
| `schedule_card_serializes_proposals_handles_refusal_and_rechecks_revision` | other: workflows, Goal and schedules |
| `schedule_card_cancellation_leaves_the_store_empty` | other: workflows, Goal and schedules |
| `schedule_card_updates_a_paused_task_and_unpins_its_model` | other: workflows, Goal and schedules |
| `schedule_card_without_a_recipient_is_a_tool_failure_and_deny_rules_need_no_card` | other: workflows, Goal and schedules |
| `agent_memory_tools_write_without_requesting_approval_in_plan_and_suggest` | other: memory |
| `a_memory_a_fetched_page_asks_for_waits_for_the_person_and_is_not_saved_when_refused` | other: permissions and safety |
| `a_memory_change_after_external_content_with_nobody_to_ask_or_a_deny_rule_is_not_made` | other: permissions and safety |
| `a_search_a_workflow_agent_ran_marks_what_the_parent_reads_even_when_resumed` | other: permissions and safety |
| `a_search_a_scheduled_run_ran_marks_its_report_and_the_turn_that_reads_it` | other: permissions and safety |
| `notes_a_run_wrote_after_a_search_reach_the_next_run_marked` | other: permissions and safety |
| `a_recurring_run_invokes_the_skill_its_task_names_and_not_one_its_notes_name` | other: extensions |
| `an_alarm_set_after_a_search_wakes_a_turn_that_still_counts_the_search` | other: permissions and safety |
| `a_search_a_background_child_ran_marks_its_report_and_the_parent_turn` | other: permissions and safety |
| `what_a_running_child_shows_is_marked_once_it_has_read_outside` | other: permissions and safety |
| `hosted_memory_turn_records_both_calls_and_indexes_the_entry_next_time` | other: memory |
| `hosted_history_search_finds_an_earlier_conversation_but_not_this_one` | other: memory |
| `agent_memory_tools_in_side_use_the_parent_prompt_and_offer_only_reads` | other: memory |
| `schedule_is_omitted_from_a_hosted_side_conversation` | other: workflows, Goal and schedules |
| `schedule_card_confirms_from_the_current_clock_in_each_mode` | other: workflows, Goal and schedules |
| `scheduled_run_writes_under_plan_and_uses_the_live_model` | other: workflows, Goal and schedules |
| `scheduled_notes_replace_text_and_reject_oversize_or_deleted_task` | other: workflows, Goal and schedules |
| `scheduled_silence_applies_only_to_a_successful_run` | other: workflows, Goal and schedules |
| `scheduled_approval_refusal_never_requests_again` | other: workflows, Goal and schedules |
| `scheduled_refusal_settlement_does_not_slow_as_runs_accumulate` | other: workflows, Goal and schedules |
| `scheduled_shell_approval_refusal_never_requests_again_on_native_sandbox` | other: permissions and safety |
| `scheduled_calls_rejected_before_a_handler_fail_promptly` | other: workflows, Goal and schedules |
| `scheduled_git_write_refuses_on_native_sandbox` | other: permissions and safety |
| `scheduled_shell_network_fails_and_continues_on_native_sandbox` | other: permissions and safety |
| `a_fork_starts_without_tasks_or_their_directory` | other: conversations on disk |
| `restores_once_and_the_flag_off_preserves_the_snapshot` | other: conversations on disk |
| `due_run_reports_usage_and_delivers_while_idle` | other: workflows, Goal and schedules |
| `a_restored_report_is_delivered_on_the_first_idle_pass` | other: workflows, Goal and schedules |
| `idle_delivery_retries_a_failed_transcript_append` | other: workflows, Goal and schedules |
| `a_report_at_a_tool_boundary_and_a_report_after_the_last_request` | other: workflows, Goal and schedules |
| `busy_paused_main_with_alarms_held_still_runs_a_due_task` | other: workflows, Goal and schedules |
| `detached_pass_leaves_due_time_and_reattach_makes_up_once` | other: workflows, Goal and schedules |
| `full_scope_skips_without_a_task_and_failed_launch_releases_its_slot` | other: workflows, Goal and schedules |
| `schedule_run_now_returns_each_attempt_to_the_model` | other: workflows, Goal and schedules |
| `schedule_run_now_returns_the_attempt_the_actor_admitted` | other: workflows, Goal and schedules |
| `schedule_run_now_does_not_claim_a_failed_attempt_was_recorded_before_settlement` | other: workflows, Goal and schedules |
| `wake_waits_for_the_worker_end_without_recording_overlaps` | other: workflows, Goal and schedules |
| `wake_restarts_the_interrupted_run_and_makes_up_due_work_once` | other: workflows, Goal and schedules |
| `timeouts_pause_after_three_and_manual_run_can_stop_a_paused_task` | other: workflows, Goal and schedules |
| `provider_failure_settles_the_registry_as_failed` | other: workflows, Goal and schedules |
| `ended_run_threads_are_kept_per_task_until_replaced_deleted_or_leaving` | other: workflows, Goal and schedules |
| `clearing_history_closes_the_kept_ended_run_and_preserves_a_live_run` | other: workflows, Goal and schedules |
| `model_can_inspect_and_stop_a_run_but_cannot_steer_or_continue_it` | other: workflows, Goal and schedules |
| `scheduled_child_has_marker_before_first_request` | other: workflows, Goal and schedules |
| `ordinary_child_has_no_scheduled_run_marker` | other: workflows, Goal and schedules |
| `a_scheduled_child_that_finishes_after_owner_shutdown_is_reaped` | other: workflows, Goal and schedules |
| `token_cancel_leave_and_shutdown_record_one_interruption` | other: stopping |
| `a_finished_agent_leaves_the_main_thread_idle_when_nothing_is_owed_or_the_user_paused` | other: subagents |
| `a_finished_background_agent_does_not_wake_a_thread_nothing_observes` | other: subagents |
| `a_wake_that_leaves_the_results_owed_is_not_repeated_until_another_agent_finishes` | other: subagents |
| `a_finished_background_agent_waits_while_the_surface_shows_another_thread` | other: subagents |
| `steer_a_finished_turn_never_applied_runs_as_the_next_turn` | other: subagents |
| `cancelled_generation_persists_unconsumed_steer_input` | other: conversations on disk |
| `an_unread_steer_kept_across_an_interrupt_is_saved_as_a_steer` | other: conversations on disk |
| `a_resource_in_a_steer_kept_across_an_interrupt_is_read_by_the_turn` | other: extensions |
| `shutdown_joins_current_generation_without_starting_queued_resume` | other: stopping |
| `headless_session_rejects_generation_resume` | other: conversations on disk |
| `thread_shutdown_cancels_and_joins_active_operation` | other: stopping |
| `host_shutdown_cancels_and_joins_every_thread_actor` | other: stopping |
| `dropping_host_cancels_and_joins_active_operation` | other: stopping |
| `event_subscriber_disconnect_is_failure_not_cancellation` | other: protocols |
| `operation_panic_has_one_terminal_and_actor_reclaims_thread_state` | other: protocols |
| `default_executor_delegates_to_runtime_thread_turn_executor` | other: protocols |
| `canonical_hosted_turn_emits_context_budget_before_turn_start` | other: turn |
| `canonical_hosted_bash_streams_output_before_tool_terminal` | delete: CMD-I-004 |
| `untracked_hosted_turn_does_not_recount_an_earlier_child_write` | other: turn |
| `canonical_hosted_edit_emits_committed_diff` | other: files |
| `canonical_hosted_pinned_prompt_preserves_previous_user_backtrack_target` | other: conversations on disk |
| `canonical_hosted_task_metadata_owns_one_main_session_lifecycle` | other: conversations on disk |
| `canonical_hosted_task_event_failure_closes_registry_task` | other: conversations on disk |
| `canonical_hosted_default_turn_does_not_emit_main_session_task_events` | other: conversations on disk |
| `generation_scoped_approval_handler_controls_canonical_tool_execution` | other: permissions and safety |
| `request_scoped_approval_handler_remains_the_hosted_fallback` | other: permissions and safety |
| `interrupting_generation_scoped_approval_wait_cancels_only_that_operation` | other: stopping |
| `canonical_turn_can_suspend_one_in_flight_provider_without_committing_terminal_state` | other: model |
| `runtime_host_owns_suspended_provider_and_releases_actor_for_the_next_turn` | other: model |
| `background_controller_trace_equivalence` | other: protocols |
| `provider_background_handoff_keeps_one_thread_event_sequence` | other: model |
| `runtime_host_shutdown_cancels_and_joins_suspended_provider_work` | other: stopping |
| `runtime_host_commits_background_provider_usage_once` | other: usage and cost |
| `runtime_host_owns_turn_launched_workflow_until_shutdown` | other: workflows, Goal and schedules |
| `runtime_host_launches_saved_workflow_without_blocking_the_next_turn` | other: workflows, Goal and schedules |
| `workflow_capacity_cleanup_keeps_the_thread_event_sequence` | other: workflows, Goal and schedules |
| `runtime_host_shutdown_cancels_and_joins_saved_workflow` | other: workflows, Goal and schedules |
| `runtime_host_rejects_saved_workflow_before_launch_when_background_capacity_is_exhausted` | other: workflows, Goal and schedules |
| `test_home_uses_the_same_directory_as_runtime_startup` | other: conversations on disk |
| `goal_store_wait_does_not_block_thread_actor` | other: workflows, Goal and schedules |
| `capability_controller_trace_equivalence` | other: protocols |
| `turn_with_goal_usage_tracking_accounts_tokens_and_flips_budget_limited` | other: workflows, Goal and schedules |
| `composite_goal_run_marks_automatic_outer_turn_as_continuation` | other: workflows, Goal and schedules |
| `goal_controller_trace_equivalence` | other: workflows, Goal and schedules |
| `interrupting_active_goal_run_persists_user_pause_before_cancellation` | other: workflows, Goal and schedules |
| `panicking_goal_run_settles_outer_turn_and_fails_closed_to_paused` | other: workflows, Goal and schedules |
| `failing_goal_run_settles_outer_turn_and_fails_closed_to_paused` | other: workflows, Goal and schedules |
| `shutting_down_active_goal_run_persists_pause_before_cancel_and_join` | other: workflows, Goal and schedules |
| `first_runtime_owner_recovers_stale_run_and_publishes_semantic_event` | other: workflows, Goal and schedules |
| `goal_run_rejects_automatic_continuation_in_plan_mode` | other: workflows, Goal and schedules |
| `goal_run_persists_late_user_input_and_yields_continuation` | other: workflows, Goal and schedules |
| `turn_without_goal_usage_tracking_does_not_account` | other: workflows, Goal and schedules |
| `failed_goal_generation_stalls_active_goal_and_clears_context` | other: workflows, Goal and schedules |
| `applied_idle_rewind_emits_one_session_rewind_stream_event` | other: conversations on disk |

### `crates/orca-runtime/tests/task_output_store.rs`

| Test | Disposition |
|---|---|
| `task_output_store_reads_delta_and_tail_without_splitting_utf8` | keep: CMD-U-002 (output, cursors and task archives) |
| `task_output_store_skips_partial_utf8_at_delta_start` | keep: CMD-U-002 (output, cursors and task archives) |
| `task_output_store_advances_when_delta_cap_splits_first_utf8_codepoint` | keep: CMD-U-002 (output, cursors and task archives) |
| `task_output_store_retains_bounded_tail_and_reports_omitted_prefix` | keep: CMD-U-002 (output, cursors and task archives) |
| `task_output_store_trims_to_utf8_boundary_when_cap_splits_multibyte_character` | keep: CMD-U-002 (output, cursors and task archives) |
| `task_output_store_remove_drops_task_buffer` | delete: X |
| `shell_session_writes_process_output_to_task_output_store` | delete: CMD-I-006 |
| `shell_session_evicts_completed_process_output_from_task_output_store` | delete: X |
| `shell_session_evicts_completed_process_output_when_read_observes_exit` | delete: X |
| `shell_session_reap_completed_removes_process_output_from_task_output_store` | delete: X |
| `shell_session_evicts_stopped_process_output_from_task_output_store` | delete: X |
| `shell_session_reports_when_retained_output_omits_prefix` | keep: CMD-U-002 (output, cursors and task archives) |
| `persistent_shell_archives_large_live_output_and_reopens_after_completion` | keep: CMD-U-002 (output, cursors and task archives) |
| `persistent_shell_rejects_unsafe_archive_before_starting_process` | keep: CMD-U-002 (output, cursors and task archives) |
| `shell_task_registry_override_owns_archive_even_with_same_session_id` | keep: CMD-U-002 (output, cursors and task archives) |

### `crates/orca-tools/src/bash.rs`

| Test | Disposition |
|---|---|
| `streaming_reader_io_failure_is_returned` | keep: CMD-U-004 (shell selection and process I/O) |
| `streaming_reader_panic_is_returned` | keep: CMD-U-004 (shell selection and process I/O) |
| `shell_children_do_not_inherit_orca_credentials` | delete: CMD-E-008 |
| `shell_children_do_not_inherit_launch_markers` | delete: CMD-E-008 |
| `streaming_reports_output_chunks_and_final_result` | delete: CMD-I-004 |
| `streaming_large_unterminated_output_is_bounded_before_result_truncation` | other: files |
| `host_bash_fixture_does_not_inherit_open_stdin` | other: stopping |
| `bash_commands_receive_eof_on_stdin_instead_of_inheriting_terminal` | delete: CMD-E-011 |
| `streaming_respects_shell_timeout_and_returns_partial_output` | delete: CMD-E-005 |
| `noisy_streaming_timeout_does_not_deadlock_reader_shutdown` | delete: CMD-E-005 |
| `escaped_session_descendant_cannot_deadlock_stream_shutdown` | keep: CMD-U-004 (shell selection and process I/O) |
| `escaped_stream_pipe_holder_helper` | keep: CMD-U-004 (shell selection and process I/O) |
| `bash_wait_observes_cancel_callback` | other: stopping |
| `bash_wait_preserves_one_shot_cancel_observation` | other: stopping |
| `streaming_bash_wait_observes_cancel_callback` | other: stopping |
| `streaming_completed_process_wins_cancellation_observed_during_callback` | other: stopping |
| `streaming_bash_keeps_polling_cancel_after_output_closes` | other: stopping |
| `noisy_streaming_cancel_does_not_deadlock_reader_shutdown` | other: stopping |
| `bash_command_allows_additional_working_directory_writes` | other: permissions and safety |

### `crates/orca-tools/src/deepseek_web.rs`

| Test | Disposition |
|---|---|
| `access_requires_official_https_endpoint_and_a_key` | keep: CMD-U-006 (search and the DeepSeek client) |
| `access_debug_redacts_the_key` | other: permissions and safety |
| `deepseek_http_errors_map_to_readable_messages` | delete: CMD-I-012 |
| `deepseek_fetch_posts_url_and_returns_markdown` | delete: CMD-I-012 |
| `deepseek_fetch_without_content_is_a_failure` | keep: CMD-U-006 (search and the DeepSeek client) |
| `deepseek_redirects_are_not_followed` | other: permissions and safety |
| `deepseek_error_messages_never_echo_the_key` | other: permissions and safety |
| `deepseek_network_errors_say_what_went_wrong` | keep: CMD-U-006 (search and the DeepSeek client) |
| `the_key_is_masked_before_the_message_is_cut` | other: permissions and safety |
| `ocr_upload_picks_a_boundary_the_file_does_not_contain` | keep: CMD-U-006 (search and the DeepSeek client) |
| `ocr_upload_refuses_a_file_past_the_limit` | keep: CMD-U-006 (search and the DeepSeek client) |
| `ocr_upload_reads_into_one_buffer` | delete: X |
| `ocr_posts_multipart_file_and_purpose` | delete: CMD-I-015 |
| `ocr_file_names_cannot_break_out_of_their_header` | keep: CMD-U-006 (search and the DeepSeek client) |
| `ocr_pages_keep_their_order_and_say_when_one_is_cut_short` | keep: CMD-U-006 (search and the DeepSeek client) |
| `ocr_numbers_pages_by_their_index` | delete: CMD-I-015 |
| `ocr_reports_a_bare_string_error` | delete: CMD-I-015 |
| `ocr_reports_a_result_that_never_came` | delete: CMD-I-015 |
| `ocr_ignores_an_empty_error_field` | delete: CMD-I-015 |
| `ocr_reports_an_error_sent_after_the_status` | delete: CMD-I-015 |
| `ocr_text_drops_layout_tokens` | keep: CMD-U-006 (search and the DeepSeek client) |

### `crates/orca-tools/src/external_source.rs`

| Test | Disposition |
|---|---|
| `a_page_or_search_that_came_back_names_its_tool_and_url` | delete: CMD-I-010 |
| `anything_an_mcp_server_answers_names_the_server` | other: extensions |
| `a_tool_is_not_judged_by_a_name_like_risso_s_loader` | other: extensions |
| `workspace_and_shell_results_are_not_external` | delete: CMD-I-010 |
| `a_page_fetched_through_the_registry_is_external` | delete: CMD-I-010 |

### `crates/orca-tools/src/lib.rs`

| Test | Disposition |
|---|---|
| `a_file_used_as_a_directory_is_an_error` | other: files |
| `a_missing_intermediate_directory_is_an_error` | other: files |
| `an_empty_path_means_the_workspace_root` | other: files |
| `relative_targets_are_normalized_against_verbatim_workspace_spellings` | other: files |
| `windows_resolver_accepts_relative_targets_from_a_verbatim_workspace` | other: files |
| `verbatim_and_normal_windows_paths_compare_equal` | other: files |
| `verbatim_unc_and_unc_compare_equal` | other: files |
| `drive_relative_paths_are_refused` | other: permissions and safety |
| `macos_read_resolver_accepts_equivalent_root_spellings_by_identity` | other: files |
| `windows_resolver_accepts_normal_and_verbatim_paths_with_mixed_separators` | other: files |
| `windows_write_rules_meet_a_file_however_its_absolute_path_is_written` | other: permissions and safety |
| `writes_refuse_a_workspace_replaced_by_a_link` | other: permissions and safety |
| `windows_writes_refuse_a_workspace_replaced_by_a_junction` | other: permissions and safety |
| `windows_workspace_reads_refuse_a_swapped_root_junction` | other: permissions and safety |
| `windows_workspace_reads_refuse_a_spill_junction_swap` | other: permissions and safety |
| `windows_unc_paths_use_the_workspace_spelling` | other: files |
| `a_directory_swapped_for_a_link_after_resolution_is_refused` | other: permissions and safety |
| `a_workspace_swapped_for_a_link_before_the_first_read_is_refused` | other: permissions and safety |
| `a_recloned_workspace_at_the_same_path_keeps_working` | other: files |
| `a_new_session_after_a_reclone_reads_normally` | other: files |
| `a_workspace_root_swapped_after_resolution_is_refused` | other: permissions and safety |
| `an_outward_link_in_a_parent_is_refused` | other: permissions and safety |
| `micro_compact_preserves_head_and_tail` | other: files |
| `default_registry_exposes_builtin_tool_metadata` | other: permissions and safety |
| `registry_control_semantics_resolves_registered_identity_and_aliases` | other: stopping |
| `registry_resolves_list_files_to_discovery_capabilities` | other: files |
| `model_visible_tools_hide_list_files_after_glob_exists` | other: files |
| `request_user_input_is_not_registered_after_canonical_name_migration` | other: protocols |
| `ask_user_question_tool_exposes_structured_questionnaire_contract` | other: protocols |
| `skill_tools_are_model_visible_readonly_tools` | other: extensions |
| `mcp_tool_execution_observes_cancel_callback` | other: stopping |
| `a_server_tool_named_load_tools_is_marked_and_risso_s_loader_is_not` | other: extensions |
| `execute_with_mcp_passes_registry_to_resource_tools` | other: extensions |
| `list_mcp_resources_reports_partial_resource_errors` | other: extensions |
| `list_mcp_resources_reports_registry_initialization_errors` | other: extensions |
| `list_mcp_resource_templates_reports_partial_template_errors` | other: extensions |
| `list_mcp_resource_templates_reports_registry_initialization_errors` | other: extensions |
| `external_tool_cannot_shadow_builtin_list_files_alias` | other: extensions |
| `external_tool_runs_to_completion_without_an_administrator_cap` | other: extensions |
| `external_tool_stops_at_the_administrator_cap` | other: extensions |
| `readonly_batch_ignores_caller_supplied_write_action_for_read_tool` | other: files |
| `canonical_action_kind_ignores_caller_supplied_read_for_shell` | other: permissions and safety |
| `registry_executes_glob_with_pattern_and_path` | other: files |
| `registry_executes_glob_with_workspace_prefixed_pattern_from_dot_path` | other: files |
| `registry_executes_glob_with_no_matches` | other: files |
| `registry_executes_glob_with_fuzzy_query` | other: files |
| `registry_exposes_glob_fuzzy_schema` | other: files |
| `registry_executes_glob_with_truncated_kind` | other: files |
| `registry_executes_builtin_tool_by_registered_name` | other: files |

### `crates/orca-tools/src/ocr_disk_cache.rs`

| Test | Disposition |
|---|---|
| `prune_keeps_the_newest_entries_under_the_cap` | keep: CMD-U-007 (OCR caches) |
| `concurrent_stores_of_one_entry_leave_it_whole` | keep: CMD-U-007 (OCR caches) |
| `stored_entries_are_owner_only` | keep: CMD-U-007 (OCR caches) |
| `a_hit_counts_as_a_use` | keep: CMD-U-007 (OCR caches) |
| `the_content_key_comes_from_the_uploaded_bytes` | keep: CMD-U-007 (OCR caches) |
| `the_cache_key_keeps_its_v1_bytes` | keep: CMD-U-007 (OCR caches) |
| `what_an_entry_holds_is_pinned_to_the_cache_version` | keep: CMD-U-007 (OCR caches) |
| `prune_removes_temp_files_a_killed_writer_left` | keep: CMD-U-007 (OCR caches) |

### `crates/orca-tools/src/process.rs`

| Test | Disposition |
|---|---|
| `orca_helper_processes_do_not_inherit_orca_credentials` | other: permissions and safety |
| `unavailable_sandbox_error_includes_backend_and_probe_reason` | other: permissions and safety |
| `shell_command_uses_the_resolved_windows_dialect` | keep: CMD-U-004 (shell selection and process I/O) |
| `child_output_is_bounded_at_ingress_with_exact_omission_counts` | other: files |
| `bounded_line_reader_caps_newline_free_stdout` | other: conversations on disk |
| `bounded_line_collector_error_still_drains_and_reaps` | other: conversations on disk |
| `inherited_pipe_descendant_cannot_extend_wait_past_deadline` | delete: CMD-U-004 (`process.rs::escaped_session_descendant_cannot_extend_wait_past_deadline`) |
| `escaped_session_descendant_cannot_extend_wait_past_deadline` | keep: CMD-U-004 (shell selection and process I/O) |
| `escaped_pipe_holder_helper` | keep: CMD-U-004 (shell selection and process I/O) |
| `reader_io_failure_is_returned` | keep: CMD-U-004 (shell selection and process I/O) |
| `reader_panic_is_returned` | keep: CMD-U-004 (shell selection and process I/O) |
| `ordinary_child_exit_leaves_a_descendant_that_ignores_term_running` | other: stopping |
| `deadlines_and_cancellation_stop_descendants_after_the_leader_exits` | other: stopping |
| `force_kill_stops_a_registered_process_group` | other: stopping |
| `escaped_descendant_writing_to_the_pipe_cannot_outlive_the_drain_timeout` | keep: CMD-U-004 (shell selection and process I/O) |
| `completed_process_wins_cancellation_observed_during_callback` | other: stopping |

### `crates/orca-tools/src/read_document.rs`

| Test | Disposition |
|---|---|
| `in_workspace_links_still_read` | other: permissions and safety (workspace boundaries. read_document returns OCR text through an inward link. FILE-E-002 checks that the file opens.) |
| `read_document_reads_a_pdf_through_ocr` | keep: CMD-U-006 (search and the DeepSeek client) |
| `read_document_says_when_pages_are_missing` | delete: CMD-I-015 |
| `read_document_reports_the_pages_deepseek_bills` | other: usage and cost |
| `a_cached_read_is_not_billed` | other: usage and cost |
| `parallel_reads_of_one_document_share_one_recognition` | keep: CMD-U-007 (OCR caches) |
| `a_waiting_read_can_be_cancelled` | other: stopping |
| `a_failed_recognition_lets_the_next_read_try_again` | delete: CMD-I-016 |
| `a_read_waiting_on_a_failed_recognition_gets_its_failure` | keep: CMD-U-007 (OCR caches) |
| `a_waiting_read_takes_over_when_the_recognizing_read_is_cancelled` | keep: CMD-U-007 (OCR caches) |
| `a_cancelled_read_neither_claims_nor_reads_the_file` | other: stopping |
| `a_read_cancelled_while_it_loads_the_file_does_not_hash_it` | other: stopping |
| `a_recognition_on_disk_serves_a_copy_of_the_file` | delete: CMD-I-016 |
| `a_partial_or_empty_recognition_stays_off_disk` | keep: CMD-U-007 (OCR caches) |
| `a_corrupt_disk_entry_is_recognized_again` | keep: CMD-U-007 (OCR caches) |
| `the_disk_cache_is_skipped_when_it_cannot_be_written` | keep: CMD-U-007 (OCR caches) |
| `read_document_is_cached` | delete: CMD-I-015 |
| `ocr_cache_keeps_the_most_recent_documents` | keep: CMD-U-007 (OCR caches) |
| `read_document_without_access_explains_what_it_needs` | delete: CMD-E-021 |
| `read_document_reports_a_missing_file_as_missing` | delete: CMD-E-021 |
| `read_document_sends_text_files_to_read_file` | delete: CMD-E-021 |
| `read_document_refuses_files_over_100_mib` | delete: CMD-I-016 |
| `read_document_can_be_cancelled_before_the_upload` | other: stopping |
| `read_document_runs_inside_a_blocking_task` | delete: CMD-I-015 |

### `crates/orca-tools/src/registry_tests.rs`

| Test | Disposition |
|---|---|
| `a_large_mcp_result_is_saved_and_pointed_to` | other: permissions and safety |
| `a_storage_failure_keeps_the_original_result` | keep: CMD-U-008 (spill previews and storage failures) |
| `read_file_reads_a_spill_file_with_offset_and_limit` | delete: CMD-E-023 |
| `grep_searches_a_spill_file` | delete: CMD-E-023 |
| `grep_matches_beyond_the_start_of_a_long_spill_line` | delete: CMD-E-023 |
| `a_symlink_in_the_spill_dir_is_refused` | other: permissions and safety |
| `spill_reads_and_writes_refuse_a_linked_ancestor` | other: permissions and safety |
| `spill_saves_the_history_redacted_result` | delete: CMD-E-023 |
| `read_file_pages_a_single_long_spill_line_by_byte` | delete: CMD-E-023 |
| `the_threshold_is_exclusive` | delete: CMD-I-017 |
| `computer_description_keeps_named_apps_in_the_gui_and_stays_short` | other: computer use |
| `memory_read_description_explains_keywords_separated_by_spaces` | other: memory |
| `history_search_is_a_read_only_tool_offered_with_memory` | other: memory |
| `memory_write_description_asks_for_the_rule_in_the_description` | other: memory |
| `computer_type_schema_exposes_literal_input_rules_to_the_model` | other: computer use |
| `computer_tool_has_the_direct_conservative_contract` | other: computer use |
| `mcp_cancellation_mapping_requires_exact_error_and_observation` | other: stopping |
| `an_mcp_result_with_images_completes_with_them` | other: extensions |
| `a_read_only_mcp_tool_is_a_read_action` | other: extensions |
| `registry_hands_deepseek_access_to_web_search` | delete: CMD-I-013 |
| `billed_tools_stay_outside_the_read_batch` | other: usage and cost |
| `registry_hands_deepseek_access_to_read_document` | delete: CMD-I-015 |
| `read_document_is_a_network_tool_outside_the_read_batch` | other: permissions and safety |
| `web_search_schema_exposes_fresh_days` | other: files |
| `registry_control_semantics_are_conservative_by_resolved_identity` | other: stopping |
| `git_status_is_refused_outside_the_runtime` | other: permissions and safety |
| `registry_rejects_arguments_that_do_not_match_tool_schema` | other: files |
| `update_goal_schema_accepts_structured_evidence_and_blocker` | other: workflows, Goal and schedules |
| `registry_rejects_glob_arguments_that_match_no_any_of_branch` | other: files |
| `update_plan_accepts_null_explanation` | other: TUI |
| `validation_errors_teach_allowed_and_required_properties` | other: files |
| `validator_rejects_arguments_that_match_multiple_one_of_branches` | other: files |
| `validator_accepts_arguments_that_match_any_of_branch` | other: files |
| `validator_rejects_arguments_that_match_no_any_of_branch` | other: files |
| `run_script_is_a_read_only_tool_the_read_batch_never_takes` | other: permissions and safety |
| `run_script_outside_the_runtime_says_so` | other: run_script |
| `workflow_mailbox_tools_have_autoedit_safe_action_kinds` | other: workflows, Goal and schedules |
| `workflow_task_list_tools_have_autoedit_safe_action_kinds` | other: workflows, Goal and schedules |
| `package3_task_tools_are_model_visible_with_safe_action_kinds` | other: files |
| `bash_is_the_only_model_visible_command_entry_point` | other: files |
| `bash_schema_separates_waiting_from_the_execution_deadline` | other: files |
| `workflow_and_subagent_schemas_document_runtime_contracts` | other: subagents |
| `subagent_schema_offers_a_reasoning_effort_for_the_child` | other: subagents |
| `workflow_draft_save_scope_names_the_orca_homes_workflows_directory` | other: workflows, Goal and schedules |
| `request_permissions_tool_is_model_visible_runtime_special` | other: permissions and safety |
| `mcp_resource_tools_are_model_visible_readonly_tools` | other: extensions |
| `mcp_resource_tools_use_risso_in_login_errors_on_an_orca_launch` | other: extensions |
| `a_cut_short_resource_list_of_one_server_tells_the_model` | other: extensions |
| `a_cut_short_template_list_of_one_server_tells_the_model` | other: extensions |
| `the_list_of_one_server_has_the_shape_of_the_list_of_all_servers` | other: extensions |
| `a_list_of_one_server_that_cannot_be_read_still_fails_the_call` | other: extensions |
| `a_cancelled_list_is_cancelled_with_or_without_a_server` | other: stopping |
| `request_permissions_schema_accepts_null_overlay_sections` | other: permissions and safety |

### `crates/orca-tools/src/schema.rs`

| Test | Disposition |
|---|---|
| `requested_targets_identify_resources_skills_and_workflows` | other: permissions and safety |
| `inline_workflow_target_cannot_match_permission_patterns` | other: permissions and safety |
| `subagent_policy_does_not_grant_unlisted_external_tools` | other: subagents |
| `report_blocker_is_exposed_only_by_the_base_policy` | other: turn |
| `web_search_fresh_days_is_coerced_before_schema_validation` | delete: CMD-I-014 |
| `normalizes_plan_boolean_status_flags` | other: TUI |
| `an_mcp_call_targets_its_own_tool_name` | other: permissions and safety |
| `command_and_task_tools_extract_a_stable_target` | other: permissions and safety |

### `crates/orca-tools/src/spill.rs`

| Test | Disposition |
|---|---|
| `spill_preview_uses_the_redacted_result` | delete: CMD-E-023 |
| `raw_tool_text_with_forged_nested_blocks_spills_on_a_small_stack` | other: permissions and safety |
| `a_redacted_result_that_fits_stays_inline` | keep: CMD-U-008 (spill previews and storage failures) |

### `crates/orca-tools/src/update_plan.rs`

| Test | Disposition |
|---|---|
| `parses_valid_plan` | other: TUI |
| `rejects_empty_step` | other: TUI |
| `accepts_empty_plan` | other: TUI |
| `handles_special_characters_in_step` | other: TUI |
| `format_success_echoes_plan_state` | other: TUI |
| `format_context_message_marks_current_plan_state` | other: TUI |
| `serializes_null_explanation` | other: TUI |
| `parses_boolean_flags_without_status` | other: TUI |
| `parses_redundant_boolean_flags_alongside_status` | other: TUI |
| `normalize_maps_flags_and_strips_unknown_keys` | other: TUI |
| `normalize_returns_none_for_clean_arguments` | other: TUI |
| `normalize_ignores_false_flags_and_keeps_valid_status` | other: TUI |
| `normalize_derives_status_when_existing_value_invalid` | other: TUI |

### `crates/orca-tools/src/web_fetch.rs`

| Test | Disposition |
|---|---|
| `a_large_web_fetch_result_is_saved` | delete: CMD-E-022 |
| `normalise_url_upgrades_http_to_https` | keep: CMD-U-005 (page handling and URL rules) |
| `normalise_url_rejects_credentials` | delete: CMD-E-018 |
| `normalise_url_rejects_single_label_host` | delete: CMD-E-018 |
| `normalise_url_rejects_single_label_host_with_trailing_dot` | delete: CMD-E-018 |
| `normalise_url_rejects_non_http_scheme` | delete: CMD-E-018 |
| `is_permitted_redirect_allows_www_addition` | keep: CMD-U-005 (page handling and URL rules) |
| `is_permitted_redirect_blocks_cross_origin` | keep: CMD-U-005 (page handling and URL rules) |
| `is_permitted_redirect_blocks_protocol_downgrade` | keep: CMD-U-005 (page handling and URL rules) |
| `html_to_text_extracts_title_and_strips_tags` | keep: CMD-U-005 (page handling and URL rules) |
| `html_to_text_removes_script_and_style_blocks` | keep: CMD-U-005 (page handling and URL rules) |
| `html_to_text_decodes_entities` | keep: CMD-U-005 (page handling and URL rules) |
| `html_to_text_passthrough_for_plain_text` | keep: CMD-U-005 (page handling and URL rules) |
| `apply_prompt_filter_keeps_matching_paragraphs` | keep: CMD-U-005 (page handling and URL rules) |
| `apply_prompt_filter_returns_all_when_no_match` | keep: CMD-U-005 (page handling and URL rules) |
| `apply_prompt_filter_noop_when_prompt_absent` | keep: CMD-U-005 (page handling and URL rules) |
| `retry_decision_skips_rejections_missing_pages_and_private_hosts` | keep: CMD-U-005 (page handling and URL rules) |
| `empty_extraction_is_retried` | delete: CMD-I-012 |
| `app_shell_page_has_no_readable_body` | keep: CMD-U-005 (page handling and URL rules) |
| `cross_origin_redirect_is_rejected_and_never_sent_to_deepseek` | delete: CMD-I-012 |
| `redirect_loop_is_rejected_and_never_sent_to_deepseek` | delete: CMD-I-012 |
| `direct_requests_identify_orca` | delete: CMD-E-016 |
| `refused_connection_reports_the_reason_and_cause` | keep: CMD-U-005 (page handling and URL rules) |
| `missing_page_is_never_sent_to_deepseek` | delete: CMD-I-012 |
| `fallback_output_starts_with_note_and_applies_prompt_filter` | delete: CMD-I-012 |
| `cancelled_local_fetch_is_not_retried` | other: stopping |
| `cancelling_during_the_deepseek_retry_cancels_the_fetch` | other: stopping |
| `unreadable_page_notes_a_failed_retry` | keep: CMD-U-005 (page handling and URL rules) |
| `both_failures_are_reported_together` | delete: CMD-I-012 |
| `a_page_from_deepseek_is_one_billed_fetch` | other: usage and cost |
| `a_direct_page_is_not_billed` | other: usage and cost |
| `a_failed_deepseek_retry_is_not_billed` | other: usage and cost |
| `without_deepseek_access_errors_are_unchanged` | delete: CMD-E-017 |

### `crates/orca-tools/src/web_search.rs`

| Test | Disposition |
|---|---|
| `web_search_cancellation_preempts_http_timeout` | delete: CMD-E-019 |
| `parses_json_args` | delete: CMD-I-013 |
| `parses_target_fallback` | delete: X |
| `parses_recency_intent_query_with_month_freshness` | keep: CMD-U-006 (search and the DeepSeek client) |
| `brave_query_params_include_inferred_freshness` | keep: CMD-U-006 (search and the DeepSeek client) |
| `fresh_days_maps_to_brave_codes_and_custom_ranges` | keep: CMD-U-006 (search and the DeepSeek client) |
| `fresh_days_accepts_whole_and_fractional_numbers` | keep: CMD-U-006 (search and the DeepSeek client) |
| `fresh_days_accepts_numeric_strings_and_clamps` | keep: CMD-U-006 (search and the DeepSeek client) |
| `legacy_freshness_codes_still_parse` | keep: CMD-U-006 (search and the DeepSeek client) |
| `fresh_days_wins_over_legacy_freshness` | keep: CMD-U-006 (search and the DeepSeek client) |
| `explicit_fresh_days_wins_over_inferred_keywords` | keep: CMD-U-006 (search and the DeepSeek client) |
| `inferred_recency_understands_today_and_chinese_keywords` | keep: CMD-U-006 (search and the DeepSeek client) |
| `exa_query_describes_day_windows_and_ranges` | keep: CMD-U-006 (search and the DeepSeek client) |
| `deepseek_ignores_inferred_recency` | delete: CMD-I-014 |
| `ambiguous_chinese_words_do_not_imply_recency` | keep: CMD-U-006 (search and the DeepSeek client) |
| `deepseek_search_with_results_is_one_billed_search` | other: usage and cost |
| `an_empty_deepseek_search_is_not_billed` | other: usage and cost |
| `deepseek_search_counts_results_it_drops` | other: usage and cost |
| `a_failed_deepseek_search_answered_by_exa_is_not_billed` | other: usage and cost |
| `a_brave_redirect_is_not_followed_with_the_key` | other: permissions and safety |
| `deepseek_search_posts_query_with_recency_operator_and_bearer_key` | delete: CMD-I-014 |
| `deepseek_titles_are_flattened_to_one_line` | delete: CMD-I-014 |
| `deepseek_summaries_are_flattened_to_one_paragraph` | delete: CMD-I-014 |
| `deepseek_search_formats_date_and_caps_summary_at_800_chars` | delete: CMD-I-014 |
| `deepseek_query_with_operators_stays_within_128_chars` | keep: CMD-U-006 (search and the DeepSeek client) |
| `auto_backend_prefers_brave_then_deepseek_then_exa` | delete: CMD-I-013 |
| `deepseek_failure_falls_back_to_exa_with_note` | delete: CMD-I-013 |
| `deepseek_and_exa_failures_are_reported_together` | delete: CMD-I-013 |
| `empty_deepseek_results_do_not_fall_back` | delete: CMD-I-013 |
| `exa_query_includes_recency_window_when_backend_has_no_freshness_arg` | keep: CMD-U-006 (search and the DeepSeek client) |
| `parse_exa_text_results_extracts_entries` | keep: CMD-U-006 (search and the DeepSeek client) |
| `parse_exa_response_handles_sse_format` | keep: CMD-U-006 (search and the DeepSeek client) |

### `tests/cli_contracts/acp_daemon.rs`

| Test | Disposition |
|---|---|
| `two_plain_clients_share_live_turn_disconnect_reload_and_restart_without_duplicate_history` | other: protocols |
| `shared_prompt_response_is_after_all_updates_and_headless_uses_same_session` | other: protocols |
| `endpoint_is_private_singleton_and_refuses_unsafe_stale_paths` | other: permissions and safety |
| `shared_load_and_settings_reject_workspace_scope_and_policy_escalation` | other: permissions and safety |
| `process_restart_does_not_resume_an_interrupted_model_request` | other: protocols |
| `permission_is_routed_only_to_owner_and_disconnect_fails_closed` | other: permissions and safety |
| `model_read_file_uses_local_disk_and_ignores_observer_resource_responses` | other: protocols |
| `a_copy_of_the_stop_signal_does_not_cut_the_shutdown_short` | other: stopping |
| `named_acp_initializes_and_runs_a_real_session` | other: protocols |

### `tests/cli_contracts/exec_jsonl.rs`

| Test | Disposition |
|---|---|
| `exec_truncated_history_never_advertises_recoverability` | other: conversations on disk |
| `exec_completion_exposes_actual_recovery_and_workspace_observation` | other: conversations on disk |
| `exec_legacy_launch_advertises_orca_resume_in_jsonl_and_text` | other: conversations on disk |
| `exec_with_saved_history_can_rewind_its_writes` | other: conversations on disk |
| `exec_session_completed_includes_subagent_writes` | other: turn |
| `exec_session_completed_does_not_count_readonly_or_failed_subagent_writes` | other: turn |
| `exec_pre_model_hook_injects_context_into_model_input` | other: extensions |
| `exec_pre_model_hook_rejects_unknown_structured_action` | other: extensions |
| `exec_post_model_hook_observes_usage_environment` | other: extensions |
| `exec_config_layers_respect_project_env_and_cli_precedence` | other: final sweep |
| `session_completed_carries_durable_session_id_when_history_is_recorded` | other: conversations on disk |
| `session_completed_omits_session_id_when_history_is_disabled` | other: conversations on disk |
| `budget_exhausted_text_mode_prints_resume_hint_with_session_id` | other: turn |
| `successful_text_mode_does_not_print_resume_hint` | other: turn |
| `exec_history_replay_repairs_unanswered_call_and_continues` | other: conversations on disk |
| `exec_resume_with_non_uuid_names_the_session_and_recovery` | other: conversations on disk |
| `exec_blocked_jsonl_resume_uses_advertised_durable_session` | other: conversations on disk |
| `exec_blocked_text_mode_prints_answer_resume_hint_with_saved_session_id` | other: conversations on disk |
| `exec_blocked_text_mode_without_question_keeps_the_plain_resume_hint` | other: conversations on disk |
| `exec_subagent_report_blocker_reports_blocked_to_parent` | other: subagents |
| `exec_subagent_report_blocker_carries_its_question_to_parent` | other: subagents |
| `exec_async_subagent_report_blocker_persists_blocked` | other: subagents |
| `root_exec_mode_json_and_common_options_reach_the_runtime` | other: turn |
| `exec_last_multiword_prompt_resumes_the_saved_session_with_an_explicit_mode` | other: conversations on disk |

### `tests/cli_contracts/exec_tool_requested_contract.rs`

| Test | Disposition |
|---|---|
| `server_deepseek_requested_events_report_canonical_action_and_target` | other: protocols |

### `tests/cli_contracts/provider_contract.rs`

| Test | Disposition |
|---|---|
| `tool_schema_preserves_canonical_definitions_across_agent_policies` | other: subagents |

### `tests/cli_contracts/signal_contract.rs`

| Test | Disposition |
|---|---|
| `sigint_cancels_the_running_command_and_commits_a_terminal` | other: stopping |
| `sigterm_cancels_the_running_command_and_commits_a_terminal` | other: stopping |
| `sigint_during_the_mcp_startup_wait_stops_the_servers` | other: stopping |
| `sigint_while_a_turn_waits_for_mcp_servers_stops_them` | other: stopping |
| `sigterm_delivered_twice_while_mcp_servers_start_still_stops_them_and_commits_a_terminal` | other: stopping |
| `sigterm_while_mcp_servers_start_stops_them_and_commits_a_terminal` | other: stopping |

### `tests/runtime_contracts/runtime_lifecycle_contract.rs`

| Test | Disposition |
|---|---|
| `reported_session_triggers_soft_compaction` | other: conversations on disk |
| `session_lifecycle_assigns_agent_task_and_monotonic_turns` | other: turn |
| `turn_started_event_carries_task_lifecycle_payload` | other: turn |
| `turn_runner_advances_lifecycle_and_builds_started_event` | other: turn |
| `turn_runner_advances_lifecycle_without_emitting_event` | other: turn |
| `finish_task_maps_run_status_to_lifecycle_status` | other: turn |
| `shell_task_snapshot_serializes_lifecycle_payload` | other: files |
| `task_actor_starts_turns_without_implicit_ceiling` | other: turn |
| `task_actor_starts_turn_from_existing_lifecycle_state` | other: turn |
| `task_actor_advances_turn_without_emitting_event` | other: turn |
| `task_actor_routes_model_turn_and_updates_cost_model` | other: turn |
| `task_actor_records_usage_and_reports_budget_exhaustion` | other: turn |
| `task_actor_runs_pre_model_hook_and_returns_injected_context` | other: extensions |
| `task_actor_formats_post_model_hook_failure_as_warning` | other: extensions |
| `task_actor_calls_streaming_provider_and_forwards_model_deltas` | other: model |
| `task_actor_builds_shell_tool_events_with_task_lifecycle` | other: files |
| `task_actor_runs_pre_tool_hook_and_formats_blocked_result` | other: extensions |
| `task_actor_formats_post_tool_hook_failure_as_warning` | other: extensions |
| `task_actor_resolves_required_tool_approval_as_allowed` | other: permissions and safety |
| `task_actor_resolves_denied_tool_approval_with_denied_result` | other: permissions and safety |
| `task_actor_routes_interactive_approval_through_handler` | other: permissions and safety |
| `tool_actor_context_routes_canonical_user_question_through_handler` | other: protocols |
| `tool_actor_context_cancelled_user_input_returns_cancelled_result` | other: protocols |
| `tool_actor_context_maps_invalid_ask_user_question_to_invalid_input_result` | other: protocols |
| `tool_actor_context_routes_ask_user_question_through_typed_handler` | other: protocols |
| `tool_actor_context_grants_request_permissions_write_roots_for_current_turn` | other: permissions and safety |
| `tool_actor_context_grants_request_permissions_entry_write_roots` | other: permissions and safety |
| `tool_actor_context_reports_request_permissions_network_domain_grants` | other: permissions and safety |
| `turn_permission_overlay_requests_and_merges_network_grants` | other: permissions and safety |
| `turn_permission_overlay_requests_and_merges_file_system_write_grants` | other: permissions and safety |
| `turn_permission_overlay_does_not_merge_denied_responses` | other: permissions and safety |
| `tool_actor_context_includes_strict_auto_review_in_permission_output` | other: permissions and safety |
| `task_actor_executes_normal_tool_with_runtime_policy` | delete: X |
| `tool_actor_context_allows_bash_writes_to_additional_working_directories` | other: permissions and safety |
| `tool_actor_context_retries_bash_after_filesystem_permission_grant` | other: permissions and safety |
| `tool_actor_context_retries_workspace_git_write_after_permission_grant` | other: permissions and safety |
| `tool_actor_context_reports_git_index_lock_sandbox_denial` | other: permissions and safety |
| `tool_actor_context_reuses_one_runtime_task_for_approval_hooks_and_execution` | delete: X |
| `tool_actor_context_cancels_normal_tool_before_admission_without_shell_task` | other: stopping |
| `omitted_yield_waits_for_an_ordinary_pipe_command_to_finish_inline` | delete: CMD-E-003 |
| `omitted_yield_keeps_pty_commands_responsive` | delete: CMD-E-003 |
| `explicit_nonzero_yield_overrides_the_pipe_default` | delete: CMD-E-003 |
| `caller_timeout_is_the_effective_execution_deadline` | delete: CMD-E-005 |
| `the_tighter_of_the_caller_deadline_and_the_configured_cap_wins` | keep: CMD-U-001 (command deadlines) |
| `task_stop_cancels_a_running_shell_task` | delete: CMD-E-013 |
| `tool_actor_context_classifies_runtime_special_tool_dispatch` | delete: X |
| `tool_actor_context_executes_workflow_ipc_guardrail_without_child_context` | other: workflows, Goal and schedules |
| `tool_actor_context_executes_workflow_ipc_against_runtime_trait` | other: workflows, Goal and schedules |
| `tool_actor_context_lists_tasks_with_package3_shape` | delete: CMD-E-004 |
| `tool_actor_context_stops_running_task_by_task_id` | delete: CMD-E-013 |
| `tool_actor_context_stops_running_task_by_deprecated_shell_id_alias` | delete: CMD-E-013 |
| `tool_actor_context_rejects_task_stop_without_id` | delete: CMD-I-008 |
| `tool_actor_context_rejects_unknown_task_stop` | delete: CMD-I-008 |
| `tool_actor_context_rejects_terminal_task_stop` | delete: CMD-E-013 |
| `tool_actor_context_executes_workflow_draft_preview` | other: workflows, Goal and schedules |
| `controller_turn_started_events_include_agent_task_lifecycle` | other: turn |

### `tests/runtime_contracts/shell_session_contract.rs`

| Test | Disposition |
|---|---|
| `shell_session_runs_interactive_stdin_and_records_task_result` | delete: CMD-E-011 |
| `shell_session_applies_environment_overrides_and_unsets` | other: protocols |
| `sandboxed_shell_session_cannot_override_seatbelt_marker` | other: permissions and safety |
| `shell_session_kill_stops_running_task_and_collects_partial_output` | delete: CMD-E-013 |
| `shell_session_kill_preserves_already_exited_terminal_with_buffered_output` | other: stopping |
| `shell_session_reaps_task_stop_requests` | delete: CMD-E-013 |
| `shell_session_read_returns_incremental_output_without_waiting_for_exit` | delete: CMD-I-006 |
| `shell_session_list_returns_running_shell_snapshots` | delete: protocols (`shell/list`, covered by `server_tests.rs::shell_list_does_not_reap_command_exec_owned_shells` and `session_server_contract.rs::server_mode_lists_runtime_shell_sessions`) |
| `shell_session_updates_description_for_list_snapshots` | delete: X |
| `shell_session_terminate_all_preserves_natural_completion` | other: stopping |
| `shell_session_pty_exposes_terminal_to_child_process` | delete: CMD-E-011 |
| `shell_session_pty_starts_with_configured_window_size` | other: protocols |

### `tests/runtime_contracts/tool_contract.rs`

| Test | Disposition |
|---|---|
| `read_file_emits_tool_request_and_completed_events` | other: files |
| `git_status_emits_completed_tool_event` | other: files |
| `grep_emits_completed_tool_event_with_matches` | other: files |
| `suggest_bash_is_denied_or_fails_closed_without_a_sandbox` | other: permissions and safety |
| `full_auto_allows_bash_tool` | delete: CMD-E-001 |
| `full_auto_bash_tool_events_include_shell_task_lifecycle` | other: files |
| `full_auto_bash_persists_runtime_shell_task_record` | delete: CMD-E-004 |
| `tool_output_truncation_policy_from_config_applies_to_bash` | delete: CMD-E-012 |
| `pre_tool_hook_cannot_modify_approval_relevant_target_after_authority` | other: extensions |
| `pre_tool_hook_json_deny_blocks_tool_even_when_exit_succeeds` | other: extensions |
| `full_auto_bash_writes_outside_workspace` | other: permissions and safety |
| `request_permissions_grants_bash_write_root_for_current_turn` | other: permissions and safety |
| `auto_edit_allows_edit_tool` | other: permissions and safety |
| `suggest_denies_edit_in_jsonl_mode` | other: permissions and safety |
| `update_plan_emits_plan_updated_event` | other: TUI |
| `malformed_update_plan_is_schema_failed_and_can_be_retried` | other: TUI |
| `external_tool_descriptor_runs_from_orca_tools_dir` | other: extensions |

### `tests/workflow_contracts/script_engine_contract.rs`

| Test | Disposition |
|---|---|
| `a_script_returns_what_it_computed_from_tool_results` | other: run_script |
| `every_script_tool_reaches_the_runtime_under_its_own_name` | other: run_script |
| `logged_lines_come_before_the_returned_value` | other: run_script |
| `a_script_that_returns_nothing_has_only_its_log` | other: run_script |
| `a_failed_tool_call_rejects_and_can_be_caught` | other: run_script |
| `a_thrown_error_fails_the_script_and_says_where` | other: run_script |
| `a_column_on_the_first_line_is_counted_from_the_start_of_the_script` | other: run_script |
| `a_syntax_error_runs_nothing` | other: run_script |
| `calls_started_together_arrive_as_one_batch_in_start_order` | other: run_script |
| `each_answer_resolves_the_call_it_answers` | other: run_script |
| `arguments_that_are_not_json_reject_the_call` | other: run_script |
| `a_script_that_never_returns_is_stopped_at_the_wall_clock` | other: run_script |
| `a_script_stopped_by_the_clock_keeps_its_log` | other: run_script |
| `a_stopped_script_keeps_logging_after_an_unmatched_surrogate` | other: run_script |
| `a_script_over_its_memory_keeps_its_log` | other: run_script |
| `a_huge_log_line_keeps_its_prefix` | other: run_script |
| `kept_log_lines_are_bounded` | other: run_script |
| `a_promise_chain_that_never_ends_is_stopped_at_the_wall_clock` | other: run_script |
| `a_regular_expression_that_never_ends_is_stopped_at_the_wall_clock` | other: run_script |
| `a_stopped_script_cannot_catch_being_stopped` | other: run_script |
| `a_script_waiting_on_nothing_is_told_so` | other: run_script |
| `unbounded_recursion_is_an_error_in_the_script` | other: run_script |
| `a_script_over_its_memory_limit_fails_and_names_the_limit` | other: run_script |
| `a_large_tool_result_within_the_memory_limit_is_handed_over_whole` | other: run_script |
| `a_cancelled_script_still_ends_as_interrupted` | other: stopping |
| `cancelling_during_the_last_tool_call_is_still_a_cancelled_script` | other: stopping |
| `an_error_that_only_mentions_memory_is_the_scripts_own_error` | other: run_script |
| `running_out_of_memory_while_reporting_an_error_names_the_limit` | other: run_script |
| `a_script_that_breaks_the_reporting_path_ends_as_having_broken_the_engine` | other: run_script |
| `a_script_has_the_language_and_its_tools_and_nothing_else` | other: run_script |
| `a_script_that_replaces_what_it_runs_on_breaks_only_itself` | other: run_script |
| `nothing_is_kept_from_one_script_to_the_next` | other: run_script |
| `time_spent_in_a_tool_call_counts_toward_the_wall_clock` | other: run_script |
| `a_panic_while_answering_is_a_failed_script_and_the_next_one_runs` | other: run_script |
| `a_script_in_a_native_loop_that_never_ends_is_stopped_and_left_behind` | other: run_script |
| `a_script_in_a_long_native_loop_is_stopped_at_its_wall_clock` | other: run_script |
| `small_allocations_past_the_memory_limit_name_the_limit` | other: run_script |
| `a_script_that_catches_a_refused_allocation_and_returns_has_completed` | other: run_script |
| `running_out_of_memory_while_results_are_delivered_names_the_limit` | other: run_script |
| `a_scripts_stack_does_not_depend_on_the_callers` | other: run_script |
| `a_script_that_replaces_object_prototype_members_breaks_only_itself` | other: run_script |
| `a_call_whose_arguments_are_over_256_kib_rejects_in_the_script` | other: run_script |
| `the_arguments_waiting_to_be_handed_over_are_limited_in_all` | other: run_script |
| `one_call_over_the_limit_is_refused_by_itself` | other: run_script |
| `what_a_waiting_call_holds_is_its_text` | other: run_script |
| `too_many_waiting_calls_reject_in_the_script` | other: run_script |
| `a_script_that_breaks_out_of_its_function_is_still_stopped_at_the_wall_clock` | other: run_script |
| `a_script_that_breaks_out_of_its_function_is_still_cancelled` | other: stopping |
| `a_script_cannot_replace_how_stacks_are_prepared` | other: run_script |
| `returning_ends_the_script_even_while_a_chain_it_started_goes_on` | other: run_script |
| `a_script_that_finishes_after_a_cancel_or_its_time_is_stopped` | other: run_script |
| `a_script_that_finishes_just_inside_its_time_is_completed` | other: run_script |

## Release additions in other files

### `crates/orca-mcp/src/http.rs`

| Test | Disposition |
|---|---|
| `mcp_clients_follow_redirects_only_on_the_same_origin` | other: permissions and safety |

### `crates/orca-mcp/src/oauth.rs`

| Test | Disposition |
|---|---|
| `discovery_sends_configured_headers_only_to_the_server` | other: permissions and safety |

### `crates/orca-runtime/src/child_agent_tests.rs`

| Test | Disposition |
|---|---|
| `a_child_whose_worktree_resolves_outside_its_repository_is_refused` | other: permissions and safety |

### `crates/orca-runtime/src/command/config.rs`

| Test | Disposition |
|---|---|
| `a_worktree_workspace_is_accepted_only_inside_its_repository` | other: permissions and safety |

### `crates/orca-runtime/src/command/launch.rs`

| Test | Disposition |
|---|---|
| `the_accepted_repository_is_carried_only_with_a_worktree` | other: permissions and safety |

### `crates/orca-runtime/src/git_status_tool.rs`

| Test | Disposition |
|---|---|
| `git_status_runs_in_the_sandbox_the_session_commands_get` | other: permissions and safety |
| `the_networked_sandbox_takes_only_a_repository_the_session_could_not_have_made` | other: permissions and safety |
| `the_networked_run_names_the_repository_the_gate_accepted` | other: permissions and safety |
| `a_worktree_s_check_starts_the_git_its_repository_was_checked_with` | other: permissions and safety |
| `a_named_status_prints_paths_from_the_folder_it_runs_in` | other: permissions and safety |
| `git_status_on_windows_runs_only_for_an_accepted_repository` | other: permissions and safety |
| `git_status_reports_the_status_from_inside_the_sandbox` | other: permissions and safety |
| `git_status_in_a_folder_inside_a_repository_reads_the_repository` | other: permissions and safety |
| `git_status_in_the_sandbox_does_not_take_a_bare_looking_folder_for_the_repository` | other: permissions and safety |
| `git_status_refuses_after_the_workspace_path_changed` | other: permissions and safety |

### `crates/orca-runtime/src/irreversible_command.rs`

| Test | Disposition |
|---|---|
| `a_call_in_a_moved_workspace_is_held_for_a_person` | other: permissions and safety |

### `crates/orca-runtime/src/runtime_host_tests.rs`

| Test | Disposition |
|---|---|
| `set_cwd_moves_the_workspace_commands_run_in` | other: permissions and safety |

### `crates/orca-runtime/src/runtime_readonly_tool_turn.rs`

| Test | Disposition |
|---|---|
| `git_status_stays_out_of_read_batches` | other: permissions and safety |

### `crates/orca-runtime/src/server/command_exec_sandbox.rs`

| Test | Disposition |
|---|---|
| `protected_folders_follow_the_sandbox_a_command_gets` | other: permissions and safety |
| `git_trust_follows_the_sandbox_a_command_gets` | other: permissions and safety |
| `git_trust_runs_no_host_git_for_a_folder_that_is_not_trusted` | other: permissions and safety |
| `git_trust_counts_the_git_folders_a_grant_opened` | other: permissions and safety |
| `the_turn_grants_open_protected_folders_inside_the_sandbox` | other: permissions and safety |

### `crates/orca-runtime/src/subagent_async_worker.rs`

| Test | Disposition |
|---|---|
| `a_refused_detached_cleanup_is_reported_as_preserved_with_its_reason` | other: permissions and safety |
| `the_worker_is_handed_the_accepted_repository_with_its_worktree` | other: permissions and safety |

### `crates/orca-runtime/src/tool_execution.rs`

| Test | Disposition |
|---|---|
| `apply_patch_keeps_protected_folders_read_only_where_the_sandbox_does` | other: permissions and safety |

### `crates/orca-runtime/src/worktree.rs`

| Test | Disposition |
|---|---|
| `a_finished_worktree_is_kept_only_when_it_has_changes` | other: permissions and safety |
| `a_changed_worktree_is_kept_whatever_repository_the_environment_names` | other: permissions and safety |
| `a_rewritten_git_file_does_not_hide_a_worktree_s_changes` | other: permissions and safety |
| `a_worktree_git_records_by_a_relative_path_is_found` | other: permissions and safety |
| `a_worktree_whose_repository_a_grant_opened_since_is_kept` | other: permissions and safety |
| `a_worktree_known_from_records_is_checked_again_before_removal` | other: permissions and safety |
| `no_worktree_is_made_through_a_linked_project_folder` | other: permissions and safety |
| `no_worktree_is_made_in_a_folder_that_is_not_trusted` | other: permissions and safety |
| `no_worktree_is_made_for_an_accepted_repository_in_a_writable_folder` | other: permissions and safety |
| `no_worktree_is_made_after_the_workspace_moved` | other: permissions and safety |
| `a_worktree_folder_made_meanwhile_is_taken_only_when_it_is_a_real_folder` | other: permissions and safety |
| `a_worktree_made_outside_the_repository_is_removed_and_refused` | other: permissions and safety |
| `a_worktree_is_added_without_the_repository_s_hooks` | other: permissions and safety |
| `no_worktree_is_made_for_a_repository_whose_git_folder_a_grant_opened` | other: permissions and safety |
| `no_worktree_is_added_for_a_repository_made_after_the_workspace_was_accepted` | other: permissions and safety |

### `crates/orca-tools/src/edit.rs`

| Test | Disposition |
|---|---|
| `an_edit_through_a_relative_link_outside_is_refused` | other: permissions and safety |
| `an_edit_through_a_link_outside_or_a_dangling_link_is_refused` | other: permissions and safety |
| `a_parent_folder_swapped_for_a_link_after_planning_is_not_followed` | other: permissions and safety |
| `an_edit_does_not_follow_a_link_swapped_in_after_planning` | other: permissions and safety |
| `an_edit_through_a_link_inside_the_workspace_still_works` | other: permissions and safety |
| `a_fifo_at_the_target_is_refused_without_waiting_for_a_writer` | other: permissions and safety |
| `absolute_paths_in_either_spelling_of_a_linked_workspace_are_edited` | other: permissions and safety |
| `a_parent_folder_swapped_for_a_junction_after_planning_is_not_followed` | other: permissions and safety |

### `crates/orca-tools/src/git.rs`

| Test | Disposition |
|---|---|
| `a_status_run_can_name_its_repository` | other: permissions and safety |
| `a_named_status_starts_the_git_it_is_given` | other: permissions and safety |
| `git_status_turns_off_the_programs_a_repository_can_name` | other: permissions and safety |
| `git_status_does_not_take_a_bare_looking_folder_for_the_repository` | other: permissions and safety |

### `crates/orca-tools/src/git_guard.rs`

| Test | Disposition |
|---|---|
| `a_repository_the_commands_cannot_write_is_used` | other: permissions and safety |
| `a_repository_the_commands_can_write_is_used_only_as_accepted` | other: permissions and safety |
| `an_accepted_repository_in_a_folder_the_commands_can_write_is_refused` | other: permissions and safety |
| `an_accepted_git_folder_elsewhere_in_a_writable_folder_is_refused` | other: permissions and safety |
| `a_repository_whose_git_folder_a_grant_opened_is_refused` | other: permissions and safety |
| `no_git_runs_outside_the_sandbox_for_a_folder_that_is_not_trusted` | other: permissions and safety |
| `configuration_the_commands_can_change_is_refused` | other: permissions and safety |
| `configuration_read_through_a_writable_alias_is_refused` | other: permissions and safety |
| `a_link_through_a_writable_folder_to_configuration_outside_is_refused` | other: permissions and safety |
| `configuration_behind_a_link_loop_is_refused` | other: permissions and safety |
| `includes_that_set_nothing_are_checked_too` | other: permissions and safety |
| `what_an_inactive_conditional_include_includes_is_checked` | other: permissions and safety |
| `a_folder_that_only_looks_like_a_bare_repository_is_no_repository` | other: permissions and safety |
| `a_session_without_a_sandbox_uses_the_repository_git_finds` | other: permissions and safety |
| `a_git_file_names_the_repository_folder` | other: permissions and safety |
| `git_is_not_run_from_a_folder_the_commands_can_write` | other: permissions and safety |
| `git_reached_through_a_link_into_a_writable_folder_is_not_run` | other: permissions and safety |
| `a_writable_folder_holding_a_link_to_a_real_git_is_passed_over` | other: permissions and safety |
| `git_is_not_looked_up_in_a_relative_folder` | other: permissions and safety |
| `a_repository_runs_only_a_git_found_outside_the_writable_folders` | other: permissions and safety |
| `a_configuration_file_with_another_name_is_refused` | other: permissions and safety |
| `a_shared_configuration_file_with_another_name_is_refused` | other: permissions and safety |
| `an_include_s_home_folder_is_the_one_git_uses` | other: permissions and safety |
| `a_git_link_to_a_git_file_names_the_repository_folder` | other: permissions and safety |
| `a_command_names_the_repository_and_runs_no_monitor` | other: permissions and safety |

### `crates/orca-tools/src/protected_metadata.rs`

| Test | Disposition |
|---|---|
| `writes_into_protected_folders_are_refused` | other: permissions and safety |
| `a_protected_folder_that_does_not_exist_yet_is_not_created` | other: permissions and safety |
| `a_protected_folder_named_in_another_case_is_refused` | other: permissions and safety |
| `files_that_only_look_like_protected_folders_are_written` | other: permissions and safety |
| `a_link_into_a_protected_folder_is_refused` | other: permissions and safety |
| `windows_a_junction_into_a_protected_folder_is_refused` | other: permissions and safety |
| `a_refusal_names_the_folder_to_ask_for` | other: permissions and safety |
| `a_workspace_inside_a_protected_folder_is_written` | other: permissions and safety |
| `the_folder_a_git_file_names_is_protected` | other: permissions and safety |
| `the_folder_a_linked_git_file_names_is_protected` | other: permissions and safety |
| `writes_into_protected_folders_go_through_where_commands_may_write_them` | other: permissions and safety |
| `a_granted_protected_folder_is_written` | other: permissions and safety |
| `a_granted_protected_folder_that_is_a_link_grants_nothing` | other: permissions and safety |
| `the_folder_a_protected_link_leads_to_is_protected_too` | other: permissions and safety |

### `crates/orca-tools/src/sandbox/mod.rs`

| Test | Disposition |
|---|---|
| `a_command_whose_folder_now_resolves_outside_the_workspace_is_refused` | other: permissions and safety |
| `a_command_in_the_workspace_gets_its_sandbox` | other: permissions and safety |

### `crates/orca-tools/src/sandbox/seatbelt.rs`

| Test | Disposition |
|---|---|
| `a_hard_link_to_protected_metadata_is_refused` | other: permissions and safety |

### `crates/orca-tools/src/write_file.rs`

| Test | Disposition |
|---|---|
| `a_relative_link_to_a_file_outside_is_refused_and_the_file_is_kept` | other: permissions and safety |
| `a_dangling_folder_link_outside_is_refused_and_nothing_is_created` | other: permissions and safety |
| `a_parent_component_after_a_link_is_taken_out_before_the_link_is_followed` | other: permissions and safety |
| `a_parent_folder_swapped_for_a_link_after_planning_is_not_followed` | other: permissions and safety |
| `absolute_paths_in_either_spelling_of_a_linked_workspace_write_inside` | other: permissions and safety |
| `absolute_paths_in_either_spelling_of_a_macos_temporary_workspace_write_inside` | other: permissions and safety |
| `a_link_to_a_missing_file_inside_creates_that_file` | other: permissions and safety |
| `a_fifo_at_the_target_is_refused_without_waiting_for_a_reader` | other: permissions and safety |
| `a_link_to_a_file_outside_is_refused_and_the_file_is_kept` | other: permissions and safety |
| `a_link_to_a_missing_file_outside_is_refused_and_nothing_is_created` | other: permissions and safety |
| `a_linked_parent_outside_is_refused_and_no_directory_is_created` | other: permissions and safety |
| `a_link_that_stays_inside_the_workspace_still_works` | other: permissions and safety |
| `the_preview_of_a_link_outside_is_none_and_reads_nothing_outside` | other: permissions and safety |
| `a_link_swapped_in_after_planning_is_not_followed` | other: permissions and safety |
| `a_junction_to_a_folder_outside_is_refused_and_nothing_is_created` | other: permissions and safety |
| `a_parent_folder_swapped_for_a_junction_after_planning_is_not_followed` | other: permissions and safety |

### `crates/orca-tui/src/git_command.rs`

| Test | Disposition |
|---|---|
| `git_reads_run_without_the_programs_a_repository_can_name` | other: permissions and safety |
| `a_bare_looking_workspace_is_not_read_as_a_repository` | other: permissions and safety |
| `git_is_not_run_from_a_folder_a_session_can_write` | other: permissions and safety |
