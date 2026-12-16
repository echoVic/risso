# Unreleased

The agent keeps its own memory across conversations: it writes entries as it works, every conversation starts with an index of the ones that apply, and `/memory` shows them.

## Changes

- **Agent memory.** The main conversation of the terminal UI has a `memory_write` tool to create, update or delete one entry: your preferences, guidance you gave on how to work, project decisions the code does not show, and stable outside references. The agent saves without being asked when you correct it or confirm an approach, or when it spent effort finding something a later conversation would look for again, and says in one sentence of its reply what it remembered. Writes need no approval in any mode. Each write shows one row, such as `Remembered release-process · Release only after main CI is green on the tagged commit`.
- **Every conversation knows its memories.** A conversation starts with an index in its system prompt of the general entries and those of its project, one line each, at most 12 KiB. `memory_read` returns entries in full or searches them. Child agents, recurring-task runs, workflows, `risso exec` and ACP read but do not write.
- **Changes from two places are safe.** The agent can update or delete only an entry it has read or written in the same conversation, unchanged since; if you edited it meanwhile, its write fails and it reads the entry again.
- **`/remember` writes an entry.** `/remember <text>` and `/remember project: <text>` now save an agent-memory entry by `person` and say `Remembered in <path>.`, or `Already remembered in <path>.` for the same text again.
- **`/memory`.** A new page lists the entries in three groups (this project, general, other projects). `Enter` shows one, `o` opens it in `$VISUAL` or `$EDITOR`, and `Ctrl+D` deletes it after a confirmation. Malformed entries and notes that could not be imported are listed with the reason.
- **The old notes are imported.** The first conversation imports each item of `~/.risso/memory/user.md` and each project's `memory.md` as an entry, once; the files are kept as they are, and lines an older Risso appends later are imported too. A note that looks like a secret is skipped and shown on `/memory`. A file that cannot be imported stays in the prompt whole, as before.
- **`agent_memory = false`** in `config.toml` gives new conversations no index and no memory tools. It defaults to `true`; `/remember` and `/memory` keep working either way, and `auto_memory` still controls automatic memory only.

## Compatibility

Older versions ignore `memory/agents/` and keep reading `user.md` and the project `memory.md` as they were when this version imported them; their `/remember` still appends to those files, and this version imports what they append. Risso 0.6.0 to 0.6.2 open conversations saved by this version and show `memory_read` and `memory_write` calls as ordinary tool rows.
