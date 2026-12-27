# Unreleased

## Fixes

- A shell command could appear completed or failed in task_list before its end notification was queued for the model. Risso now queues the notification first.

- A pipe command the model started with `bash` could hang until its deadline while reading stdin. It now receives EOF immediately. Previously `task_send_input` could send input to that program. Risso now refuses the write and tells the model to use `terminal: "pty"` for interactive input.
- On Unix, a PTY command waiting for input used to keep waiting after `task_send_input` sent `eof: true`. It now receives EOF, and Risso refuses further input.
- When a command hit its deadline while `bash` was waiting, the model saw `terminal_observed` as the return reason. It now sees `deadline_exceeded` alongside `timed_out`.
- When the model returns an empty reply, Risso asks once more as before; if that reply is empty too, the turn now stops with an error instead of retrying until five billed requests were sent.
- When DeepSeek answers with reasoning and tool calls, `risso exec` again reports `provider.replay.updated` with the reasoning and the call ids, before `model.response.completed`, as the harness contract describes; text output shows it as `provider replay updated`. DeepSeek replies had not produced the event since v0.1.43.
- Waits before a retry to DeepSeek now vary by up to 10% in both directions, as intended. Before, they were always 5 to 10% shorter than their base: a one-second wait lasted 0.90 to 0.95 seconds, never longer.
- `risso exec --verifier` now runs the command in the `--cwd` workspace instead of the folder Risso was started from.
- A model server that accepts the connection but never answers no longer keeps a run waiting forever: Risso now gives up on the response headers after 120 seconds and retries, as for other timeouts; after five tries (about ten minutes) the turn fails with a timeout error, sooner with `--max-wall-time-secs`. Before, a turn without `--max-wall-time-secs` waited indefinitely.
