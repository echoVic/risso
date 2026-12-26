# Old tests around the turn loop (inventory for the pilot)

> **How to read the `block` column.** This inventory was written before the pilot's case list was
> split in two. `0` here means blocks 0 and 1 of the design (`TURN` and `MODEL`), the pilot. Every
> other number is one lower than in the design's block table (`1` here is Tools, block 2 there, and
> so on; `13` here is the final sweep). `?` means no block claims the test yet.
> The plan `../2026-12-20-test-triangle-pilot.md` says which rows are deleted and which are kept.

Read at commit 7ebff1856 (worktree `.orca-fix/test-triangle`), read-only; nothing was built or run.
One row per `#[test]` / `#[tokio::test]` in the 15 files below (173 tests).

Block numbers follow the design's block table (0 = the pilot, 1 tools, 2 permissions and safety
incl. secrets, 3 stopping, 4 conversations on disk incl. resume/rewind/compaction, 6 subagents,
7 workflows/Goal/alarms, 8 extensions incl. hooks and skills, 9 protocols, 11 computer use,
12 install/migrate, ? = no block clearly owns it).

Kind: E = reachable with the real binary and a fake DeepSeek server, checked by events, exit code,
files or requests; I = an exact contract detail (event fields, flags, request fields, text formats);
U = pure logic with many input combinations; F = needs a fault or a fixed duration that cannot be
produced from outside; X = pins an implementation detail nobody outside can observe.

Judgment calls: `session.completed` fields about saved history (`resumable`, `resume`,
`resume_unavailable_reason`, `session_id`) and text-mode resume hints are block 4; `writes_applied`,
`workspace_observation`, status, terminal and exit code are block 0; subagent variants are block 6.
Image routing and steer input have no owning block (`?`).

