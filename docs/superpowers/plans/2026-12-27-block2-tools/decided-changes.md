# Block 2: decided changes outside the case lists

- Date: 2026-12-27. The owner approved both case lists and every recommended answer in `decisions.md` sections 1 to 4. The lists beside this file (`02-files.md`, `03-commands-web.md`) already carry the answers. This file lists what has to change elsewhere, for the implementer.
- File locations are at `3ab8ddd65`, this worktree's base. Re-check them before editing.
- Each entry gives the decision, the change, the files, the plan task (`2026-12-27-block2-tools.md`), and whether it is a product change that needs its own commit and a release note.
- Release notes go in `docs/releases/unreleased.md`, which has only `## Fixes` today. Add `## Changes` and `## Compatibility` when their first line lands.
- **Order**: every tool-description change below (entries 1, 3, 4) lands before Task A7 writes the FILE-I-001 snapshot. A description change after A7 updates the snapshot in the same commit.
- **Shared release-note line**: the description changes in entries 1, 3 and 4 change the cached request prefix once per session after upgrading (v0.5.26 and v0.5.28 noted the same). Add one Compatibility line when the first of them lands and extend it with the next: "The changed `grep` and `glob` descriptions, and `apply_patch`'s where it is turned on, change the cached request prefix once for every session after upgrading."

## Summary

| # | Decision | Task | Product code | Own commit | Release note |
|---|---|---|---|---|---|
| 1 | FILE-E-011: document apply_patch's two limits | A3 | description text only | yes | shared Compatibility line |
| 2 | FILE-I-006: promise id, error, exit_code, diff, cancelled | A7 | no | doc commit | Compatibility |
| 3 | FILE-I-009: glob skips `.git`, ignored and unnamed hidden entries | A5 | **yes, behaviour** | yes, before the test | Changes + Compatibility |
| 4 | FILE-I-011: fix grep's head_limit description | A5 | description text only | yes | Fixes + shared line |
| 5 | CMD-I-003: out-of-range numbers are clamped | B4 | no | doc commit | no |
| 6 | CMD-I-004: promise `tool.output.delta` | B4 | no | doc commit | joins entry 2's line |
| 7 | CMD-I-011: web_fetch's 100,000 bytes | B5 | rename and comment, no behaviour | yes | no |
| 8 | Section 2: `shell_timeout_secs` comments | B3 | comments only | yes | no |
| 9 | Decision 1 and section 3: block split, run_script's own list | B9, B8 | no | doc commit | no |
| 10 | Decision 2: rows shared with other blocks stay here | A9, B8, B9 | no | (deletion commits) | no |
| 11 | Decision 3: test-only service origins | B2 | test builds only | yes | no |
| 12 | Decision 4: notice before "finished" | B4 | only if G5 finds a gap | yes, if made | Fixes, if made and visible |
| 13 | Decision 5: snapshot, system-prompt tests | A7, A9, B8 | no | no | no |
| 14 | Decision 6: update_plan, ask_user_question | A9, B8, B9 | no | no | no |
| 15 | Decision 7: K-1 to K-3 before every release | B9 | no | doc commit | no |
| 16 | Decision 9: external-content split | B5, B8, B9 | no | no | no |
| 17 | Decision 10: the v0.5.1 workspace-lifetime test | B7, B8 | no | no | no |

Decision 8 (`RISSO_SHELL`) needs nothing outside the lists: CMD-U-004 keeps the cmd.exe quoting test, and nothing new is documented. FILE-E-006 (section 2: already promised by v0.2.24) needs nothing.

## 1. FILE-E-011: apply_patch's limits (A3)

- **Decision**: (a). Write the two limits into the tool description and the site docs; the case asserts today's behaviour (`crates/orca-tools/src/apply_patch.rs:22-23`: 1 MiB of input, 100 operations, nothing written when either is exceeded).
- **Change**:
  - `crates/orca-tools/src/registry.rs:1010` (apply_patch description): after the first sentence add "A patch may hold at most 100 operations and 1 MiB."
  - `site/src/docs/md/en/agent-loop.mdx:208`: after "Risso checks every path and hunk before writing." add "A patch can hold at most 100 operations and 1 MiB; a larger one is refused before anything is written."
  - `site/src/docs/md/zh/agent-loop.mdx:200`: after "Risso 会在写入前检查所有路径和修改块。" add "一个补丁最多 100 个操作、1 MiB，超出的补丁在写入前就被拒绝。"
