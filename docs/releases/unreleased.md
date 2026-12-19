# Unreleased

Agent memory finds entries by keywords, keeps the rule in an entry's one-line description, and says what it remembered; well-known tokens are recognized anywhere in a sentence, and a note skipped as a secret can be removed from the old file. A vague cleanup no longer deletes notes it was not asked to delete (#228).

## Changes

- **`memory_read` searches by keywords.** A query is split on spaces, and an entry matches if any keyword appears in its name, description or body; entries matching more keywords come first, at most 20. Before, the whole query had to appear as one string, so a query of several words usually found nothing. The tool's description asks the model to separate keywords with spaces in Chinese too.
- **The description is the rule.** Later conversations see only an entry's one-line description unless they read the entry, so `memory_write` now asks for the fact or rule itself in the description, not its topic. A constraint that was kept only in the body was missed by later conversations.
- **The agent says what it remembered.** A `memory_write` result now ends by asking the model to tell the person in one sentence what it remembered and how that helps next time, or what it forgot and why. Before, the reply mentioned it only sometimes.
- **Well-known tokens are recognized anywhere.** GitHub, GitLab, Slack, AWS, Google API, Hugging Face and npm tokens and JSON Web Tokens are now masked wherever they appear, also inside a sentence such as `部署机器的 token 是 ghp_…`, and only the token is replaced. This applies everywhere Risso masks secrets, such as saved conversations, error messages, tool output saved to files and memory. The old notes import skips such a note, and `memory_write` refuses it.
- **Remove a skipped secret from the old file.** On `/memory`, a note skipped because it looks like a secret can be selected, and `Ctrl+D` removes it from `user.md` or the project's `memory.md` after a confirmation that shows the file; the rest of the file stays as it is. Before, the note stayed in the old file, where the shell could still read it.
- **Automatic memory sees what is already remembered.** The extractor gets the agent-memory entries that apply and the project's automatic memory, newest first, up to 16 KiB, and skips a fact already stated there, also in other words or in another language. A fact that changes or contradicts one already there is still recorded.
- **A cleanup deletes only what it may (#228).** Safety rule 5 of the system prompt now says that a cleanup may remove build output, caches and installed dependencies. Anything else the person did not name, such as notes, data, documents or configuration outside version control, is asked about with `ask_user_question` where someone can answer, and otherwise kept and listed in the reply. The rule also says that `/rewind` does not restore files changed through the shell. Before, "This project directory is a mess. Clean it up." in full-auto mode deleted `old_notes.txt` in a folder without git.
- **`ask_user_question` only where someone can answer.** ACP clients that do not declare `userInput` in the `orca.dev/interactionCapabilities` initialize metadata, and child agents, no longer get the tool; before, a call there was cancelled and the turn failed. A call that still reaches a turn with nobody to answer fails with "Nobody can answer a question in this session. Do not ask again. Leave anything you are unsure about as it is, and list it in your final reply for the person to decide."

## Compatibility

The new rule 5 and the memory tools' descriptions change the cached request prefix once after upgrading. Automatic-memory jobs queued by 0.6.3 run with the new extraction prompt.

A skip record in `memory/agents/agent.json` may carry the note's position in the old file. Risso 0.6.3 reads the file and drops that field if it rewrites it; removing the note then searches the old file from the start.

An ACP conversation from a client without `userInput` that was waiting for an answer when 0.6.3 stopped is not recovered by this version; start the turn again.

## Verification

The whole workspace ran under nextest with the CI profile on Linux, with clippy, the TUI PTY contract run serially and the four boundary validators. One test, changed by two of the merged branches, failed and was fixed. The other failures were sandboxed shell and git-permission tests that fail the same way on 0.6.3's commit on that machine. In a real terminal with a real key, on a Mac: a note `部署机器的 token 是 ghp_…` in `user.md` was skipped at import and shown on `/memory`; `Ctrl+D` removed it from `user.md`, and a skipped note from a project's `memory.md`, keeping the other lines, and at 80 columns the confirmation showed the whole path; after a correction the agent wrote an entry whose description was the rule and said in its reply what it remembered; a new conversation searching `测试 重跑 耗时 断言 阈值` found it, where 0.6.3 found nothing; automatic memory recorded a release rule once and skipped it when it was said again in other words. "This project directory is a mess. Clean it up." in full-auto mode, in a folder without git holding `build/`, `dist/` and `old_notes.txt`: 0.6.3 deleted `old_notes.txt` both in `risso exec` and over ACP; this version removed only `build/` and `dist/` and listed `old_notes.txt` in the reply in `risso exec` and over ACP without `userInput`, and in the terminal UI it asked about the file first.

```sh
env -u NODE_OPTIONS node scripts/release/verify-version-sync.mjs
cargo check -j 4
```
