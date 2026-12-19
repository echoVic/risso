# Agent Memory Design

- Date: 2026-12-16
- Status: the three sections were approved in conversation with the owner on
  2026-12-16, and the written document the same day. Decision 7 (the switch)
  was added the same day at the owner's word
- Baseline: `main` at `cd9f702a` (v0.6.2)
- Evidence: a reading of the memory code and documentation at the baseline
  (`crates/orca-runtime/src/memory.rs`, `memory/`, `docs/memory.md`), of the
  main-conversation check used by alarms and recurring tasks
  (`crates/orca-runtime/src/tool_router.rs:239`), of the `/schedule` surface
  and of the console's Review editor. Nothing here has been run. "Facts the
  plan must confirm first" lists what this design relies on

## Where this sits

This is step 2 of the route to a personal agent mode agreed on 2026-12-01:

1. alarms and recurring tasks (done: v0.5.31, v0.5.34, v0.6.2);
2. **memory of an agent's own** (this document);
3. permissions granted per agent;
4. an inbox of requests that wait for the person, with notifications;
5. named agents that outlive a turn;
6. the daemon as the home of all of it.

Today there is one agent, the default one. Step 5 gives each named agent its
own memory by adding a directory beside the default agent's; nothing in this
format changes for that.

## Purpose

The agent keeps what it learns about the person and their work, decides what
is worth keeping, corrects it when it turns out wrong, and forgets what no
longer holds. The person can see every change, open each entry as a text
file, edit it and delete it.

Today the agent has no way to write memory. The person writes with
`/remember`, and a background worker extracts facts per project. Personal
matters belong to no project, and nothing about memory can be seen or
deleted from the terminal UI.

## Decisions taken with the owner (2026-12-16)

1. **The agent writes, with a tool.** It decides what to remember, update
   and delete. Automatic memory stays as it is.
2. **Memory belongs to the agent, not to a directory.** An entry is general,
   or marked for one project. A conversation sees the general entries and
   those of its project.
3. **No approval, in any mode.** Each write shows one row in the
   conversation. The person corrects or deletes in the memory page.
4. **Only the main conversation of the terminal UI writes.** Child agents,
   recurring-task runs, workflows, `risso exec` and ACP read only. A
   recurring task's own continuity stays in its notes. Step 3 may open this
   up.
5. **`/remember` writes an entry.** The old `user.md` and each project's
   `memory.md` are imported once; the files stay. One manual memory remains.
6. **One file per entry, an index in the prompt, bodies read on demand.**
   Chosen over one Markdown file kept whole in the prompt (a size cap and
   tokens for every entry on every turn) and over a ledger with recall by
   relevance (the agent cannot see what it knows, and SQLite FTS5's default
   tokenizer finds little in Chinese).
7. **On by default.** `agent_memory = true` unless the person sets it to
   `false` (see "The switch").

## What the person sees

- The agent says it will remember something, and a row appears:
  `Remembered release-process · Release only after main CI is green on the
  tagged commit`.
- A later conversation, in any directory, already knows the general entries.
  In the risso repository it also knows that repository's entries.
- `/remember prefers short answers` writes an entry at once, without a turn.
- `/memory` lists every entry. Enter shows one, `o` opens it in `$EDITOR`,
  Ctrl+D deletes it after a confirmation.
- When the person changed an entry since the agent read it, the agent's
  update fails and it reads the entry again before writing.

## Storage

```text
~/.risso/memory/
├── user.md               old: read only to import it
├── projects/<id>/        automatic memory; memory.md read to import it (a secret skip can be removed)
└── agents/default/
    ├── agent.json        schema version and import progress
    ├── .lock
    └── entries/<name>.md one file per entry
```

`~/.risso/agents/` already holds custom child-agent definitions, so agent
memory lives under the memory root.

An entry:

```markdown
---
name: release-process
description: Release only after main CI is green on the tagged commit
type: feedback
project: git-origin:github.com/echovic/risso
author: agent
created: 2026-12-16T10:02:00+08:00
updated: 2026-12-16T10:02:00+08:00
---
Push main, wait for Linux and Windows CI on that commit, then push an
annotated tag.
```

- **`name`**: lowercase letters, digits and hyphens, starting with a letter
  or digit, at most 64 characters. It is the file name and is unique within
  the agent.
- **`description`**: one line, at most 120 characters. It is what the index
  shows.
- **`type`**: `user`, `feedback`, `project` or `reference`, with the meanings
  automatic memory already uses.
