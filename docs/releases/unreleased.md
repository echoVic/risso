# Unreleased

## Fixes

- `web_fetch` now says why a request got no response, such as a refused connection or a timeout. Before, it said only `error sending request for url`.
- On Windows, `bash` could report `running` and `eof: false` when a pipe command filled exactly one page and exited within `yield_time_ms`. Risso now waits for the command to exit, produce more output, or reach the end of the wait.
- On Windows, lines the model sends to an interactive command with `task_send_input` now end with Enter, even when CR and LF arrive in separate calls.
- A pipe command the model started with `bash` could hang until its deadline while reading stdin. It now receives EOF immediately. Previously `task_send_input` could send input to that program. Risso now refuses the write and tells the model to use `terminal: "pty"` for interactive input.
- On Unix, a PTY command waiting for input used to keep waiting after `task_send_input` sent `eof: true`. It now receives EOF, and Risso refuses further input.
- When a command hit its deadline while `bash` was waiting, the model saw `terminal_observed` as the return reason. It now sees `deadline_exceeded` alongside `timed_out`.

## Compatibility

- The harness contract documents the numeric bounds, and the harness contract and JSONL page document `tool.output.delta`.