- **Old tests**: the one apply_patch.rs test that hangs on this row is replaced by FILE-E-011 (A9).
- **Product change**: description text only, no behaviour change. Own commit (for example `docs(tools): say apply_patch's limits`), separate from the test commit. Release note: the shared Compatibility line.

## 2. FILE-I-006: the fields of `tool.call.completed` (A7)

- **Decision**: (b). Promise `id` (the same as the call's `tool.call.requested`), `error`, `exit_code`, `diff` and the `cancelled` status. Everything else is internal and may change.
- **Change**:
  - `docs/harness-contract.md:578-579`, replace the two bullets with:

    ```markdown
    - `tool.call.requested` — emitted before execution, contains `id`, `name`, `action`, `target`
    - `tool.call.completed` — emitted after execution, contains `id` (the same as the call's `tool.call.requested`), `name`, `status` (completed/failed/denied/cancelled), `output`, `truncated`, `error` (why a failed, denied or cancelled call ended; null when the call completed), `exit_code` (for `bash`, the command's exit code once it has ended), and `diff` when the call changed a file (a unified diff of the change; a large change's diff is shortened, or replaced by a note when the file is too large to compare). Other fields and status values are internal and may change.
    ```

  - `site/src/docs/md/en/jsonl-output.mdx`: in "Requested-tool metadata" (:50-58) add `id` to the first sentence, and add a section after it, "## Completed-tool fields", with the field list and the internal-fields sentence above. Mirror both in `site/src/docs/md/zh/jsonl-output.mdx` ("工具请求元数据", :39).
- **Why no numbers for `diff`**: the 256 KiB cut and the 4 MiB omission (`crates/orca-tools/src/file_admission.rs:18-19`) stay internal, like the other details the decision leaves out. Their two tests stay as unit tests: FILE-U-006 now names them.
- **Facts behind the wording**: every completed result carries `exit_code` 0, whatever the tool (`crates/orca-core/src/tool_types.rs:1111-1124`), so the contract promises `exit_code` for `bash` only. Failed, denied and cancelled results carry `error`; completed ones do not.
- **Old tests** (15 hang on this row; A9 decides each in `disposition-a.md`): those asserting `id`, `error`, `exit_code`, `diff` or `cancelled` are replaced by FILE-I-006. `file_admission.rs` `file_change_preview_omits_oversized_inputs` and `file_change_preview_bounds_rendered_unified_diff` stay under FILE-U-006. The rest pin internal fields (the `kind` values, `terminal_source`, `file_effects`, the command task snapshot, the extra `task.status.updated` on truncation). Delete them as implementation details, unless the refreshed mapping finds one guarding a bug in `research/history.md`; then keep it under FILE-U-006 and say why.
- **Product change**: none. Doc commit. Release note, under Compatibility, because integrators learn what they may rely on (entry 6 joins it): "The harness contract and the JSONL page now list what `tool.call.completed` promises: `id`, `name`, `status` (completed, failed, denied or cancelled), `output`, `truncated`, `error`, `exit_code` and `diff`. They also document `tool.output.delta`, which carries a running command's output. Other fields and status values, such as `kind` or `running`, are internal and may change."
- Aside: TURN-I-003 (block 0) already asserts `raw_arguments` on `tool.call.requested`, and neither page lists it. Adding it to the requested bullet is a one-word fix.

## 3. FILE-I-009: glob skips what grep skips (A5)

- **Decision**: (b). glob always skips `.git` and applies the ignore rules. It lists hidden entries only when the pattern names them. `*` keeps matching across `/`, and the description says so. This is a product change: own commit in block 2's PR, with a release note.
- **Product change**, `crates/orca-tools/src/glob.rs`:
  - Pattern mode (`match_tree` :266-281, `walk_listing` :292-330): never list or enter `.git`. Reuse grep's `is_git_directory` (`crates/orca-tools/src/grep.rs:289-295`, which ignores case on Windows).
  - Pattern mode: build the ignore rules as grep does (`grep.rs:195-202`: `IgnoreReads`, the global excludes file, `WorkspaceIgnores`, the 1 MiB cap). Skip ignored entries, and do not enter ignored directories.
  - Pattern mode: skip a hidden entry (a name starting with `.`) unless the pattern names it, that is, the pattern has a part that starts with a literal `.` and matches the name (`.github/**`, `**/.env`, `.*`). `**/*` and `*.rs` list no hidden entry.
  - Fuzzy mode (`execute_fuzzy` :145): it already skips hidden entries; skip ignored entries too. The decision applies to the tool, and fuzzy results drown in ignored build output the same way.
  - An explicit `path`: treat it as grep treats its search root. A `path` inside `.git` returns `(no matches)`, as grep does for an explicit `.git` file (FILE-E-024).
  - `list_files` (`list_files.rs`, FILE-I-010) is unchanged: it still lists every name in one folder. `run_script`'s `tools.glob` gets the new behaviour, since it calls the same tool.
  - The FILE-I-009 test fails on today's code, so this is the plan's found-bug flow: product commit first (for example `fix(tools): glob skips .git, ignored files and unnamed hidden files, as grep does`), then the test commit.
- **Description**, `crates/orca-tools/src/registry.rs:822`: "Find files and directories by glob pattern or fuzzy path query. Use this for project file discovery. `*` also matches `/`. Skips `.git` and ignored files, and lists hidden files only when the pattern names them, such as `.github/**`."
- **Contract**, `docs/harness-contract.md`:
  - :508 (the glob row): append "; skips `.git` and ignored entries as `grep` does, lists hidden entries only when the pattern names them, and `*` also matches `/`".
  - :529: replace "`.git` is always skipped. Recursive searches skip hidden entries unless an ignore rule explicitly includes them." with "`grep` and `glob` always skip `.git` and apply these ignore rules. Recursive `grep` searches skip hidden entries unless an ignore rule explicitly includes them; `glob` lists a hidden entry only when its pattern names it with a part that starts with `.`, such as `.github/**` or `**/.env`."
  - :598: append "In a glob pattern `*` also matches `/`, so `*.rs` finds Rust files in subfolders too."
- **Site**: `site/src/docs/md/en/configuration.mdx:327`, the same replacement as the contract's :529. `site/src/docs/md/zh/configuration.mdx:270`: replace "`grep` 始终跳过 `.git`。递归搜索默认跳过隐藏文件，可以用 `!.env` 这类忽略规则显式纳入。" with "`grep` 和 `glob` 始终跳过 `.git`，并遵守下面的忽略规则。递归的 `grep` 默认跳过隐藏文件，可以用 `!.env` 这类忽略规则显式纳入；`glob` 只在模式里有一段以 `.` 开头、点名了隐藏文件时才列出它，比如 `.github/**` 或 `**/.env`。"
- **Release note**:
  - Under `## Changes`: "- **`glob` skips what `grep` skips.** It no longer lists `.git` or files your ignore rules exclude, and it lists hidden files and folders only when the pattern names them, such as `.github/**` or `**/.env`. Before, a pattern such as `**/*` listed Git's objects and ignored build output, which filled the output limit before the files you were looking for. `*` still matches across folders."
  - Under `## Compatibility`: "- A `glob` that relied on finding hidden or ignored files now returns fewer paths: name the hidden part in the pattern, or read an ignored file by its path." Then the shared line.
- **Open detail**: grep lists a hidden entry that an ignore rule re-includes (`!.env`); the decision names only the pattern for glob. Default: implement the decision as written (pattern only). If A5's review wants the two tools to agree on `!` rules too, ask the owner first.

## 4. FILE-I-011: grep's `head_limit` description (A5)

- **Decision**: (a). Fix the description; the behaviour stays (`grep.rs:28-29`, `:797-802`: 0 and no value mean 250, any value is capped at 1000).
- **Change**: `crates/orca-tools/src/registry.rs:901` becomes "Maximum number of matches to return. Defaults to 250, at most 1000; 0 means the default." glob's `head_limit` (:850, "Use 0 for unlimited") is right and stays.
- **Old tests**: `grep.rs` `grep_zero_head_limit_uses_default_page` and `grep_head_limit_is_clamped_to_safety_ceiling` leave FILE-U-003 (the list no longer names head_limit there) and are replaced by FILE-I-011; A9 deletes them after break-it. FILE-U-003 keeps 8 tests (`mapping-summary.md` still says 10).
- **Product change**: description text only. Own commit (for example `fix(tools): grep's head_limit description says what 0 and the ceiling do`). Release note under Fixes: "- The `grep` tool's description told the model that `head_limit: 0` returns every match. It returns the default page of 250, and any value is capped at 1000; the description now says so." Plus the shared Compatibility line.

## 5. CMD-I-003: numbers outside a tool's range (B4)

- **Decision**: (a). Keep clamping, and say so in the contract.
- **Change**: `docs/harness-contract.md:535`, after "...and `oneOf` / `anyOf` composition." add: "Numeric bounds (`minimum`, `maximum`) are not part of this check; the tools apply them. In the file, command, task and web tools, a number above its documented maximum counts as that maximum and an `offset` of 0 counts as 1, so the call still runs. `bash` refuses `timeout_ms: 0`."
- **Why narrower than the decision's wording** ("out-of-range numbers use the nearest bound"): that sentence would be false in two places today. `limit: 0` in read_file and read_document returns no lines instead of one (`crates/orca-tools/src/read_file.rs:244-246`). A negative number for an unsigned argument fails argument parsing. `timeout_ms: 0` is refused (`crates/orca-runtime/src/runtime_normal_tool.rs:212-215`, CMD-I-002). The sentence above names only what holds and what CMD-I-002 and CMD-I-003 test.
- **Check before committing**: every numeric argument of those tools against the sentence. read_file and read_document `offset`, `limit`; glob and grep `head_limit`, `offset`; bash `yield_time_ms`, `timeout_ms`, `max_output_tokens`; task_read_output `cursor`, `max_output_tokens`; task_send_input `yield_time_ms`, `max_output_tokens`; task_wait `wait_ms`, `max_output_tokens`; web_search `count`, `fresh_days`. Report an exception instead of widening the sentence.
- **Product change**: none. Doc commit, no release note.

## 6. CMD-I-004: `tool.output.delta` (B4)

- **Decision**: (a). Put it in the contract's event list and the JSONL docs.
- **Change**:
  - `docs/harness-contract.md:202-221` (Event Types): add `` - `tool.output.delta` `` after `tool.call.requested`.
  - `docs/harness-contract.md:577-579` (Tool events): add "`tool.output.delta` — emitted while a tool produces output, such as a running `bash` command; contains `id` (the call's id) and `chunk` (the next piece of output). A call's chunks, joined in order, are the output it produced during the call, and they all come before its `tool.call.completed`. Text output prints each chunk as it arrives."
  - `site/src/docs/md/en/jsonl-output.mdx` and `zh/jsonl-output.mdx`: the same paragraph, next to entry 2's section.
- **Facts**: the handler is set per call (`crates/orca-runtime/src/tool_router.rs:659-663`), so a command that outlives its call streams nothing after `tool.call.completed`. Text mode writes the chunk as is (`crates/orca-core/src/event_sink.rs:211-215`).
- **Old tests**: CMD-I-004 replaces three (bash.rs `streaming_reports_output_chunks_and_final_result`, one in `tool_turn_tests.rs`, one in runtime tests `runtime_host.rs`). `.config/nextest.toml:44` drops the bash test from its filter in the same commit as the deletion (B8).
- **Product change**: none. Doc commit. Release note: joins entry 2's Compatibility line.

## 7. CMD-I-011: web_fetch's 100,000 bytes (B5)

- **Decision**: (a). Document it as "at most 100,000 bytes, and never more than the output limit".
- **Change**:
  - `site/src/docs/md/en/configuration.mdx`, "Web search and fetch" (:296), after the `web_fetch` paragraph and its list (:304-308): "`web_fetch` returns at most 100,000 bytes of a page's text, and never more than the tool output limit (`[tools] output_truncation`, 8 KiB by default); a longer page keeps its beginning and end. In a run that records history, a result over 12,500 tokens is saved in full instead, as the [context window](#context-window) page describes." Mirror it in `site/src/docs/md/zh/configuration.mdx`, after the `web_fetch` paragraph at :247 and its list.
  - `crates/orca-tools/src/web_fetch.rs:33-35` and `:123`: rename `MAX_OUTPUT_CHARS` to `MAX_OUTPUT_BYTES`, and make the comment say "at most 100,000 bytes of page text; the output limit can make it less". No behaviour change.
  - `docs/releases/v0.5.18.md:10,18` say "100,000 characters". Leave that note as it was released.
- **Product change**: a rename with no behaviour change. Own commit (for example `refactor(tools): web_fetch's cap is bytes`), or together with the doc commit. No release note.

## 8. Section 2: `shell_timeout_secs` comments (B3)

- **Decision**: the v0.5.18 release note is the promise (0, the default, is a ten-minute hard cap; an explicit value is clamped to one hour); only the code comments contradict it.
- **Change**: `crates/orca-core/src/config/mod.rs:302-306` ("`0` means no administrator cap") and `:440-447` ("Commands have no default execution deadline") must describe the ten-minute cap that `effective_shell_timeout_secs` applies (`crates/orca-runtime/src/runtime_tool_call.rs:158-164`, `DEFAULT_SHELL_TIMEOUT_HARD_CAP_SECS`) and the one-hour clamp. Confirm both values in code first.
- **Product change**: comments only. Own commit (for example `docs(config): shell_timeout_secs = 0 is a ten-minute cap`). No release note.

## 9. Decision 1 and section 3: the split and run_script's own list (B9, B8)

- **Decision**: block 2 is two lists (02 files, 03 commands and web), and run_script gets its own list `04-code-mode.md`, written and flipped in a round of its own, outside block 2's two pull requests. Later blocks move down by two, not one.
- **Change**, `docs/superpowers/specs/2026-12-20-inverted-triangle-testing-design.md`:
  - The block table (:507-524). Rows 0 and 1 unchanged, then:

    ```markdown
    | 2 | Files (`FILE`) | reading, `glob`, `grep`, `git_status`, `edit`, `write_file`, `apply_patch`, the tool output limit, the tool definitions sent to the model |
    | 3 | Commands and web tools (`CMD`) | `bash` and the `task_*` tools, `web_fetch`, `web_search`, `read_document`, saved (spilled) results |
    | 4 | Scripts that call tools (code mode) | `run_script`: its own list `04-code-mode.md`, written and flipped in a round of its own after blocks 2 and 3; mostly unit subjects for the script engine, which the list explains |
    ```

    Then today's rows 3 to 15 as 5 to 17, unchanged except: row 5 (Permissions and safety) appends "the rules of the external-content markers (ids, source encoding, forged markers, parallel fetches)" (entry 16); row 8 (The TUI) appends "the plan panel (`update_plan`)"; row 12 (Protocols) appends "`ask_user_question` answers" (entry 14).
  - :528-530: "Block 14 was added" and "They stay until block 14" become block 16.
  - :532-534: append "Block 2 (tools) came to about 100 rows and was split the same way into blocks 2 and 3 (2026-12-27); `run_script` became block 4."
  - :562: "blocks 2 to 5" becomes "blocks 2 to 7".
  - :600: "belong to block 5" becomes "belong to block 7".
  - :639: after "(2026-12-27: the block numbers moved down by one when the pilot was split" add "and by two more when block 2 was split and `run_script` got a block of its own".
  - The plan's B9 line ("later blocks move down by one") is superseded: by two. B9's phrase "what the design should change before block 3" now means before block 5 (permissions and safety).
  - Dated records keep the numbers they were written with: `docs/testing/pilot-report.md`, `docs/testing/cases/*.break-it.md`, `mapping-summary.md`.
- **B8**: leave the 93 run_script tests (`mapping-summary.md`, "Not mapped to a case") untouched; they belong to `04-code-mode.md`'s round.
- **Product change**: none. Doc commit in B9 (`docs(testing): block 2 report and spec amendments`).

## 10. Decision 2: rows that touch other blocks stay (A9, B8, B9)

- **Decision**: (a). The rows stay in block 2, and blocks 5 and 6 cite their IDs when they flip. Both lists now carry a "和别的块共用的行" header bullet.
- **Change**: after break-it, delete the 11 old tests in `mapping-summary.md` ("Overlap with tests the inventories gave to blocks 3 and 4"):
  - A9, for FILE-E-002: `lib.rs` `an_outward_link_in_a_parent_is_refused`, `glob.rs` `glob_skips_entries_whose_real_location_is_outside`, `list_files.rs` `list_files_skips_entries_whose_real_location_is_outside`, `grep.rs` `a_path_outside_the_workspace_is_refused` and `a_symlink_leading_out_of_the_workspace_is_refused`.
  - B8, the other six: `runtime_normal_tool.rs` `rejects_absolute_workdir_outside_base_workspace` (CMD-E-002); `bash.rs` `shell_children_do_not_inherit_orca_credentials` and runtime tests `runtime_contracts/shell_session_credentials.rs` `shell_sessions_do_not_inherit_orca_credentials` (CMD-E-008); `spill.rs` `spill_preview_uses_the_redacted_result` and `registry_tests.rs` `spill_saves_the_history_redacted_result` (CMD-E-023); `web_search.rs` `web_search_cancellation_preempts_http_timeout` (CMD-E-019).
  - The three "related but not redundant" tests in the same section stay with their blocks.
  - B9's report lists the shared rows, so blocks 5 and 6 find them.
- **Product change**: none.

## 11. Decision 3: test-only service origins (B2)

- **Decision**: (a). Add them; the plan's Task B2 (G3, G4) is no longer conditional.
- **Change**: as `prerequisites.md` G3 and G4 describe. Under `#[cfg(feature = "test-utils")]`, origin overrides read from environment variables, accepting loopback origins only, for:
  - DeepSeek's search, fetch and OCR APIs (`crates/orca-tools/src/deepseek_web.rs:15-79`);
  - Brave (`crates/orca-tools/src/web_search.rs:347`) and Exa (`:59`, beside the in-process `answer_searches_at`, `:63-85`).
  - While the DeepSeek override is set, a loopback page host counts as public, so CMD-I-012's "no readable text" variant is reachable.
  - `TestEnv` points Brave and Exa at a local listener that answers 503 by default.
- **Product change**: product source compiled only in test builds. Own commit (`feat(tools): test-only service origins for the web tools`) with a code comment saying why. No release note. Run the http-client-boundary validator pair.

## 12. Decision 4: a command's end notice before "finished" (B4)

- **Decision**: (b), if G5 finds that today's order cannot be relied on.
- **Change**: B4 settles G5 first. Read where the supervisor in `crates/orca-runtime/src/terminal_service.rs` settles a command and queues its `TerminalCompletion` notice, and where the task registry marks the task finished.
  - If the notice is queued no later than task_list can show the task finished: no product change. CMD-E-014's test polls task_list (`prerequisites.md` G5, option 2).
  - Otherwise: the supervisor queues the notice first and marks the task finished after, so "task_list shows it finished" means "the notice is queued". CMD-U-003 already covers the notice races; add a unit test of the new order there.
- **Product change**: only in the second case. Own commit (for example `fix(runtime): queue a command's end notice before task_list shows it finished`). Release note under Fixes only if the old order had a visible effect, such as a model seeing a command finished in task_list and getting its notice a request late; say what was visible.

## 13. Decision 5: tool-definition snapshot; system-prompt wording tests (A7, A9, B8)

- **Decision**: (a). Snapshot the tool definitions (FILE-I-001); delete the four system-prompt wording tests; no system-prompt snapshot.
- **Change**:
  - A7 writes the FILE-I-001 snapshot after entries 1, 3 and 4.
  - Delete in `crates/orca-runtime/src/system_prompt.rs`: A9 deletes `prompt_recommends_glob_without_repeating_the_tool_catalog`. B8 deletes `prompt_names_bash_as_the_single_command_entry_point`, `prompt_explains_when_a_background_command_is_reported` and `prompt_requires_fresh_days_for_recent_web_searches`.
- **Product change**: none.

## 14. Decision 6: update_plan and ask_user_question (A9, B8, B9)

- **Decision**: ask_user_question belongs to the protocols block (12, the contract states its JSON-RPC answer format). update_plan belongs to the TUI block (8, people see the plan panel); its normalising of DeepSeek's boolean arguments stays a unit subject there.
- **Change**: A9 and B8 leave the 17 tests `decisions.md` section 4.6 names. The spec table names both tools (entry 9). `02-files.md`'s "不在这里" bullet now says where they went.
- **Product change**: none.

## 15. Decision 7: K-1 to K-3 before every release (B9)

- **Decision**: (a). Add the three scenarios to the pre-release checks; CMD-L-001 now points at them.
- **Change**: `docs/release-process.md`, the real-API block (:136-146). After the `real-api-*` lines add:

  ```sh
  eval_out="$(mktemp -d)"
  python3 scripts/eval/capability/run.py --provider deepseek --binary "$risso_bin" \
    --scenarios K-1-web-search,K-2-web-fetch,K-3-read-document-ocr --out "$eval_out"
  ```

  Then add a sentence: "These three scenarios show that the real DeepSeek still accepts Risso's search, fetch and OCR requests. Record their result with the others and delete `$eval_out` afterwards." The runner otherwise writes under `jobs/`, where attempt workspaces trip the Windows platform validator.
- **Before writing it**: check the flags (`scripts/eval/capability/run.py:252-277`; the standard profile runs one attempt), and that the runner exits non-zero when a scenario fails. If it does not, the sentence must say how to read the result.
- **Product change**: none. Doc commit. No release note.
- FILE-L-001 (`B-l2-three-files`) is not covered by the decision; see "Open items".

## 16. Decision 9: external content, block 2 and block 5 (B5, B8, B9)

- **Decision**: block 2 keeps the site docs' promises about web results (CMD-I-010, CMD-I-013). Block 5 (permissions and safety) gets the marker rules (random ids, source encoding, forged nested markers) and marking during parallel fetches.
- **Change**:
  - B5 asserts only what CMD-I-010 and CMD-I-013 say.
  - B8 deletes only the old tests those two rows replace (`mapping-summary.md`: three in `external_source.rs` for CMD-I-010). Tests of the marker rules stay for block 5, as does `tool_turn_tests.rs` `fetches_in_a_parallel_batch_are_marked_like_fetches_run_one_by_one`.
  - The spec table names the marker rules under block 5 (entry 9).
- **Product change**: none.

## 17. Decision 10: the v0.5.1 workspace-lifetime test (B7, B8)

- **Decision**: break-it tries history T1's second bug on purpose. If CMD-E-015 catches it, the old test goes; if not, it stays.
- **Change**: B7's breakages include it: re-reading the task file drops `lifetime: "workspace"`, so ending the conversation stopped the service (v0.5.1). If CMD-E-015 goes red, B8 deletes `crates/orca-runtime/src/tasks_tests.rs` `a_workspace_lifetime_survives_a_refresh_from_disk`. If not, B8 keeps it under CMD-U-002, which now says so.
- **Product change**: none.

## Open items the decisions did not settle

- **FILE-L-001**: `B-l2-three-files` is not run before releases either, and decision 7 adds only K-1 to K-3. The owner chooses: add it to entry 15's command, or drop FILE-L-001 (TURN-L-001's `real-api-e2e.mjs` already has a real model read and change files). The row is unchanged for now.
- **glob and `!` rules**: see entry 3, "Open detail".
- **CMD-I-003's sentence**: entry 5 writes a narrower sentence than the decision's wording, because `limit: 0` and negative numbers are not moved to the nearest bound. If the owner wants the general sentence, `limit: 0` must first read one line: a product change with a release note.

