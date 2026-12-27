# Unreleased

## Security

- `write_file` no longer follows a link inside the workspace to a file or folder outside it (GHSA-7xq6-cpqj-m4m3). Before, a link such as one in a cloned repository let a `write_file` call create, overwrite or empty files outside the workspace, and create folders there, without asking in the default mode. Now `write_file` refuses a file or folder link that leads outside the workspace with `path escapes workspace via symlink`, even when what the link points to does not exist yet, and nothing is written or created outside. A link to a file that does not exist yet still works when that file would be inside the workspace: `write_file` creates it. `write_file` and `edit` now also fail, instead of writing outside, when a link takes the place of the file or of a folder above it while they run. `write_file`, `edit` and `apply_patch` now refuse to write when the workspace folder itself was replaced by a link after Risso started, as reads already did.
- Commands from `bash` now start only in the workspace folder Risso accepted when it started. Before, when that folder was moved while Risso ran and a link to another folder was put at its path, later commands ran in the other folder, and in `suggest` and `auto-edit` the sandbox let them write there. Now Risso refuses such a command with `workspace path changed while Risso was running`, as `write_file`, `edit` and `apply_patch` now refuse such a write.

## Fixes

- When the model returns an empty reply, Risso asks once more as before; if that reply is empty too, the turn now stops with an error instead of retrying until five billed requests were sent.
- When DeepSeek answers with reasoning and tool calls, `risso exec` again reports `provider.replay.updated` with the reasoning and the call ids, before `model.response.completed`, as the harness contract describes; text output shows it as `provider replay updated`. DeepSeek replies had not produced the event since v0.1.43.
- Waits before a retry to DeepSeek now vary by up to 10% in both directions, as intended. Before, they were always 5 to 10% shorter than their base: a one-second wait lasted 0.90 to 0.95 seconds, never longer.
- `risso exec --verifier` now runs the command in the `--cwd` workspace instead of the folder Risso was started from.
- A model server that accepts the connection but never answers no longer keeps a run waiting forever: Risso now gives up on the response headers after 120 seconds and retries, as for other timeouts; after five tries (about ten minutes) the turn fails with a timeout error, sooner with `--max-wall-time-secs`. Before, a turn without `--max-wall-time-secs` waited indefinitely.
- `edit` and `apply_patch` now accept an absolute path that names the workspace as it resolves, such as `/private/tmp/x/a.txt` for `--cwd /tmp/x` on macOS or a path printed by `pwd -P`. Before, they refused it as outside the workspace.
- `write_file` now refuses a FIFO or other special file at its path instead of waiting for another program to open it.
