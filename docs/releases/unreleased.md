# Risso v0.6.7

A turn moved to the background with `Ctrl+B` keeps its reply: you see it when it arrives, and the model reads it on its next turn. A conversation opens again after Risso was killed while it saved a turn.

## Changes

### Background turns

- **Their replies are shown and read.** When a turn moved to the background ended with a reply in text, the reply was not shown and the model never read it. Now it appears as soon as it arrives. If the conversation has moved on by then, a line above the reply names the message it answers, on the screen and for the model. If you have scrolled up, the view stays where it is and the reply counts as a new message. If a background turn fails, the conversation shows why. The model can read a reply while Risso is still trying to save it.
- **The next turn is shown in full.** While a turn ran in the background, the reply to your next message lost its beginning on the screen, or did not appear at all, until you opened the conversation again. When that turn ended, the notice `Background session completed` named the wrong one, and in plan mode the dialog for its plan did not open.

### After a crash

- **The conversation opens.** Risso saves each step in two parts. A crash between the two could leave a conversation that no longer opened. Now Risso finishes the step when it opens the conversation, or drops it if it cannot be finished. If the file cannot be written, such as on a full disk, Risso says so and leaves the file as it is, so the next open can finish the step.
- **The model reads what you saw.** A reply or a tool result saved just before a crash could be on the screen after a reopen while the model did not read it. Now it reads both.

### Linked home directories

- **Commands run on Linux.** If the path of your home directory went through a symbolic link, every command in the sandbox failed with `bwrap: Can't mkdir …/.ssh`. Now they run, and `~/.ssh` and Risso's own folder stay hidden from them.
- **Conversations can be deleted.** If your home directory or `~/.risso` was a symbolic link, deleting a conversation or pruning archived ones failed with `Not a directory`, and long tool results were not saved in full. This also happened on macOS. Now both work.

The details are in the documentation: [the terminal UI](https://rissoagent.dev/docs/#terminal-ui) and [sessions](https://rissoagent.dev/docs/#session-commands).

## Compatibility

- Conversations that v0.6.6 or v0.6.5 left unable to open in this way open now.
- v0.6.6 and v0.6.5 open conversations this version saved.
- A background reply that an earlier version lost is on the screen when you open the conversation again, but the model still does not read it.

## Known gaps

- A new tool on an MCP server Risso already knows is trusted the first time it is seen.
- A `$skill` in the objective of a goal the model set itself still invokes the skill.
- Text recalled from the input history with `↑` counts as typed, also where an MCP prompt wrote it.