## Appendix: section 5 of `decisions.md` (no decision was asked)

`decisions.md` recommends one doc commit for each of these in block 2's pull requests. The owner's approval covered sections 1 to 4, so confirm these with the controller before starting. Suggested tasks:

- `docs/harness-contract.md:513` says bash "Executes via `sh -c`". It runs in the resolved host shell, which is PowerShell 7 on Windows when installed (README :65-70, `crates/orca-tools/src/registry.rs:922`). Task B3.
- The contract's tool table (:505-523) lacks `web_fetch`, `read_document`, `apply_patch`, `run_script` and the five `task_*` tools. Tasks A7 and B4.
- `[tools] output_truncation` (the 8 KiB output limit) is documented nowhere; FILE-E-027, CMD-E-012 and entry 7's site sentence rely on it. Task A6.
- Contract :529 and the site's mirrors do not say that `.gitignore`, `info/exclude` and global excludes apply only inside a Git repository, while `.ignore` and `.rgignore` apply everywhere (`crates/orca-tools/src/workspace_ignore.rs:132-166`). Task A5, in the same edit as entry 3.
- The site's agent-loop page describes a tool result object (`status: success | error | timeout`, stdout and stderr, artifacts, `duration_ms`), "a sandboxed subprocess with a timeout", "semantic code search" and "retrying file I/O with another handle". None of these match the product. Task A7 or B9.
