# Unreleased

## Fixes

- A program reading stdin in a pipe command started by the model could hang until its deadline. It now receives EOF immediately. For interactive input, the model can start the command with `terminal: "pty"`.
- On Unix, sending `eof: true` through `task_send_input` now lets a PTY command waiting for input finish. Previously the command kept waiting.
- When a command timed out after an earlier poll showed it running, the model saw `terminal_observed` as the return reason. It now sees `deadline_exceeded` alongside `timed_out`.
- When the model returns an empty reply, Risso asks once more as before; if that reply is empty too, the turn now stops with an error instead of retrying until five billed requests were sent.
- When DeepSeek answers with reasoning and tool calls, `risso exec` again reports `provider.replay.updated` with the reasoning and the call ids, before `model.response.completed`, as the harness contract describes; text output shows it as `provider replay updated`. DeepSeek replies had not produced the event since v0.1.43.
- Waits before a retry to DeepSeek now vary by up to 10% in both directions, as intended. Before, they were always 5 to 10% shorter than their base: a one-second wait lasted 0.90 to 0.95 seconds, never longer.
- `risso exec --verifier` now runs the command in the `--cwd` workspace instead of the folder Risso was started from.
- A model server that accepts the connection but never answers no longer keeps a run waiting forever: Risso now gives up on the response headers after 120 seconds and retries, as for other timeouts; after five tries (about ten minutes) the turn fails with a timeout error, sooner with `--max-wall-time-secs`. Before, a turn without `--max-wall-time-secs` waited indefinitely.