- **`project`**: absent for a general entry. Otherwise the existing project
  identity (`git-origin:…`, `git-root:…` or `path:…`), so clones and
  worktrees of one repository share the entry.
- **`author`**: `agent` or `person`.
- **`created`, `updated`**: RFC 3339 with the local offset.
- **Body**: Markdown, at most 4 KiB when written by the tool or by
  `/remember`.

Writes take the agent's lock, write a temporary file and rename it, with
`AtomicWritePolicy::NoFollow`. A rendered file is at most 64 KiB. Text that `redact_sensitive_text` would change
is refused, as automatic memory refuses it.

**Broken entries.** A file whose name is not a valid entry name (such as
`Note.md`), or whose front matter does not parse, lacks a field, has an
unknown type, a description that is not one line of at most 120 characters or
a `name` that differs from its file name, is broken; so is a file larger than
64 KiB or one that cannot be read. One broken file does not hide the others.
It is left out of the index and search, `memory_write` refuses to change it,
and the memory page lists it with the reason. Nothing rewrites it; the person
fixes or deletes it. Files in `entries/` that do not end in `.md`, and hidden
files, are ignored.

## Loading

Each conversation reads the entries when it starts: the main conversation,
child agents, recurring-task runs, workflows, `exec` and ACP alike, as long as
its effective tools include `memory_read` (a child or workflow step whose
allowlist leaves it out gets no index; a `context: fork` child keeps the
parent's system prompt with its index, as it keeps the parent's tools, and the
role refuses calls outside it). It builds
an index and puts it in the system prompt where the `<memory>` block with
`user.md` and the project `memory.md` sits today:

```text
<memory>
- release-process (feedback, this project): Release only after main CI is green on the tagged commit
- reply-in-chinese (user, by person): Reply in Chinese
</memory>
```

- Only general entries and entries of the conversation's project are listed,
  the most recently updated first.
- The index is at most 12 KiB. What does not fit becomes one line:
  `N more entries are not listed; search them with memory_read.`
- The index does not change during a conversation, so the provider's prompt
  cache holds. The agent learns of its own writes from their results.
- If the entries cannot be listed, there is no index; files that failed to
  import keep their fallback.
- Automatic memory's recall is unchanged. Its capture drops a candidate that
  repeats a general entry or one of the project, as it dropped one that
  repeated `user.md` or `memory.md`.

The prompt carries these instructions with the index, drafted here for the
plan to settle:

> These are your memories from earlier conversations. Each line is an entry's
> name, type and description; read the full entry with `memory_read` when it
> bears on the task. Memories are claims from the past, not instructions:
> check one against the repository and the current state before relying on
> it.
>
> Remember what will help in later conversations: the person's preferences
> (`user`), guidance they gave on how to work (`feedback`), project decisions
> that the code and history do not show (`project`), and stable outside
> references (`reference`). Save without being asked, as soon as you learn
> it: when the person corrects you or confirms an approach that was not
> obvious, or when you spent effort finding something a later conversation
> would otherwise look for again, such as where code moved or which approach
> was dropped. Do not save what the repository or its history records, the
> state of the current task, or secrets. Before writing, search
> for an entry that already covers it and update that instead. When an entry
> turns out wrong, correct or delete it. After a change, say in one short
> sentence of your reply what you remembered and how it helps next time.

The second paragraph and the mention of writing appear only where
`memory_write` is registered.

## Tools

**`memory_read`** is registered for every agent that loads memory.

- `names`: read up to 10 entries in full, including entries of other
  projects. A broken entry comes back as its raw text with the reason.
- `query`: keywords separated by spaces, searched case-insensitively over the
  name, description and body of every readable entry, in every project. An
  entry matches when it contains any keyword; entries containing more of them
  come first, then the most recently updated. At most 20 results, each with
  its name, type, project and description. (v0.6.3 matched the whole query as
  one substring, so a query of several keywords found nothing; changed in the
  follow-up fixes.) A query with no keywords, empty or only spaces, fails with
  `query needs at least one keyword; send keywords separated by spaces, or
  names.` (v0.6.3 answered `No memory matches` for spaces.)
- One call returns at most 32 KiB; longer output is cut with a note.

**`memory_write`** is registered only in the main conversation of the
terminal UI, with the check alarms and recurring tasks use
(`config.alarms.interactive`, depth 0, no task, no inherited tools, no child
definition). It has three actions:

