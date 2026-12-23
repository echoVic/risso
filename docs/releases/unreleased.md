# Risso v0.6.6

Risso now asks before a shell command that cannot be undone, in every approval mode, and before an MCP tool whose definition changed. Text from outside the workspace reaches the model marked as data, and a memory change after such text waits for your confirmation. The agent can search your past conversations. `Esc` and `/rewind` now hold after a resume, and background turns wait for approval as they should.

## Changes

### Irreversible shell commands

- **They ask in every mode.** In auto-edit and full-auto, a `bash` command such as `git push --force`, `git reset --hard`, `git clean -f`, `terraform destroy`, `kubectl delete`, `gh repo delete` or a deletion outside the workspace now asks first, and the approval says why in one line per command. Risso looks inside pipes, `sh -c`, `sudo`, `xargs`, functions and similar wrappers, and knows the PowerShell and cmd forms. An allow rule lets such a command run only if it names it: with `cargo *` allowed, `cargo build && git push --force` still asks.
- **They are denied where nobody can confirm.** In `risso exec`, a scheduled run, a background agent or an ACP client that cannot answer, that one command is denied, the model reads why, and the run goes on.
- **Rewind keeps what a command deletes.** Files a `bash` command deletes inside the workspace are copied into the turn's checkpoint first, so rewind restores them, and the command does not ask. It asks when a full copy is not possible, such as for a file over 16 MiB. Folders a build makes again, such as `target` and `node_modules`, are not copied.

### External content

- **A changed MCP tool asks first.** Risso remembers each MCP tool's definition the first time it sees it. When the server later offers another one, every call to the tool asks and shows what changed, in every mode and whatever its `readOnlyHint` or your allow rules say, until you confirm the new definition on the approval or with `Ctrl+A` in `/mcp`. Where nobody can confirm, the call is denied.
- **Outside text is marked as data.** The model reads the results of web searches and fetches, MCP tools and resources, and computer use between two marker lines that name the source. Reports of child agents, workflows and recurring tasks that read such text are marked too. You see the text without the markers.
- **A memory change after outside text is confirmed first.** In a turn that read marked text, `memory_write` shows a card with the source and the memory. Automatic memory skips such turns.
- **Only what you type invokes a skill.** A `$skill` inside an attached file, an MCP prompt or resource, a goal's quoted answer or marked text no longer invokes the skill. An MCP prompt that `Esc` brings back to the input and that begins with `/` is sent as a message, not run as a command.

### New for the agent

- **`history_search` finds past conversations.** It searches your prompts, the agent's replies and the names of the tools it called, in this project or in all of them. It only reads and needs no approval. `agent_memory = false` turns it off along with the memory tools.
- **Network reads run in parallel under a budget** when the whole batch fits in what is left of it. Before, any budget made them run one at a time.
- **Context window per model.** `[models."<name>"]` accepts `context_window` and `max_output_tokens`.
- **Reasoning effort per child agent.** The `subagent` tool and custom agent files accept `reasoning_effort`.

### Fixes

- **Deny rules hold for file paths.** A deny rule for a tool that only reads, such as `read_file` `secret*`, was never checked, and one for `write_file` or `edit` missed `./secret.txt` and absolute paths. Now both hold on every path a call runs through, however the call writes the file's path, and a rule for `vault/**` also covers a `grep` or a listing of `vault`. A turn that a deny rule or plan mode stopped ends with a line that says so, instead of `Approval could not be requested`.
- **`Esc` and `/rewind` hold after a resume.** After you quit and resumed, a message taken back with `Esc` was back, the model read it again, and messages removed by `/rewind` were shown again. A conversation rewound to a message from before `/compact` did not open; such files open again. `Esc` no longer takes back text Risso wrote, such as an alarm's turn, in place of your message. The screen now shows the conversation the model reads, also in a fork and after `/compact`, and files are restored from the message you pick.
- **Background turns wait for approval.** Most turns moved to the background with `Ctrl+B` before the model answered never parked for approval and could not be stopped, and a reply with several tool calls could leave a conversation that did not open. A waiting call that a deny rule or plan mode forbids no longer runs because its tool was allowed for the session.
- **Queued messages.** A queued message that mentions an image is sent with it; before, it stopped the queue without a word. A message that cannot be sent comes back to the input with the reason, and the ones behind it go on. A text file over 5 MiB is no longer refused as an image.
- **Replies show once, and goal steps apart.** While a workflow started from the terminal UI ran, each reply of the conversation was shown twice. The replies of a goal's steps ran together in one paragraph.
- **Cache hits from OpenAI-compatible endpoints** are read from `prompt_tokens_details.cached_tokens`, so cost estimates no longer price every input token as a cache miss.
- **Eval summaries** report the tokens and cost per solved task.

The details of each change are in the documentation: [approval modes](https://rissoagent.dev/docs/#approval-modes), [MCP](https://rissoagent.dev/docs/#mcp-integration) and [the terminal UI](https://rissoagent.dev/docs/#terminal-ui).

## Compatibility

- Auto-edit and full-auto ask before an irreversible shell command that no allow rule names, and `risso exec`, scheduled runs and background agents deny it. The denial is a tool result: the exit code and the run status do not change by themselves.
- The first session after the upgrade records every MCP tool's definition without asking. In `risso exec`, a call to a tool that changed later is denied and the run goes on.
- A deny rule you wrote for a tool that only reads now takes effect, and the turn ends on a denied call, as for other tools.
- What the model reads of outside results now includes the marker lines. Earlier history is not rewritten. The tool list changed, so the first request of each conversation after the upgrade misses the provider's prompt cache.
- `risso rewind --mode summarize-from` and `summarize-up-to` refuse a message from before a compaction, because the summary would drop what came after it.
- A `context_window` below 32768 or a `max_output_tokens` outside 16384 to 384000 in a `[models."<name>"]` table is a config error; before, both keys were ignored.
- v0.6.5 opens conversations this version saved. It ignores the new records, so a conversation rewound to a message from before a compaction can fail to open there, as it does with its own files.

## Known gaps

- If Risso is killed at the moment it saves a turn, between two lines of the conversation's file, the conversation may not open again, as in v0.6.5.
- When a turn moved to the background with `Ctrl+B` ends with a reply in text, the reply is not shown in the conversation and the model does not read it, as in v0.6.5.
- A new tool on an MCP server Risso already knows is trusted the first time it is seen.
- A `$skill` in the objective of a goal the model set itself still invokes the skill, as in v0.6.5.
- Text recalled from the input history with `↑` counts as typed, also where an MCP prompt wrote it.
