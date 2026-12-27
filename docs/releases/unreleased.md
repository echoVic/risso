# Unreleased

## Security

- `write_file` no longer follows a link inside the workspace to a file or folder outside it (GHSA-7xq6-cpqj-m4m3). Before, a link such as one in a cloned repository let a `write_file` call create, overwrite or empty files outside the workspace, and create folders there, without asking in the default mode. It now refuses a target or parent folder that leads outside, and a link whose target does not exist, with `path escapes workspace via symlink`, as `edit` and `apply_patch` already did. `write_file` and `edit` also no longer follow a link put in place of the file between the check and the write.

## Fixes

- When the model returns an empty reply, Risso asks once more as before; if that reply is empty too, the turn now stops with an error instead of retrying until five billed requests were sent.
- When DeepSeek answers with reasoning and tool calls, `risso exec` again reports `provider.replay.updated` with the reasoning and the call ids, before `model.response.completed`, as the harness contract describes; text output shows it as `provider replay updated`. DeepSeek replies had not produced the event since v0.1.43.
- Waits before a retry to DeepSeek now vary by up to 10% in both directions, as intended. Before, they were always 5 to 10% shorter than their base: a one-second wait lasted 0.90 to 0.95 seconds, never longer.
- `risso exec --verifier` now runs the command in the `--cwd` workspace instead of the folder Risso was started from.
- A model server that accepts the connection but never answers no longer keeps a run waiting forever: Risso now gives up on the response headers after 120 seconds and retries, as for other timeouts; after five tries (about ten minutes) the turn fails with a timeout error, sooner with `--max-wall-time-secs`. Before, a turn without `--max-wall-time-secs` waited indefinitely.