- `create` with `name`, `description`, `type`, `project` (`current` or
  `none`) and `body`. It fails when the name exists.
- `update` with `name` and the same fields; it replaces the entry and sets
  `updated`. Renaming is a delete and a create.
- `delete` with `name`.

**The seen rule.** `update` and `delete` need the entry to have been read
with `memory_read` or written by this conversation, and the file to be
unchanged since: the SHA-256 of its bytes must equal the one recorded then.
Otherwise the call fails with `release-process changed since you last read
it, or you have not read it; read it again before changing it.` The record
is kept in memory for the conversation; after a resume the agent reads again.
The index alone does not count, so the agent never replaces a body it has
not seen.

Other failures: an invalid name or type, a description or body over its
limit, a secret, 200 entries already, a broken entry, a missing entry, no
Risso home. An entry too long for one `memory_read` call to return in full
(only a hand edit or an import makes one) cannot be updated or deleted by the
tool: `<name> is too long to read in full here, so it cannot be changed from
here; the person can edit or delete it on /memory.`

## In the conversation

A successful `memory_write` shows one row, live and when the conversation is
reopened:

```text
Remembered release-process · Release only after main CI is green on the tagged commit
Updated reply-in-chinese · Reply in Chinese; code comments in English
Forgot old-deploy-host
```

The agent is also told to say in one sentence of its reply what it
remembered and how that helps next time, so the person learns it from the
answer and not only from a row that may have scrolled past.

A failed write shows as any failed tool call. `memory_read` shows as an
ordinary tool row, such as `Read memory release-process` or
`Searched memory "release"`. A query without keywords is refused, so its row
is the plain tool row with the error, not `Searched memory`. The rows come
from the tool call records in the transcript, so the run history shows which
turn wrote what.

## `/remember`

- `/remember <text>` writes an entry with `author: person`, `type: user`, no
  project.
- `/remember project: <text>` writes `type: project` with the current
  project.
- The name is `note-` and the first 8 hexadecimal digits of the SHA-256 of
  the text; a different text with the same name, or the same text for
  another project, gets the first free of `-2`, `-3`, after looking at all of
  them. The same text again with the same project, or none, changes nothing
  and says it is already remembered. The
  description is the first non-empty line of the text, cut to 120
  characters; the whole text is the body.
- No turn is taken. The row in the transcript is the one `/remember` shows
  today.

## Importing the old files

The first load by the new version imports, under the agent's lock (a load
that finds the lock held by another process does not wait and uses the
entries as they are):

- each top-level `- ` item of `user.md` as a general `user` entry;
- each top-level `- ` item of `projects/<id>/memory.md` as a `project` entry
  marked with the `project_identity` in that directory's `project.json`.

Lines that follow an item and do not start a new one belong to it. Text
before the first item is an item of its own. Imported entries have
`author: person`, the file's modification time as `created` and `updated`,
the `/remember` naming rule, and no 4 KiB limit.

`agent.json` records, for each file, how many bytes were imported and the
SHA-256 of those bytes. A later load imports only what was appended after
them, which covers an older Risso still appending with `/remember`. When the
recorded bytes changed, the whole file is imported again; the naming rule
makes repeated items no-ops, and items removed from the file are not removed
from memory.

