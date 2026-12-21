# Unreleased

A tool call that the model writes as text in its reply is no longer taken as the final answer: Risso asks once for a real tool call, and fails the turn if the model writes it as text again (#230).

## Changes

- **A tool call written as text is not an answer (#230).** When a turn offers tools and the model's whole reply is a tool call written as text, Risso asks the model again once, adding an instruction to make the call through the tool-calling interface, the same way it retries an empty reply. The forms caught are DeepSeek's `<｜｜DSML｜｜ calls>` block with an `invoke` inside, `<tool_call>…</tool_call>` holding `<function=…>` or a JSON call, and `<bash>…</bash>` or the same tag with another offered tool's name, alone or several in a row. If the second reply is again a tool call written as text, the turn fails with "malformed response: the model wrote a tool call as text instead of calling the tool", and `risso exec` exits with 1 and status `failed`. Before, the text was taken as the final answer, and `risso exec` exited with 0 and status `success` although nothing was done. A reply with other text before, between or after the blocks, or one that only mentions the markup, is still an answer. Requests that offer no tools, such as the goal verifier's, are not retried.
- **The markup is not shown.** While the start of a reply could still be such a tool call, Risso holds it back; a reply that turns out to be an answer is then shown in full, also when the stream breaks before it ends. A retried reply is never shown, and the status line says why the request is retried.

## Compatibility

A reply that starts with `<tool_call>`, `<bash>`, a DSML tag or another offered tool's tag now appears when it ends rather than as it streams. Other replies stream as before; one that starts with `<` is held only until it can no longer be such a call.

A turn in which the model writes a tool call as text twice now ends as `failed` rather than `success`.

## Verification

The provider tests replay DeepSeek's DSML block, a `<tool_call>` block and a `<bash>` block as streamed replies. Each is asked for once more with the instruction and none of its markup is streamed; a second textual call fails as a malformed response that the runtime does not retry, with both attempts' usage; a request that offers no tools gets the text back; answers that start with or mention the markup, or put prose between call blocks, are kept and streamed; a held answer is streamed before a broken stream fails the request, and dropped when the request is cancelled; a reply of 200,000 unmatched closing tags is checked in linear time; and a plain answer arrives in as many pieces as it was sent. Two `risso exec` contract tests run against a scripted endpoint: a DSML reply, then a real `bash` call, ends `success` after three requests, and two DSML replies end with exit code 1 and status `failed` after two. With the detection turned off, both failed the way the issue describes: exit 0 after one request, with the DSML block in the output. The whole workspace ran under nextest with the CI profile on a Mac, with the orca-tui library and the TUI PTY contract run serially and the four boundary validators. One test failed: the system prompt budget test, which has failed on every Mac since 0.6.4 because the prompt names the test's temp directory and that path is 44 characters longer on macOS than on Linux. It now counts the path at the Linux length and passes on both. With a real key on a Mac, `risso exec` answered a plain question and ran a real `bash` call as before. Asked to reply with nothing but a `<tool_call>` block, it reported one retry of kind `malformed_response`, and the second reply was an answer.

```sh
env -u NODE_OPTIONS node scripts/release/verify-version-sync.mjs
cargo check -j 4
```
