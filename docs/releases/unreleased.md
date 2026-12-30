# Unreleased

## Changes

- **`glob` skips what `grep` skips.** It no longer lists `.git` or files your ignore rules exclude, and it lists hidden files and folders only when the pattern names them, such as `.github/**` or `**/.env`, or a `!` rule re-includes them. On Windows, files and folders with the hidden attribute count as hidden too; a `!` rule re-includes them. Before, a pattern such as `**/*` listed Git's objects and ignored build output, which filled the output limit before the files you were looking for. `*` still matches across folders.

## Fixes

- Before, `--verifier` could report a verifier that passed as `verifier timed out` on a busy machine: Risso gave its output only 20 ms to end after the verifier exited. It now waits up to 2 seconds, within the verifier's timeout. A verifier that leaves a process holding its output longer than that still counts as timed out, and such a process can no longer keep Risso waiting past the verifier's timeout by writing without pause.
- Tool argument validation now checks `null` and lists of allowed types. Before, a value of the wrong type, such as `head_limit: "abc"` in `glob`, could pass validation and fail inside the tool.
- Before, `read_file` refused `offset: null`, `limit: null` and `unit: null`, and `glob` refused `mode: null` alongside a pattern. Built-in tools now treat an optional top-level argument set to `null` as omitted unless its schema gives `null` a meaning.
- A `list_files` call with only a `path`, as older prompts made it, failed schema validation; it lists the folder again.
- Before, the TUI could show `git_status` as failed when you pressed Esc. It now shows the call as interrupted. Risso tells the model the call was cancelled, including when you stop a call in `exec` just as Git exits.
- Before, a long `git_status` result could exceed `[tools] output_truncation` (2,036 bytes under a 2,000-byte limit) and report the wrong number of omitted bytes (4,632 when 4,675 were missing). In `suggest` and `auto-edit`, the model got no count at all. When the limit can hold the notice, it now reports the exact number of bytes omitted from Git's output, even for file names with invalid UTF-8. Both ends fit within the display limit with whole characters. Smaller limits return only the start of the output without a count.
- `read_file` and `read_document` now report a missing file with the standard not-found reason. Before, they described the path as changed while it was being opened.
- Given an absolute path inside the workspace, `grep` now reports paths relative to the workspace, as it does for relative paths. Before, it reported absolute paths.
- The `grep` tool's description told the model that `head_limit: 0` returns every match. It returns the default page of 250, and any value is capped at 1000; the description now says so.
- The `task_read_output` description used to say reads never move a shared cursor. It now explains that omitting the cursor resumes at the command's own read position, advanced by `bash`, `task_send_input` and reads without a cursor. An explicit cursor moves nothing. Cursors count bytes for commands and characters for other tasks, which start at 0 when the cursor is omitted.
- A command's end notice now identifies it as `Terminal task <id>`. End notices and `task_wait` results show the task id without the internal session id.
- `web_fetch` now says why a request got no response, such as a refused connection or a timeout. Before, it said only `error sending request for url`.
- On Windows, `bash` could report `running` and `eof: false` when a pipe command filled exactly one page and exited within `yield_time_ms`. Risso now waits for the command to exit, produce more output, or reach the end of the wait.
- On Windows, lines the model sends to an interactive command with `task_send_input` now end with Enter, even when CR and LF arrive in separate calls.
- A pipe command the model started with `bash` could hang until its deadline while reading stdin. It now receives EOF immediately. Previously `task_send_input` could send input to that program. Risso now refuses the write and tells the model to use `terminal: "pty"` for interactive input.
- On Unix, a PTY command waiting for input used to keep waiting after `task_send_input` sent `eof: true`. It now receives the terminal's end-of-input character, so a program reading lines (the terminal's normal mode) sees EOF; a program that put the terminal in raw mode receives a Ctrl+D byte and has to treat it as end of input itself. Risso refuses further input after `eof`.
- When a command hit its deadline while `bash` was waiting, the model saw `terminal_observed` as the return reason. It now sees `deadline_exceeded` alongside `timed_out`.

## Compatibility

- Risso now checks type lists and `null` branches before calling MCP and external tools. It rejects values of the wrong type, such as `"10"` for a nullable integer. A `oneOf` with a `null` branch now accepts values matching the other branch. Even when the validator does not recognize a type name, it still checks the declared structure of objects and arrays, including `required`, `additionalProperties` and `items`.
- A `glob` that relied on finding hidden or ignored files now returns fewer paths: name the hidden part in the pattern, or read an ignored file by its path.
- The updated definitions of `task_read_output`, `glob`, `grep` and, in sessions that enable it, `apply_patch` change the cached request prefix once per session after upgrading.
- Pipe commands the model starts now have closed stdin. A background command kept alive by reading stdin (for example, `read` or `cat`) exits immediately. Use `sleep` to keep a command running or a PTY for input (`terminal: "pty"` in `bash`).
- The harness contract documents the numeric bounds. The harness contract and the JSONL page now document `id` and `raw_arguments` on `tool.call.requested`. They also list the promised fields of `tool.call.completed`, namely `id`, `name`, `status` (completed, failed, denied or cancelled), `output`, `truncated`, `error`, `exit_code` and `diff`. They document `tool.output.delta`, which carries a running command's output. Other fields and status values, such as `kind` or `running`, are internal and may change.