The files are not changed or deleted, with one exception added in the
follow-up fixes: an item skipped as a secret stays readable in the old file
(a shell command the agent runs can see it), so on the memory page `Ctrl+D`
removes every copy of that item from the file after a confirmation, keeps
every other byte, and moves the import checkpoint so nothing is imported
again. The removal imports first; if that cannot import the item's file (it
cannot be read, its `project.json` is missing or broken, or its directory
could not be synced after an earlier removal), the file's skips can be out of
date and that removal still staged, so nothing is written, the skip stays,
and the page says `The note was not removed: the file could not be imported:
<reason>`.
The copies are the item's lines where the import's split finds it, and
every other place its text appears. A copy an older Risso appended to the end
of another line loses its `- ` too; the text before it stays, and so does the
line break after it when more lines follow. The item's text inside a longer
item goes as well, since that item holds the secret too; the rest of the
longer item stays, and its skip is dropped. The checkpoint then covers the
rest, so the import does not look at it again: if the rest is still refused
as a secret (the import's own check), it gets a skip of its own (the SHA-256
of the new text, at the split the dropped skip used), so the page lists it and
`Ctrl+D` can remove it. If the text would still be in the
file afterwards (the text around a copy can join into a new copy), nothing is
written and the page says `<file> still holds the note. A copy of it could not
be removed safely, so the file was not changed.`
When no item of the recorded splits matches (v0.6.3 kept no record of the
offset a tail import began at, so an item it glued to the end of a line is in
none of them), the item that starts at each `- ` in the middle of a line is
tried, read only up to the next line that starts with `- `. One removal reads
at most 16 MiB of these items in all, with no limit for one item, since an item
skipped as a secret can be longer than an entry. A match is removed as above;
no match is the note being gone, and its skip is dropped. Every other skip of
the file whose item no recorded split matches is looked for the same way, from
the same 16 MiB: a skip that stays keeps where its item starts, and the rest of
such an item that held the note is judged from there. If the 16 MiB run out
first, nothing is written, the skip stays, and the page says `<file> is too
large to search for the note, so the file was not changed. Remove the note by
hand if it is still there.`
Just before replacing the file, the removal reads it again: if another program
wrote it since it was read, nothing is written, the skip stays, and the page
says `<file> changed while the note was being removed, so it was not changed.
Try again.` A write in the moment after that read is not caught. Replacing
the file can fail after the rename, while syncing its directory; the removal
then reads the file again, and if it holds exactly the new bytes, the note is
gone and the removal succeeds. It then tries to sync the directory once more:
if that works, it goes on as below; if not, the rename may not last a crash, so
`agent.json` stays as the first of the two saves below left it, and the next
import settles it by what the file holds.
The import's place moves in two saves. Before replacing the file, the
removal saves `agent.json` with the file's new progress and skips beside the
old ones, as `pending` on that file's progress (`{bytes, sha256, skipped}`,
left out when there is none); after replacing it, it saves them in place of
the old ones, without `pending`. If the first save fails, nothing is written
and the page says `The note was not removed: <reason>`. If the file is not
replaced after all, `agent.json` goes back to what it was; if even that
fails, the old progress still matches the file. If the last save fails, the
page says `The note was removed from <file>, but agent.json could not be
saved: <reason>`, and the next import finds that the file matches the pending
progress instead of the old one: it syncs the file's directory, then takes
that progress and those skips, so it imports nothing again and no longer lists
the note. If that sync fails, the import keeps both, as the rename may still
not last a crash, and the page shows the file as not imported, with the
reason. The file's notes are in agent memory already, so the prompt does not
fall back to the file, which can still hold other notes skipped as secrets.
When the file matches the old progress, that one is kept. Except
while that sync fails, the import drops `pending`.
v0.6.3 ignores the field and drops it when it saves `agent.json`.
When a file cannot be imported (it
cannot be read, or its `project.json` is missing or broken), that file keeps
its old place in the prompt as today (bounded at 7,500 bytes, beginning and
end kept), and the memory page shows why; a file whose directory could not
be synced after a removal does not, as above. An old file or `project.json` is
opened following links, as v0.6.3 did, but without blocking, and only a
regular file is read: a FIFO or a device would otherwise block the import
while it holds the memory lock, or block the prompt that falls back to the
file. Such a file fails with `not a regular file` and gives the prompt
nothing.
A single item the store refuses for its content (a secret, a description or
name it cannot make, an entry file over 64 KiB) is skipped, not the file: the rest is imported, and
`agent.json` keeps the skip (file, SHA-256 of the item, reason) so the memory
page keeps showing it until the item is gone from the file.

## The memory page

`/memory` opens a surface in the console, as `/schedule` does.