| file | test name | behaviour | block | kind |
|---|---|---|---|---|
| agent_loop.rs | an_owned_restricted_loop_prompt_matches_its_computer_tool_schema | A restricted agent allowed `read_file` and `computer` is offered only the tool it can really use here (`read_file`), and its system prompt describes only offered tools (no computer or bash sections). | 11 | I |
| agent_loop.rs | runtime_turn_context_snapshots_agent_loop_entry_values | Internal: the turn context returns the cwd, prompt, depth, delta flag and agent type it was built with. | 0 | X |
| agent_loop.rs | agent_loop_context_exposes_runtime_turn_context | Internal: the loop context hands out the turn context it was built with. | 0 | X |
| agent_loop.rs | agent_loop_context_carries_initial_provider_response | Internal: a loop context can carry an already received reply (the builder is `#[allow(dead_code)]`, used only by tests). | 0 | X |
| agent_loop.rs | agent_loop_context_carries_runtime_turn_continuation | Internal: a loop context can carry a continuation with a pre-approved tool call id. | 0 | X |
| agent_loop.rs | agent_loop_context_carries_readonly_services | Internal: the loop context holds the instructions, memory, MCP registry and hooks it was given. | 0 | X |
| agent_loop.rs | runtime_turn_deps_group_agent_loop_services | Internal: the deps group holds the same four service references. | 0 | X |
| agent_loop.rs | agent_loop_context_exposes_runtime_turn_deps | Internal: the loop context exposes its deps group. | 0 | X |
| agent_loop.rs | agent_loop_context_carries_runtime_refs | Internal: the loop context holds the cost tracker, cancel token and task registry. | 0 | X |
| agent_loop.rs | runtime_turn_state_groups_mutable_runtime_refs | Internal: the turn state groups the same mutable references. | 0 | X |
| agent_loop.rs | runtime_turn_state_exposes_runtime_extension_context | Internal: the turn state exposes its extension registry and thread and turn stores. | 0 | X |
| agent_loop.rs | runtime_turn_state_applies_runtime_directives_in_order | Model-switch, tool-narrowing and system-message directives accumulate in order with their reasons; no production code issues directives today (`apply_directive` is `#[allow(dead_code)]`). | 8 | X |
| agent_loop.rs | runtime_directives_replace_agent_loop_tool_policy | A tool-narrowing directive replaces the loop's tool policy (same test-only path). | 8 | X |
| agent_loop.rs | agent_loop_context_exposes_runtime_turn_state | Internal: the loop context exposes its turn state. | 0 | X |
| agent_loop.rs | agent_loop_context_carries_execution_refs | Internal: the loop context holds background workflows, workflow IPC and the lifecycle. | 0 | X |
| agent_loop.rs | runtime_turn_execution_groups_lifecycle_refs | Internal: the execution group holds the same references. | 0 | X |
| agent_loop.rs | runtime_turn_interaction_state_groups_permission_handler | Internal: the interaction state returns the permission handler it was given. | 0 | X |
| agent_loop.rs | runtime_turn_interaction_state_groups_user_input_handler | Internal: the interaction state returns the user-input handler it was given. | 0 | X |
| agent_loop.rs | agent_loop_context_exposes_runtime_turn_interactions | Internal: the loop context returns both handlers. | 0 | X |
| agent_loop.rs | agent_loop_context_exposes_runtime_turn_execution | Internal: the loop context exposes its execution group. | 0 | X |
| provider_turn.rs | provider_step_batcher_preserves_cancellation_when_publication_fails | If the live view stops accepting streamed text while the turn is being cancelled, the turn still ends as a cancel; without a cancel the publication error fails the turn; text already delivered is kept. | 3 | F |
| provider_turn.rs | interrupted_reply_recording_preserves_cancellation_when_publication_closes | When the live view has closed, keeping a reply the user cut short counts as a clean cancel, while a reply cut by the output limit reports the error; neither is added to the conversation. | 3 | F |
| provider_turn.rs | provider_step_batcher_commits_at_the_limit_and_flushes_the_tail | Streamed deltas reach the live view in fixed-size batches and the last partial batch is flushed. | 0 | X |
| provider_turn.rs | provider_turn_error_handler_emits_failure_event_for_non_compaction_errors | A model error other than "prompt too long" fails the turn and writes an `error` event with the provider's message. | 0 | E |
| provider_turn.rs | provider_retry_marks_root_task_and_emits_visible_summary | After a prompt-too-long error is compacted and retried, the root task records a retry and an error, and a `task.status.updated` event with `retryCount` is written. | 4 | I |
| provider_turn.rs | provider_delta_emits_tool_call_progress_event | While the model streams a tool call's arguments, Risso writes `tool.call.progress` with the call id, tool name and bytes received. | 0 | I |
| provider_turn.rs | provider_delta_requires_typed_commit_before_legacy_visibility | A streamed delta that the live view failed to record never appears in the JSONL stream. | 0 | F |
| provider_turn.rs | cancelled_provider_turn_preserves_completed_usage | A turn cancelled after the model reported usage still counts those tokens (one `usage.updated`, one `context.updated`) and writes no `error` event (the mock prompt `mock_usage_then_cancel` cancels from inside the provider). | 3 | E |
| provider_turn.rs | provider_turn_accounts_response_cost_on_top_of_restored_durable_usage | When an operation's spend was restored from its journal, a new reply's cost is added on top of it (uses the `#[cfg(test)]` `restore_usage`; in production the restore happens when a journal is reopened). | 4 | F |
| provider_turn.rs | provider_turn_injects_runtime_system_messages_without_mutating_conversation | Runtime system messages reach the model for one request but are not stored in the conversation; production never supplies any (the directive state is test-only). | 8 | X |
| provider_turn.rs | shared_retry_first_delta_observation_includes_retry_wait | After a retried stream, `model.response.completed.observation.elapsed_ms` includes the retry wait and `first_delta_kind` is `reasoning`. | 0 | I |
| provider_turn.rs | a_retry_is_reported_before_the_backoff | After a 503, `provider.retry` (attempt 1, max_attempts 5) is written before the wait, and the reply text follows at least `delay_ms` later. | 0 | I |
| provider_turn.rs | no_retry_is_announced_after_the_last_attempt | Five 503s: retries are announced for attempts 1 to 4 only, and the final error ends with "(HTTP 503, request id …)". | 0 | I |
| provider_turn.rs | a_secret_in_an_error_body_never_reaches_jsonl | A key in a provider error body never appears in the JSONL stream or in the events observers see. | 2 | E |
| provider_turn.rs | a_huge_final_error_body_is_bounded | A 4 MiB HTML error body (a 400, or a 503 after four retries) becomes an error under 5 KiB, marked "… [truncated]", ending with the HTTP status and request id. | 0 | E |
| provider_turn.rs | nested_stream_recovery_reports_consistent_attempts | Streams repeatedly cut after usage are retried with attempts 1, 2, 3 of one shared limit of 5, then the turn fails. | 0 | I |
| provider_turn.rs | the_context_meter_counts_one_attempt | After a cut stream is retried, usage counts both attempts (2000 input tokens) but `context.updated` shows one attempt (1000), and one retry is announced. | 0 | I |
| provider_turn.rs | retry_review_unrepresentable_finite_deadline_rejects_retry_wait | A finite deadline too large to represent never turns into "no deadline": the retry wait is refused. | 0 | U |
| provider_turn.rs | retry_review_normal_and_exhausted_deadlines_keep_their_bounds | No deadline stays unlimited, a remaining time becomes now plus that time, and zero remaining forbids any retry. | 0 | U |
| provider_turn.rs | retry_review_cancelled_retry_wait_settles_current_usage_once | Cancelling while Risso waits to retry ends the turn cancelled and bills the failed attempt's usage exactly once, with a `usage.updated` event. | 3 | E |
| provider_turn.rs | retry_review_cancelled_retry_wait_settles_prior_and_current_usage_once | The same after two billed failed attempts. | 3 | E |
| provider_turn.rs | retry_report_error_settles_prior_and_current_usage_once | If reporting a retry to the live view fails, the turn errors but every billed attempt is counted once. | 0 | F |
| provider_turn.rs | retry_stream_report_error_settles_already_billed_usage | If the stream-level retry report fails, the attempt already billed is counted once. | 0 | F |
| provider_turn.rs | retry_review_actual_refreshed_tool_analysis_backtracks_human_prompt | Stored analyses of tool screenshots are skipped when stepping back to the last human prompt; malformed analysis records count as human text. | ? | U |
| provider_turn.rs | provider_turn_describes_images_before_calling_a_non_vision_model | With Pro selected and an image attached, Flash describes the image first and the description is stored as untrusted user data (not system); stepping back removes the human image turn. | ? | E |
| provider_turn.rs | provider_error_step_returns_failure_and_resets_reactive_state | A provider error ends the turn failed with an `error` event and clears the one-shot "already compacted for prompt too long" flag. | 0 | E |
| provider_turn.rs | provider_error_result_step_folds_continue_loop_and_failure | Internal: maps provider-error outcomes to continue, loop again or return failed. | 0 | X |
| provider_turn.rs | review_completion_append_failure_does_not_mutate_live_assistant_or_plan_age | If recording the finished reply fails, the conversation and the plan-reminder age stay unchanged, and a retry records the reply once. | 4 | F |
| provider_turn.rs | provider_response_step_records_final_assistant_message | A text-only reply ends the turn as success with that text, is recorded once, and yields one `model.response.completed` carrying the observation fields. | 0 | I |
| provider_turn.rs | provider_response_waits_for_history_before_publishing_completion | If the history write fails, the turn errors and no completion event is published. | 4 | F |
| provider_turn.rs | provider_cycle_step_handles_final_response | A final reply returns success with its text as the final message. | 0 | E |
| provider_turn.rs | provider_cycle_step_can_start_from_continuation_response_without_provider_call | A turn continued from a reply it already has (a background turn continued after approval) finishes without asking the model again. | 2 | E |
| provider_turn.rs | provider_turn_output_preserves_terminal_error | Internal: constructor round trip. | 0 | X |
| provider_turn.rs | provider_turn_result_step_suppresses_cancelled_error_event | A cancelled turn writes no `error` event. | 3 | I |
| provider_turn.rs | provider_turn_result_result_step_folds_response_and_failure | Internal: maps a response to "continue" and a failure to a failed result. | 0 | X |
| provider_turn.rs | provider_response_result_step_folds_success_return_and_continue | Internal: maps success, cancel and continue outcomes to loop results. | 0 | X |
| provider_turn.rs | provider_response_result_step_folds_blocked_turn_with_blocker | A blocked turn's result carries the blocker in its typed terminal. | 0 | I |
| provider_turn.rs | a_successful_request_anchors_the_next_measurement | A reply's reported prompt tokens anchor the next context estimate; a reply without usage clears the anchor. | 4 | U |
| provider_retry.rs | transient_errors_retry_until_attempt_budget_is_exhausted_bits_spec_ut | Transport, timeout, 5xx and 429 errors are retried until 5 attempts (empty-response errors were too, until ruling R23 of the pilot). | 0 | U |
| provider_retry.rs | permanent_or_unsafe_errors_do_not_retry_bits_spec_ut | Malformed-response, context-exceeded, cancelled and other errors are never retried. | 0 | U |
| provider_retry.rs | truncated_streams_retry_once_but_do_not_loop_indefinitely | A closed stream is retried once (2 attempts), then stops. | 0 | U |
| provider_retry.rs | shared_retry_nested_runtime_and_http_bound_actual_sends | Against a server that always answers 503 with `Retry-After: 0`, one logical request makes exactly 5 HTTP sends (runtime and HTTP retries do not multiply). | 0 | I |
| runtime_turn_loop.rs | a_failed_append_leaves_the_alarm_due | If writing an alarm notice to the session fails, nothing is added to the conversation and both alarms stay due. | 7 | F |
| runtime_turn_loop.rs | settle_children_indeterminate_requires_a_live_lease_to_wait | A running child whose continuation is indeterminate is waited on only while a lease owner holds an unexpired lease. | 6 | U |
| runtime_turn_loop.rs | thirty_two_parent_loops_release_and_reacquire_leases_while_waiting | 32 parent agents waiting on children release their slots so the queued children run (never more than 32 at once), and all finish. | 6 | E |
| runtime_turn_loop.rs | a_turn_that_ended_on_its_own_continues_while_steer_input_is_pending | A turn that finished on its own keeps going to answer pending steer input; a failed turn ends instead. | ? | U |
| runtime_turn_loop.rs | a_turn_that_ends_refuses_steer_input_until_the_next_generation | Once a turn has decided to end, new steer input is refused (the sender is told) until the next generation reopens it. | ? | U |
| runtime_turn_loop.rs | turn_loop_input_passes_continuation_to_first_iteration_only | A continuation reply and its pre-approved tool id are used for the first iteration only. | 2 | X |
| budget_controller.rs | concurrent_child_leases_never_double_spend_remaining_budget | Two subagents started under a turn budget cannot both claim the parent's remaining turns; the second is refused. | 6 | U |
| budget_controller.rs | batch_child_leases_partition_current_remaining_capacity_atomically | Parallel subagents split the parent's remaining turns, tool calls and cost (5 and 4, 4 and 3, 4500 and 4500) and share its wall-clock deadline. | 6 | U |
| budget_controller.rs | batch_child_leases_refuse_atomically_when_a_finite_dimension_cannot_cover_all_children | A batch of subagents the remaining budget cannot cover is refused as a whole and reserves nothing. | 6 | U |
| budget_controller.rs | child_receipts_do_not_double_count_parallel_wall_clock | A subagent's elapsed time is not added to the parent's wall clock. | 6 | U |
| budget_controller.rs | durable_usage_restore_keeps_wall_clock_running | After an operation is rebuilt from its journal, time spent suspended counts against the original wall-time limit. | 4 | F |
| budget_controller.rs | child_lease_enforces_its_wall_clock_deadline | A subagent stops when its own wall-time limit passes. | 6 | U |
| budget_controller.rs | settled_lease_returns_reservation_for_later_children | A finished subagent returns its unused reservation to later subagents. | 6 | U |
| budget_controller.rs | dropped_lease_returns_reservation_exactly_once | An abandoned subagent lease returns its reservation exactly once. | 6 | U |
| budget_controller.rs | unlimited_controller_admits_more_than_128_turns_and_tools | With no budget set there is no turn or tool-call ceiling (200 of each admitted). | 0 | E |
| budget_controller.rs | turn_budget_stops_on_exhausted_dimension | With a 3-turn budget the 4th turn is refused as a turn-budget stop, and the stop stays latched. | 0 | E |
| budget_controller.rs | tool_call_budget_stops_independently_of_turns | With a 2-tool-call budget the 3rd call is refused as a tool-call-budget stop. | 0 | E |
| budget_controller.rs | cost_budget_stops_when_usage_exceeds_limit | Spending past the cost budget stops the run and reports the spend (1100 of 1000 micros). | 0 | E |
| budget_controller.rs | wall_time_budget_stops_when_elapsed_exceeds_limit | Once the wall-time budget has passed, the next turn is refused as a wall-time stop. | 0 | E |
| budget_controller.rs | checkpoint_controls_resumability_of_stopped_terminal | A budget stop is marked resumable, with its checkpoint id, only after a checkpoint is recorded. | 0 | I |
| budget_controller.rs | inner_turn_soft_landing_reminders_arrive_before_the_wall | With a 32-turn budget, a reminder naming 16 remaining turns is queued once after 16 turns, without changing the outcome. | 0 | E |
| budget_controller.rs | cost_soft_landing_reminder_uses_fraction_thresholds | A "Cost budget" reminder is queued once when 25% of the cost budget remains. | 0 | E |
| budget_controller.rs | child_lease_is_bounded_by_child_spec_and_reports_consumed_usage | A subagent stops at its own turn limit and its consumed turns are added to the parent. | 6 | U |
| budget_controller.rs | child_lease_never_exceeds_parent_remaining_budget | A subagent cannot start when the parent has no turns left. | 6 | U |
| budget_controller.rs | child_lease_effective_spec_is_intersection_with_parent_remaining | A subagent asking for 3 turns gets only the parent's 2 remaining. | 6 | U |
| budget_controller.rs | zero_dimensions_normalize_to_unlimited_instead_of_panicking | A zero limit that reaches the controller is treated as unlimited instead of crashing (config rejects zeros earlier). | 0 | U |
| budget_soft_landing.rs | inner_turn_reminder_crosses_thresholds_once_each | Turn-budget reminders fire at 16, 8, 4 and 2 remaining turns, once each, jumping to the latest threshold crossed. | 0 | U |
| budget_soft_landing.rs | cost_and_goal_token_reminders_use_fraction_thresholds | Cost and Goal-token reminders fire at 25%, 10% and 5% remaining. | 0 | U |
| budget_soft_landing.rs | soft_landing_message_mentions_remaining_budget | The turn reminder names "4 of 128" turns and tells the model not to mark the goal complete because of the budget. | 0 | U |
| budget.rs | default_spec_is_unlimited_on_every_dimension | With no budget configured every dimension is unlimited and valid. | 0 | U |
| budget.rs | any_present_dimension_disables_unlimited_shortcut | Setting any one budget dimension makes the run budgeted. | 0 | U |
| budget.rs | validation_rejects_zero_dimensions | A zero turn, tool-call, cost or wall-time budget is rejected. | 0 | U |
| budget.rs | usage_counters_saturate_instead_of_wrapping | Usage counters stop at their maximum instead of wrapping. | 0 | U |
| budget.rs | usage_merge_saturates_every_counter | Merging usage saturates every counter too. | 0 | U |
| budget.rs | budget_spec_serializes_stable_snake_case | The budget spec serializes as `max_turns`, `max_tool_calls`, `max_cost_usd_micros`, `max_wall_time_ms`. | 0 | I |
| budget.rs | usage_serializes_stable_snake_case_with_defaults | Usage serializes as `turns`, `tool_calls`, `cost_usd_micros`, `wall_time_ms`; missing fields read as 0. | 0 | I |
| budget.rs | terminal_serializes_typed_variants_snake_case | The typed terminal serializes as `{"stopped":{"reason":{"turn_budget":{"max_turns":3}},"usage":{…},"checkpoint_id":…,"resumable":…}}` and `{"completed":{"usage":{…}}}`. | 0 | I |
| budget.rs | stop_reason_and_class_strings_are_stable | Stop reasons read `turn_budget`, `tool_call_budget`, `cost_budget`, `wall_time_budget`; failure class `verification`; cancel reason `goal_pause`. | 0 | I |
| budget.rs | terminal_exit_codes_preserve_legacy_mapping | Terminal exit codes: completed 0, stopped 4, failed 1, cancelled 130. | 0 | I |
| verification.rs | verifier_command_uses_resolved_windows_shell_dialect | On Windows the verifier runs through the resolved PowerShell with `-NoLogo -NoProfile -NonInteractive -Command` and UTF-8 output. | 0 | U |
| verification.rs | verifier_command_timeout_kills_descendant_processes | A verifier that outlives its time limit is stopped with its child processes, reported failed with "timed out", and keeps the output printed so far (the product limit is a fixed 30 s; the test uses 5 s, or 10 s on Windows). | 0 | F |
| verification.rs | verifier_output_is_bounded_at_ingress | Verifier output over about 1 MiB keeps its head and tail with an "omitted" marker. | 0 | E |
| verification.rs | inherited_pipe_descendant_cannot_extend_verifier_deadline | A background child holding the verifier's output pipe cannot keep the verifier running past its limit (Unix). | 0 | F |
| verification.rs | escaped_session_descendant_cannot_extend_verifier_deadline | A child that escapes into its own session and holds the pipe cannot extend the limit either (Unix). | 0 | F |
| verification.rs | escaped_verifier_pipe_holder_helper | Not a behaviour: the helper process body for the test above; it returns at once unless ORCA_VERIFIER_ESCAPE_HOLDER is set. | 0 | X |
| agent_loop_contract.rs | agent_loop_fixture_completes_multi_turn | A task with one tool round trip runs two turns (reasoning, tool call and result, then the final answer) and ends success with exit 0 (deepseek-fixture provider). | 0 | E |
| agent_loop_contract.rs | agent_loop_deepseek_without_key_fails_on_first_turn | Without an API key the run fails on its first turn with exit 1 and an `error` event naming DEEPSEEK_API_KEY. | 0 | E |
| agent_loop_contract.rs | headless_unlimited_run_completes_128_tool_cycles | Without a budget, a task needing 128 tool calls runs 129 turns, settles all 128 calls (also in the saved transcript) and ends success. | 0 | E |
| agent_loop_contract.rs | headless_explicit_three_turn_budget_stops_with_typed_terminal | With `[budget] max_turns = 3` the run stops after 3 turns and 3 settled tool calls, exits 4, ends with `budget_exhausted` as the last event after an `error` saying "budget stopped", and the transcript has no 4th call. | 0 | E |
| agent_loop_contract.rs | synchronous_subagent_batch_has_one_terminal_per_assistant_call | A reply with three subagent calls (the first fails) gets exactly one requested and one completed event per call, in order, matching the saved transcript. | 6 | E |
| agent_loop_contract.rs | headless_budget_stop_skips_verifier_and_keeps_stopped_terminal | A budget stop does not run the verifier and keeps exit 4 with the typed `stopped` terminal (not resumable without saved history, checkpoint id present). | 0 | E |
| exec_jsonl.rs | exec_truncated_history_never_advertises_recoverability | When the saved history is truncated during the run, `session.completed` says not resumable with reason `history_write_failed` and no resume command. | 4 | I |
| exec_jsonl.rs | exec_completion_exposes_actual_recovery_and_workspace_observation | With saved history `session.completed` offers `risso exec resume` and the session id; without it the reason is `history_disabled`; both report the changed file in `workspace_observation`. | 4 | I |
| exec_jsonl.rs | exec_legacy_launch_advertises_orca_resume_in_jsonl_and_text | Launched as `orca`, a blocked run advertises `orca exec resume` in JSONL and in the text hint (with `"<your answer>"`). | 12 | I |
| exec_jsonl.rs | exec_observes_shell_write_from_preexisting_dirty_content_without_write_receipt | A file changed only by a shell command leaves `writes_applied` false but appears in `workspace_observation`. | 0 | I |
| exec_jsonl.rs | exec_session_completed_reports_writes_applied_false_without_writes | A read-only run reports `writes_applied: false`. | 0 | I |
| exec_jsonl.rs | exec_session_completed_reports_writes_applied_true_after_a_write | A run that edits a file changes it and reports `writes_applied: true`. | 0 | I |
| exec_jsonl.rs | exec_with_saved_history_can_rewind_its_writes | A headless run with saved history (workspace given through a symlink) keeps a file checkpoint, so `risso rewind --last --mode both` restores the file. | 4 | E |
| exec_jsonl.rs | exec_session_completed_includes_subagent_writes | Edits made by sync, async and nested subagents count in `writes_applied`. | 6 | I |
| exec_jsonl.rs | exec_session_completed_does_not_count_readonly_or_failed_subagent_writes | Read-only or failed subagent edits do not count in `writes_applied`. | 6 | I |
| exec_jsonl.rs | exec_outputs_jsonl_contract_and_success_status | A JSONL run writes nothing to stderr, starts with `session.started` (version "1"), streams reasoning and text deltas, and ends with `session.completed` success, with rising `seq` and a UUIDv7 `run_id` on every event. | 0 | I |
| exec_jsonl.rs | exec_reads_prompt_from_piped_stdin_when_prompt_is_omitted | With no prompt argument the prompt is read from piped stdin byte-exact (trailing newline kept). | 0 | I |
| exec_jsonl.rs | exec_dash_prompt_reads_piped_stdin_as_prompt | A `-` prompt reads the prompt from stdin. | 0 | I |
| exec_jsonl.rs | exec_appends_piped_stdin_to_prompt_argument | A prompt argument plus piped stdin becomes the prompt followed by a `<stdin>` block. | 0 | I |
| exec_jsonl.rs | exec_without_prompt_rejects_empty_piped_stdin | No prompt and empty stdin exits 1 with "No prompt provided via stdin." and no JSONL. | 0 | I |
| exec_jsonl.rs | exec_emits_usage_event_when_provider_reports_usage | Reported usage appears as `usage.updated` (120, 30, 10, total 150, cost above 0), and `model.response.completed` carries elapsed and first-delta timing. | 0 | I |
| exec_jsonl.rs | exec_pre_model_hook_injects_context_into_model_input | A `pre_model_call` hook's injected context reaches the model. | 8 | I |
| exec_jsonl.rs | exec_pre_model_hook_rejects_unknown_structured_action | A hook answering with an unknown action fails the run (exit 1, `error` "unsupported hook action 'injcet'", status failed). | 8 | I |
| exec_jsonl.rs | exec_post_model_hook_observes_usage_environment | A `post_model_call` hook sees the reply's token counts in ORCA_USAGE_* variables. | 8 | I |
| exec_jsonl.rs | exec_auto_model_defaults_to_flash | With no model set, `model.routed` reports requested `auto`, actual `deepseek-flash`, reason `default_flash`. | 0 | I |
| exec_jsonl.rs | exec_auto_model_routes_any_prompt_to_flash | `--model auto` routes any prompt to `deepseek-flash`. | 0 | I |
| exec_jsonl.rs | exec_retired_flash_alias_routes_as_canonical_flash | `--model deepseek-v4-flash` is normalized to `deepseek-flash` (reason `explicit`). | 0 | I |
| exec_jsonl.rs | exec_config_layers_respect_project_env_and_cli_precedence | CLI flags beat ORCA_MODEL and ORCA_MODE, which beat project and user config (mode `plan` and model `auto` win). | ? | I |
| exec_jsonl.rs | exec_stops_when_usage_exceeds_max_budget | A run whose cost passes `--max-budget` exits 4, writes an `error` mentioning the budget and ends `budget_exhausted`. | 0 | E |
| exec_jsonl.rs | session_completed_carries_durable_session_id_when_history_is_recorded | With `--save-history`, `session.completed.session_id` matches the saved session's id. | 4 | I |
| exec_jsonl.rs | session_completed_omits_session_id_when_history_is_disabled | A JSONL run without `--save-history` has a null `session_id`. | 4 | I |
| exec_jsonl.rs | budget_exhausted_text_mode_prints_resume_hint_with_session_id | A text run stopped by its budget prints "To continue this session, run: risso exec resume <id>". | 4 | I |
| exec_jsonl.rs | successful_text_mode_does_not_print_resume_hint | A successful text run prints no resume hint. | 4 | I |
| exec_jsonl.rs | exec_history_replay_repairs_unanswered_call_and_continues | Resuming an old session with an unanswered tool call marks the call indeterminate, never re-runs it, and continues. | 4 | E |
| exec_jsonl.rs | exec_resume_with_non_uuid_names_the_session_and_recovery | Resuming a session whose id is not a UUID fails with a message naming the id, "UUID" and `--fork`; forking it works and leaves the source intact. | 4 | E |
| exec_jsonl.rs | exec_blocked_jsonl_resume_uses_advertised_durable_session | A blocked run's advertised resume command, given the answer, continues the same session to success with no open blockers. | 4 | E |
| exec_jsonl.rs | exec_report_blocker_ends_blocked_with_exit_5 | When the model reports a blocker the run exits 5 with status `blocked`, the blocker's kind and summary and the usage in the typed terminal; no verifier runs. | 0 | E |
| exec_jsonl.rs | exec_report_blocker_with_passing_verifier_stays_blocked | A configured passing verifier neither runs nor changes a blocked run. | 0 | E |
| exec_jsonl.rs | exec_report_blocker_carries_question | A blocker's question appears in `terminal.blocked.blocker.question`. | 0 | I |
| exec_jsonl.rs | exec_blocked_text_mode_prints_question_without_resume_line_when_history_is_off | In text mode without history a blocked run prints "blocked: <kind> — <summary>" and "Question: …" and no resume command. | 0 | I |
| exec_jsonl.rs | exec_blocked_text_mode_prints_answer_resume_hint_with_saved_session_id | In text mode with history, a blocked run with a question prints the resume hint ending in `"<your answer>"`. | 4 | I |
| exec_jsonl.rs | exec_blocked_text_mode_without_question_keeps_the_plain_resume_hint | Without a question the resume hint has no `"<your answer>"`. | 4 | I |
| exec_jsonl.rs | exec_report_blocker_text_mode_prints_the_reason | In text mode a blocked run prints "status: blocked" and the kind and summary. | 0 | I |
| exec_jsonl.rs | exec_subagent_report_blocker_reports_blocked_to_parent | A blocked sync subagent shows as blocked to the parent (a failed tool result naming the blocker), the parent still succeeds, and `session.completed.blockers` lists the child's blocker. | 6 | E |
| exec_jsonl.rs | exec_subagent_report_blocker_carries_its_question_to_parent | The same, with the child's question passed to the parent. | 6 | E |
| exec_jsonl.rs | exec_async_subagent_report_blocker_persists_blocked | An async subagent's blocked status, kind, summary and question are saved and readable from a later run. | 6 | E |
| exec_jsonl.rs | root_exec_mode_json_and_common_options_reach_the_runtime | Options given before `exec` (`--mode`, `-m`, `-C`) reach the run: plan mode refuses the edit with exit 3, full-auto applies it. | 2 | I |
| exec_jsonl.rs | exec_last_multiword_prompt_resumes_the_saved_session_with_an_explicit_mode | `risso --plan exec resume --last fix failing test` resumes the last saved session in plan mode with the multi-word prompt. | 4 | I |
| exec_jsonl_coalescing_contract.rs | exec_jsonl_coalesces_streamed_deltas_without_losing_response_text | 200 reasoning and 4 text deltas from a fake DeepSeek arrive as at most 3 JSONL delta events each, whose text joins back exactly (Unicode, whitespace) and equals the text in `model.response.completed`. | 0 | I |
| exec_jsonl_coalescing_contract.rs | exec_text_preserves_each_streamed_delta | In text mode every streamed delta is printed as its own "thinking:" or "assistant:" line. | 0 | I |
| exec_jsonl_coalescing_contract.rs | jsonl_exec_emits_provider_retry | One 503 from DeepSeek yields `provider.retry` (attempt 1 of 5, delay above 0, kind `server`, reason with HTTP status and request id) before the reply, and the run succeeds after 2 requests. | 0 | I |
| exec_jsonl_coalescing_contract.rs | jsonl_exec_keeps_the_terminal_provider_error_after_retries | Five 503s: four retries are announced, then the run fails with exit 1 and an `error` ending "(HTTP 503, request id retry-fixture)"; 5 requests in total. | 0 | E |
| exec_tool_requested_contract.rs | server_deepseek_requested_events_report_canonical_action_and_target | Over the in-process JSONL server surface, a DeepSeek `write_file` call is reported with name, action `write`, target `snake.py` and raw arguments, and the file is written. | 9 | I |
| exec_tool_requested_contract.rs | exec_deepseek_requested_events_report_canonical_action_and_target | One DeepSeek reply with `write_file` and `bash` calls yields two `tool.call.requested` events with name, action, target and raw arguments; the shell call carries a task object; the file is written, the command output returned and the results sent back. | 0 | I |
| provider_contract.rs | tool_schema_preserves_canonical_definitions_across_agent_policies | Tool definitions offered to the model stay identical across policies; Goal tools appear only under Goal; a code-reviewer subagent gets read tools but no subagent, MCP or external tools. | 1 | I |
| provider_contract.rs | tool_schema_lowering_is_generic_and_preserves_deepseek_wire_shape | Tools are sent to DeepSeek as `{"type":"function","function":{name, description, parameters}}` without `strict`; on the beta endpoint strict mode marks every property required. | 0 | I |
| provider_contract.rs | deepseek_fixture_preserves_reasoning_and_replay_state | A reasoning reply with a tool call emits the reasoning delta, `provider.replay.updated` (provider, reasoning_content, tool_call_ids) and the tool request, then succeeds. | 0 | I |
| provider_contract.rs | deepseek_provider_without_api_key_emits_error_and_fails | Without an API key the run fails with exit 1, an `error` naming DEEPSEEK_API_KEY and status failed. | 0 | E |
| pricing_contract.rs | offline_pricing_contract_accepts_case_and_whitespace_but_requires_a_value | ORCA_PRICING_URL=off works in any case or with whitespace (no price cache written); the unset, empty and "on" cases fail only because of the suite's own guard. | ? | I |
| pricing_contract.rs | cargo_spawned_exec_inherits_offline_pricing_without_writing_a_cache | With ORCA_PRICING_URL=off inherited from Cargo, a run never writes `pricing-cache.json` into the home. | ? | I |
| pricing_contract.rs | exec_without_a_cache_uses_the_builtin_prices | Without a price cache the cost uses the built-in table (off-peak or doubled peak), and a development build does not fetch prices. | ? | U |
| pricing_contract.rs | exec_prices_usage_from_a_current_cache | A cache whose prices are dated on or after the built-in table's date is used. | ? | U |
| pricing_contract.rs | exec_ignores_stale_prices_even_when_fetched_on_the_builtin_date | Cached prices dated before the built-in table are ignored. | ? | U |
| pricing_contract.rs | exec_ignores_a_corrupt_cache | A corrupt price cache is ignored and the built-in prices are used. | ? | U |
| verification_contract.rs | verifier_success_keeps_success_status | A passing `--verifier` emits `verification.started` (command) and `verification.completed` (success, stdout); the run stays success with exit 0 and `completion_proof.verification` is `verified` with the same result. | 0 | E |
| verification_contract.rs | verifier_failure_maps_to_verification_failed | A failing verifier (exit 7) makes the run `verification_failed` with exit 2, and `completion_proof.verification` is `failed` with the same result. | 0 | E |
