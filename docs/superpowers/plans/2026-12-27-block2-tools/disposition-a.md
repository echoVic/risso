# List A disposition of old tests

At `240ffa1fc` on 2026-12-30 the scan counted Rust test functions before platform filtering. The 687 provisional rows cover 46 files. Decision 14 adds `update_plan.rs`. The full-file count includes every test in these 47 files, including tests that list B retained. It excludes tests already deleted in list B. The release supplement counts only tests added in other Rust files from `3ab8ddd65` through `8eb119123`, outside the new case binaries.

Each row gives the primary replacement from [the file cases](../../../testing/cases/02-files.md) or [the turn cases](../../../testing/cases/00-turn.md), a unit subject from [the approved list](02-files.md), or the owning block. `X` covers implementation details and the glob prompt wording check in decision 13. The five boundary checks in decision 10 go to FILE-E-002, including `an_outward_link_in_a_parent_is_refused`, which list B had left with permissions and safety. The 93 `run_script` tests stay with code mode. The 15 plan tests and two question tests from decision 14 stay with the TUI and protocols respectively.

## Totals

| Scope | Delete | Keep | Other | Total |
|---|---:|---:|---:|---:|
| Provisional rows after review | 143 | 126 | 418 | 687 |
| Remaining tests in the same scan | 1 | 7 | 607 | 615 |
| Release supplement | 0 | 0 | 84 | 84 |
| All rows | 144 | 133 | 1109 | 1386 |

