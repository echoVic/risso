# Old tests in crates/orca-provider (inventory for the pilot)

> **How to read the `block` column.** This inventory was written before the pilot's case list was
> split in two. `0` here means blocks 0 and 1 of the design (`TURN` and `MODEL`), the pilot. Every
> other number is one lower than in the design's block table (`1` here is Tools, block 2 there, and
> so on; `13` here is the final sweep). `?` means no block claims the test yet.
> The plan `../2026-12-20-test-triangle-pilot.md` says which rows are deleted and which are kept.

Read at commit 7ebff1856 (worktree `.orca-fix/test-triangle`). One row per `#[test]` /
`#[tokio::test]` in lib.rs, deepseek_http.rs, http_client.rs, streaming.rs, tool_schema.rs,
key_check.rs, prompt_cache.rs, tests/http_no_system_certs.rs and tests/prompt_cache.rs.
context.rs, context_tests.rs and summary_cache.rs are out of scope (block 4).

Block numbers follow the design's block table (0 = the pilot, 1 tools, 2 permissions and safety,
3 stopping, 4 conversations on disk incl. compaction, 6 subagents, 8 extensions incl. MCP,
12 install, 13 final sweep incl. in-product fake providers, ? = unclear).

Kind: E = reachable through the real binary and a fake DeepSeek server; I = a contract detail
(request fields, event fields, schema shape); U = pure logic with many input combinations;
F = needs a fault or a long fixed duration that cannot be produced from outside; X = pins an
implementation detail no outside party can observe.

Conventions used below:
- Tests of the in-product mock provider (`--provider mock`, `ProviderKind::Mock`, the scripted
  prompts in lib.rs `mock_call` / `parse_mock_prompt`) are block 13, kind X: only other tests rely
  on those scripts.
- "Interactive turn" = the streaming request of an ordinary turn (`StreamingRequest::Turn`);
  "auxiliary request" = the bounded, thinking-disabled, tool-free request used for summaries and
  the bounded final report.

