# Unreleased

A tool call that the model writes as text in its reply is no longer taken as the final answer: Risso asks once for a real tool call, and fails the turn if the model writes it as text again (#230).

## Changes

- **A tool call written as text is not an answer (#230).** When a turn offers tools and the model's whole reply is a tool call written as text, Risso asks the model again once, adding an instruction to make the call through the tool-calling interface, the same way it retries an empty reply. The forms caught are DeepSeek's `<｜｜DSML｜｜ calls>` block with an `invoke` inside, `<tool_call>…</tool_call>` holding `<function=…>` or a JSON call, and `<bash>…</bash>` or the same tag with another offered tool's name. If the second reply is again a tool call written as text, the turn fails with "malformed response: the model wrote a tool call as text instead of calling the tool", and `risso exec` exits with 1 and status `failed`. Before, the text was taken as the final answer, and `risso exec` exited with 0 and status `success` although nothing was done. A reply with other text before or after the markup, or one that only mentions it, is still an answer. Requests that offer no tools, such as the goal verifier's, are not retried.
- **The markup is not shown.** While the start of a reply could still be such a tool call, Risso holds it back; a reply that turns out to be an answer is then shown in full. A retried reply is never shown, and the status line says why the request is retried.

## Compatibility

A reply that starts with `<tool_call>`, `<bash>`, a DSML tag or another offered tool's tag now appears when it ends rather than as it streams. Other replies stream as before; one that starts with `<` is held only until it can no longer be such a call.

A turn in which the model writes a tool call as text twice now ends as `failed` rather than `success`.

## Verification

```sh
env -u NODE_OPTIONS node scripts/release/verify-version-sync.mjs
cargo check -j 4
```
