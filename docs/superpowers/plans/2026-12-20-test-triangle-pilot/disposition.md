# What happens to each old test of the pilot

One row per old test the inventories put in the pilot (`block` 0 in
`old-tests-provider.md` and `old-tests-runtime.md`). Task 17 deletes every
row marked `delete` and keeps every row marked with a unit subject. Rows the
inventories put in other blocks are not listed here and are not touched.

Two rows the inventory put in the pilot were moved out after review: they
rebuild spending from the operation journal, which is recovery (block 5 of
the design, "Conversations on disk"). They are kept.

Totals: 60 kept as unit subjects, 157 deleted.

| file | test | inventory kind | fate |
|---|---|---|---|
| lib.rs | `transferable_stream_call_preserves_in_flight_provider_after_first_delta` | E | delete |
| lib.rs | `synchronous_streaming_facade_invokes_callbacks_on_the_calling_thread` | X | delete |
| lib.rs | `synchronous_streaming_facade_callback_panic_cancels_and_joins_worker` | F | keep: MODEL-U-007 |
| deepseek_http.rs | `missing_api_key_names_the_resolved_auth_path` | E | delete |
| deepseek_http.rs | `deepseek_errors_are_classified_for_attempt_retry_bits_spec_ut` | U | keep: MODEL-U-004 |
| deepseek_http.rs | `status_decides_the_kind` | I | keep: MODEL-U-004 |
| deepseek_http.rs | `a_client_error_mentioning_500_is_not_a_server_error` | I | keep: MODEL-U-004 |
| deepseek_http.rs | `strict_beta_400_without_schema_rejection_is_terminal` | I | delete |
| deepseek_http.rs | `request_id_prefers_x_request_id` | I | delete |
| deepseek_http.rs | `diagnostic_limit_includes_request_id_and_status` | I | delete |
| deepseek_http.rs | `rejected_key_and_balance_messages` | E | delete |
| deepseek_http.rs | `tool_call_progress_is_transient_stream_state` | X | delete |
| deepseek_http.rs | `parse_read_file` | X | delete |
| deepseek_http.rs | `parse_list_files_with_path` | X | delete |
| deepseek_http.rs | `parse_list_files_without_path_defaults_to_dot` | X | delete |
| deepseek_http.rs | `parse_tool_call_does_not_apply_registry_collision_policy` | X | delete |
| deepseek_http.rs | `parse_update_plan_leaves_arguments_for_runtime_normalization` | X | delete |
| deepseek_http.rs | `parse_update_goal_leaves_arguments_for_runtime_normalization` | X | delete |
| deepseek_http.rs | `parse_update_plan_leaves_clean_arguments_untouched` | X | delete |
| deepseek_http.rs | `strict_tools_apply_only_on_beta_endpoint_to_eligible_definitions` | I | keep: MODEL-U-005 |
| deepseek_http.rs | `parse_glob_with_pattern_and_path` | X | delete |
| deepseek_http.rs | `parse_glob_with_pattern_only_defaults_path_to_dot` | X | delete |
| deepseek_http.rs | `parse_grep` | X | delete |
| deepseek_http.rs | `parse_bash` | X | delete |
| deepseek_http.rs | `parse_tool_call_does_not_apply_external_action_policy` | X | delete |
| deepseek_http.rs | `parse_edit` | X | delete |
| deepseek_http.rs | `parse_git_status` | X | delete |
| deepseek_http.rs | `parse_subagent` | X | delete |
| deepseek_http.rs | `parse_mcp_tool` | X | delete |
| deepseek_http.rs | `parse_web_search` | X | delete |
| deepseek_http.rs | `parse_update_plan` | X | delete |
| deepseek_http.rs | `parse_unknown_tool_preserves_call_for_model_correction` | E | delete |
| deepseek_http.rs | `parse_unresolved_namespaced_tool_preserves_namespaced_identity` | X | delete |
| deepseek_http.rs | `parse_namespaced_tool_does_not_apply_external_configuration` | X | delete |
| deepseek_http.rs | `parse_invalid_json_preserves_known_tool_call` | E | delete |
| deepseek_http.rs | `fragment_messages_keep_thinking_mode_requests_valid` | I | keep: MODEL-U-009 |
| deepseek_http.rs | `api_replay_omits_stale_reasoning_content` | I | keep: MODEL-U-009 |
| deepseek_http.rs | `api_messages_drop_reasoning_only_assistant` | I | keep: MODEL-U-009 |
| deepseek_http.rs | `api_replay_preserves_reasoning_content_for_tool_call_turns` | I | keep: MODEL-U-009 |
| deepseek_http.rs | `api_replay_sends_an_empty_reasoning_instead_of_the_omitted_placeholder` | I | keep: MODEL-U-009 |
| deepseek_http.rs | `api_replay_keeps_reasoning_on_a_reply_the_turn_went_on_after` | I | keep: MODEL-U-009 |
| deepseek_http.rs | `api_replay_omits_reasoning_from_a_reply_that_ended_its_turn` | I | keep: MODEL-U-009 |
| deepseek_http.rs | `api_messages_repair_incomplete_tool_call_boundaries_without_mutating_source` | I | keep: MODEL-U-009 |
| deepseek_http.rs | `chat_request_serializes_latest_reasoning_contract` | I | delete |
| deepseek_http.rs | `request_chat_retries_once_after_empty_response` | E | delete |
| deepseek_http.rs | `chat_request_reserves_the_configured_reply_budget` | I | delete |
| deepseek_http.rs | `streaming_request_reserves_the_configured_reply_budget` | I | delete |
| deepseek_http.rs | `empty_response_recovery_joins_the_user_prompt_ahead_of_internal_context` | I | delete |
| deepseek_http.rs | `non_streaming_reasoning_only_response_is_rejected` | E | delete |
| deepseek_http.rs | `non_streaming_length_finish_reason_is_a_truncation_error` | E | delete |
| deepseek_http.rs | `non_streaming_content_filter_finish_reason_is_an_error` | E | delete |
| deepseek_http.rs | `non_streaming_tool_call_without_reasoning_does_not_fabricate_replay_state` | I | delete |
| deepseek_http.rs | `non_streaming_facade_preserves_usage_when_recovery_also_fails` | E | delete |
| deepseek_http.rs | `non_streaming_unknown_tool_is_returned_for_model_correction` | E | delete |
| deepseek_http.rs | `streaming_reasoning_only_response_is_rejected` | E | delete |
| deepseek_http.rs | `a_length_finish_returns_the_partial_reply` | E | delete |
| deepseek_http.rs | `streaming_content_filter_finish_reason_is_an_error` | E | delete |
| deepseek_http.rs | `streaming_facade_preserves_usage_when_recovery_also_fails` | E | delete |
| deepseek_http.rs | `streaming_empty_response_retry_adds_recovery_instruction` | E | delete |
| deepseek_http.rs | `streaming_invalid_tool_arguments_are_returned_for_tool_failure` | E | delete |
| deepseek_http.rs | `streaming_tool_call_without_reasoning_does_not_fabricate_replay_state` | I | delete |
| deepseek_http.rs | `streaming_unknown_tool_is_returned_for_model_correction` | E | delete |
| deepseek_http.rs | `streaming_premature_eof_without_visible_delta_retries_once` | E | delete |
| deepseek_http.rs | `streaming_integrity_error_after_visible_delta_does_not_retry` | E | delete |
| deepseek_http.rs | `primary_tool_payload_sorts_before_capping_for_plain_and_strict_requests` | I | keep: MODEL-U-005 |
| http_client.rs | `blocking_retry_refused_by_deadline_keeps_http_failure` | E | delete |
| http_client.rs | `blocking_retry_checks_the_redirected_cooldown_before_restarting` | I | delete |
| http_client.rs | `retry_reports_each_wait_when_a_peer_extends_the_cooldown` | I | keep: MODEL-U-008 |
| http_client.rs | `retry_does_not_wait_for_a_stalled_error_body` | E | keep: MODEL-U-011 |
| http_client.rs | `redirect_review_streaming_preserves_post_or_switches_to_get_and_charges_hops` | I | delete |
| http_client.rs | `redirect_review_blocking_preserves_post_and_counts_every_hop` | I | delete |
| http_client.rs | `redirect_review_loop_cannot_bypass_actual_send_cap` | E | delete |
| http_client.rs | `redirect_review_destination_cooldown_preserves_cancellation_and_deadline` | I | keep: MODEL-U-008 |
| http_client.rs | `redirect_review_request_timeout_bounds_destination_cooldown_wait` | F | keep: MODEL-U-008 |
| http_client.rs | `gateway_5xx_codes_outside_the_old_allow_list_are_retryable` | E | keep: MODEL-U-004 |
| http_client.rs | `backoff_increases_exponentially` | U | keep: MODEL-U-002 |
| http_client.rs | `backoff_caps_at_max` | U | keep: MODEL-U-002 |
| http_client.rs | `jitter_value_is_in_range` | X | delete |
| http_client.rs | `streaming_client_uses_idle_read_timeout` | F | keep: MODEL-U-006 |
| http_client.rs | `blocking_retry_recovers_after_retryable_statuses` | E | delete |
| http_client.rs | `blocking_retry_reports_exhaustion_after_max_retries` | E | delete |
| http_client.rs | `retry_after_header_drives_the_blocking_backoff_delay` | E | delete |
| http_client.rs | `pr160_retry_after_imf_fixdate` | U | keep: MODEL-U-003 |
| http_client.rs | `pr160_retry_after_rfc850` | U | keep: MODEL-U-003 |
| http_client.rs | `pr160_retry_after_asctime` | U | keep: MODEL-U-003 |
| http_client.rs | `pr160_retry_after_rfc850_uses_http_fifty_year_window` | U | keep: MODEL-U-003 |
| http_client.rs | `shared_retry_http_date_is_parsed_without_a_new_dependency` | U | keep: MODEL-U-003 |
| http_client.rs | `shared_retry_last_summary_response_cools_children_blocking_and_summary` | I | keep: MODEL-U-008 |
| http_client.rs | `a_peer_cooldown_is_included_in_the_reported_delay` | I | keep: MODEL-U-008 |
| http_client.rs | `shared_retry_cooldown_spaces_waiting_sends` | I | keep: MODEL-U-008 |
| http_client.rs | `shared_retry_deadline_and_wait_budget_never_allow_early_sends` | E | delete |
| http_client.rs | `shared_retry_unrepresentable_retry_after_cannot_fall_back_to_early_retry` | I | keep: MODEL-U-003 |
| streaming.rs | `parse_simple_content_stream` | E | delete |
| streaming.rs | `parse_reasoning_and_content` | E | delete |
| streaming.rs | `parse_tool_calls_stream` | E | delete |
| streaming.rs | `parse_tool_calls_stream_rejects_malformed_data_frame` | E | delete |
| streaming.rs | `parse_tool_calls_stream_rejects_premature_eof` | E | delete |
| streaming.rs | `a_stream_error_chunk_reports_deepseeks_reason` | E | delete |
| streaming.rs | `a_stream_whose_chunks_carry_an_empty_error_field_completes` | I | delete |
| streaming.rs | `stream_error_chunk_keeps_usage_for_the_runtime_retry` | E | delete |
| streaming.rs | `partial_eof_keeps_usage_for_the_runtime_retry` | E | delete |
| streaming.rs | `invalid_utf8_stream_error_is_retryable_before_visible_output` | E | keep: MODEL-U-001 |
| streaming.rs | `parse_tool_calls_stream_emits_argument_progress` | I | delete |
| streaming.rs | `parse_tool_calls_stream_waits_for_stable_id_before_progress` | I | delete |
| streaming.rs | `parse_usage_chunk` | I | delete |
| streaming.rs | `incremental_line_buffer_reassembles_utf8_sse_across_chunks` | E | keep: MODEL-U-001 |
| streaming.rs | `async_response_parser_times_out_a_stalled_body_read` | F | keep: MODEL-U-006 |
| tool_schema.rs | `base_lowering_is_deterministic_and_omits_strict` | I | delete |
| tool_schema.rs | `strict_lowering_uses_definition_metadata_instead_of_tool_names` | I | keep: MODEL-U-005 |
| tool_schema.rs | `tool_definition_order_does_not_change_plain_payload` | I | delete |
| tool_schema.rs | `tool_definition_order_does_not_change_strict_payload` | I | delete |
| tool_schema.rs | `custom_and_trailing_slash_endpoints_are_not_strict_by_default` | U | keep: MODEL-U-005 |
| tool_schema.rs | `strict_tools_can_be_forced_for_a_custom_endpoint` | I | keep: MODEL-U-005 |
| agent_loop.rs | `runtime_turn_context_snapshots_agent_loop_entry_values` | X | delete |
| agent_loop.rs | `agent_loop_context_exposes_runtime_turn_context` | X | delete |
| agent_loop.rs | `agent_loop_context_carries_initial_provider_response` | X | delete |
| agent_loop.rs | `agent_loop_context_carries_runtime_turn_continuation` | X | delete |
| agent_loop.rs | `agent_loop_context_carries_readonly_services` | X | delete |
| agent_loop.rs | `runtime_turn_deps_group_agent_loop_services` | X | delete |
| agent_loop.rs | `agent_loop_context_exposes_runtime_turn_deps` | X | delete |
| agent_loop.rs | `agent_loop_context_carries_runtime_refs` | X | delete |
| agent_loop.rs | `runtime_turn_state_groups_mutable_runtime_refs` | X | delete |
| agent_loop.rs | `runtime_turn_state_exposes_runtime_extension_context` | X | delete |
| agent_loop.rs | `agent_loop_context_exposes_runtime_turn_state` | X | delete |
| agent_loop.rs | `agent_loop_context_carries_execution_refs` | X | delete |
| agent_loop.rs | `runtime_turn_execution_groups_lifecycle_refs` | X | delete |
| agent_loop.rs | `runtime_turn_interaction_state_groups_permission_handler` | X | delete |
| agent_loop.rs | `runtime_turn_interaction_state_groups_user_input_handler` | X | delete |
| agent_loop.rs | `agent_loop_context_exposes_runtime_turn_interactions` | X | delete |
| agent_loop.rs | `agent_loop_context_exposes_runtime_turn_execution` | X | delete |
| provider_turn.rs | `provider_step_batcher_commits_at_the_limit_and_flushes_the_tail` | X | delete |
| provider_turn.rs | `provider_turn_error_handler_emits_failure_event_for_non_compaction_errors` | E | delete |
| provider_turn.rs | `provider_delta_emits_tool_call_progress_event` | I | delete |
| provider_turn.rs | `provider_delta_requires_typed_commit_before_legacy_visibility` | F | keep: TURN-U-004 |
| provider_turn.rs | `shared_retry_first_delta_observation_includes_retry_wait` | I | delete |
| provider_turn.rs | `a_retry_is_reported_before_the_backoff` | I | delete |
| provider_turn.rs | `no_retry_is_announced_after_the_last_attempt` | I | delete |
| provider_turn.rs | `a_huge_final_error_body_is_bounded` | E | delete |
| provider_turn.rs | `nested_stream_recovery_reports_consistent_attempts` | I | delete |
| provider_turn.rs | `the_context_meter_counts_one_attempt` | I | delete |
| provider_turn.rs | `retry_review_unrepresentable_finite_deadline_rejects_retry_wait` | U | keep: MODEL-U-002 |
| provider_turn.rs | `retry_review_normal_and_exhausted_deadlines_keep_their_bounds` | U | keep: MODEL-U-002 |
| provider_turn.rs | `retry_report_error_settles_prior_and_current_usage_once` | F | keep: TURN-U-004 |
| provider_turn.rs | `retry_stream_report_error_settles_already_billed_usage` | F | keep: TURN-U-004 |
| provider_turn.rs | `provider_error_step_returns_failure_and_resets_reactive_state` | E | delete |
| provider_turn.rs | `provider_error_result_step_folds_continue_loop_and_failure` | X | delete |
| provider_turn.rs | `provider_response_step_records_final_assistant_message` | I | delete |
| provider_turn.rs | `provider_cycle_step_handles_final_response` | E | delete |
| provider_turn.rs | `provider_turn_output_preserves_terminal_error` | X | delete |
| provider_turn.rs | `provider_turn_result_result_step_folds_response_and_failure` | X | delete |
| provider_turn.rs | `provider_response_result_step_folds_success_return_and_continue` | X | delete |
| provider_turn.rs | `provider_response_result_step_folds_blocked_turn_with_blocker` | I | delete |
| provider_retry.rs | `transient_errors_retry_until_attempt_budget_is_exhausted_bits_spec_ut` | U | keep: MODEL-U-004 |
| provider_retry.rs | `permanent_or_unsafe_errors_do_not_retry_bits_spec_ut` | U | keep: MODEL-U-004 |
| provider_retry.rs | `truncated_streams_retry_once_but_do_not_loop_indefinitely` | U | keep: MODEL-U-004 |
| provider_retry.rs | `shared_retry_nested_runtime_and_http_bound_actual_sends` | I | delete |
| budget_controller.rs | `unlimited_controller_admits_more_than_128_turns_and_tools` | E | delete |
| budget_controller.rs | `turn_budget_stops_on_exhausted_dimension` | E | delete |
| budget_controller.rs | `tool_call_budget_stops_independently_of_turns` | E | delete |
| budget_controller.rs | `cost_budget_stops_when_usage_exceeds_limit` | E | delete |
| budget_controller.rs | `wall_time_budget_stops_when_elapsed_exceeds_limit` | E | delete |
| budget_controller.rs | `checkpoint_controls_resumability_of_stopped_terminal` | I | delete |
| budget_controller.rs | `inner_turn_soft_landing_reminders_arrive_before_the_wall` | E | delete |
| budget_controller.rs | `cost_soft_landing_reminder_uses_fraction_thresholds` | E | delete |
| budget_controller.rs | `zero_dimensions_normalize_to_unlimited_instead_of_panicking` | U | keep: TURN-U-001 |
| budget_soft_landing.rs | `inner_turn_reminder_crosses_thresholds_once_each` | U | keep: TURN-U-001 |
| budget_soft_landing.rs | `cost_and_goal_token_reminders_use_fraction_thresholds` | U | keep: TURN-U-001 |
| budget_soft_landing.rs | `soft_landing_message_mentions_remaining_budget` | U | keep: TURN-U-001 |
| budget.rs | `default_spec_is_unlimited_on_every_dimension` | U | keep: TURN-U-001 |
| budget.rs | `any_present_dimension_disables_unlimited_shortcut` | U | keep: TURN-U-001 |
| budget.rs | `validation_rejects_zero_dimensions` | U | keep: TURN-U-001 |
| budget.rs | `usage_counters_saturate_instead_of_wrapping` | U | keep: TURN-U-001 |
| budget.rs | `usage_merge_saturates_every_counter` | U | keep: TURN-U-001 |
| budget.rs | `budget_spec_serializes_stable_snake_case` | I | delete |
| budget.rs | `usage_serializes_stable_snake_case_with_defaults` | I | delete |
| budget.rs | `terminal_serializes_typed_variants_snake_case` | I | delete |
| budget.rs | `stop_reason_and_class_strings_are_stable` | I | delete |
| budget.rs | `terminal_exit_codes_preserve_legacy_mapping` | I | delete |
| verification.rs | `verifier_command_uses_resolved_windows_shell_dialect` | U | keep: TURN-U-003 |
| verification.rs | `verifier_command_timeout_kills_descendant_processes` | F | keep: TURN-U-003 |
| verification.rs | `verifier_output_is_bounded_at_ingress` | E | keep: TURN-U-002 |
| verification.rs | `inherited_pipe_descendant_cannot_extend_verifier_deadline` | F | keep: TURN-U-003 |
| verification.rs | `escaped_session_descendant_cannot_extend_verifier_deadline` | F | keep: TURN-U-003 |
| verification.rs | `escaped_verifier_pipe_holder_helper` | X | keep: TURN-U-003 |
| agent_loop_contract.rs | `agent_loop_fixture_completes_multi_turn` | E | delete |
| agent_loop_contract.rs | `agent_loop_deepseek_without_key_fails_on_first_turn` | E | delete |
| agent_loop_contract.rs | `headless_unlimited_run_completes_128_tool_cycles` | E | delete |
| agent_loop_contract.rs | `headless_explicit_three_turn_budget_stops_with_typed_terminal` | E | delete |
| agent_loop_contract.rs | `headless_budget_stop_skips_verifier_and_keeps_stopped_terminal` | E | delete |
| exec_jsonl.rs | `exec_observes_shell_write_from_preexisting_dirty_content_without_write_receipt` | I | delete |
| exec_jsonl.rs | `exec_session_completed_reports_writes_applied_false_without_writes` | I | delete |
| exec_jsonl.rs | `exec_session_completed_reports_writes_applied_true_after_a_write` | I | delete |
| exec_jsonl.rs | `exec_outputs_jsonl_contract_and_success_status` | I | delete |
| exec_jsonl.rs | `exec_reads_prompt_from_piped_stdin_when_prompt_is_omitted` | I | delete |
| exec_jsonl.rs | `exec_dash_prompt_reads_piped_stdin_as_prompt` | I | delete |
| exec_jsonl.rs | `exec_appends_piped_stdin_to_prompt_argument` | I | delete |
| exec_jsonl.rs | `exec_without_prompt_rejects_empty_piped_stdin` | I | delete |
| exec_jsonl.rs | `exec_emits_usage_event_when_provider_reports_usage` | I | delete |
| exec_jsonl.rs | `exec_auto_model_defaults_to_flash` | I | delete |
| exec_jsonl.rs | `exec_auto_model_routes_any_prompt_to_flash` | I | delete |
| exec_jsonl.rs | `exec_retired_flash_alias_routes_as_canonical_flash` | I | delete |
| exec_jsonl.rs | `exec_stops_when_usage_exceeds_max_budget` | E | delete |
| exec_jsonl.rs | `exec_report_blocker_ends_blocked_with_exit_5` | E | delete |
| exec_jsonl.rs | `exec_report_blocker_with_passing_verifier_stays_blocked` | E | delete |
| exec_jsonl.rs | `exec_report_blocker_carries_question` | I | delete |
| exec_jsonl.rs | `exec_blocked_text_mode_prints_question_without_resume_line_when_history_is_off` | I | delete |
| exec_jsonl.rs | `exec_report_blocker_text_mode_prints_the_reason` | I | delete |
| exec_jsonl_coalescing_contract.rs | `exec_jsonl_coalesces_streamed_deltas_without_losing_response_text` | I | delete |
| exec_jsonl_coalescing_contract.rs | `exec_text_preserves_each_streamed_delta` | I | delete |
| exec_jsonl_coalescing_contract.rs | `jsonl_exec_emits_provider_retry` | I | delete |
| exec_jsonl_coalescing_contract.rs | `jsonl_exec_keeps_the_terminal_provider_error_after_retries` | E | delete |
| exec_tool_requested_contract.rs | `exec_deepseek_requested_events_report_canonical_action_and_target` | I | delete |
| provider_contract.rs | `tool_schema_lowering_is_generic_and_preserves_deepseek_wire_shape` | I | delete |
| provider_contract.rs | `deepseek_fixture_preserves_reasoning_and_replay_state` | I | delete |
| provider_contract.rs | `deepseek_provider_without_api_key_emits_error_and_fails` | E | delete |
| verification_contract.rs | `verifier_success_keeps_success_status` | E | delete |
| verification_contract.rs | `verifier_failure_maps_to_verification_failed` | E | delete |

## Added after the merge of v0.6.5 (ruling R31)

`tests/cli_contracts/exec_text_tool_call_contract.rs` came from main's fix for #230 (PR #231). Its two tests guard the same promise as TURN-E-017 (runs A and B). Task 16 runs them with the block's old tests; Task 17 deletes them if TURN-E-017 catches every breakage they catch.

| file | test | inventory kind | fate |
|---|---|---|---|
| exec_text_tool_call_contract.rs | `exec_asks_once_for_a_real_call_after_a_text_tool_call` | E | delete (after break-it) |
| exec_text_tool_call_contract.rs | `exec_fails_when_the_model_writes_a_tool_call_as_text_twice` | E | delete (after break-it) |