| file | test name | behaviour | block | kind |
|---|---|---|---|---|
| lib.rs | mock_prompt_parses_async_subagent_mode | The test-only mock provider turns the prompt `subagent async <task>` into an async subagent tool call. | 13 | X |
| lib.rs | mock_prompt_parses_subagent_schema | The test-only mock provider turns "subagent sync schema_fail" into a subagent call that carries an output schema. | 13 | X |
| lib.rs | mock_repeat_read_requests_the_next_unsettled_tool | The test-only mock provider's "mock_repeat_read N" asks for N reads one at a time and then answers. | 13 | X |
| lib.rs | mock_repeat_read_scopes_progress_and_ids_to_each_user_request | The test-only mock provider restarts its repeat-read progress and tool-call ids for each new user request. | 13 | X |
| lib.rs | mock_proposed_plan_returns_tagged_plan_block | The test-only mock provider answers "mock_proposed_plan" with a reply containing a `<proposed_plan>` block. | 13 | X |
| lib.rs | mock_provider_can_request_permissions_then_bash | The test-only mock provider can ask for extra permissions and a bash command in one reply. | 13 | X |
| lib.rs | mock_force_bash_uses_fresh_tool_ids_across_turns_and_stops_after_result | The test-only mock provider's "force_bash" uses a new tool-call id each turn and answers once the result is back. | 13 | X |
| lib.rs | mock_provider_can_request_network_permissions | The test-only mock provider can ask for network permission for a named domain. | 13 | X |
| lib.rs | mock_prompt_parses_task_stop | The test-only mock provider turns `task_stop <id>` into a task_stop call. | 13 | X |
| lib.rs | mock_prompt_parses_task_list | The test-only mock provider turns "task_list" into a task_list call with empty arguments. | 13 | X |
| lib.rs | mock_provider_can_stop_main_session_from_task_list_output | The test-only mock provider lists tasks and then stops the main-session task it found. | 13 | X |
| lib.rs | mock_flaky_once_fails_once_then_succeeds | The test-only mock provider's "mock_flaky_once" fails the first call and succeeds the next. | 13 | X |
| lib.rs | mock_stream_delay_ms_emits_streaming_deltas_with_delay | The test-only mock provider's "mock_stream_delay_ms" streams two deltas with a pause between them. | 13 | X |
| lib.rs | mock_stream_slow_cancel_ms_ends_that_long_after_it_is_cancelled | The test-only mock provider's "mock_stream_slow_cancel_ms" keeps running for the given time after it is cancelled. | 13 | X |
| lib.rs | mock_stream_usage_after_cancel_marker_ends_with_usage_once_cancelled_and_marked | The test-only mock provider's usage-after-cancel script ends with token usage only after cancel and a marker file. | 13 | X |
| lib.rs | mock_stream_release_marker_reports_timeout_when_the_marker_is_never_written | The test-only mock provider's release-marker script gives up with a non-retryable error when its marker never appears. | 13 | X |
| lib.rs | mock_stream_release_marker_waits_for_marker_before_completing | The test-only mock provider's release-marker script holds its reply until a marker file appears. | 13 | X |
| lib.rs | mock_stream_tool_release_marker_waits_before_returning_tool_call | The test-only mock provider's tool release-marker script holds its tool call until a marker file appears. | 13 | X |
| lib.rs | transferable_stream_call_preserves_in_flight_provider_after_first_delta | A reply that pauses after its first delta is not cut off: the later deltas and the full answer still arrive. | 0 | E |
| lib.rs | dropping_transferable_stream_call_cancels_and_joins_worker | Abandoning an in-flight reply cancels the model request at once instead of waiting for the reply to finish. | 3 | E |
| lib.rs | transferable_stream_cancel_and_join_is_idempotent | Cancelling an in-flight reply twice is harmless. | 3 | X |
| lib.rs | synchronous_streaming_facade_invokes_callbacks_on_the_calling_thread | Streamed reply pieces are handed to the turn on the thread that started the request. | 0 | X |
| lib.rs | synchronous_streaming_facade_callback_panic_cancels_and_joins_worker | If the code consuming a streamed reply crashes, the model request is cancelled and nothing hangs. | 0 | F |
| lib.rs | synchronous_streaming_facade_joins_after_mock_cancellation | Stopping during a slow reply ends the model call promptly instead of waiting for the reply. | 3 | E |
| lib.rs | mock_stream_tool_delay_ms_returns_tool_call_after_streaming_delta | The test-only mock provider's "mock_stream_tool_delay_ms" streams a delta and then returns the named tool call. | 13 | X |
| lib.rs | mock_stream_tool_delay_ms_completes_after_tool_result | The test-only mock provider's delayed-tool script answers once the tool result is back. | 13 | X |
| lib.rs | mock_streaming_ignores_tool_results_from_previous_turns | The test-only mock provider asks for its tool again in a new turn even though an earlier turn has a tool result. | 13 | X |
| lib.rs | shared_retry_bounded_final_report_keeps_supplied_send_budget | The bounded final-report request of a read-only investigation shares its operation's send allowance across retries (503 with Retry-After: 0), and is not sent at all once the operation's deadline has passed. | 6 | F |
| deepseek_http.rs | missing_api_key_names_the_resolved_auth_path | Without an API key the request is refused with a message naming RISSO_API_KEY, DEEPSEEK_API_KEY and the auth.json path actually in use (a legacy `.orca` home here); tested on the non-streaming path, the streaming path builds the same message. | 0 | E |
| deepseek_http.rs | a_fork_child_sees_mcp_tools_it_loads | A forked subagent sends the tool list captured from its parent and, after it loads tools from an on-demand MCP server, adds those tools behind it (unix only). | 6 | E |
| deepseek_http.rs | redirect_review_production_summary_allows_budgeted_redirect | The compaction summary request follows a 307 redirect from the endpoint and resends the identical body. | 4 | E |
| deepseek_http.rs | redirect_review_production_bounded_facade_allows_budgeted_redirect | The read-only investigation final-report request follows a 307 redirect and resends the identical body. | 6 | E |
| deepseek_http.rs | redirect_review_production_streaming_worker_allows_budgeted_redirect | The read-only investigation final-report request, started on a worker thread the way the runtime starts it, follows a 307 redirect and resends the identical body. | 6 | E |
| deepseek_http.rs | redirect_review_production_summary_does_not_retry_transient_response | The compaction summary request is sent once: a 503 with Retry-After: 0 ends it with an error naming 503 and no second request arrives. | 4 | E |
| deepseek_http.rs | deepseek_errors_are_classified_for_attempt_retry_bits_spec_ut | Transport and stream error texts are sorted into kinds (transport, timeout, stream closed, server, malformed, rate limit, context exceeded, other) that later decide whether a retry happens. | 0 | U |
| deepseek_http.rs | vision_user_message_serializes_openai_compatible_image_blocks | Images attached to a prompt are sent as OpenAI-style content blocks: the text first, then `image_url` (data URL or URL, with detail) or `file` blocks. | ? | I |
| deepseek_http.rs | tool_images_are_sent_inside_the_tool_message | An image returned by a tool (a screenshot here) is sent inside that tool's message as a text block plus an `image_url` block. | ? | I |
| deepseek_http.rs | only_the_three_newest_tool_images_are_sent | Only the three newest tool images are sent; older tool messages lose their images and carry the "superseded" note instead. | ? | I |
| deepseek_http.rs | status_decides_the_kind | The HTTP status decides how a failed request is classed (429 rate limit; 503 and 529 server; 400/413 with a context-length body context exceeded; 401, 402, 403, 404 and a plain 413 other) and the error carries `http_status`. | 0 | I |
| deepseek_http.rs | a_client_error_mentioning_500_is_not_a_server_error | A 400 whose body mentions "5000" is a non-retryable client error, not a server error. | 0 | I |
| deepseek_http.rs | strict_beta_400_without_schema_rejection_is_terminal | On a /beta endpoint with strict tools, a 400 that is not a schema rejection ends the request after one send, keeping its status and request id. | 0 | I |
| deepseek_http.rs | request_id_prefers_x_request_id | The error names the request id from `x-request-id` before `request-id`, and also reads `x-deepseek-request-id`. | 0 | I |
| deepseek_http.rs | diagnostic_rejects_unusable_request_ids | A request id that looks like a credential (Bearer, Basic, sk-, ghp_, a JWT), holds a control character or is empty is left out of the error. | 2 | U |
| deepseek_http.rs | diagnostic_hides_an_echo_of_the_outgoing_key | When the server echoes the API key in the body or as the request id, the error shows `<redacted>` and no request id. | 2 | E |
| deepseek_http.rs | diagnostic_limit_includes_request_id_and_status | A long error body is cut so the whole message, ending "… [truncated] (HTTP 404, request id …)", stays within 4 KiB; an over-long request id is dropped. | 0 | I |
| deepseek_http.rs | rejected_key_and_balance_messages | A 401 reads "DeepSeek rejected the API key" and a 402 or a 400 "Insufficient Balance" reads "DeepSeek reports an insufficient account balance", each with the body, status and request id (401 checked on the non-streaming path, 402/400 on the summary path). | 0 | E |
| deepseek_http.rs | tool_call_progress_is_transient_stream_state | Tool-call argument progress is streamed live but not kept in the finished reply's steps. | 0 | X |
| deepseek_http.rs | parse_read_file | A read_file call from the model is recognised as the read tool with its id kept; permission class and target are left for the runtime. | 0 | X |
| deepseek_http.rs | parse_list_files_with_path | A list_files call is recognised as list_files with no target decided here. | 0 | X |
| deepseek_http.rs | parse_list_files_without_path_defaults_to_dot | A list_files call without a path is recognised as list_files (the "defaults to dot" in the name is no longer asserted). | 0 | X |
| deepseek_http.rs | parse_tool_call_does_not_apply_registry_collision_policy | Recognising a tool call does not apply tool-registry name-collision rules; the arguments pass through untouched. | 0 | X |
| deepseek_http.rs | parse_update_plan_leaves_arguments_for_runtime_normalization | An update_plan call with odd-shaped arguments is passed through unchanged for the runtime to normalise. | 0 | X |
| deepseek_http.rs | parse_update_goal_leaves_arguments_for_runtime_normalization | An update_goal call's arguments are passed through unchanged for the runtime to normalise. | 0 | X |
| deepseek_http.rs | parse_update_plan_leaves_clean_arguments_untouched | A well-formed update_plan call's arguments are passed through byte for byte. | 0 | X |
| deepseek_http.rs | strict_tools_apply_only_on_beta_endpoint_to_eligible_definitions | Strict tool schemas are produced only for a /beta endpoint and only for strict-capable tools, whose optional fields become required and nullable; the plain list never carries `strict`. | 0 | I |
| deepseek_http.rs | parse_glob_with_pattern_and_path | A glob call is recognised with its arguments passed through byte for byte. | 0 | X |
| deepseek_http.rs | parse_glob_with_pattern_only_defaults_path_to_dot | A glob call without a path is passed through unchanged (no "." default is added here despite the name). | 0 | X |
| deepseek_http.rs | parse_grep | A grep call is recognised as the search tool. | 0 | X |
| deepseek_http.rs | parse_bash | A bash call is recognised as the shell tool with no permission class decided here. | 0 | X |
| deepseek_http.rs | parse_tool_call_does_not_apply_external_action_policy | Recognising a bash call applies no action policy; id and arguments pass through untouched. | 0 | X |
| deepseek_http.rs | parse_edit | An edit call is recognised as the edit tool with its arguments kept. | 0 | X |
| deepseek_http.rs | parse_git_status | A git_status call is recognised as git_status. | 0 | X |
| deepseek_http.rs | parse_subagent | A subagent call is recognised as the subagent tool with its arguments kept. | 0 | X |
| deepseek_http.rs | parse_mcp_tool | A call named `mcp__<server>__<tool>` is recognised as an MCP tool call with its arguments kept. | 0 | X |
| deepseek_http.rs | parse_web_search | A web_search call is recognised as web search with its arguments kept. | 0 | X |
| deepseek_http.rs | parse_update_plan | An update_plan call is recognised as update_plan with its arguments kept. | 0 | X |
| deepseek_http.rs | parse_unknown_tool_preserves_call_for_model_correction | A call to a tool that does not exist (named "wc -l") is kept as an unknown tool, never mapped to bash, so the model can be told to correct it. | 0 | E |
| deepseek_http.rs | parse_unresolved_namespaced_tool_preserves_namespaced_identity | A `server__tool` name that matches nothing keeps its two-part identity instead of becoming a plain unknown name. | 0 | X |
| deepseek_http.rs | parse_namespaced_tool_does_not_apply_external_configuration | A namespaced call is recognised without consulting custom-tool configuration. | 0 | X |
| deepseek_http.rs | parse_invalid_json_preserves_known_tool_call | A known tool call with broken JSON arguments stays a call to that tool with the raw text kept, so the tool can fail and the model can retry. | 0 | E |
| deepseek_http.rs | eager_mcp_request_matches_origin_main | A request with an MCP server's instructions and one MCP tool is byte-identical to the captured fixture `src/fixtures/eager-mcp-origin-main.json` ("Orca" renamed to "Risso"); the fixture is a `"stream":false` body, i.e. the non-streaming path the binary never sends. | 8 | I |
| deepseek_http.rs | mcp_instructions_are_a_separate_framed_message | MCP server instructions are sent as their own system message after the plan, with a fixed preamble and one tagged block per server in the order given. | 8 | I |
| deepseek_http.rs | server_text_cannot_close_its_block | An MCP server's instructions cannot break out of their frame: a closing tag inside them is escaped and markup characters are stripped from the server name. | 8 | U |
| deepseek_http.rs | a_fork_child_appends_only_changed_fragments | A forked subagent's request reuses the parent's captured context and re-sends only what changed (the date context once, the new memory context last). | 6 | I |
| deepseek_http.rs | an_unchanged_fragment_appends_nothing | Unchanged memory context adds no new message to the next request. | 4 | I |
| deepseek_http.rs | a_changed_fragment_appends_one_replacement | Changed memory and goal context are appended once as a single "this replaces any earlier version" message. | 4 | I |
| deepseek_http.rs | a_removed_fragment_appends_the_no_longer_applies_note | Removing the memory context appends one "The memory context no longer applies." note. | 4 | I |
| deepseek_http.rs | plan_stays_at_the_tail | The plan is always the last message of a request, after any context update. | 4 | I |
| deepseek_http.rs | compaction_reappends_current_fragments_once | After compaction the current memory context is sent once, after the summary. | 4 | I |
| deepseek_http.rs | fragment_messages_keep_thinking_mode_requests_valid | A context update appended after a tool result still leaves the tool-calling reply with its reasoning, so the thinking-mode request stays valid. | 0 | I |
| deepseek_http.rs | uncached_tail_tokens_drop_on_a_scripted_session | Over a scripted five-step session, the new (uncached) context each request adds costs fewer bytes and tokens than re-sending memory and plan in full. | 4 | I |
| deepseek_http.rs | direct_requests_render_context_changes_before_the_plan | A request built without the runtime's preparation still sends the goal context as a system message before the plan, which stays last. | 4 | I |
| deepseek_http.rs | changing_internal_context_leaves_the_history_prefix_unchanged | Changing plan or memory leaves every earlier message of the request byte-identical (the summary right after the system prompt) and only appends at the end. | 4 | I |
| deepseek_http.rs | internal_context_fragment_respects_its_token_limit | A runtime context note longer than its token limit is cut to that limit under a `Current <name> context (this replaces any earlier version):` heading. | 4 | U |
| deepseek_http.rs | internal_context_does_not_modify_tool_result | The plan goes into its own trailing system message and the tool result text is sent unchanged. | 4 | I |
| deepseek_http.rs | no_internal_context_means_no_overlay | Without plan or context nothing extra is appended to the request. | 4 | I |
| deepseek_http.rs | the_request_after_a_kept_reply_is_valid_in_thinking_mode | A reply that was interrupted and kept is sent back with its reasoning while its turn is open, and without it once a new user message follows. | 3 | I |
| deepseek_http.rs | api_replay_omits_stale_reasoning_content | Reasoning from a reply that ended its turn is not sent back in later turns. | 0 | I |
| deepseek_http.rs | api_messages_drop_reasoning_only_assistant | A reply that had only reasoning (no text, no tool call) is left out of later requests. | 0 | I |
| deepseek_http.rs | api_replay_preserves_reasoning_content_for_tool_call_turns | A tool-calling reply is sent back with its reasoning. | 0 | I |
| deepseek_http.rs | api_replay_sends_an_empty_reasoning_instead_of_the_omitted_placeholder | A tool-calling reply whose stored reasoning is the "(reasoning omitted)" placeholder is sent back with an empty `reasoning_content`. | 0 | I |
| deepseek_http.rs | api_replay_keeps_reasoning_on_a_reply_the_turn_went_on_after | A reply after which the turn went on (a task notification arrived) keeps `reasoning_content`, empty if it had none, so DeepSeek does not answer 400, and keeps it in later turns so the cached prefix holds. | 0 | I |
| deepseek_http.rs | api_replay_omits_reasoning_from_a_reply_that_ended_its_turn | A reply that ended its turn is sent without reasoning, even when a notification lands before the next prompt. | 0 | I |
| deepseek_http.rs | internal_context_rendering_does_not_mutate_source_messages | Building a request does not change the stored conversation. | 4 | X |
| deepseek_http.rs | api_messages_repair_incomplete_tool_call_boundaries_without_mutating_source | After a failed turn the next request is repaired: a tool call with no result gets an "indeterminate" result, orphan and duplicate results are dropped, the same way every time and without changing the stored conversation. | 0 | I |
| deepseek_http.rs | chat_request_serializes_latest_reasoning_contract | The request carries `reasoning_effort` ("low" here), `thinking: {type: "enabled"}` and `max_tokens`. | 0 | I |
| deepseek_http.rs | request_chat_retries_once_after_empty_response | A reply with no choices is retried once with the recovery instruction joined to the user prompt, the answer is used, both replies' tokens are counted, and a retired flash model name is sent as the current one (non-streaming path). | 0 | E |
| deepseek_http.rs | chat_request_reserves_the_configured_reply_budget | The request's `max_tokens` is the runtime's reply budget, or 65,536 at high effort when none is given (non-streaming path). | 0 | I |
| deepseek_http.rs | streaming_request_reserves_the_configured_reply_budget | The streaming request's `max_tokens` is the runtime's reply budget. | 0 | I |
| deepseek_http.rs | empty_response_recovery_joins_the_user_prompt_ahead_of_internal_context | On the empty-reply retry the recovery instruction is joined to the user prompt, before the trailing plan message, and the reusable request prefix is recorded only up to that point (non-streaming path). | 0 | I |
| deepseek_http.rs | non_streaming_reasoning_only_response_is_rejected | A reasoning-only reply is retried once and then ends in the "did not contain content or tool calls" error with both replies' tokens counted (non-streaming path). | 0 | E |
| deepseek_http.rs | non_streaming_length_finish_reason_is_a_truncation_error | finish_reason "length" ends the request at once with the truncation message and keeps its token usage (non-streaming path). | 0 | E |
| deepseek_http.rs | non_streaming_content_filter_finish_reason_is_an_error | finish_reason "content_filter" ends the request at once with "Response blocked by content filter" (non-streaming path). | 0 | E |
| deepseek_http.rs | non_streaming_tool_call_without_reasoning_does_not_fabricate_replay_state | A tool call that comes with blank reasoning still runs and no reasoning is invented for it (non-streaming path). | 0 | I |
| deepseek_http.rs | non_streaming_facade_preserves_usage_when_recovery_also_fails | Two replies with no choices end the request with "response did not contain choices" and still count both replies' tokens (non-streaming path). | 0 | E |
| deepseek_http.rs | non_streaming_unknown_tool_is_returned_for_model_correction | A call to an unknown tool comes back as a tool call for the runtime to reject, not as an error or a retry (non-streaming path). | 0 | E |
| deepseek_http.rs | streaming_reasoning_only_response_is_rejected | A streamed reasoning-only reply is retried once and then ends in the "did not contain content or tool calls" error with both replies' tokens counted. | 0 | E |
| deepseek_http.rs | a_length_finish_returns_the_partial_reply | A streamed finish_reason "length" ends the request at once with the truncation message, drops the half-written tool call, keeps the partial text and reasoning in the error's `partial_reply`, and keeps the token usage. | 0 | E |
| deepseek_http.rs | bounded_streaming_accepts_length_as_a_partial_report | The bounded final-report request (thinking disabled, max_tokens 256) accepts a length-cut reply as a partial report ending "[Partial report: runtime output limit reached.]". | 6 | E |
| deepseek_http.rs | bounded_streaming_deadline_returns_a_partial_terminal_report | When the bounded final report misses its deadline (90 s in production), a "Status: partial" report is returned instead of an error. | 6 | F |
| deepseek_http.rs | streaming_content_filter_finish_reason_is_an_error | A streamed finish_reason "content_filter" ends the request at once with "Response blocked by content filter". | 0 | E |
| deepseek_http.rs | streaming_facade_preserves_usage_when_recovery_also_fails | Two empty streamed replies end the turn with "response did not contain content or tool calls" after one retry notice, still counting both replies' tokens. | 0 | E |
| deepseek_http.rs | streaming_empty_response_retry_adds_recovery_instruction | After a reasoning-only streamed reply one retry is sent with the recovery instruction as a new user message after the tool result; the retry's reasoning is not shown, the first attempt's is not sent back, and the stored conversation is unchanged. | 0 | E |
| deepseek_http.rs | streaming_invalid_tool_arguments_are_returned_for_tool_failure | A streamed tool call with broken JSON arguments comes back as a tool call (so the tool fails and the model can correct it), with no retry. | 0 | E |
| deepseek_http.rs | streaming_tool_call_without_reasoning_does_not_fabricate_replay_state | A streamed tool call without reasoning still runs and no reasoning is invented; a retired vision model name is sent as the flash model. | 0 | I |
| deepseek_http.rs | streaming_unknown_tool_is_returned_for_model_correction | A streamed call to an unknown tool comes back as a tool call for the runtime to reject, not as an error or a retry. | 0 | E |
| deepseek_http.rs | streaming_premature_eof_without_visible_delta_retries_once | A stream that ends without a finish marker before anything visible was shown is retried once, unseen by the person. | 0 | E |
| deepseek_http.rs | streaming_integrity_error_after_visible_delta_does_not_retry | A stream cut after text was shown is not silently resent at this layer; it ends with "stream ended before terminal marker" and keeps the usage. | 0 | E |
| deepseek_http.rs | synchronous_facade_cancellation_does_not_deliver_prefetched_deltas | Stopping after the first streamed text shows no further text, returns within 0.5 s and closes the connection. | 3 | E |
| deepseek_http.rs | synchronous_facade_cancellation_stops_remaining_same_frame_callbacks | Stopping right after the reasoning part of an SSE frame drops the content part of the same frame. | 3 | X |
| deepseek_http.rs | cancelled_streaming_body_closes_in_flight_connection | Stopping while the stream is stalled ends the request as "cancelled" within 0.5 s, without usage, and closes the connection. | 3 | E |
| deepseek_http.rs | deepseek_tool_cap_keeps_orca_tools_before_mcp_tools | With more than 128 tools every built-in tool is kept and MCP tools past the limit are dropped, in name order. | 8 | I |
| deepseek_http.rs | deepseek_tools_are_capped_at_api_limit | No more than 128 tools are sent. | 8 | I |
| deepseek_http.rs | primary_tool_payload_sorts_before_capping_for_plain_and_strict_requests | The tool list is sorted by name before the 128 cap, so definition order never changes the plain or the strict payload. | 0 | I |
| http_client.rs | retry_cancelled_by_immediate_report_is_not_charged | Stopping the moment a 429 retry notice appears ends the request as cancelled without sending again. | 3 | E |
| http_client.rs | blocking_retry_refused_by_deadline_keeps_http_failure | A 429 whose Retry-After (30 s) is longer than the time left before the deadline is not waited out: the request ends at once with the 429 status, request id and "exceeds retry deadline" (blocking path, which the binary does not use; the streaming path has the same rule). | 0 | E |
| http_client.rs | blocking_retry_checks_the_redirected_cooldown_before_restarting | When a redirect leads to an endpoint that answers 429 with a long Retry-After, the retry checks that destination's cooldown before starting over and gives up at the deadline after two sends (blocking path). | 0 | I |
| http_client.rs | retry_reports_each_wait_when_a_peer_extends_the_cooldown | If another request lengthens the 429 cooldown while a retry waits, a second retry notice with the new wait is reported before the request goes out. | 0 | I |
| http_client.rs | retry_does_not_wait_for_a_stalled_error_body | A 503 whose error body stalls does not hold up the retry: the retry notice, naming HTTP 503 and the request id, comes at once. | 0 | E |
| http_client.rs | redirect_review_rejects_https_downgrades_and_preserves_secure_targets | A redirect from HTTPS to plain HTTP is refused for every redirect status; HTTPS-to-HTTPS and relative redirects are followed. | 2 | U |
| http_client.rs | redirect_review_streaming_preserves_post_or_switches_to_get_and_charges_hops | A 307/308 redirect resends the POST with its body, 301/302/303 switch to GET without the body, a same-origin hop keeps the Authorization header, and every hop counts as a send. | 0 | I |
| http_client.rs | redirect_review_blocking_preserves_post_and_counts_every_hop | A 308 redirect resends the POST with its body and both hops count as sends (blocking path). | 0 | I |
| http_client.rs | redirect_review_loop_cannot_bypass_actual_send_cap | A redirect loop stops with a "send budget" error once the allowed number of sends is spent. | 0 | E |
| http_client.rs | redirect_review_cross_origin_drops_credentials | A redirect to another origin drops the Authorization, Cookie and x-api-key headers. | 2 | I |
| http_client.rs | redirect_review_summary_once_follows_redirect_with_shared_budget | A single-attempt request (summaries, final reports) follows a 307 with its body and counts both hops against its allowance. | 4 | I |
| http_client.rs | redirect_review_malformed_and_non_http_locations_fail_without_extra_send | A redirect to a file: URL, a malformed URL or a URL carrying credentials fails with a "redirect" error that does not repeat the location, and nothing more is sent. | 2 | E |
| http_client.rs | redirect_review_destination_cooldown_preserves_cancellation_and_deadline | Waiting out a redirect destination's 429 cooldown still ends at once when the person stops or the deadline passes, after one send. | 0 | I |
| http_client.rs | redirect_review_request_timeout_bounds_destination_cooldown_wait | A per-request timeout shorter than a destination's cooldown ends the request at the timeout instead of after the cooldown (the only production per-request timeout is the fixed 120 s on single-attempt requests). | 0 | F |
| http_client.rs | gateway_5xx_codes_outside_the_old_allow_list_are_retryable | Every 5xx, including gateway codes such as Cloudflare's 520-526 and 598, and 429 are retried; 400, 401, 403, 404, 409, 413, 422 and 499 are not (issue #68). | 0 | E |
| http_client.rs | backoff_increases_exponentially | Without Retry-After the waits before retries are about 1 s, 2 s and 4 s, within 10% jitter. | 0 | U |
| http_client.rs | backoff_caps_at_max | The wait before a retry never exceeds 60 s plus jitter. | 0 | U |
| http_client.rs | jitter_value_is_in_range | The jitter source returns a value between 0 and 1. | 0 | X |
| http_client.rs | streaming_client_uses_idle_read_timeout | A streamed reply may run long but fails after 300 s without data (the test only pins the constant). | 0 | F |
| http_client.rs | streaming_retry_backoff_stops_when_cancelled | Stopping during the wait after a 503 (Retry-After: 1) ends at once with no second request. | 3 | E |
| http_client.rs | cancelled_streaming_request_closes_in_flight_connection | Stopping while waiting for the response headers ends at once and closes the connection. | 3 | E |
| http_client.rs | blocking_retry_recovers_after_retryable_statuses | Two 503s followed by a success end in success after three requests (blocking path). | 0 | E |
| http_client.rs | blocking_retry_reports_exhaustion_after_max_retries | When the first attempt and all three retries answer 500 (Retry-After: 0), the request gives up with "max retries exceeded (last status: 500 Internal Server Error)" after four requests (blocking path). | 0 | E |
| http_client.rs | retry_after_header_drives_the_blocking_backoff_delay | A 429 with Retry-After: 0 is retried at once instead of after the ~1 s backoff (blocking path). | 0 | E |
| http_client.rs | pr160_retry_after_imf_fixdate | A Retry-After given as an IMF-fixdate HTTP date is honoured as the wait. | 0 | U |
| http_client.rs | pr160_retry_after_rfc850 | A Retry-After in the RFC 850 date format is honoured. | 0 | U |
| http_client.rs | pr160_retry_after_asctime | A Retry-After in the asctime date format is honoured. | 0 | U |
| http_client.rs | pr160_retry_after_rfc850_uses_http_fifty_year_window | RFC 850 two-digit years follow HTTP's sliding 50-year window, and a date in the past means no wait. | 0 | U |
| http_client.rs | shared_retry_http_date_is_parsed_without_a_new_dependency | Retry-After in seconds or as a future date gives that wait, a past date gives none, and an unparseable value is ignored. | 0 | U |
| http_client.rs | shared_retry_last_summary_response_cools_children_blocking_and_summary | After a 429 with Retry-After: 1, no request with the same key to the same endpoint (child agents, summaries, blocking calls) goes out before it expires, while a request with another key goes at once. | 0 | I |
| http_client.rs | a_peer_cooldown_is_included_in_the_reported_delay | A retry notice after a 503 reports a wait that includes the 30 s cooldown another request just received. | 0 | I |
| http_client.rs | shared_retry_wait_is_cancelled_before_another_send | Stopping while a request waits out another request's 429 cooldown ends it at once with nothing sent. | 3 | E |
| http_client.rs | shared_retry_cooldown_spaces_waiting_sends | When a shared cooldown ends, the requests waiting on it go out spaced apart instead of all at once. | 0 | I |
| http_client.rs | shared_retry_deadline_and_wait_budget_never_allow_early_sends | A cooldown longer than the time left before the deadline, or than the 120 s wait allowance, ends the request at once ("deadline" or "wait budget") without sending early. | 0 | E |
| http_client.rs | shared_retry_unrepresentable_retry_after_cannot_fall_back_to_early_retry | A Retry-After too large to represent never lets the request go out early. | 0 | I |
| streaming.rs | parse_simple_content_stream | Streamed text arrives piece by piece in order and the pieces join into the final answer, ending on finish_reason "stop". | 0 | E |
| streaming.rs | parse_reasoning_and_content | Streamed reasoning is reported apart from the answer text. | 0 | E |
| streaming.rs | parse_tool_calls_stream | A tool call whose id and name come first and whose arguments come in later pieces is assembled into one complete call. | 0 | E |
| streaming.rs | parse_tool_calls_stream_rejects_malformed_data_frame | A data line that is not valid JSON fails the stream with "invalid SSE data JSON" instead of being skipped. | 0 | E |
| streaming.rs | parse_tool_calls_stream_rejects_premature_eof | A stream that ends with neither a finish_reason nor `[DONE]` fails with "stream ended before terminal marker". | 0 | E |
| streaming.rs | a_stream_error_chunk_reports_deepseeks_reason | A stream DeepSeek ends with an error chunk fails with DeepSeek's reason and type ("the stream ended with an error (api_error): …") and counts as a retryable stream failure. | 0 | E |
| streaming.rs | a_stream_whose_chunks_carry_an_empty_error_field_completes | An `error` field that is empty (false, "", {}) on every chunk, as some gateways send, does not end the stream. | 0 | I |
| streaming.rs | stream_error_chunk_keeps_usage_for_the_runtime_retry | The token usage carried by an error chunk is kept, so the failed attempt is still counted. | 0 | E |
| streaming.rs | partial_eof_keeps_usage_for_the_runtime_retry | A stream cut before its terminal marker still keeps the usage it carried. | 0 | E |
| streaming.rs | invalid_utf8_stream_error_is_retryable_before_visible_output | Invalid UTF-8 in SSE data counts as a stream failure that may be retried while nothing was shown yet (the test only checks the classification). | 0 | E |
| streaming.rs | parse_tool_calls_stream_emits_argument_progress | Progress for a tool call being written is reported once its id and name are known and again every 8 KiB of arguments. | 0 | I |
| streaming.rs | parse_tool_calls_stream_waits_for_stable_id_before_progress | No tool-call progress is reported before the call has its id; the first report then gives all bytes so far. | 0 | I |
| streaming.rs | cancel_interrupts_stream | A stream read after stopping ends as "cancelled" (through the reader-based parser `parse_sse_stream`, which only tests use). | 3 | X |
| streaming.rs | parse_usage_chunk | Token usage is read from the trailing usage chunk: prompt_tokens as input, completion_tokens as output, prompt_cache_hit_tokens as cached. | 0 | I |
| streaming.rs | incremental_line_buffer_reassembles_utf8_sse_across_chunks | A multibyte character split across two network reads still arrives as one correct piece of text. | 0 | E |
| streaming.rs | async_response_parser_times_out_a_stalled_body_read | A stream that goes silent longer than the idle timeout fails with "idle read timed out" (20 ms injected here, 300 s fixed in production). | 0 | F |
| tool_schema.rs | limit_keeps_every_builtin_tool_and_drops_mcp_tools_past_the_limit | Past 128 tools every built-in tool is kept and the MCP tools beyond the limit (by name) are dropped, the survivors keeping their order. | 8 | U |
| tool_schema.rs | limit_leaves_a_list_under_the_limit_unchanged | A tool list under the limit is left as it is. | 8 | U |
| tool_schema.rs | limit_truncates_builtins_only_when_they_alone_exceed_the_limit | When built-in tools alone pass 128, the last built-ins by name and every MCP tool are dropped. | 8 | U |
| tool_schema.rs | base_lowering_is_deterministic_and_omits_strict | The plain tool schema is the same every time and never carries `strict`. | 0 | I |
| tool_schema.rs | strict_lowering_uses_definition_metadata_instead_of_tool_names | In strict mode a strict-capable tool gets `strict: true`, every property listed as required (nested and nullable objects too) and `additionalProperties: false`. | 0 | I |
| tool_schema.rs | tool_definition_order_does_not_change_plain_payload | The order tools are defined in does not change the plain payload. | 0 | I |
| tool_schema.rs | tool_definition_order_does_not_change_strict_payload | The order tools are defined in does not change the strict payload. | 0 | I |
| tool_schema.rs | custom_and_trailing_slash_endpoints_are_not_strict_by_default | Only an endpoint ending in /beta (with or without a trailing slash) gets strict tools by default; SiliconFlow, OpenRouter, a local Ollama and the plain DeepSeek endpoint do not. | 0 | U |
| tool_schema.rs | strict_tools_can_be_forced_for_a_custom_endpoint | Setting ORCA_STRICT_TOOLS to exactly "1" forces strict tools for any endpoint, "true" does not (RISSO_STRICT_TOOLS, when set, wins over it). | 0 | I |
| key_check.rs | models_url_uses_the_official_origin_or_the_configured_base | `doctor --online` checks the key at DeepSeek's root `/models` (dropping a /beta path) or at `<base>/models` for any other endpoint. | 12 | U |
| key_check.rs | key_check_reads_the_models_status | `doctor --online` sends GET /models with the key as a bearer token and reads 2xx as valid, 401/403 as rejected and anything else as unexpected. | 12 | E |
| key_check.rs | key_check_reports_an_unreachable_endpoint | `doctor --online` reports an endpoint nothing listens on as unreachable. | 12 | E |
| prompt_cache.rs | json_hashes_are_stable | The prompt-cache checkpoint digest of a fixed input never changes, so checkpoints saved by older versions stay comparable. | 4 | I |
| tests/http_no_system_certs.rs | a_system_without_ca_certificates_is_a_provider_error_not_a_panic | On Linux with no CA certificates a turn (non-streaming and streaming) ends in a provider error that names the reason and says to install ca-certificates, instead of a panic (Linux only). | 12 | E |
| tests/prompt_cache.rs | checkpoint_accepts_an_extended_lowered_message_prefix | A prompt-cache checkpoint matches a later request that only adds messages after the recorded ones. | 4 | U |
| tests/prompt_cache.rs | checkpoint_rejects_a_changed_system_message | A checkpoint stops matching once the system message changed. | 4 | U |
| tests/prompt_cache.rs | checkpoint_rejects_changed_tools | A checkpoint stops matching once the tool list changed. | 4 | U |
| tests/prompt_cache.rs | retired_flash_aliases_share_the_canonical_cache_scope | Retired flash and vision model names share the current flash model's cache scope. | 4 | U |
| tests/prompt_cache.rs | serialized_checkpoint_contains_no_known_prompt_text | A saved checkpoint holds digests only, never prompt or tool text. | 4 | U |
