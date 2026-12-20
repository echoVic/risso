# Unreleased

## Fixes

- When the model returns an empty reply, Risso asks once more as before; if that reply is empty too, the turn now stops with an error instead of retrying until five billed requests were sent.
- When DeepSeek answers with reasoning and tool calls, `risso exec` again reports `provider.replay.updated` with the reasoning and the call ids, before `model.response.completed`, as the harness contract describes; text output shows it as `provider replay updated`. DeepSeek replies had not produced the event since v0.1.43.