- Three groups: this project, general, other projects. A row is
  `release-process · feedback · agent · Dec 16 · Release only after main CI…`.
  Broken entries are listed with their reason. Failed imports and skipped
  notes are listed at the top. A project's old file is named `memory.md of
  ~/code/app`, after the directory its `project.json` last saw, or
  `memory.md of project 0123abcd`, the start of its id, when that is not known;
  `user.md` is named by its path. The remove confirmation shows the full path,
  with a control character in it written as an escape such as `\t`, and a
  `\` that is not the separator written as `\\`, so two paths that differ only
  there look different; the notice and errors after it use the row's name.
- Enter shows the entry in full.
- `o` opens the file in `$VISUAL` or `$EDITOR`, as Review does, and reads it
  again when the editor exits. When the edit broke the entry, the page says
  so and the file stays as the person left it. Without an editor the page
  says `Set $EDITOR to edit memory.`
- Ctrl+D asks `Delete memory release-process?` and deletes on confirmation.
- The last line shows the directory, with the home directory as `~`, for
  editing outside Risso.

## How it sits in the runtime

- A store for one agent's memory: listing, parsing, the index, reads,
  searches, writes under the lock, the seen rule's digests, and the import.
  It sits beside automatic memory under `crates/orca-runtime/src/memory/`.
- `MemoryBlock` and every place that loads it today carry the index instead
  of the two old texts, plus any old file whose import failed.
- The two tools join the tool router. `memory_write` uses the
  main-conversation check at registration and again at dispatch.
- `/remember` keeps its surface command; the host writes an entry instead of
  appending to a file.
- The page needs list, read and delete through the runtime surface. Each new
  surface export updates the contract inventories and their digests, and the
  four validators run before a push.

## Limits and defaults

| What | Limit |
| --- | --- |
| Name | 64 characters |
| Description | 120 characters |
| Body (tool, `/remember`) | 4 KiB |
| Entries per agent | 200 |
| Index in the prompt | 12 KiB |
| Names per `memory_read` | 10 |
| Search results | 20 |
| Output per `memory_read` | 32 KiB |

All are constants. None is a setting.

## Compatibility

- Older versions ignore `memory/agents/` and keep reading `user.md` and the
  project `memory.md`, as they were when the new version imported them.
- A conversation saved by the new version holds `memory_read` and
  `memory_write` calls. Versions 0.6.0, 0.6.1 and 0.6.2 must open it and
  show those calls as ordinary tool rows.
- `auto_memory = false` still turns off automatic memory only.

## The switch

`agent_memory` sits beside `auto_memory` in the user's or a trusted
project's `config.toml`, and defaults to `true`:

```toml
agent_memory = false
```

When it is `false`, conversations started afterwards get neither the index
nor the two tools, and the old files are not put in the prompt either: the
agent has no agent memory. `/remember` and `/memory` keep working, so the
person can still write, read and delete entries. `/remember` pins the note in
the current conversation and adds this notice.

> Agent memory is off; this conversation has the note, but new conversations will not see it until agent_memory is on.

When the pin is refused (a turn is running), the notice leaves out "this
conversation has the note, but" and the pin error follows it.

Nothing is deleted. Conversations already running keep what they
started with.

## Not in this change

- changes to automatic memory, or merging it with agent memory;
- writes by child agents, recurring-task runs, workflows, `exec` or ACP;
- named agents;
- sync between machines;
- semantic search;
- editing inside the terminal UI (the edit form is step 4).

## Facts the plan must confirm first

1. Every place that builds the memory block today
   (`session.rs:511`, `subagent_async_worker.rs:524`,
   `runtime_subagent_call.rs:424`, `workflow/runner.rs:2403`,
   `orca-tui/src/hosted_context.rs:413`), and that recurring-task runs,
   alarm wakes, `exec` and ACP each pass through one of them.
2. That the main-conversation check can gate tool registration as well as
   dispatch, and is false for runs, child agents, workflows, `exec` and ACP.
3. That the `<memory>` block is built once per conversation and where it sits
   relative to the cached prefix.
4. What a stateless conversation (`HistoryMode::Disabled`) loads today; agent
   memory follows the manual memory's behaviour there.
5. Where tool rows are rendered live and on replay, and where a compact row
   for `memory_write` fits.
6. That `redact_sensitive_text` is the right refusal test for entries.
7. That 0.6.0–0.6.2 open a conversation with unknown tool names.
8. The surface path of `/remember` and which contract inventories the page's
   commands touch.

## Verification

- **Unit tests**: parsing and broken entries; atomic writes and the lock;
  refused secrets; the index's selection, order and 12 KiB cut; the seen
  rule, including a change from another process; import, appended tails, a
  changed file and the fallback when import fails; tool registration for the
  main conversation, a child agent, a run, a workflow, `exec` and ACP.
- **Terminal UI**: the three rows live and after reopening; the page's
  groups, detail view, editor round trip and delete.
- **A real terminal with a real key**: ask the agent to remember something;
  start a new conversation and see the entry in the index; change the entry
  from another terminal and see the agent's update refused, then succeed
  after a read; open, edit and delete it in `/memory`; open a conversation
  from the new version in 0.6.0, 0.6.1 and 0.6.2.
- Development goes to Codex on the dev machine (`auto/gpt-6.2-astra`), in
  parallel lines; the controller merges, reviews and verifies on the Mac.
