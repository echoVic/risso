# Block 2: old tests by case (summary for the deletion mapping)

- Date: 2026-12-27. Drafts: `02-files.md` (list A) and `03-commands-web.md` (list B) in this folder.
- Source: the two inventories, `research/inventory-orca-tools.md` (575 rows) and `research/inventory-rest.md` (682 rows), read at `3ab8ddd65`. A script kept outside the repository mapped every row's proposed fate (`case:`, `keep:`, `X: delete`, `block N`) to a draft case ID; the test-level changes it made are listed below. The plan refreshes this mapping just before deletion (spec, "Deleting old tests"), so tests added later are claimed too.
- Not inventoried: the 22 tests of `crates/orca-platform/src/shell/resolve.rs` (19) and `shell/command.rs` (3). CMD-U-004 proposes to keep the shell-resolution and cmd.exe quoting ones (#70, v0.5.23); the refreshed mapping must read them.

## Totals

| | Tests |
|---|---|
| Block-2 rows in the inventories | 646 |
| Claimed from block 4 (`git.rs` `a_status_told_to_stop_is_cancelled`, into FILE-U-003) | 1 |
| **Handled by block 2** | **647** |
| Deleted after the break-it check, redundant with an E or I case | 266 (list A 124, list B 142) |
| of which hang on a 待定 row (their fate follows the decision) | 19 |
| Deleted as implementation details (`X`) | 47 |
| Kept as unit subjects | 233 (list A 107, list B 126) |
| Set aside: run_script, until the owner places it | 93 |
| Handed to block 3 | 3 |
| Handed to block 10 | 1 |
| System-prompt wording, decision 5 in `decisions.md` | 4 |
| **Other blocks' tests in the same inventories, untouched** | **610** (block 0 16, block 3 243, block 4 59, block 5 50, block 6 39, block 7 33, block 8 30, block 9 59, block 10 35, block 11 3, block 12 3, block 13 1, block 14 22, no block 17) |

If every 待定 row stays a case, block 2 deletes 313 old tests and keeps 233. The pilot deleted 158 and kept 60, so this block keeps a larger share as unit tests; most of it is the background-command output store (CMD-U-002, 47), the call scheduler (FILE-U-007, 31) and apply_patch's parsing and matching (FILE-U-005, 22). The break-it check's quarter rule will show whether the block leans on them.

## List A, `02-files.md`

### E and I cases: old tests each one makes redundant

| ID | Old tests | Where |
|---|---|---|
| FILE-E-001 | 0 | none (new coverage) |
| FILE-E-002 | 1 | orca-tools `read_document.rs` 1 |
| FILE-E-003 | 6 | orca-tools `edit.rs` 2, orca-tools `write_file.rs` 4 |
| FILE-E-004 | 4 | orca-tools `edit.rs` 4 |
| FILE-E-005 | 2 | orca-tools `edit.rs` 1, orca-tools `write_file.rs` 1 |
| FILE-E-006 | 1 | orca-tools `edit.rs` 1 |
| FILE-E-007 | 1 | orca-tools `apply_patch.rs` 1 |
| FILE-E-008 | 2 | orca-tools `apply_patch.rs` 2 |
| FILE-E-009 | 3 | orca-tools `apply_patch.rs` 3 |
| FILE-E-010 | 0 | none (new coverage) |
| FILE-E-011 (待定) | 1 | orca-tools `apply_patch.rs` 1 |
| FILE-E-012 | 2 | orca-tools `read_file.rs` 2 |
| FILE-E-013 | 5 | orca-tools `file_admission.rs` 1, orca-tools `lib.rs` 2, orca-tools `read_file.rs` 1, root `runtime_contracts/tool_contract.rs` 1 |
| FILE-E-014 | 4 | orca-tools `file_admission.rs` 1, orca-tools `read_file.rs` 3 |
| FILE-E-015 | 4 | orca-tools `lib.rs` 3, orca-tools `read_file.rs` 1 |
| FILE-E-016 | 2 | orca-tools `lib.rs` 2 |
| FILE-E-017 | 3 | orca-tools `lib.rs` 3 |
| FILE-E-018 | 2 | orca-tools `glob.rs` 2 |
| FILE-E-019 | 3 | orca-tools `glob.rs` 2, orca-tools `lib.rs` 1 |
| FILE-E-020 | 7 | orca-tools `grep.rs` 6, root `runtime_contracts/tool_contract.rs` 1 |
| FILE-E-021 | 4 | orca-tools `grep.rs` 4 |
| FILE-E-022 | 3 | orca-tools `grep.rs` 3 |
| FILE-E-023 | 1 | orca-tools `grep.rs` 1 |
| FILE-E-024 | 2 | orca-tools `grep.rs` 2 |
| FILE-E-025 | 4 | orca-tools `bash.rs` 1, orca-tools `git.rs` 1, orca-tools `process.rs` 1, root `runtime_contracts/tool_contract.rs` 1 |
| FILE-E-026 | 0 | none (new coverage) |
| FILE-E-027 | 1 | orca-tools `lib.rs` 1 |

| ID | Old tests | Where |
|---|---|---|
| FILE-I-001 | 13 | orca-tools `lib.rs` 2, orca-tools `registry.rs` 5, orca-tools `registry_tests.rs` 4, runtime `tool_invocation.rs` 2 |
| FILE-I-002 | 3 | runtime `system_prompt.rs` 2, runtime `tool_invocation.rs` 1 |
| FILE-I-003 | 2 | orca-tools `registry_tests.rs` 2 |
| FILE-I-004 | 0 | none (new coverage) |
| FILE-I-005 | 0 | none (new coverage) |
| FILE-I-006 (待定) | 15 | core `event_schema.rs` 3, core `tool_types.rs` 1, orca-tools `edit.rs` 1, orca-tools `file_admission.rs` 2, orca-tools `write_file.rs` 1, runtime `lifecycle.rs` 2, runtime `tool_turn_tests.rs` 1, runtime tests `runtime_host.rs` 1, root `runtime_contracts/runtime_lifecycle_contract.rs` 2, root `runtime_contracts/tool_contract.rs` 1 |
| FILE-I-007 | 4 | runtime `controller_tests.rs` 1, runtime `runtime_readonly_tool_turn.rs` 1, runtime `tool_turn_tests.rs` 2 |
| FILE-I-008 | 4 | runtime `session.rs` 4 |
| FILE-I-009 (待定) | 0 | none (new coverage) |
| FILE-I-010 | 2 | orca-tools `lib.rs` 1, orca-tools `list_files.rs` 1 |
| FILE-I-011 (待定) | 0 | none (new coverage) |
| FILE-I-012 | 5 | orca-tools `grep.rs` 5 |
| FILE-I-013 | 4 | orca-tools `grep.rs` 4 |
| FILE-I-014 | 3 | orca-tools `grep.rs` 3 |
| FILE-I-015 | 1 | orca-tools `grep.rs` 1 |
| FILE-I-016 | 0 | none (new coverage) |

E and I total: 124.

### Unit subjects: old tests each one keeps

| ID | Old tests kept | Where |
|---|---|---|
| FILE-U-001 | 7 | orca-tools `lib.rs` 7 |
| FILE-U-002 | 5 | orca-tools `file_admission.rs` 3, orca-tools `read_file.rs` 2 |
| FILE-U-003 | 10 | orca-tools `git.rs` 1, orca-tools `grep.rs` 9 |
| FILE-U-004 | 17 | orca-tools `grep.rs` 6, runtime `workspace_git.rs` 11 |
| FILE-U-005 | 22 | orca-tools `apply_patch.rs` 17, orca-tools `edit.rs` 3, orca-tools `write_file.rs` 2 |
| FILE-U-006 | 15 | core `config/file.rs` 3, core `retained_output.rs` 6, core `tool_types.rs` 2, orca-tools `registry_tests.rs` 4 |
| FILE-U-007 | 31 | runtime `controller_tests.rs` 5, runtime `runtime_tool_call.rs` 6, runtime `runtime_tool_scheduler.rs` 8, runtime `tool_execution.rs` 1, runtime `tool_turn_tests.rs` 11 |

Unit total: 107.

## List B, `03-commands-web.md`

### E and I cases: old tests each one makes redundant

| ID | Old tests | Where |
|---|---|---|
| CMD-E-001 | 3 | runtime `runtime_normal_tool.rs` 1, runtime `terminal_service.rs` 1, root `runtime_contracts/tool_contract.rs` 1 |
| CMD-E-002 | 0 | none (new coverage) |
| CMD-E-003 | 2 | root `runtime_contracts/runtime_lifecycle_contract.rs` 2 |
| CMD-E-004 | 8 | runtime `runtime_normal_tool.rs` 1, runtime `task_view.rs` 1, runtime `terminal_service.rs` 2, root `runtime_contracts/runtime_lifecycle_contract.rs` 2, root `runtime_contracts/shell_session_contract.rs` 1, root `runtime_contracts/tool_contract.rs` 1 |
| CMD-E-005 | 5 | orca-tools `bash.rs` 2, runtime `runtime_normal_tool.rs` 1, runtime `terminal_service.rs` 1, root `runtime_contracts/runtime_lifecycle_contract.rs` 1 |
| CMD-E-006 | 1 | runtime `terminal_service.rs` 1 |
| CMD-E-007 | 4 | orca-tools `bash.rs` 1, orca-tools `process.rs` 3 |
| CMD-E-008 | 1 | orca-tools `bash.rs` 1 |
| CMD-E-009 | 0 | none (new coverage) |
| CMD-E-010 | 1 | runtime `task_output/persistence.rs` 1 |
| CMD-E-011 | 6 | orca-tools `bash.rs` 1, runtime `terminal_service.rs` 2, root `runtime_contracts/shell_session_contract.rs` 3 |
| CMD-E-012 | 1 | root `runtime_contracts/tool_contract.rs` 1 |
| CMD-E-013 | 9 | runtime `runtime_normal_tool.rs` 1, runtime `terminal_service.rs` 3, root `runtime_contracts/runtime_lifecycle_contract.rs` 3, root `runtime_contracts/shell_session_contract.rs` 2 |
| CMD-E-014 | 14 | runtime `controller_tests.rs` 4, runtime `terminal_service.rs` 10 |
| CMD-E-015 | 3 | runtime `tasks_tests.rs` 2, runtime `terminal_service.rs` 1 |
| CMD-E-016 | 1 | orca-tools `web_fetch.rs` 1 |
| CMD-E-017 | 1 | orca-tools `web_fetch.rs` 1 |
| CMD-E-018 | 4 | orca-tools `web_fetch.rs` 4 |
| CMD-E-019 | 0 | none (new coverage) |
| CMD-E-020 | 0 | none (new coverage) |
| CMD-E-021 | 3 | orca-tools `read_document.rs` 3 |
| CMD-E-022 | 4 | orca-tools `registry_tests.rs` 1, orca-tools `web_fetch.rs` 1, runtime `agent_common.rs` 2 |
| CMD-E-023 | 4 | orca-tools `registry_tests.rs` 4 |
| CMD-E-024 | 0 | none (new coverage) |

| ID | Old tests | Where |
|---|---|---|
| CMD-I-001 | 1 | runtime `runtime_normal_tool.rs` 1 |
| CMD-I-002 | 3 | runtime `runtime_normal_tool.rs` 3 |
| CMD-I-003 (待定) | 0 | none (new coverage) |
| CMD-I-004 (待定) | 3 | orca-tools `bash.rs` 1, runtime `tool_turn_tests.rs` 1, runtime tests `runtime_host.rs` 1 |
| CMD-I-005 | 0 | none (new coverage) |
| CMD-I-006 | 8 | runtime `terminal_service.rs` 5, runtime tests `task_output_store.rs` 2, root `runtime_contracts/shell_session_contract.rs` 1 |
| CMD-I-007 | 2 | runtime `runtime_normal_tool.rs` 1, runtime `terminal_service.rs` 1 |
| CMD-I-008 | 6 | runtime `controller_tests.rs` 1, runtime `runtime_normal_tool.rs` 2, root `runtime_contracts/runtime_lifecycle_contract.rs` 3 |
| CMD-I-009 | 1 | runtime `terminal_service.rs` 1 |
| CMD-I-010 | 3 | orca-tools `external_source.rs` 3 |
| CMD-I-011 (待定) | 0 | none (new coverage) |
| CMD-I-012 | 10 | orca-tools `deepseek_web.rs` 3, orca-tools `web_fetch.rs` 7 |
| CMD-I-013 | 7 | orca-tools `registry_tests.rs` 1, orca-tools `web_search.rs` 5, runtime `runtime_normal_tool.rs` 1 |
| CMD-I-014 | 6 | orca-tools `schema.rs` 1, orca-tools `web_search.rs` 5 |
| CMD-I-015 | 12 | orca-tools `deepseek_web.rs` 7, orca-tools `read_document.rs` 4, orca-tools `registry_tests.rs` 1 |
| CMD-I-016 | 3 | orca-tools `read_document.rs` 3 |
| CMD-I-017 | 2 | orca-tools `registry_tests.rs` 1, orca-tools `spill.rs` 1 |

E and I total: 142.

### Unit subjects: old tests each one keeps

| ID | Old tests kept | Where |
|---|---|---|
| CMD-U-001 | 3 | core `config/file.rs` 1, runtime `runtime_tool_call.rs` 1, root `runtime_contracts/runtime_lifecycle_contract.rs` 1 |
| CMD-U-002 | 47 | runtime `task_output.rs` 5, runtime `task_output/owner_tests.rs` 6, runtime `task_output/persistence.rs` 14, runtime `task_owner.rs` 1, runtime `task_view.rs` 1, runtime `tasks_tests.rs` 1, runtime `terminal_service.rs` 7, runtime `tool_router.rs` 3, runtime tests `runtime_contracts/task_registry_owner.rs` 2, runtime tests `task_output_store.rs` 7 |
| CMD-U-003 | 18 | runtime `controller_tests.rs` 8, runtime `runtime_actor/thread_actor_shell_tasks.rs` 1, runtime `terminal_service.rs` 9 |
| CMD-U-004 | 8 | orca-tools `bash.rs` 2, orca-tools `process.rs` 3, runtime `shell_session.rs` 3 |
| CMD-U-005 | 13 | orca-tools `web_fetch.rs` 13 |
| CMD-U-006 | 21 | orca-tools `deepseek_web.rs` 6, orca-tools `web_search.rs` 15 |
| CMD-U-007 | 15 | orca-tools `ocr_disk_cache.rs` 8, orca-tools `read_document.rs` 7 |
| CMD-U-008 | 1 | orca-tools `registry_tests.rs` 1 |

Unit total: 126.

## Not mapped to a case

- **run_script (93)**: core `config/file.rs` 1, orca-tools `registry_tests.rs` 1, runtime `script/calls.rs` 25, runtime `script/engine.rs` 4, runtime `script/mod.rs` 7, runtime `tool_invocation.rs` 1, runtime `tool_turn_tests.rs` 5, root `workflow_contracts/script_engine_contract.rs` 49. Left out of both lists; decision in `decisions.md` section 3.
- **Handed to block 3 (3)**, all apply_patch tests about links or a target that changes while the patch waits for approval:
  - orca-tools `apply_patch.rs` `deleting_or_moving_a_link_leaves_its_target_intact`
  - orca-tools `apply_patch.rs` `patch_refuses_replaced_or_edited_targets`
  - orca-tools `apply_patch.rs` `patch_refuses_a_file_whose_permissions_changed_after_preparation`
- **Handed to block 10 (1)**: the model's bash has no environment argument, so a shell session's environment overrides are reachable only through the app-server's command API:
  - root `runtime_contracts/shell_session_contract.rs` `shell_session_applies_environment_overrides_and_unsets`
- **System-prompt wording (4)**, deleted or kept as a snapshot by decision 5:
  - runtime `system_prompt.rs` `prompt_recommends_glob_without_repeating_the_tool_catalog`
  - runtime `system_prompt.rs` `prompt_names_bash_as_the_single_command_entry_point`
  - runtime `system_prompt.rs` `prompt_explains_when_a_background_command_is_reported`
  - runtime `system_prompt.rs` `prompt_requires_fresh_days_for_recent_web_searches`
- **Implementation details, deleted (`X`, 47)**: core `tool_types.rs` 5, orca-tools `apply_patch.rs` 1, orca-tools `bash.rs` 2, orca-tools `deepseek_web.rs` 1, orca-tools `edit.rs` 3, orca-tools `lib.rs` 1, orca-tools `process.rs` 1, orca-tools `web_search.rs` 1, runtime `controller_tests.rs` 2, runtime `runtime_tool_call.rs` 2, runtime `runtime_tool_scheduler.rs` 3, runtime `shell_session.rs` 2, runtime `task_view.rs` 1, runtime `tasks_tests.rs` 5, runtime `terminal_service.rs` 2, runtime `tool_router.rs` 1, runtime `tool_turn_tests.rs` 3, runtime `workspace_git.rs` 1, runtime tests `task_output_store.rs` 6, root `runtime_contracts/runtime_lifecycle_contract.rs` 3, root `runtime_contracts/shell_session_contract.rs` 1. Caveats:
  - the three child-process helpers (`bash.rs` `escaped_stream_pipe_holder_helper`, `process.rs` `escaped_pipe_holder_helper`, `bash.rs` `host_bash_fixture_does_not_inherit_open_stdin`) go only with the tests that spawn them, some of which are block 4's;
  - `runtime tasks_tests.rs` `a_workspace_lifetime_survives_a_refresh_from_disk` guards history T1's v0.5.1 bug: delete it only if the break-it check shows CMD-E-015 catches that bug (decision 10);
  - `runtime shell_session.rs` `native_pty_capabilities_match_supported_hosts` is named in `.github/workflows/windows-ci.yml` and `release.yml`; both change in the same commit.

## Test-level changes to the inventories' fates

- `grep.rs` `grep_skips_an_oversized_ignore_file`: keep → FILE-I-015, which asserts exactly that.
- `terminal_service.rs` `execution_deadline_terminates_the_process_tree_and_reports_timed_out`: the timeout case → CMD-E-006 (the process tree).
- `terminal_service.rs` `a_command_that_ended_before_its_deadline_is_not_timed_out_when_read_after_it`: the timeout case → CMD-I-009 (v0.5.9).
- `git.rs` `a_status_told_to_stop_is_cancelled`: block 4 → FILE-U-003 (v0.5.32).
- `case` → unit subject, because no E or I case asserts it: the macOS spelling of the workspace (FILE-U-001, 1), apply_patch's memory and matching budgets (FILE-U-005, 3), a partial OCR recognition not kept (CMD-U-007, 1), notice order among other notices, a notice deferred past the final answer and a command the user stopped (CMD-U-003, 6), parallel web fetch batches (FILE-U-007, 7; they can become cases once web_fetch reaches a local page server), output dropped past 32 MiB (CMD-U-002, 1).
- `read_document.rs` `in_workspace_links_still_read` (in-workspace links still read for read_file, read_document and grep): its inventory behaviour pointed at read_document → FILE-E-002, which names all three tools.

## Overlap with tests the inventories gave to blocks 3 and 4

If the owner keeps the boundary rows in block 2 (decision 2), these 11 tests are redundant with block 2's cases and are deleted with block 2 after the break-it check; otherwise they stay for their blocks. They are not counted in the totals above.

- FILE-E-002 (block 3): `lib.rs` `an_outward_link_in_a_parent_is_refused`, `glob.rs` `glob_skips_entries_whose_real_location_is_outside`, `list_files.rs` `list_files_skips_entries_whose_real_location_is_outside`, `grep.rs` `a_path_outside_the_workspace_is_refused`, `grep.rs` `a_symlink_leading_out_of_the_workspace_is_refused`.
- CMD-E-002 (block 3): `runtime_normal_tool.rs` `rejects_absolute_workdir_outside_base_workspace`.
- CMD-E-008 (block 3): `bash.rs` `shell_children_do_not_inherit_orca_credentials`, runtime tests `runtime_contracts/shell_session_credentials.rs` `shell_sessions_do_not_inherit_orca_credentials`.
- CMD-E-023 (block 3): `spill.rs` `spill_preview_uses_the_redacted_result`, `registry_tests.rs` `spill_saves_the_history_redacted_result`.
- CMD-E-019 (block 4): `web_search.rs` `web_search_cancellation_preempts_http_timeout`.

Related but not redundant, so they stay with their blocks: `process.rs` `deadlines_and_cancellation_stop_descendants_after_the_leader_exits` (helper processes, not the model's bash), `registry_tests.rs` `a_symlink_in_the_spill_dir_is_refused` (a link, which CMD-E-024 does not use), `tool_turn_tests.rs` `fetches_in_a_parallel_batch_are_marked_like_fetches_run_one_by_one` (parallel batches).

## What deleting touches outside the test files

- `.config/nextest.toml` line 44 names nine orca-tools bash tests. Five map to block-2 cases: `streaming_reports_output_chunks_and_final_result` (CMD-I-004), `streaming_large_unterminated_output_is_bounded_before_result_truncation` (FILE-E-025), `bash_commands_receive_eof_on_stdin_instead_of_inheriting_terminal` (CMD-E-011), `streaming_respects_shell_timeout_and_returns_partial_output` and `noisy_streaming_timeout_does_not_deadlock_reader_shutdown` (CMD-E-005). The other four are block 4's cancel tests, so the filter shrinks and the override stays until block 4.
- The override for `terminal_service::tests::execution_deadline_terminates_the_process_tree_and_reports_timed_out` goes with that test (CMD-E-006); the one for `task_output::tests::persistent_store_keeps_output_before_memory_eviction_and_after_reopen` stays (CMD-U-002).
- `scripts/test-validate-windows-platform-boundaries.mjs` slices `terminal_service.rs` between `fn stop_task_terminates_the_owned_process()` (CMD-E-013) and `fn background_command_settles_without_poll()` (CMD-E-014). Deleting either breaks the validator's self-test, so it changes in the same commit.
- `.github/workflows/windows-ci.yml` names four orca-tools tests: two stay in FILE-U-001 (`windows_resolver_accepts_normal_and_verbatim_paths_with_mixed_separators`, `windows_unc_paths_use_the_workspace_spelling`), two are block 3's.
- The inventories list 26 + 16 old tests that return early on some hosts. The kept ones are unchanged by this block; the new tests never return early.
