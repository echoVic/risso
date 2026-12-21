# Unreleased

The agent can search your earlier conversations with a new read-only tool, `history_search`.

## Changes

- **The agent can search past conversations.** The new `history_search` tool searches your prompts, the agent's replies and the names of the tools it called, in the conversations `/resume` lists. Keywords work as in `memory_read`: any of them matches, ignoring case, and conversations with more of them come first, then the newest. It lists up to ten conversations, each with its id, date, title, and a few lines from the best match; with `session_id` it shows up to ten matching messages of one conversation. `scope` `"project"`, the default, searches the conversations of the current working directory; `"all"` searches every project. Tool results, the current conversation, child agents, recurring-task runs, archived conversations and messages removed with `/rewind` are not searched. Text that looks like a secret is shown as `<redacted>` and is never matched. One result is at most 32 KiB, and one search reads at most 128 MiB of saved conversations, newest first; the result says when it stopped there. The tool only reads and needs no approval in any mode. It is offered with `memory_read`: in the main conversation, child agents, recurring-task runs, workflows, `risso exec` and ACP.

## Compatibility

`agent_memory = false` now also removes `history_search`. A custom agent or a workflow step with a list of allowed tools gets it only if the list names it.

The six built-in agent roles now list `history_search` among their tools. The tool list the model sees grows by 90 characters and changes once, so the first request of each conversation after the upgrade misses the provider's prompt cache.

In a conversation that is not saved, such as one started with `--no-history` or a side conversation, the tool is still offered and answers that history is off.

## Verification

Unit tests save conversations in a throwaway Risso home and check that a keyword is found in a prompt, in a reply and in a tool name; that conversations rank by keywords found, then by date; that tool results, the current conversation and its root, child threads and messages removed by `/rewind` are not searched; that compressed, forked and image-bearing conversations and replies saved as model response events are searched; project and all scopes; `session_id`; masking of a GitHub token in excerpts and titles; the 32 KiB cut on a character boundary; the history-off and nothing-saved answers; the early stop; and the read ceiling. A hosted runtime test runs two conversations against a scripted provider: the second finds the first and not itself. Tool offering is checked for the main conversation, child agents, workflows, recurring-task runs, exec, ACP and custom tool lists, with `agent_memory` on and off. Over a generated home of 1,200 conversations (257 MiB, mostly tool output), a debug build found ten matches in the newest conversations in 35 ms and read up to the 128 MiB ceiling in about 1.5 s.