117 deletions have a case ID and 27 have `X`. The 15 candidates for FILE-I-006 split into seven checks of the promised completion fields, two FILE-U-006 checks of the exact diff limits and six internal checks. The latter pin terminal metadata serialization, task snapshots or an extra truncation event. Risso once recorded DeepSeek edits and writes as reads. When a successful call returned a diff, the reducer rejected it with `IllegalTransition` and failed the turn after the file had changed. TURN-I-003 checks the requested write action. TURN-E-003 and TURN-E-029 check how the turn ends. [v0.5.3](../../../releases/v0.5.3.md) · [#139](https://github.com/echoVic/risso/issues/139)

## Changes to provisional deletions

- **FILE-U-005** keeps `a_partial_move_reports_its_written_destination` and `patch_reports_a_directory_created_before_a_failed_file`. FILE-E-009 checks failure between complete additions. These two failures leave part of a single operation on disk. One checks the destination and its diff when removing the source fails. The other checks that the error reports a directory already created.
- **FILE-U-007** keeps `readonly_batch_executes_results_in_request_order` and `run_readonly_tool_turn_executes_and_records_batch_results`. Both caught file-24. Conversation normalization restores order before FILE-I-007 sees the model request. The seven original unit catchers also stay. [Break-it results](../../../testing/cases/02-files.break-it.md)
- **FILE-U-004** keeps `git_work_tree_decision_is_memoized_by_canonical_cwd`. A process continues to use its first repository decision for a folder even after the Git marker appears or disappears. FILE-I-002 uses separate processes.
- **FILE-U-006** keeps `validation_errors_teach_allowed_and_required_properties`. It checks both property lists in schema errors. FILE-I-003 checks the error prefix and the offending parameter.
- **Permissions and safety** owns the approval and concurrency checks for `task_stop` and `task_list`, and the workspace boundary check for OCR through an inward link. The tool snapshot covers 12 of the 13 provisional FILE-I-001 replacements.

## Additional coverage retained after review

- At the time of the scan the branch had added 20 regression tests. The 16 in the provisional rows cover absolute grep paths (FILE-U-001), missing-file errors (FILE-U-002), cancellation at worker exit (FILE-U-003), three glob ignore cases (FILE-U-004), four Git output boundaries and six argument checks (FILE-U-006). The scan adds the Windows hidden attribute under FILE-U-004 and three unknown or empty type-list checks under FILE-U-006. All three file-21 catchers stay under FILE-U-006.
- Of the 15 Windows-only tests in the full files, three exercise workspace path spelling and one exercises hidden files. The other eleven belong to permissions and safety. That block owns all 128 security additions from v0.6.8 and v0.6.9, 44 in full files and 84 in the supplement. It keeps `writes_refuse_a_workspace_replaced_by_a_link` (file-06). Stopping keeps `a_walk_told_to_stop_is_cancelled` (file-12).
- The scan found three more reminder tests in `session.rs`. FILE-I-008 checks the count restarting after the path changes. The turn block owns the reset at a user message. The final sweep retains the nested JSON key-order check because the approved cases use one argument key and the validator subjects cover schemas.
- TURN-I-003 checks the requested action, target and raw arguments for write_file and bash. The protocols block owns those JSONL fields for reads. FILE-I-007 checks the batch result order. FILE-E-025 checks the shared head, tail and omitted byte count. The old bash fixture also measured its internal live callback budget.

## Per-file totals

| File | Delete | Keep | Other | Total |
|---|---:|---:|---:|---:|
| `crates/orca-core/src/config/file.rs` | 0 | 3 | 94 | 97 |
| `crates/orca-core/src/event_schema.rs` | 3 | 0 | 28 | 31 |
| `crates/orca-core/src/retained_output.rs` | 0 | 6 | 0 | 6 |
| `crates/orca-core/src/tool_types.rs` | 6 | 2 | 9 | 17 |
| `crates/orca-runtime/src/controller_tests.rs` | 2 | 6 | 118 | 126 |
| `crates/orca-runtime/src/deny_rule_tests.rs` | 0 | 0 | 17 | 17 |
| `crates/orca-runtime/src/git_status_tool.rs` | 0 | 1 | 10 | 11 |
| `crates/orca-runtime/src/lifecycle.rs` | 2 | 0 | 15 | 17 |
| `crates/orca-runtime/src/runtime_event_projector.rs` | 0 | 0 | 3 | 3 |
| `crates/orca-runtime/src/runtime_readonly_tool_turn.rs` | 1 | 0 | 5 | 6 |
| `crates/orca-runtime/src/runtime_tool_call.rs` | 2 | 7 | 9 | 18 |
| `crates/orca-runtime/src/runtime_tool_scheduler.rs` | 3 | 8 | 9 | 20 |
| `crates/orca-runtime/src/script/calls.rs` | 0 | 0 | 27 | 27 |
| `crates/orca-runtime/src/script/engine.rs` | 0 | 0 | 4 | 4 |
| `crates/orca-runtime/src/script/mod.rs` | 0 | 0 | 8 | 8 |
| `crates/orca-runtime/src/session.rs` | 5 | 0 | 46 | 51 |
| `crates/orca-runtime/src/system_prompt.rs` | 3 | 0 | 13 | 16 |
| `crates/orca-runtime/src/tool_execution.rs` | 0 | 1 | 56 | 57 |
| `crates/orca-runtime/src/tool_invocation.rs` | 3 | 0 | 39 | 42 |
| `crates/orca-runtime/src/tool_turn_tests.rs` | 5 | 12 | 35 | 52 |
| `crates/orca-runtime/src/workspace_git.rs` | 0 | 12 | 0 | 12 |
| `crates/orca-runtime/tests/runtime_host.rs` | 1 | 0 | 168 | 169 |
| `crates/orca-tools/src/apply_patch.rs` | 6 | 19 | 10 | 35 |
| `crates/orca-tools/src/bash.rs` | 1 | 0 | 12 | 13 |
| `crates/orca-tools/src/edit.rs` | 12 | 3 | 10 | 25 |
| `crates/orca-tools/src/file_admission.rs` | 2 | 5 | 1 | 8 |
| `crates/orca-tools/src/git.rs` | 1 | 4 | 4 | 9 |
| `crates/orca-tools/src/glob.rs` | 5 | 4 | 2 | 11 |
| `crates/orca-tools/src/grep.rs` | 33 | 14 | 4 | 51 |
| `crates/orca-tools/src/lib.rs` | 17 | 7 | 25 | 49 |
| `crates/orca-tools/src/list_files.rs` | 2 | 0 | 1 | 3 |
| `crates/orca-tools/src/process.rs` | 1 | 0 | 14 | 15 |
| `crates/orca-tools/src/read_document.rs` | 0 | 0 | 15 | 15 |
| `crates/orca-tools/src/read_file.rs` | 7 | 2 | 1 | 10 |
| `crates/orca-tools/src/registry.rs` | 5 | 0 | 1 | 6 |
| `crates/orca-tools/src/registry_tests.rs` | 4 | 14 | 36 | 54 |
| `crates/orca-tools/src/schema.rs` | 0 | 0 | 7 | 7 |
| `crates/orca-tools/src/update_plan.rs` | 0 | 0 | 13 | 13 |
| `crates/orca-tools/src/workspace_read.rs` | 0 | 1 | 0 | 1 |
| `crates/orca-tools/src/write_file.rs` | 6 | 2 | 19 | 27 |
| `tests/cli_contracts/acp_daemon.rs` | 0 | 0 | 9 | 9 |
| `tests/cli_contracts/exec_jsonl.rs` | 0 | 0 | 24 | 24 |
| `tests/cli_contracts/exec_tool_requested_contract.rs` | 0 | 0 | 1 | 1 |
| `tests/cli_contracts/provider_contract.rs` | 0 | 0 | 1 | 1 |
| `tests/runtime_contracts/runtime_lifecycle_contract.rs` | 2 | 0 | 40 | 42 |
| `tests/runtime_contracts/tool_contract.rs` | 4 | 0 | 10 | 14 |
| `tests/workflow_contracts/script_engine_contract.rs` | 0 | 0 | 52 | 52 |
| **Full files** | 144 | 133 | 1025 | 1302 |
| `crates/orca-mcp/src/http.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-mcp/src/oauth.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/child_agent_tests.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/command/config.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/command/launch.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/irreversible_command.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/runtime_host_tests.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-runtime/src/runtime_normal_tool.rs` | 0 | 0 | 7 | 7 |
| `crates/orca-runtime/src/server/command_exec_sandbox.rs` | 0 | 0 | 5 | 5 |
| `crates/orca-runtime/src/subagent_async_worker.rs` | 0 | 0 | 2 | 2 |
| `crates/orca-runtime/src/terminal_service.rs` | 0 | 0 | 2 | 2 |
| `crates/orca-runtime/src/worktree.rs` | 0 | 0 | 15 | 15 |
| `crates/orca-tools/src/git_guard.rs` | 0 | 0 | 25 | 25 |
| `crates/orca-tools/src/protected_metadata.rs` | 0 | 0 | 14 | 14 |
| `crates/orca-tools/src/sandbox/mod.rs` | 0 | 0 | 2 | 2 |
| `crates/orca-tools/src/sandbox/seatbelt.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-tools/src/web_search.rs` | 0 | 0 | 1 | 1 |
| `crates/orca-tui/src/git_command.rs` | 0 | 0 | 3 | 3 |
| **Release supplement** | 0 | 0 | 84 | 84 |
| **All rows** | 144 | 133 | 1109 | 1386 |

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
| `parse_tool_config` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `parse_tool_config_normalizes_output_truncation_limit` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `shell_timeout_secs_is_an_explicit_administrator_cap` | other: commands and web tools |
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
| `tools_deepseek_web_defaults_on_and_parses_off` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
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

### `crates/orca-core/src/event_schema.rs`

| Test | Disposition |
|---|---|
| `factory_increments_seq` | other: protocols |
| `usage_events_carry_the_service_fees` | other: usage and cost |
| `factory_preserves_run_id` | other: protocols |
| `event_type_serializes_correctly` | other: protocols |
| `run_status_exit_codes` | other: turn |
| `tool_terminal_event_serializes_cancelled_status_and_kind` | delete: FILE-I-006 |
| `observed_tool_terminal_keeps_legacy_event_payload_shape` | delete: FILE-I-006 |
| `session_started_payload_structure` | other: protocols |
| `completion_without_history_explicitly_reports_nonresumable` | other: conversations on disk |
| `session_completed_payload_carries_durable_session_id_when_present` | other: conversations on disk |
| `session_completed_terminal_includes_writes_applied` | other: turn |
| `session_rewind_payload_reports_the_applied_outcome` | other: conversations on disk |
| `session_rewind_omits_conversation_and_session_when_absent` | other: conversations on disk |
| `session_rewind_is_a_stream_event_and_never_becomes_a_message` | other: conversations on disk |
| `turn_started_with_and_without_prompt` | other: turn |
| `approval_requested_payload_includes_display_metadata` | other: permissions and safety |
| `workflow_result_payload_includes_tui_notification_metadata` | other: workflows, Goal and schedules |
| `workflow_lifecycle_payloads_cover_declared_event_types` | other: workflows, Goal and schedules |
| `workflow_tasks_updated_payload_includes_task_summaries` | other: workflows, Goal and schedules |
| `task_status_updated_payload_includes_single_task_summary` | other: subagents |
| `context_compacted_payload_includes_projection_details` | other: conversations on disk |
| `context_compaction_started_payload_includes_trigger_and_message_count` | other: conversations on disk |
| `context_updated_payload_carries_wire_budget` | other: conversations on disk |
| `tool_output_delta_payload_carries_call_identity_and_chunk` | other: commands and web tools |
| `tool_completed_payload_carries_committed_file_preview` | delete: FILE-I-006 |
| `goal_events_are_typed_semantic_records` | other: workflows, Goal and schedules |
| `event_envelope_serializes_to_valid_json` | other: protocols |
| `forked_event_factories_share_one_sequence` | other: protocols |
| `blocked_run_status_has_correct_string_and_exit_code` | other: turn |
| `blocked_operation_terminal_has_correct_exit_code` | other: turn |
| `session_completed_terminal_emits_blocked_status` | other: turn |

### `crates/orca-core/src/retained_output.rs`

| Test | Disposition |
|---|---|
| `output_below_budget_remains_contiguous` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `output_over_budget_keeps_stable_head_and_rolling_tail` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `append_larger_than_budget_preserves_first_and_last_bytes` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `zero_budget_counts_every_observed_byte_as_omitted` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `one_byte_budget_keeps_the_stable_prefix` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `rendered_bytes_insert_omission_marker_between_head_and_tail` | keep: FILE-U-006 (output limits, arguments and tool configuration) |

### `crates/orca-core/src/tool_types.rs`

| Test | Disposition |
|---|---|
| `an_error_note_is_appended_only_to_failed_results` | other: turn |
| `service_usage_never_enters_a_transcript` | other: usage and cost |
| `computer_actions_have_a_builtin_name_and_take_capability_precedence` | other: computer use |
| `tool_name_round_trips_plain_names` | delete: X |
| `history_search_is_a_read_only_builtin_name` | other: memory |
| `file_change_preview_is_internal_and_not_serialized` | delete: X |
| `a_tool_result_without_images_serializes_as_before` | other: protocols |
| `tool_name_preserves_mcp_namespace` | other: extensions |
| `tool_name_helpers_support_non_legacy_namespaced_tools` | other: extensions |
| `capability_set_derives_action_kind` | other: permissions and safety |
| `empty_capability_set_is_not_read_only` | other: permissions and safety |
| `completed_result_kinds_remain_completed_status` | delete: X |
| `tool_terminal_constructors_distinguish_cancelled_and_indeterminate` | delete: X |
| `tool_terminal_metadata_serializes_with_stable_snake_case_names` | delete: X |
| `completed_kind_rejects_non_completion_kinds` | delete: X |
| `truncation_policy_bytes_keeps_existing_middle_compaction_marker` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `truncation_policy_tokens_reports_original_size_and_line_count` | keep: FILE-U-006 (output limits, arguments and tool configuration) |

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
| `turn_keeps_notices_pending_when_a_recorded_session_loses_its_writer` | other: commands and web tools |
| `child_results_come_before_shell_completions_at_both_boundaries` | other: commands and web tools |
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
| `an_alarm_and_shell_completion_follow_the_saved_tool_result_in_one_request` | other: commands and web tools |
| `a_failed_tool_result_commit_keeps_the_notice` | other: commands and web tools |
| `stopping_an_already_finished_command_withdraws_its_notice` | other: commands and web tools |
| `a_completion_during_the_final_answer_does_not_extend_the_turn` | other: commands and web tools |
| `a_completion_during_the_final_answer_with_budget_left_does_not_add_a_request` | other: commands and web tools |
| `two_completions_are_delivered_at_the_next_boundary_in_order` | other: commands and web tools |
| `a_delivered_notice_is_not_repeated_after_resume` | other: conversations on disk |
| `shell_completions_retry_in_order_after_a_transcript_write_failure` | other: commands and web tools |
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
| `readonly_batch_respects_parallel_limit` | keep: FILE-U-007 (batch scheduling and result order) |
| `readonly_batch_stops_at_first_mutating_tool` | keep: FILE-U-007 (batch scheduling and result order) |
| `readonly_batch_uses_spec_not_request_action` | keep: FILE-U-007 (batch scheduling and result order) |
| `readonly_batch_rejects_shell_by_capability` | keep: FILE-U-007 (batch scheduling and result order) |
| `approval_action_rejects_caller_supplied_read_for_shell` | other: permissions and safety |
| `readonly_batch_skips_network_actions` | keep: FILE-U-007 (batch scheduling and result order) |
| `readonly_batch_executes_results_in_request_order` | keep: FILE-U-007 (batch scheduling and result order) |
| `pre_model_hook_context_is_added_as_pinned_system_message` | other: extensions |
| `agent_tool_policy_context_groups_child_tool_policy` | other: subagents |
| `tool_execution_context_groups_tool_services` | other: final sweep |
| `tool_execution_context_groups_runtime_state` | other: final sweep |
| `tool_execution_actor_owns_runtime_tool_actor_state` | other: final sweep |
| `tool_execution_actor_executes_normal_tool_from_context` | delete: X |
| `tool_execution_actor_approval_allows_read_tool_to_continue` | other: permissions and safety |
| `runtime_tool_router_dispatches_normal_tool` | delete: X |
| `runtime_tool_router_merges_normal_permission_delta_before_next_call` | other: permissions and safety |

### `crates/orca-runtime/src/deny_rule_tests.rs`

| Test | Disposition |
|---|---|
| `a_deny_rule_refuses_a_read_however_its_path_is_written` | other: permissions and safety |
| `a_deny_rule_refuses_one_read_of_a_batch_as_it_refuses_a_bash_call` | other: permissions and safety |
| `a_deny_rule_refuses_a_read_a_script_makes` | other: permissions and safety |
| `a_deny_rule_refuses_a_read_only_mcp_tool` | other: permissions and safety |
| `a_deny_rule_refuses_request_permissions_in_full_auto_and_in_plan` | other: permissions and safety |
| `a_tool_that_meets_deny_rules_itself_is_left_to_them` | other: permissions and safety |
| `a_deny_rule_refuses_a_write_however_its_path_is_written` | other: permissions and safety |
| `a_prompt_rule_asks_for_a_write_however_its_path_is_written_and_an_allow_rule_is_no_broader` | other: permissions and safety |
| `a_rule_written_as_an_absolute_path_holds_inside_the_workspace` | other: permissions and safety |
| `a_deny_rule_for_grep_holds_for_the_path_it_searches` | other: permissions and safety |
| `a_rule_for_a_folder_covers_a_search_of_it` | other: permissions and safety |
| `a_rule_for_read_document_holds_however_its_path_is_written` | other: permissions and safety |
| `a_relative_rule_is_not_about_the_folders_the_workspace_is_in` | other: permissions and safety |
| `an_absolute_rule_holds_by_the_path_the_session_has` | other: permissions and safety |
| `a_rule_for_a_folder_covers_a_listing_of_it` | other: permissions and safety |
| `a_deny_rule_for_glob_or_list_files_holds_for_the_other_name` | other: permissions and safety |
| `a_deny_rule_refuses_a_subagent_call_however_it_asks_to_run` | other: permissions and safety |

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
| `git_status_in_the_sandbox_fits_both_ends_and_the_count_before_the_truncation_mark` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `git_status_in_a_folder_inside_a_repository_reads_the_repository` | other: permissions and safety |
| `git_status_in_the_sandbox_does_not_take_a_bare_looking_folder_for_the_repository` | other: permissions and safety |
| `git_status_refuses_after_the_workspace_path_changed` | other: permissions and safety |

### `crates/orca-runtime/src/lifecycle.rs`

| Test | Disposition |
|---|---|
| `requested_event_classifies_provider_shaped_builtin_requests` | other: turn |
| `provider_shaped_shell_events_carry_task_snapshots` | delete: X |
| `requested_event_uses_mcp_and_external_registry_metadata` | other: extensions |
| `agent_loop_result_constructors_preserve_terminal_shape` | other: turn |
| `agent_loop_result_preserves_turn_end_reason` | other: turn |
| `tool_terminal_events_preserve_cancelled_and_unknown_task_statuses` | delete: FILE-I-006 |
| `turn_start_result_step_folds_error_and_continue` | other: turn |
| `turn_start_step_emits_started_event` | other: turn |
| `turn_opening_step_compacts_starts_routes_and_steers` | other: conversations on disk |
| `turn_opening_tells_the_model_today` | other: model |
| `turn_opening_injects_pending_cost_soft_landing_once` | other: usage and cost |
| `a_tool_image_makes_the_turn_image_bearing` | other: model |
| `model_route_step_returns_provider_config_and_emits_event` | other: model |
| `model_route_step_applies_runtime_model_override_directive` | other: model |
| `turn_setup_step_builds_runtime_context_policy_and_provider_config` | other: model |
| `conversation_bootstrap_step_builds_owned_conversation_when_missing` | other: conversations on disk |
| `budget_stops_carry_distinct_reasons` | other: turn |

### `crates/orca-runtime/src/runtime_event_projector.rs`

| Test | Disposition |
|---|---|
| `consecutive_model_responses_keep_distinct_item_lifecycles` | other: protocols |
| `malformed_completed_model_response_fails_closed` | other: protocols |
| `unified_exec_tools_are_projected_as_builtins` | other: protocols |

### `crates/orca-runtime/src/runtime_readonly_tool_turn.rs`

| Test | Disposition |
|---|---|
| `readonly_batch_requested_events_derive_provider_targets` | delete: TURN-I-003 (requested fields for write_file and bash. The read target belongs to protocols.) |
| `readonly_execution_commits_all_results_in_one_semantic_batch` | other: conversations on disk |
| `git_status_stays_out_of_read_batches` | other: permissions and safety |
| `readonly_batch_cancels_an_in_flight_mcp_resource_call` | other: stopping |
| `network_batch_validates_and_resolves_approval_before_pre_hooks` | other: permissions and safety |
| `runtime_host_interrupt_joins_readonly_invocations_before_next_turn` | other: stopping |

### `crates/orca-runtime/src/runtime_tool_call.rs`

| Test | Disposition |
|---|---|
| `in_flight_readonly_invocation_observes_cancellation_before_return` | other: stopping |
| `readonly_results_preserve_provider_order_when_tasks_finish_out_of_order` | keep: FILE-U-007 (batch scheduling and result order) |
| `cancellation_before_permit_never_starts_waiting_invocation` | other: stopping |
| `observed_completion_wins_cancellation_race` | other: stopping |
| `batch_returns_only_after_every_worker_is_joined` | keep: FILE-U-007 (batch scheduling and result order) |
| `readonly_worker_panic_is_indeterminate_after_start` | keep: FILE-U-007 (batch scheduling and result order) |
| `runtime_tool_terminal_accepts_only_one_result` | delete: X |
| `git_status_cancel_racing_the_workers_exit_wins_over_success_or_failure` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `normal_cancellation_before_admission_never_invokes_handler` | other: stopping |
| `cooperative_normal_cancellation_joins_cleanup_before_return` | other: stopping |
| `wait_for_terminal_normal_tool_is_not_cancelled_after_start` | other: stopping |
| `normal_observed_completion_wins_cancellation_race` | other: stopping |
| `normal_worker_panic_is_indeterminate_after_start` | keep: FILE-U-007 (batch scheduling and result order) |
| `normal_output_failure_cancels_and_joins_worker_before_return` | keep: FILE-U-007 (batch scheduling and result order) |
| `normal_parent_output_panic_still_cancels_and_joins_worker` | keep: FILE-U-007 (batch scheduling and result order) |
| `zero_shell_timeout_uses_the_hard_cap_instead_of_running_forever` | other: commands and web tools |
| `normal_permission_bridge_returns_typed_overlay_delta` | other: permissions and safety |
| `detach_and_observe_normal_tool_is_rejected_before_start` | delete: X |

### `crates/orca-runtime/src/runtime_tool_scheduler.rs`

| Test | Disposition |
|---|---|
| `scheduler_keeps_a_network_read_forbidden_by_the_frozen_agent_out_of_the_batch` | other: subagents |
| `scheduler_uses_permission_rules_for_the_whole_network_window` | other: permissions and safety |
| `scheduler_builds_the_tool_registry_at_most_once_a_dispatch` | delete: X |
| `scheduler_batches_adjacent_readonly_requests_until_first_non_readonly_boundary` | keep: FILE-U-007 (batch scheduling and result order) |
| `scheduler_serializes_billed_network_reads_when_the_operation_has_a_budget` | other: usage and cost |
| `scheduler_runs_network_reads_in_parallel_when_the_tool_calls_left_cover_the_batch` | keep: FILE-U-007 (batch scheduling and result order) |
| `scheduler_shrinks_a_network_batch_to_the_tool_calls_left_then_runs_the_rest_one_by_one` | keep: FILE-U-007 (batch scheduling and result order) |
| `scheduler_runs_network_reads_in_parallel_only_while_their_fees_fit_the_cost_left` | other: usage and cost |
| `scheduler_keeps_ocr_reads_sequential_under_a_cost_limit` | other: usage and cost |
| `scheduler_counts_local_reads_in_a_network_batch_against_the_tool_calls_left` | keep: FILE-U-007 (batch scheduling and result order) |
| `scheduler_runs_a_bash_call_or_an_mcp_call_on_its_own_never_in_a_batch` | keep: FILE-U-007 (batch scheduling and result order) |
| `scheduler_limits_a_parallel_window_to_remaining_tool_call_allowance` | keep: FILE-U-007 (batch scheduling and result order) |
| `operation_admission_leaves_the_last_network_call_available_for_dispatch` | keep: FILE-U-007 (batch scheduling and result order) |
| `subagent_batch_fits_the_remaining_tool_call_allowance` | other: subagents |
| `scheduler_serializes_same_document_reads` | keep: FILE-U-007 (batch scheduling and result order) |
| `scheduler_keeps_goal_control_tools_out_of_readonly_batches` | other: workflows, Goal and schedules |
| `scheduler_batches_adjacent_sync_subagents_until_first_non_batchable_boundary` | other: subagents |
| `scheduler_batches_only_subagents_the_policy_lets_run_without_asking` | other: permissions and safety |
| `scheduler_dispatches_non_batchable_current_request_as_normal_single_tool` | delete: X |
| `scheduler_returns_none_when_sampling_state_has_no_current_request` | delete: X |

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

### `crates/orca-runtime/src/session.rs`

| Test | Disposition |
|---|---|
| `resume_rebuilds_the_last_appended_state_without_new_messages` | other: conversations on disk |
| `the_system_prompt_sections_are_recorded_at_session_start` | other: conversations on disk |
| `resume_with_an_unchanged_prompt_sends_the_recorded_prompt` | other: conversations on disk |
| `resume_after_a_prompt_change_appends_one_notice` | other: conversations on disk |
| `revoked_trust_rebuilds_the_prompt_without_the_old_instructions` | other: permissions and safety |
| `revoked_nested_trust_rebuilds_the_prompt_without_the_delivered_instructions` | other: permissions and safety |
| `redaction_does_not_change_the_sent_prompt_or_fragments` | other: permissions and safety |
| `a_change_hidden_by_redaction_is_still_delivered` | other: permissions and safety |
| `a_redacted_section_resumes_by_rebuilding` | other: permissions and safety |
| `resuming_twice_at_the_same_boundary_writes_one_notice` | other: conversations on disk |
| `a_removed_section_appends_the_no_longer_applies_note` | other: conversations on disk |
| `fork_reports_the_cwd_and_project_instruction_paths` | other: conversations on disk |
| `duplicate_prompt_section_names_rebuild_the_prompt` | other: conversations on disk |
| `prompt_sections_must_reconstruct_the_stored_content` | other: conversations on disk |
| `malformed_prompt_sections_leave_the_transcript_readable` | other: conversations on disk |
| `an_unknown_prompt_metadata_version_rebuilds_without_notices` | other: conversations on disk |
| `a_session_without_recorded_sections_resumes_as_before` | other: conversations on disk |
| `the_recorded_sections_are_readable_by_the_previous_release` | other: conversations on disk |
| `compaction_rebuilds_the_changed_system_prompt` | other: conversations on disk |
| `session_from_handmade_run_config_installs_user_price_overrides` | other: usage and cost |
| `headless_main_session_prompt_does_not_advertise_computer` | other: computer use |
| `denied_main_session_prompt_does_not_advertise_computer` | other: computer use |
| `custom_main_session_prompt_does_not_advertise_computer` | other: computer use |
| `automatic_memory_recovers_the_exact_turn_from_the_durable_ledger` | other: memory |
| `a_fork_keeps_its_own_copy_of_inherited_large_tool_results` | other: conversations on disk |
| `fork_refuses_a_later_schema_two_meta` | other: conversations on disk |
| `a_fork_does_not_copy_skipped_records_and_the_parent_keeps_them` | other: conversations on disk |
| `fork_writer_does_not_copy_parent_prompt_cache_checkpoint` | other: conversations on disk |
| `agent_memory_prompt_uses_the_starting_project_and_setting` | other: memory |
| `bootstrap_agent_conversation_for_loop_builds_prompt_and_user_turn` | other: turn |
| `three_identical_calls_add_the_reminder` | delete: FILE-I-008 |
| `the_fifth_reminder_includes_the_arguments` | delete: FILE-I-008 (the fifth and eighth reminders include the full short arguments or the first 300 characters of long arguments) |
| `reminders_wait_until_every_tool_in_the_assistant_group_has_settled` | delete: FILE-I-008 (three identical reads and one different read in one reply give a single three-call reminder after all four results) |
| `reminder_streak_survives_compaction_of_older_tool_groups` | other: conversations on disk |
| `a_different_call_resets_the_count` | delete: FILE-I-008 (A, A, B, A, A gives no reminder because changing the path resets the streak) |
| `a_user_message_resets_the_count` | other: turn |
| `argument_key_order_does_not_change_the_key` | other: final sweep |
| `task_wait_never_triggers_a_reminder` | delete: FILE-I-008 (eight calls each to task_wait, task_read_output and task_list give no reminder and preserve the read streak) |
| `the_reminder_survives_resume_as_a_system_message` | other: conversations on disk (also checks list A's poll exemptions for task_wait and task_read_output when rebuilding the streak from history) |
| `tool_result_persistence_failure_keeps_the_live_result_and_marks_degraded` | other: conversations on disk |
| `record_assistant_response_rejects_empty_payload` | other: turn |
| `recorded_assistant_responses_age_an_open_plan_into_a_reminder` | other: TUI |
| `agent_tool_results_keep_only_the_three_newest_images` | other: model |
| `a_tool_results_images_are_recorded_on_its_tool_message` | other: model |
| `interactive_session_records_initial_conversation_and_backtracks_user` | other: conversations on disk |
| `interactive_session_resume_replays_preloaded_transcript` | other: conversations on disk |
| `interrupted_resume_adds_runtime_worktree_hint` | other: conversations on disk |
| `interrupted_resume_exit_does_not_add_runtime_worktree_hint` | other: conversations on disk |
| `interactive_session_resume_restores_compressed_transcript_before_appending` | other: conversations on disk |
| `interactive_session_reports_active_workflows_from_runtime_registry` | other: workflows, Goal and schedules |
| `complete_with_terminal_derives_transcript_status_from_typed_terminal` | other: conversations on disk |

### `crates/orca-runtime/src/system_prompt.rs`

| Test | Disposition |
|---|---|
| `non_repo_prompt_hides_git_status_and_reports_environment` | delete: FILE-I-002 |
| `repo_prompt_preserves_existing_text_except_non_repo_git_context` | delete: FILE-I-002 |
| `prompt_recommends_glob_without_repeating_the_tool_catalog` | delete: X |
| `prompt_does_not_inline_full_tool_json_schemas` | other: model |
| `prompt_asks_for_a_plan_update_as_each_step_finishes` | other: TUI |
| `restricted_prompt_preserves_no_shell_guidance_without_tool_listing` | other: permissions and safety |
| `prompt_separates_waiting_from_the_execution_deadline` | other: model |
| `prompt_names_powershell_7_as_the_active_shell_dialect` | other: model |
| `prompt_warns_against_powershell_7_operators_on_windows_powershell` | other: model |
| `prompt_names_cmd_as_the_active_shell_dialect` | other: model |
| `system_prompt_has_no_date` | other: model |
| `every_prompt_variant_names_what_a_cleanup_may_delete` | other: permissions and safety |
| `prompt_requires_honest_reporting_and_treats_outside_text_as_data` | other: permissions and safety |
| `default_request_prefix_stays_within_the_reviewed_character_budget` | other: model |
| `prompt_routes_dynamic_workflows_through_preview_drafts` | other: workflows, Goal and schedules |
| `prompt_hides_goal_only_tool_from_base_prompt` | other: workflows, Goal and schedules |

### `crates/orca-runtime/src/tool_execution.rs`

| Test | Disposition |
|---|---|
| `typed_tool_completion_commits_before_legacy_visibility` | keep: FILE-U-007 (batch scheduling and result order) |
| `policy_for_tool_execution_preserves_config_permission_rules` | other: permissions and safety |
| `tool_terminal_status_maps_to_runtime_and_extension_lifecycle` | other: extensions |
| `cancelled_pre_tool_hook_returns_cancelled_before_start_result` | other: stopping |
| `full_auto_runs_computer_app_calls_without_asking_but_asks_for_password_entry` | other: computer use |
| `computer_approval_continuation_rejects_changed_bundle` | other: computer use |
| `computer_approval_continuation_rejects_new_secure_field` | other: computer use |
| `computer_approval_continuation_runs_unchanged_request` | other: computer use |
| `computer_window_denial_keeps_the_window_and_continues_the_turn` | other: computer use |
| `computer_window_denial_without_a_snapshot_omits_the_title` | other: computer use |
| `computer_app_and_password_denials_still_require_approval` | other: computer use |
| `computer_secure_text_keys_ask_through_the_real_approval_path` | other: computer use |
| `computer_password_rules_only_preapprove_with_a_whole_tool_allow` | other: computer use |
| `computer_app_prompt_rules_ask_for_password_entry_despite_whole_tool_allow` | other: computer use |
| `computer_hidden_sessions_refuse_list_apps_before_launch_or_approval` | other: computer use |
| `an_approved_computer_call_executes_through_the_runtime_router` | other: computer use |
| `a_computer_call_asks_with_the_bundle_id_as_its_target` | other: computer use |
| `computer_use_preparation_failure_completes_before_start_without_approval` | other: computer use |
| `tool_execution_validation_failure_publishes_once_before_preparation` | other: computer use |
| `an_edit_approval_shows_the_diff_it_would_make` | other: permissions and safety |
| `a_refusal_without_asking_is_a_denied_result_and_the_turn_goes_on` | other: permissions and safety |
| `a_prompt_that_fails_is_still_a_failed_dispatch` | other: permissions and safety |
| `a_changed_read_only_mcp_tool_asks_in_full_auto_and_says_what_changed` | other: permissions and safety |
| `approving_a_changed_mcp_tool_confirms_only_the_definition_that_was_shown` | other: permissions and safety |
| `a_changed_mcp_tool_that_keeps_changing_while_asked_is_denied` | other: permissions and safety |
| `denying_a_changed_mcp_tool_leaves_it_changed` | other: permissions and safety |
| `a_changed_mcp_tool_nobody_can_confirm_is_denied_and_the_run_goes_on` | other: permissions and safety |
| `a_changed_mcp_tool_asks_only_where_a_person_can_answer` | other: permissions and safety |
| `a_trusted_mcp_tool_that_changed_while_asked_is_asked_again_with_the_change` | other: permissions and safety |
| `denying_a_trusted_mcp_tool_that_changed_while_asked_does_not_run_it` | other: permissions and safety |
| `a_trusted_mcp_tool_that_changed_while_asked_is_denied_where_nobody_can_confirm` | other: permissions and safety |
| `an_unchanged_trusted_mcp_tool_is_asked_once` | other: permissions and safety |
| `a_resumed_parked_call_to_a_tool_that_changed_while_its_card_was_open_asks_again` | other: permissions and safety |
| `approval_gate_consumes_matching_preapproved_tool_call_once` | other: permissions and safety |
| `a_prompt_rule_asks_in_full_auto_when_the_provider_names_no_target` | other: permissions and safety |
| `apply_patch_approval_checks_normalized_move_targets` | other: permissions and safety |
| `apply_patch_approval_checks_absolute_rules` | other: permissions and safety |
| `apply_patch_approval_checks_the_effective_alias_target` | other: permissions and safety |
| `apply_patch_keeps_protected_folders_read_only_where_the_sandbox_does` | other: permissions and safety |
| `apply_patch_rewind_exclusions_fail_before_writing` | other: conversations on disk |
| `apply_patch_rewind_removes_effects_of_a_failed_dispatch` | other: conversations on disk |
| `apply_patch_rewind_rejects_paths_the_restore_planner_cannot_resolve` | other: conversations on disk |
| `apply_patch_approval_keeps_the_preview_bound_to_the_prepared_file` | other: permissions and safety |
| `irreversible_commands_ask_in_auto_edit_and_full_auto_unless_a_rule_decides` | other: permissions and safety |
| `an_allow_rule_lets_an_irreversible_command_run_only_when_it_names_each_part` | other: permissions and safety |
| `an_approved_rm_with_a_target_outside_still_keeps_a_copy_of_the_inside_ones` | other: conversations on disk |
| `suggest_shows_why_a_command_is_irreversible` | other: permissions and safety |
| `an_irreversible_command_is_denied_where_nobody_can_confirm_it_and_the_run_goes_on` | other: permissions and safety |
| `an_in_workspace_rm_keeps_a_copy_that_rewind_restores` | other: conversations on disk |
| `denied_approval_preserves_terminal_after_resolved_event_io_error` | other: permissions and safety |
| `approval_event_io_error_stops_dispatch_with_failed_before_start_terminal` | other: permissions and safety |
| `tool_execution_notifies_extension_lifecycle_for_completed_tool` | other: extensions |
| `approval_relevant_pre_tool_mutation_fails_before_dispatch` | other: extensions |
| `tool_execution_routes_ask_user_question_through_turn_interaction_handler` | other: protocols |
| `ask_user_question_without_an_answerer_says_what_to_do_instead` | other: protocols |
| `tool_execution_maps_interaction_io_error_to_indeterminate_terminal` | other: protocols |
| `an_allow_stands_only_while_the_tool_makes_the_call_the_same_kind_of_call` | other: permissions and safety |

### `crates/orca-runtime/src/tool_invocation.rs`

| Test | Disposition |
|---|---|
| `provider_tools_omit_computer_outside_the_tui` | other: computer use |
| `provider_keeps_computer_for_an_interactive_root` | other: computer use |
| `invalid_memory_values_use_the_memory_write_error_at_admission` | other: memory |
| `agent_memory_tools_follow_the_conversation_scope_and_setting` | other: memory |
| `alarm_and_schedule_are_offered_only_to_the_tui_main_conversation` | other: workflows, Goal and schedules |
| `a_disabled_schedule_builtin_leaves_other_tools_resolvable` | other: workflows, Goal and schedules |
| `provider_git_status_exposure_matches_prompt_and_stays_fixed_for_cwd` | delete: FILE-I-002 (prompt and tool visibility in separate folders. FILE-U-004 checks that the decision stays fixed for the same folder.) |
| `apply_patch_flag_off_preserves_the_serialized_provider_prefix` | delete: FILE-I-001 |
| `apply_patch_flag_off_dispatches_the_external_tool` | other: extensions |
| `alarm_flag_off_dispatches_the_external_tool` | other: workflows, Goal and schedules |
| `alarm_is_allowed_in_every_mode_unless_a_user_rule_denies_it` | other: workflows, Goal and schedules |
| `apply_patch_is_absent_unless_enabled` | delete: FILE-I-001 |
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

### `crates/orca-runtime/src/tool_turn_tests.rs`

| Test | Disposition |
|---|---|
| `semantic_commit_failure_precedes_closed_sibling_history_recording` | other: conversations on disk |
| `closing_zero_siblings_skips_semantic_commit` | other: conversations on disk |
| `truncated_tool_output_marks_root_task_and_emits_visible_summary` | delete: X |
| `tool_service_usage_is_charged_to_tracker_budget_and_usage_stream` | other: usage and cost |
| `the_usage_stream_lists_tool_fees_apart_from_the_total` | other: usage and cost |
| `empty_service_usage_charges_nothing` | other: usage and cost |
| `a_service_fee_over_the_budget_stops_the_next_tool_admission` | other: usage and cost |
| `consecutive_web_fetches_run_in_parallel_when_allowed` | keep: FILE-U-007 (batch scheduling and result order) |
| `network_reads_that_need_approval_run_one_by_one` | keep: FILE-U-007 (batch scheduling and result order) |
| `a_failing_fetch_does_not_disturb_the_others_order` | keep: FILE-U-007 (batch scheduling and result order) |
| `an_indeterminate_fetch_settles_the_batch_before_stopping_later_tools` | keep: FILE-U-007 (batch scheduling and result order) |
| `a_write_ends_the_network_batch` | keep: FILE-U-007 (batch scheduling and result order) |
| `the_batch_respects_max_read_parallel` | keep: FILE-U-007 (batch scheduling and result order) |
| `network_reads_run_in_parallel_under_a_tool_call_budget_that_covers_them` | keep: FILE-U-007 (batch scheduling and result order) |
| `a_network_batch_never_starts_a_call_past_the_tool_call_budget` | keep: FILE-U-007 (batch scheduling and result order) |
| `a_cost_budget_runs_together_only_the_fetches_whose_fees_fit` | other: usage and cost |
| `fetches_in_a_parallel_batch_are_marked_like_fetches_run_one_by_one` | other: permissions and safety |
| `a_budgeted_network_batch_settles_like_fetches_run_one_by_one` | other: usage and cost |
| `run_tool_turns_charges_a_billed_tool_call` | other: usage and cost |
| `run_tool_turns_closes_unstarted_siblings_when_a_fee_cannot_be_reported` | other: usage and cost |
| `sampling_request_state_advances_over_single_and_batch_tool_requests` | delete: X |
| `sampling_request_state_builds_and_advances_dispatch_windows` | delete: X |
| `sampling_request_state_records_approval_required_normal_tool_result` | other: permissions and safety |
| `sampling_request_state_returns_subagent_failure_to_the_model` | other: subagents |
| `sampling_request_state_terminalizes_continuation_ownership_violation` | other: permissions and safety |
| `sampling_request_state_records_cancelled_normal_tool_result_as_terminal` | other: stopping |
| `sampling_request_state_returns_for_indeterminate_normal_tool_result` | delete: X |
| `record_readonly_batch_results_records_each_tool_message_in_order` | delete: FILE-I-007 |
| `record_readonly_batch_results_keeps_live_terminals_after_history_failure` | other: conversations on disk |
| `run_normal_tool_turn_executes_and_records_tool_result` | other: turn |
| `run_script_reads_a_real_file_and_returns_only_what_the_script_computed` | other: run_script |
| `run_script_records_each_batch_of_calls_as_it_ends` | other: run_script |
| `run_script_says_when_it_is_turned_off` | other: run_script |
| `a_script_cannot_write_or_read_outside_the_workspace` | other: permissions and safety |
| `a_long_script_result_is_cut_like_any_tool_output` | other: run_script |
| `a_script_stops_at_its_tool_call_limit_and_can_still_answer` | other: run_script |
| `run_normal_tool_turn_preserves_root_task_cancellation_scope` | other: stopping |
| `readonly_tool_batch_uses_the_workspace_path_selected_at_acceptance` | other: permissions and safety |
| `run_readonly_tool_turn_executes_and_records_batch_results` | keep: FILE-U-007 (batch scheduling and result order) |
| `run_readonly_tool_turn_returns_cancelled_after_closing_batch` | other: stopping |
| `run_readonly_tool_turn_records_pre_hook_failures_without_panicking` | other: extensions |
| `run_readonly_tool_turn_cancels_blocked_pre_hook_before_tool_start` | other: stopping |
| `child_policy_failure_cancels_unstarted_siblings_and_ends_the_turn` | other: subagents |
| `run_tool_turns_closes_requests_after_subagent_batch_event_io_error` | other: subagents |
| `run_tool_turns_preserves_known_current_result_after_event_io_error` | keep: FILE-U-007 (batch scheduling and result order) |
| `run_tool_turns_preserves_invalid_input_after_pre_dispatch_event_io_error` | keep: FILE-U-007 (batch scheduling and result order) |
| `run_tool_turns_preserves_readonly_batch_results_after_event_io_error` | keep: FILE-U-007 (batch scheduling and result order) |
| `run_tool_turns_degrades_history_and_keeps_sibling_running` | other: conversations on disk |
| `tool_turn_closes_unstarted_siblings_on_cancel` | other: stopping |
| `tool_turn_closes_all_pending_calls_when_cancelled_before_dispatch` | other: stopping |
| `sequential_subagents_stop_after_first_child_crosses_budget` | other: subagents |
| `terminal_tool_turn_carries_status_and_optional_error` | other: turn |

### `crates/orca-runtime/src/workspace_git.rs`

| Test | Disposition |
|---|---|
| `detects_git_directory_at_workspace_root` | keep: FILE-U-004 (Git detection and ignore rules) |
| `detects_git_file_for_worktrees_and_submodules` | keep: FILE-U-004 (Git detection and ignore rules) |
| `detects_git_directory_in_cwd_ancestor` | keep: FILE-U-004 (Git detection and ignore rules) |
| `detects_non_repo_without_walking_above_fixture_ceiling` | keep: FILE-U-004 (Git detection and ignore rules) |
| `detects_repository_when_git_dir_is_set` | keep: FILE-U-004 (Git detection and ignore rules) |
| `detects_relative_git_dir_from_cwd` | keep: FILE-U-004 (Git detection and ignore rules) |
| `ignores_invalid_git_dir` | keep: FILE-U-004 (Git detection and ignore rules) |
| `invalid_git_dir_keeps_walking_for_repository_markers` | keep: FILE-U-004 (Git detection and ignore rules) |
| `detects_git_file_with_relative_gitdir` | keep: FILE-U-004 (Git detection and ignore rules) |
| `rejects_invalid_git_markers` | keep: FILE-U-004 (Git detection and ignore rules) |
| `ignores_invalid_markers_and_keeps_walking` | keep: FILE-U-004 (Git detection and ignore rules) |
| `git_work_tree_decision_is_memoized_by_canonical_cwd` | keep: FILE-U-004 (Git detection and ignore rules, including the per-folder repository decision) |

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
| `untracked_hosted_turn_does_not_recount_an_earlier_child_write` | other: turn |
| `canonical_hosted_edit_emits_committed_diff` | delete: FILE-I-006 |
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

### `crates/orca-tools/src/apply_patch.rs`

| Test | Disposition |
|---|---|
| `partial_preview_uses_the_written_file_after_an_editor_save` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `a_move_sets_destination_mode_before_a_failed_write` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `eof_deletion_preserves_the_last_retained_line_ending` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `dense_source_lines_are_checked_against_the_working_memory_budget` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `apply_patch_applies_a_multi_file_patch` | delete: FILE-E-007 |
| `a_commit_failure_reports_written_failed_and_not_attempted` | delete: FILE-E-009 (Unix only. On Windows, `patch_refuses_replaced_or_edited_targets` checks failed commits and `patch_reports_cancellation_before_an_operation_as_not_attempted` checks the unattempted operation.) |
| `parses_add_delete_update_and_move` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `preflight_retains_the_source_and_destination_of_a_move` | delete: X |
| `deleting_or_moving_a_link_leaves_its_target_intact` | other: permissions and safety |
| `case_aliases_on_a_case_insensitive_volume_are_repeated_paths` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `a_partial_move_reports_its_written_destination` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `rejects_a_patch_without_begin_or_end` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `a_path_used_twice_in_one_patch_is_rejected` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `an_outside_path_rejects_the_whole_patch` | other: permissions and safety |
| `drive_relative_and_root_relative_paths_are_rejected` | other: permissions and safety |
| `updating_a_missing_file_is_rejected` | delete: FILE-E-008 |
| `adding_an_existing_file_is_rejected` | delete: FILE-E-008 |
| `context_matching_falls_back_through_whitespace_levels` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `an_ambiguous_hunk_is_rejected` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `patch_refuses_a_parent_link_introduced_after_preparation` | other: permissions and safety |
| `patch_rejects_windows_special_path_forms` | other: permissions and safety |
| `patch_refuses_a_parent_reparse_point_introduced_after_preparation` | other: permissions and safety |
| `patch_refuses_replaced_or_edited_targets` | other: permissions and safety |
| `patch_refuses_a_file_whose_permissions_changed_after_preparation` | other: permissions and safety |
| `patch_refuses_hard_links_before_writing` | other: permissions and safety |
| `patch_rejects_equivalent_unicode_names_before_creating_either` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `patch_reports_cancellation_before_an_operation_as_not_attempted` | other: stopping |
| `patch_reports_a_directory_created_before_a_failed_file` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `patch_preserves_an_explicit_blank_line` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `patch_rejects_context_only_hunks` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `patch_rejects_a_forward_whitespace_match_after_an_exact_match` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `patch_limits_input_and_operation_count` | delete: FILE-E-011 |
| `patch_limits_retained_text_before_writing` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `patch_limits_matching_work_before_writing` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `a_crlf_file_keeps_its_line_endings` | keep: FILE-U-005 (line endings, patch matching and commit failures) |

### `crates/orca-tools/src/bash.rs`

| Test | Disposition |
|---|---|
| `streaming_reader_io_failure_is_returned` | other: commands and web tools |
| `streaming_reader_panic_is_returned` | other: commands and web tools |
| `streaming_large_unterminated_output_is_bounded_before_result_truncation` | delete: FILE-E-025 |
| `host_bash_fixture_does_not_inherit_open_stdin` | other: stopping |
| `escaped_session_descendant_cannot_deadlock_stream_shutdown` | other: commands and web tools |
| `escaped_stream_pipe_holder_helper` | other: commands and web tools |
| `bash_wait_observes_cancel_callback` | other: stopping |
| `bash_wait_preserves_one_shot_cancel_observation` | other: stopping |
| `streaming_bash_wait_observes_cancel_callback` | other: stopping |
| `streaming_completed_process_wins_cancellation_observed_during_callback` | other: stopping |
| `streaming_bash_keeps_polling_cancel_after_output_closes` | other: stopping |
| `noisy_streaming_cancel_does_not_deadlock_reader_shutdown` | other: stopping |
| `bash_command_allows_additional_working_directory_writes` | other: permissions and safety |

### `crates/orca-tools/src/edit.rs`

| Test | Disposition |
|---|---|
| `a_multi_line_edit_matches_a_crlf_file` | delete: FILE-E-005 |
| `old_text_with_crlf_still_matches_a_crlf_file` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `uniqueness_is_counted_on_normalized_text` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `an_lf_file_is_edited_as_before` | delete: FILE-E-003 |
| `a_file_without_crlf_majority_is_edited_byte_exactly` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `successful_edit_via_raw_arguments` | delete: FILE-E-003 |
| `successful_edit_via_dsl_target` | delete: X |
| `fails_when_old_text_not_found` | delete: FILE-E-004 |
| `fails_when_old_text_matches_multiple` | delete: FILE-E-004 |
| `fails_when_old_text_is_empty` | delete: FILE-E-004 |
| `fails_when_file_does_not_exist` | delete: FILE-E-004 |
| `fails_with_invalid_json_arguments` | delete: X |
| `raw_arguments_takes_precedence_over_target` | delete: X |
| `oversized_file_is_rejected_before_exact_match_scan` | delete: FILE-E-006 |
| `preview_shows_the_diff_an_edit_would_make_without_writing` | other: permissions and safety |
| `preview_of_an_edit_that_cannot_apply_is_none` | other: permissions and safety |
| `successful_edit_emits_committed_file_change_preview` | delete: FILE-I-006 |
| `an_edit_through_a_relative_link_outside_is_refused` | other: permissions and safety |
| `an_edit_through_a_link_outside_or_a_dangling_link_is_refused` | other: permissions and safety |
| `a_parent_folder_swapped_for_a_link_after_planning_is_not_followed` | other: permissions and safety |
| `an_edit_does_not_follow_a_link_swapped_in_after_planning` | other: permissions and safety |
| `an_edit_through_a_link_inside_the_workspace_still_works` | other: permissions and safety |
| `a_fifo_at_the_target_is_refused_without_waiting_for_a_writer` | other: permissions and safety |
| `absolute_paths_in_either_spelling_of_a_linked_workspace_are_edited` | other: permissions and safety |
| `a_parent_folder_swapped_for_a_junction_after_planning_is_not_followed` | other: permissions and safety |

### `crates/orca-tools/src/file_admission.rs`

| Test | Disposition |
|---|---|
| `whole_file_reader_rejects_growth_beyond_descriptor_metadata` | keep: FILE-U-002 (streaming file reads) |
| `streamed_utf8_accepts_codepoint_split_across_read_chunks` | keep: FILE-U-002 (streaming file reads) |
| `streamed_utf8_rejects_invalid_bytes_outside_retained_output` | delete: FILE-E-014 |
| `streamed_read_observes_cancellation_between_chunks` | other: stopping |
| `bounded_text_matches_existing_micro_compaction_shape` | delete: FILE-E-013 |
| `tiny_bounded_text_keeps_only_a_valid_prefix` | keep: FILE-U-002 (streaming file reads) |
| `file_change_preview_omits_oversized_inputs` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `file_change_preview_bounds_rendered_unified_diff` | keep: FILE-U-006 (output limits, arguments and tool configuration) |

### `crates/orca-tools/src/git.rs`

| Test | Disposition |
|---|---|
| `a_status_told_to_stop_is_cancelled` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `a_status_run_can_name_its_repository` | other: permissions and safety |
| `a_named_status_starts_the_git_it_is_given` | other: permissions and safety |
| `git_status_turns_off_the_programs_a_repository_can_name` | other: permissions and safety |
| `git_status_does_not_take_a_bare_looking_folder_for_the_repository` | other: permissions and safety |
| `git_status_capture_counts_both_partial_characters_at_the_gap` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `git_status_capture_trims_a_split_character_after_an_invalid_byte` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `git_status_counts_the_bytes_missing_between_complete_characters` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `git_status_output_is_bounded_at_ingress` | delete: FILE-E-025 |

### `crates/orca-tools/src/glob.rs`

| Test | Disposition |
|---|---|
| `glob_prunes_git_even_when_named_or_reincluded_or_used_as_the_base` | keep: FILE-U-004 (Git detection and ignore rules) |
| `glob_only_opens_hidden_names_matching_a_dot_component_or_reincluded` | keep: FILE-U-004 (Git detection and ignore rules) |
| `glob_filters_the_windows_hidden_attribute_unless_reincluded` | keep: FILE-U-004 (Git detection and ignore rules) |
| `glob_both_modes_inherit_ignore_rules_and_prune_ignored_directories` | keep: FILE-U-004 (Git detection and ignore rules) |
| `glob_skips_entries_whose_real_location_is_outside` | delete: FILE-E-002 |
| `glob_rechecks_selected_entries_before_emission` | other: permissions and safety |
| `a_walk_told_to_stop_is_cancelled` | other: stopping |
| `glob_defaults_to_first_500_results` | delete: FILE-E-018 |
| `glob_respects_explicit_offset_and_head_limit` | delete: FILE-E-018 |
| `fuzzy_mode_returns_ranked_relative_matches` | delete: FILE-E-019 |
| `fuzzy_mode_scopes_search_path` | delete: FILE-E-019 |

### `crates/orca-tools/src/grep.rs`

| Test | Disposition |
|---|---|
| `grep_retries_starting_the_pool_after_a_failure` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `a_search_after_a_stalled_one_still_completes` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `grep_returns_at_the_deadline_while_the_search_is_still_blocked` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `grep_matches_the_whole_line_without_matching_a_cut` | delete: FILE-I-014 |
| `grep_notes_each_line_over_sixteen_mib_once` | delete: FILE-I-014 |
| `grep_continues_at_the_first_match_cut_by_the_byte_budget` | delete: FILE-E-023 |
| `grep_reports_a_budget_too_small_to_show_a_match` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `grep_paginates_without_skipping_matches_across_chunk_and_batch_boundaries` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `grep_checks_cancellation_during_discovery` | other: stopping |
| `grep_skips_an_oversized_ignore_file` | delete: FILE-I-015 |
| `grep_searches_deep_trees_with_a_low_descriptor_limit` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `grep_uses_byte_regex_with_unicode_defaults` | delete: FILE-I-012 |
| `grep_refuses_explicit_line_breaks_in_patterns` | delete: FILE-I-012 |
| `grep_admits_whitelisted_hidden_files_and_always_skips_dot_git` | delete: FILE-E-024 |
| `grep_reports_explicit_binary_matches` | delete: FILE-I-013 (Unix only. The explicit binary match report has no Windows check.) |
| `grep_reports_an_unreadable_explicit_file_and_skips_it_recursively` | delete: FILE-I-013 |
| `grep_preserves_literal_backslashes_in_unix_paths` | delete: FILE-I-013 |
| `grep_resolves_a_relative_global_excludes_file_from_the_workspace` | keep: FILE-U-004 (Git detection and ignore rules) |
| `directory_search_keeps_matches_in_utf8_files_with_a_bom` | delete: FILE-I-012 |
| `recursive_grep_keeps_native_filenames_in_the_page` | delete: FILE-E-022 |
| `recursive_grep_decodes_unicode_and_returns_a_sorted_page` | delete: FILE-I-012 |
| `an_unreadable_file_is_skipped_and_search_continues` | delete: FILE-I-013 |
| `a_symlinked_ignore_file_pointing_outside_is_not_read` | other: permissions and safety |
| `the_global_excludes_file_still_filters` | keep: FILE-U-004 (Git detection and ignore rules) |
| `a_linked_worktrees_info_exclude_still_filters` | keep: FILE-U-004 (Git detection and ignore rules) |
| `repository_excludes_apply_when_the_workspace_is_a_subdirectory` | keep: FILE-U-004 (Git detection and ignore rules) |
| `ancestor_ignore_rules_stop_at_the_repository_root` | keep: FILE-U-004 (Git detection and ignore rules) |
| `outside_repository_excludes_require_an_association` | keep: FILE-U-004 (Git detection and ignore rules) |
| `in_tree_gitignore_still_filters` | delete: FILE-E-024 |
| `a_pattern_starting_with_a_dash_is_searched_literally` | delete: FILE-E-021 |
| `option_shaped_patterns_are_searched_literally` | delete: FILE-E-021 |
| `a_pattern_with_an_equals_sign_is_searched_literally` | delete: FILE-E-021 |
| `an_empty_pattern_still_matches_every_line` | delete: FILE-I-012 |
| `a_path_outside_the_workspace_is_refused` | delete: FILE-E-002 (Unix only. On Windows, CMD-E-024 checks the shared path resolver through read_file and `windows_resolver_accepts_relative_targets_from_a_verbatim_workspace` checks rejection of `..`.) |
| `a_symlink_leading_out_of_the_workspace_is_refused` | delete: FILE-E-002 |
| `a_path_naming_the_workspace_itself_searches_everything` | delete: FILE-E-020 |
| `an_absolute_path_inside_the_workspace_is_searched` | delete: FILE-E-020 |
| `absolute_search_roots_report_workspace_relative_paths` | keep: FILE-U-001 (workspace paths) |
| `a_dot_slash_prefix_keeps_relative_output` | delete: FILE-E-020 |
| `a_path_named_dash_is_searched_as_a_file` | delete: FILE-E-021 |
| `search_matches_the_resolved_path` | delete: FILE-E-020 |
| `missing_search_path_completes_with_no_matches` | delete: FILE-E-020 |
| `grep_defaults_to_first_250_results` | delete: FILE-E-022 |
| `grep_respects_explicit_offset_and_head_limit` | delete: FILE-E-022 |
| `grep_zero_head_limit_uses_default_page` | delete: FILE-I-011 |
| `grep_head_limit_is_clamped_to_safety_ceiling` | delete: FILE-I-011 |
| `grep_paginates_the_complete_stream_before_retention` | keep: FILE-U-003 (grep and git_status paging and failures) |
| `grep_output_is_bounded_at_process_ingress` | delete: FILE-I-014 |
| `search_reports_no_matches_with_the_builtin_contract` | delete: FILE-E-020 |
| `a_search_told_to_stop_is_cancelled` | other: stopping |
| `grep_keeps_a_cancellation_observed_once` | other: stopping |

### `crates/orca-tools/src/lib.rs`

| Test | Disposition |
|---|---|
| `a_file_used_as_a_directory_is_an_error` | delete: FILE-E-015 |
| `a_missing_intermediate_directory_is_an_error` | delete: FILE-E-015 |
| `an_empty_path_means_the_workspace_root` | delete: FILE-E-015 |
| `relative_targets_are_normalized_against_verbatim_workspace_spellings` | keep: FILE-U-001 (workspace paths) |
| `windows_resolver_accepts_relative_targets_from_a_verbatim_workspace` | keep: FILE-U-001 (workspace paths) |
| `verbatim_and_normal_windows_paths_compare_equal` | keep: FILE-U-001 (workspace paths) |
| `verbatim_unc_and_unc_compare_equal` | keep: FILE-U-001 (workspace paths) |
| `drive_relative_paths_are_refused` | other: permissions and safety |
| `macos_read_resolver_accepts_equivalent_root_spellings_by_identity` | keep: FILE-U-001 (workspace paths) |
| `windows_resolver_accepts_normal_and_verbatim_paths_with_mixed_separators` | keep: FILE-U-001 (workspace paths) |
| `windows_write_rules_meet_a_file_however_its_absolute_path_is_written` | other: permissions and safety |
| `writes_refuse_a_workspace_replaced_by_a_link` | other: permissions and safety |
| `windows_writes_refuse_a_workspace_replaced_by_a_junction` | other: permissions and safety |
| `windows_workspace_reads_refuse_a_swapped_root_junction` | other: permissions and safety |
| `windows_workspace_reads_refuse_a_spill_junction_swap` | other: permissions and safety |
| `windows_unc_paths_use_the_workspace_spelling` | keep: FILE-U-001 (workspace paths) |
| `a_directory_swapped_for_a_link_after_resolution_is_refused` | other: permissions and safety |
| `a_workspace_swapped_for_a_link_before_the_first_read_is_refused` | other: permissions and safety |
| `a_recloned_workspace_at_the_same_path_keeps_working` | delete: FILE-E-016 |
| `a_new_session_after_a_reclone_reads_normally` | delete: FILE-E-016 |
| `a_workspace_root_swapped_after_resolution_is_refused` | other: permissions and safety |
| `an_outward_link_in_a_parent_is_refused` | delete: FILE-E-002 |
| `micro_compact_preserves_head_and_tail` | delete: FILE-E-013 |
| `default_registry_exposes_builtin_tool_metadata` | other: permissions and safety |
| `registry_control_semantics_resolves_registered_identity_and_aliases` | other: stopping |
| `registry_resolves_list_files_to_discovery_capabilities` | delete: FILE-I-010 |
| `model_visible_tools_hide_list_files_after_glob_exists` | delete: FILE-I-001 |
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
| `readonly_batch_ignores_caller_supplied_write_action_for_read_tool` | delete: X |
| `canonical_action_kind_ignores_caller_supplied_read_for_shell` | other: permissions and safety |
| `registry_executes_glob_with_pattern_and_path` | delete: FILE-E-017 |
| `registry_executes_glob_with_workspace_prefixed_pattern_from_dot_path` | delete: FILE-E-017 |
| `registry_executes_glob_with_no_matches` | delete: FILE-E-017 |
| `registry_executes_glob_with_fuzzy_query` | delete: FILE-E-019 |
| `registry_exposes_glob_fuzzy_schema` | delete: FILE-I-001 |
| `registry_executes_glob_with_truncated_kind` | delete: FILE-E-027 |
| `registry_executes_builtin_tool_by_registered_name` | delete: FILE-E-013 |

### `crates/orca-tools/src/list_files.rs`

| Test | Disposition |
|---|---|
| `list_files_skips_entries_whose_real_location_is_outside` | delete: FILE-E-002 |
| `list_files_rechecks_selected_entries_before_emission` | other: permissions and safety |
| `missing_directory_completes_with_empty_listing` | delete: FILE-I-010 |

### `crates/orca-tools/src/process.rs`

| Test | Disposition |
|---|---|
| `orca_helper_processes_do_not_inherit_orca_credentials` | other: permissions and safety |
| `unavailable_sandbox_error_includes_backend_and_probe_reason` | other: permissions and safety |
| `shell_command_uses_the_resolved_windows_dialect` | other: commands and web tools |
| `child_output_is_bounded_at_ingress_with_exact_omission_counts` | delete: FILE-E-025 |
| `bounded_line_reader_caps_newline_free_stdout` | other: conversations on disk |
| `bounded_line_collector_error_still_drains_and_reaps` | other: conversations on disk |
| `escaped_session_descendant_cannot_extend_wait_past_deadline` | other: commands and web tools |
| `escaped_pipe_holder_helper` | other: commands and web tools |
| `reader_io_failure_is_returned` | other: commands and web tools |
| `reader_panic_is_returned` | other: commands and web tools |
| `ordinary_child_exit_leaves_a_descendant_that_ignores_term_running` | other: stopping |
| `deadlines_and_cancellation_stop_descendants_after_the_leader_exits` | other: stopping |
| `force_kill_stops_a_registered_process_group` | other: stopping |
| `escaped_descendant_writing_to_the_pipe_cannot_outlive_the_drain_timeout` | other: commands and web tools |
| `completed_process_wins_cancellation_observed_during_callback` | other: stopping |

### `crates/orca-tools/src/read_document.rs`

| Test | Disposition |
|---|---|
| `in_workspace_links_still_read` | other: permissions and safety (workspace boundaries. read_document returns OCR text through an inward link. FILE-E-002 checks that the file opens.) |
| `read_document_reads_a_pdf_through_ocr` | other: commands and web tools |
| `read_document_reports_the_pages_deepseek_bills` | other: usage and cost |
| `a_cached_read_is_not_billed` | other: usage and cost |
| `parallel_reads_of_one_document_share_one_recognition` | other: commands and web tools |
| `a_waiting_read_can_be_cancelled` | other: stopping |
| `a_read_waiting_on_a_failed_recognition_gets_its_failure` | other: commands and web tools |
| `a_waiting_read_takes_over_when_the_recognizing_read_is_cancelled` | other: commands and web tools |
| `a_cancelled_read_neither_claims_nor_reads_the_file` | other: stopping |
| `a_read_cancelled_while_it_loads_the_file_does_not_hash_it` | other: stopping |
| `a_partial_or_empty_recognition_stays_off_disk` | other: commands and web tools |
| `a_corrupt_disk_entry_is_recognized_again` | other: commands and web tools |
| `the_disk_cache_is_skipped_when_it_cannot_be_written` | other: commands and web tools |
| `ocr_cache_keeps_the_most_recent_documents` | other: commands and web tools |
| `read_document_can_be_cancelled_before_the_upload` | other: stopping |

### `crates/orca-tools/src/read_file.rs`

| Test | Disposition |
|---|---|
| `truncated_read_completes_with_truncated_kind` | delete: FILE-E-013 |
| `read_file_respects_offset_and_limit` | delete: FILE-E-012 |
| `read_file_reports_short_file_when_offset_is_past_end` | delete: FILE-E-012 |
| `read_file_rejects_non_regular_paths_before_reading` | delete: FILE-E-015 |
| `ranged_read_bounds_a_selected_newline_free_line` | keep: FILE-U-002 (streaming file reads) |
| `read_file_observes_cancellation_between_chunks` | other: stopping |
| `raw_read_rejects_invalid_utf8_beyond_the_retained_preview` | delete: FILE-E-014 |
| `ranged_read_preserves_crlf_and_unterminated_final_line_semantics` | keep: FILE-U-002 (streaming file reads) |
| `read_file_points_binary_documents_at_read_document` | delete: FILE-E-014 |
| `read_file_still_reads_documents_that_are_text` | delete: FILE-E-014 |

### `crates/orca-tools/src/registry.rs`

| Test | Disposition |
|---|---|
| `bash_tool_description_does_not_claim_a_posix_shell_on_every_host` | delete: FILE-I-001 |
| `the_bash_description_has_the_guidance_and_no_stray_spaces` | delete: FILE-I-001 |
| `the_edit_description_says_to_read_first` | delete: FILE-I-001 |
| `the_read_file_description_prefers_it_over_shell` | delete: FILE-I-001 |
| `apply_patch_catalog_describes_partial_commit_results` | delete: FILE-I-001 (the opt-in apply_patch snapshot checks the description, including Written and Partially written, and the parameter schema) |
| `alarm_is_registered_only_for_an_enabled_session` | other: workflows, Goal and schedules |

### `crates/orca-tools/src/registry_tests.rs`

| Test | Disposition |
|---|---|
| `a_large_mcp_result_is_saved_and_pointed_to` | other: permissions and safety |
| `a_storage_failure_keeps_the_original_result` | other: commands and web tools |
| `a_symlink_in_the_spill_dir_is_refused` | other: permissions and safety |
| `spill_reads_and_writes_refuse_a_linked_ancestor` | other: permissions and safety |
| `computer_description_keeps_named_apps_in_the_gui_and_stays_short` | other: computer use |
| `memory_read_description_explains_keywords_separated_by_spaces` | other: memory |
| `history_search_is_a_read_only_tool_offered_with_memory` | other: memory |
| `memory_write_description_asks_for_the_rule_in_the_description` | other: memory |
| `computer_type_schema_exposes_literal_input_rules_to_the_model` | other: computer use |
| `computer_tool_has_the_direct_conservative_contract` | other: computer use |
| `mcp_cancellation_mapping_requires_exact_error_and_observation` | other: stopping |
| `an_mcp_result_with_images_completes_with_them` | other: extensions |
| `a_read_only_mcp_tool_is_a_read_action` | other: extensions |
| `billed_tools_stay_outside_the_read_batch` | other: usage and cost |
| `read_document_is_a_network_tool_outside_the_read_batch` | other: permissions and safety |
| `web_search_schema_exposes_fresh_days` | delete: FILE-I-001 |
| `registry_control_semantics_are_conservative_by_resolved_identity` | other: stopping |
| `git_status_is_refused_outside_the_runtime` | other: permissions and safety |
| `registry_rejects_arguments_that_do_not_match_tool_schema` | delete: FILE-I-003 |
| `update_goal_schema_accepts_structured_evidence_and_blocker` | other: workflows, Goal and schedules |
| `list_files_accepts_a_path_without_a_pattern_in_validation_and_execution` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `registry_rejects_glob_arguments_that_match_no_any_of_branch` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `update_plan_accepts_null_explanation` | other: TUI |
| `validation_errors_teach_allowed_and_required_properties` | keep: FILE-U-006 (output limits, arguments and tool configuration, including allowed and required property lists) |
| `optional_nulls_are_omitted_only_for_builtin_arguments_that_reject_null` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `registry_omits_null_read_options_even_for_direct_calls` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `glob_accepts_null_mode_with_a_pattern_including_all_strict_fields` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `validator_null_branch_only_accepts_null` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `validator_ignores_unknown_type_names_including_in_type_lists` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `validator_type_lists_without_names_leave_the_value_unconstrained` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `validator_checks_structure_under_unknown_types` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `validator_type_lists_check_the_value_and_its_children` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `validator_rejects_arguments_that_match_multiple_one_of_branches` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `validator_accepts_arguments_that_match_any_of_branch` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `validator_rejects_arguments_that_match_no_any_of_branch` | keep: FILE-U-006 (output limits, arguments and tool configuration) |
| `run_script_is_a_read_only_tool_the_read_batch_never_takes` | other: permissions and safety |
| `run_script_outside_the_runtime_says_so` | other: run_script |
| `workflow_mailbox_tools_have_autoedit_safe_action_kinds` | other: workflows, Goal and schedules |
| `workflow_task_list_tools_have_autoedit_safe_action_kinds` | other: workflows, Goal and schedules |
| `package3_task_tools_are_model_visible_with_safe_action_kinds` | other: permissions and safety (the snapshot omits approval classes and concurrency. task_stop is Write and runs alone. task_list is Read and concurrent-safe.) |
| `bash_is_the_only_model_visible_command_entry_point` | delete: FILE-I-001 |
| `bash_schema_separates_waiting_from_the_execution_deadline` | delete: FILE-I-001 |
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
| `normalizes_plan_boolean_status_flags` | other: TUI |
| `an_mcp_call_targets_its_own_tool_name` | other: permissions and safety |
| `command_and_task_tools_extract_a_stable_target` | other: permissions and safety |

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

### `crates/orca-tools/src/workspace_read.rs`

| Test | Disposition |
|---|---|
| `missing_workspace_file_reports_not_found` | keep: FILE-U-002 (streaming file reads) |

### `crates/orca-tools/src/write_file.rs`

| Test | Disposition |
|---|---|
| `preview_shows_a_new_file_without_creating_it_or_its_directory` | other: permissions and safety |
| `preview_of_a_path_outside_the_workspace_is_none` | other: permissions and safety |
| `writing_lf_text_over_a_crlf_file_keeps_crlf` | delete: FILE-E-005 |
| `write_file_samples_the_start_of_a_large_file` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `overwriting_a_crlf_file_too_large_to_preview_keeps_crlf` | keep: FILE-U-005 (line endings, patch matching and commit failures) |
| `content_with_crlf_is_written_as_given` | delete: FILE-E-003 |
| `a_new_file_is_written_as_given` | delete: FILE-E-003 |
| `write_creates_file` | delete: FILE-E-003 |
| `write_creates_parent_dirs` | delete: FILE-E-003 |
| `write_rejects_path_escape` | other: permissions and safety |
| `overwrite_emits_committed_file_change_preview` | delete: FILE-I-006 (the write_file overwrite of note.txt produces a unified diff naming the file with -patched and +replaced) |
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

### `tests/runtime_contracts/runtime_lifecycle_contract.rs`

| Test | Disposition |
|---|---|
| `reported_session_triggers_soft_compaction` | other: conversations on disk |
| `session_lifecycle_assigns_agent_task_and_monotonic_turns` | other: turn |
| `turn_started_event_carries_task_lifecycle_payload` | other: turn |
| `turn_runner_advances_lifecycle_and_builds_started_event` | other: turn |
| `turn_runner_advances_lifecycle_without_emitting_event` | other: turn |
| `finish_task_maps_run_status_to_lifecycle_status` | other: turn |
| `shell_task_snapshot_serializes_lifecycle_payload` | delete: X |
| `task_actor_starts_turns_without_implicit_ceiling` | other: turn |
| `task_actor_starts_turn_from_existing_lifecycle_state` | other: turn |
| `task_actor_advances_turn_without_emitting_event` | other: turn |
| `task_actor_routes_model_turn_and_updates_cost_model` | other: turn |
| `task_actor_records_usage_and_reports_budget_exhaustion` | other: turn |
| `task_actor_runs_pre_model_hook_and_returns_injected_context` | other: extensions |
| `task_actor_formats_post_model_hook_failure_as_warning` | other: extensions |
| `task_actor_calls_streaming_provider_and_forwards_model_deltas` | other: model |
| `task_actor_builds_shell_tool_events_with_task_lifecycle` | delete: X |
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
| `tool_actor_context_allows_bash_writes_to_additional_working_directories` | other: permissions and safety |
| `tool_actor_context_retries_bash_after_filesystem_permission_grant` | other: permissions and safety |
| `tool_actor_context_retries_workspace_git_write_after_permission_grant` | other: permissions and safety |
| `tool_actor_context_reports_git_index_lock_sandbox_denial` | other: permissions and safety |
| `tool_actor_context_cancels_normal_tool_before_admission_without_shell_task` | other: stopping |
| `the_tighter_of_the_caller_deadline_and_the_configured_cap_wins` | other: commands and web tools |
| `tool_actor_context_executes_workflow_ipc_guardrail_without_child_context` | other: workflows, Goal and schedules |
| `tool_actor_context_executes_workflow_ipc_against_runtime_trait` | other: workflows, Goal and schedules |
| `tool_actor_context_executes_workflow_draft_preview` | other: workflows, Goal and schedules |
| `controller_turn_started_events_include_agent_task_lifecycle` | other: turn |

### `tests/runtime_contracts/tool_contract.rs`

| Test | Disposition |
|---|---|
| `read_file_emits_tool_request_and_completed_events` | delete: FILE-E-013 (read result and truncation. Protocols owns the requested read action and target.) |
| `git_status_emits_completed_tool_event` | delete: FILE-E-025 (full-auto on all platforms. FILE-E-026 exercises sandboxed cancellation in the TUI on Unix only. On Windows, `git_status_on_windows_runs_only_for_an_accepted_repository` checks the sandbox at the runtime layer.) |
| `grep_emits_completed_tool_event_with_matches` | delete: FILE-E-020 (search results. Protocols owns the requested read action and target.) |
| `suggest_bash_is_denied_or_fails_closed_without_a_sandbox` | other: permissions and safety |
| `full_auto_bash_tool_events_include_shell_task_lifecycle` | delete: X |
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

### `crates/orca-runtime/src/irreversible_command.rs`

| Test | Disposition |
|---|---|
| `a_call_in_a_moved_workspace_is_held_for_a_person` | other: permissions and safety |

### `crates/orca-runtime/src/runtime_host_tests.rs`

| Test | Disposition |
|---|---|
| `set_cwd_moves_the_workspace_commands_run_in` | other: permissions and safety |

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

### `crates/orca-runtime/src/terminal_service.rs`

| Test | Disposition |
|---|---|
| `a_command_is_refused_at_launch_when_its_folder_left_the_accepted_workspace` | other: permissions and safety |
| `a_command_in_the_accepted_workspace_passes_the_launch_check` | other: permissions and safety |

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

### `crates/orca-tools/src/web_search.rs`

| Test | Disposition |
|---|---|
| `a_brave_redirect_is_not_followed_with_the_key` | other: permissions and safety |

### `crates/orca-tui/src/git_command.rs`

| Test | Disposition |
|---|---|
| `git_reads_run_without_the_programs_a_repository_can_name` | other: permissions and safety |
| `a_bare_looking_workspace_is_not_read_as_a_repository` | other: permissions and safety |
| `git_is_not_run_from_a_folder_a_session_can_write` | other: permissions and safety |
