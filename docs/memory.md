# Memory

Risso keeps two kinds of local memory, with different owners:

- **Agent memory** is what the agent keeps for itself. It writes entries with
  the `memory_write` tool as it works, without being asked and without an
  approval; you add entries with `/remember` and look after them with
  `/memory`. Every conversation starts with an index of the entries that apply
  to it.
- **Automatic memory** extracts a small set of durable project facts after a
  successful recorded root turn. Later turns retrieve only candidates relevant
  to the new prompt.

Both are on by default. Each has its own switch in user or trusted-project
`config.toml`:

```toml
agent_memory = false  # no index and no memory tools in new conversations
auto_memory = false   # no automatic capture or recall
```

Neither switch deletes anything, and each leaves the other kind alone.

## Agent Memory

### What a Conversation Sees

When a conversation starts, Risso lists the entries that apply to it in the
system prompt: the general entries and those of the conversation's project,
most recently updated first, one line each:

```text
- release-process (feedback, this project): Release only after main CI is green on the tagged commit
- reply-in-chinese (user, by person): Reply in Chinese
```

The index holds at most 12 KiB; what does not fit is counted in one line that
points to `memory_read`. It is built once per conversation so the provider's
prompt cache holds; the agent learns of its own writes from their results. The
prompt tells the agent that entries are claims from the past, to be checked
against the repository and the current state before it relies on them.

Every conversation reads: the main conversation, child agents, recurring-task
runs, workflows, `risso exec` and ACP. A child agent or workflow step whose
allowed tools leave out `memory_read` gets no index, except a child started with
`"context": "fork"`: it keeps the parent's system prompt, index included, as it
keeps the parent's tool list, and a `memory_read` call its role does not allow is
refused. If the entries cannot be
listed, the conversation starts without the index; old notes that could not be
imported still go into the prompt as described under The Old Notes.
`memory_read` returns up to ten entries
in full by name, from any project, or searches the name, description and body
of every entry and lists up to twenty matches. A search query is words separated
by spaces: an entry matches when it contains any of them, ignoring case, and
entries that contain more of them come first, then the most recently updated.
A query that is empty or only spaces fails and asks for keywords or names.
Chinese text has no spaces, so a run of characters is one word; the tool tells
the agent to put spaces between keywords. One call returns at most 32 KiB.

### How the Agent Writes

Only the main conversation of the terminal UI writes, with `memory_write`:
create, update or delete one entry. Child agents, recurring-task runs,
workflows, `exec` and ACP only read. The tool changes nothing in the
workspace, so it needs no approval in any mode, plan mode included, unless
the turn read text from outside the workspace: a `web_search` or `web_fetch`
result, an MCP result, what computer use read from the screen, or what a
child agent, a workflow or a recurring-task run reports when it, or an agent
below it, read any of these. A recurring task's notes carry this from one
run to the next: notes written by a run that had read such text are shown to
the next run marked (`task-notes via web_search`, say), and that run's report
counts as having read it, until a run that read nothing outside replaces the
notes. An alarm set in a turn that had read such text carries it the same
way: its note arrives marked (`alarm via web_search`, say) and counts for
the turn it reaches, and `alarm` `list` shows it marked. What the setting
turn read is saved with the alarm, redacted. A report that arrives while no
turn runs, or as a turn starts, counts for the turn it is delivered into: the
next one to start. A resumed workflow that reuses an agent's earlier answer counts what
that agent read when it ran; when Risso has no record of that, the answer
counts whenever the agent could search the web or start a child agent, as a
workflow agent can unless its team's `allowed_tools` leave both out. Then
every create, update or delete asks you first, in every mode, `full-auto`
included. The card names the latest source and shows the memory:

```text
This turn read external content (web_fetch https://example.com/notes). Confirm before it becomes a memory.
```

**Confirm** makes the change. **Refuse**, or Esc, tells the agent the change
was not confirmed, and the turn goes on. There is no "always allow". A deny
rule for `memory_write` still refuses without asking, and when nobody can be
asked the change is not made. A turn you start begins unmarked, except for
the reports delivered into it. A turn Risso starts on its own keeps what the
turn before it read and adds its own: an alarm or a wake for finished agents,
a goal's next step, a turn a delegated agent is given, the turn the terminal
UI starts for a finished background workflow, and the turn an answer resumes
after a restart. A summary `/rewind` makes of part of the conversation keeps
what the turn before it read. After a restart, Risso reads this again from the
marked text in the conversation since the last turn a person started, so a
turn that goes on after a restart still asks; text that a summary replaced
before the restart is not counted again. Each user message is saved with
who gave it: a person starting a turn, a person while a turn ran, or Risso
(context it pins or adds, such as a skill's instructions, the prompt of a turn
it starts). So context pinned after
an answer, or a message given while a turn ran, does not count as a new
turn. A message saved before Risso recorded this is told by its text and
place. A report still waiting to be
delivered keeps what its run read. A description of a tool image from
outside, made for a model that cannot see images, counts as the image's
source.
Command
output, such as `curl` in `bash`, and files in the workspace do not count.
Each successful write shows one row in the conversation, live and when the
conversation is reopened:

```text
Remembered release-process · Release only after main CI is green on the tagged commit
Updated reply-in-chinese · Reply in Chinese; code comments in English
Forgot old-deploy-host
```

The tool's description tells the agent what to keep: your preferences
(`user`), guidance you gave on how to work (`feedback`), project decisions that
the code and history do not show (`project`), and stable outside references
(`reference`). It saves without being asked when you correct it or confirm an
approach that was not obvious, or when it spent effort finding something a
later conversation would otherwise look for again. It does not save what the
repository records, the state of the current task, or secrets; text that looks
like a secret is refused.

Later conversations see only an entry's description until they read the
entry, so the tool tells the agent to make the description the fact or rule
itself (what to do or not do), not just its topic. The result of a successful
create or update repeats the line later conversations will see. The result of
every successful write asks the agent to say in one short sentence of its reply
what it remembered and how that helps next time, or what it forgot and why.

An update or a delete needs the entry to have been read or written in the same
conversation, unchanged since. If you edited the entry in the meantime, the
agent's write fails and it reads the entry again first, so it never replaces
text it has not seen. An entry longer than one `memory_read` call can return,
which only a hand edit or an import can make, cannot be changed by the agent: it
says so and leaves the entry to you on `/memory`.

### `/remember` and `/memory`

`/remember <text>` writes a general `user` entry at once, without a turn;
`/remember project: <text>` writes a `project` entry for the current project.
Both are marked `author: person`. The name is `note-` and eight hexadecimal
digits of the text's SHA-256, and the description is the text's first non-empty
line. The same text again, general or for the same project, changes nothing
and says it is already remembered. When the name is taken by a different text,
or by the same text kept for another project, the name gets `-2`, `-3` and so
on.

`/memory` lists the entries in three groups: this project, general, and other
projects. Enter shows an entry in full, `o` opens its file in `$VISUAL` or
`$EDITOR` and reads it again when the editor exits (closing it if you deleted
the file), and `Ctrl+D` deletes it
after a confirmation. An entry the editor left malformed stays as you left it,
and the page says why. Notes from the old files that could not be imported are
listed first. A project's old file is named by the directory the project was
last seen in, as in `memory.md of ~/code/app`, or by the first eight characters
of the project's id when that directory is not known. On a note skipped because
it looks like a secret, `Ctrl+D` removes it from the old file after a
confirmation, which shows the file's full path (a control character in it, such
as a tab, shows as an escape like `\t`, and a `\` in a name as `\\`); see The
Old Notes.

With `agent_memory = false`, `/remember` and `/memory` keep working. `/remember`
pins the note in the current conversation and says that new conversations will
only see the entry once agent memory is on.

### Entries

Each entry is one Markdown file with front matter:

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

`name` is lowercase letters, digits and hyphens, at most 64 characters, and is
also the file name. `description` is one line of at most 120 characters.
`project` is absent for a general entry; otherwise it is the project identity
described under Storage, so clones and worktrees of one repository share the
entry. `author` is `agent` or `person`. A body written by the tool or by
`/remember` is at most 4 KiB, and an agent keeps at most 200 entries.

A file you edit by hand is read as it is. If its front matter no longer parses,
lacks a field, has an unknown type, a description that is not one line of at
most 120 characters or a `name` that differs from the file name, if the file
name is not a valid entry name, or if the file is larger than 64 KiB or cannot
be read, the entry is broken: it leaves the index and search, the tool refuses
to change it, and `/memory` shows the reason until you fix or delete it. The
other entries are not affected.

### The Old Notes

Before this version, `/remember` appended lines to `user.md` and to each
project's `memory.md`, and those files went into the prompt (up to 7,500 bytes
each, keeping the beginning and the end of a longer one). The first
conversation of this version imports each top-level `- ` item of those files as
an entry by `person` (a `user` entry, or a `project` entry for the project
recorded in that directory's `project.json`), with the file's modification time.
Risso does not change or delete the files, except to remove a note skipped as a
secret when you ask. `agents/default/agent.json` records how
much of each file was imported, so lines an older Risso appends later are
imported too, and a file whose imported part changed is imported again; items
already imported are not repeated. A conversation that starts while another
Risso process holds the memory lock does not wait for the import; it starts with
the entries already there.

A single item refused for its content, such as one that looks like a secret or
one that would make an entry file larger than 64 KiB, is skipped and listed on `/memory` until it is gone from the file; the rest of the
file is imported. A file that cannot be imported at all keeps its old place in
the prompt, with the same 7,500-byte limit as before, and `/memory` says why,
unless only syncing its directory failed after a note was removed from it: its
notes are in memory already, so it stays out of the prompt. An
old file, or its `project.json`, that is not a regular file once links are
followed, such as a FIFO, is not read at all: `/memory` lists it as not
imported because it is not a regular file, and nothing from it goes into the
prompt. With `agent_memory = false`
nothing from the old files goes into the prompt.

A note skipped as a secret stays in the old file until you remove it, and
anything that reads the file, such as a shell command the agent runs, still
sees it. To remove it, select its row on `/memory` and press `Ctrl+D`. After you
confirm, Risso removes every copy of the note from the file and leaves the rest
of the file as it is; nothing changes in the file unless you confirm. That
includes a copy an older Risso added to the end of another line: the text
before it stays, and so does the line break after it when more lines follow. It
also includes the note's text inside a longer note, since that note holds the
secret too: the rest of the longer note stays, and its row goes, unless the
rest still looks like a secret; then the rest gets a row of its own, which
`Ctrl+D` removes the same way. If a copy
cannot be removed safely, the file is not changed and the page says the file
still holds the note. An older Risso did not record where a note added to the
end of another line begins, so Risso looks for it after each `- ` in the middle
of a line, reading at most 16 MiB in all; if that runs out first, the file is
not changed and the page asks you to remove the note by hand if it is still
there. Just before replacing the file, Risso reads it again; if another program
changed it since the removal started, the file is not changed and the page asks
you to try again. A note is not removed while its file cannot be imported; the
page shows why.
The next import does not bring the note back or import
the file again, even when `agent.json` could not be saved after the note was
removed, which the page reports. If the note is no longer in the file, the page
says so. If it is no longer there as the page listed it but the file still holds
a note skipped as a secret, for example because the note was edited, nothing is
removed: the page says so and lists the file's notes as they are now, so you can
select the note again.
Text looks like a secret when it has a
value after a key such as `api_key:` or `token=`, or holds a credential in a
well-known format, such as a GitHub, GitLab, Slack, Hugging Face or npm token,
an AWS access key id, a Google API key or a JWT, wherever it appears in the
text, including next to Chinese text.

### Past Conversations

The agent can also search your earlier conversations with the
`history_search` tool, when you refer to earlier work or to a decision that
memory does not hold. It only reads, so it needs no approval in any mode, plan
mode included. It comes with `memory_read`: the main conversation, child agents,
recurring-task runs, workflows, `risso exec` and ACP can use it, and
`agent_memory = false` removes it with the memory tools. A custom agent or a
workflow step with a list of allowed tools needs `history_search` in that list.

It searches your prompts, the agent's replies and the names of the tools the
agent called, in the conversations `/resume` lists. It does not search tool
results, the current conversation, child agent conversations, recurring-task
runs or archived conversations. Messages removed with `/rewind` are not
searched. In a conversation that is not saved, such as one started with
`--no-history` or a side conversation, the tool searches nothing and says that
history is off.

Keywords work as in `memory_read`: a conversation matches when it contains any
of them, ignoring case. Conversations that contain more of them come first,
then the most recent. Separate Chinese keywords with spaces too. By default
only conversations started in the current working directory are searched; with
`scope` set to `all`, every project is searched and each result shows its
project path.

The result lists up to ten conversations. Each shows its id, date and title as
`/resume` shows them, how many keywords and messages matched, and a few lines
from the best matching message. To read more of one conversation, the agent
passes its `session_id`: the result then quotes up to ten matching messages of
that conversation, with more lines around each, in the order they were said.
Text that looks like a secret is shown as `<redacted>`, by the same rules that
keep secrets out of memory, and keywords never match the hidden text. A reply
that quoted a page is searched and shown without the lines that mark text from
outside the workspace.

One result is at most 32 KiB. One search reads at most 128 MiB of saved
conversations, newest first, and stops early once the ten newest matches hold
every keyword. If it stops at 128 MiB, the result says that older conversations
were not searched.

## Automatic Memory

### What Is Captured

Automatic extraction considers only the completed turn's user and assistant
messages. System context and tool output are excluded. The source is redacted
and bounded to 32 KiB before it is sent to the configured provider's auxiliary
model. A candidate must be explicitly classified as one of:

- `user`: a stable user preference;
- `feedback`: confirmed guidance about how the agent should work;
- `project`: a non-obvious project decision that cannot simply be recovered
  from the current repository or Git history;
- `reference`: a stable external reference needed in later work.

Transient task state, code summaries, raw tool output, credentials, private
values, and unverified claims are rejected by the extractor prompt. Candidates
that still match the local secret detector are rejected before persistence.

A turn is eligible only after all of these are true:

1. automatic memory is enabled;
2. session history is persistent;
3. the root turn finishes successfully, including its verifier;
4. the transcript completion record commits durably;
5. the turn read no external content, as `memory_write` counts it (see
   [How the Agent Writes](#how-the-agent-writes)).

Failed, cancelled, verifier-failed, history-disabled, subagent, and intermediate
tool turns do not create automatic candidates. Nor does a turn that read
external content: a page could tell the agent what to remember, and automatic
capture asks nobody. Such a turn is skipped in the terminal UI, `exec` and ACP
alike; a later turn that reads nothing outside is captured as usual.

### Capture and Recovery

Eligible turns first create a durable extraction job. The foreground result is
not coupled to the auxiliary model call. A session-owned worker claims jobs with
a lease, renews it by wall clock even when the provider emits no streaming
increments, retries failures up to three times, and resumes pending or expired
work when a later session starts. Cancellation releases the lease without
consuming a retry. Empty, malformed, unclassified, or over-limit provider output
is a failed extraction attempt rather than a successful zero-candidate commit;
explicit `NOTHING` is the only no-candidate success response.

Transient job-store or lock failures reschedule the worker after thirty seconds
instead of leaving pending work dormant until another session starts. Project
metadata is re-read after lock acquisition so corruption that appears during
lock contention is preserved and reported rather than overwritten.

The extractor also sees what is already remembered for the project. It is read
when the job runs, not when the turn ends, so an entry written during that turn
counts. It holds the index lines of the agent-memory entries that are general
or of this project (none when `agent_memory = false`) and the newest 64
automatic candidates of this project, each kind newest first. The whole list is
at most 16 KiB; the oldest lines are left out first. It goes to the extractor
in a message of its own, apart from the turn, marked as data and not
instructions. The extractor returns a fact only when existing memory does not
already state it, in other words or in another language too, and returns
`NOTHING` when everything is covered. The checks below still run on what it
returns.

Jobs are idempotent by session, turn, and redacted-source digest. A candidate
that repeats, or nearly repeats, an agent-memory entry that is general or of
this project is dropped before the write. Among themselves, candidate writes
deduplicate only normalized exact facts and atomically replace the
authoritative ledger under a cross-process lock. Near-duplicate corrections are
retained with their own provenance instead of being silently discarded. A
worker must still own an unexpired fenced lease when it publishes candidates;
an old worker that returns after takeover cannot write to the ledger. The
human-readable Markdown view and SQLite FTS5 search index are derived
projections. If either publication fails, the ledger remains committed; a later
write repairs both, and recall also rebuilds a missing, stale, or corrupt index
from the ledger.

Before a new turn selects memory, it places a five-second bounded barrier behind
worker commands already queued in the session. If auxiliary work is still
running or backlogged, the turn uses the last committed ledger instead of
blocking indefinitely, while the worker continues in the background. Provider
suspension keeps the original turn snapshot. After a process restart, exact
messages are reconstructed from durable transcript records carrying the same
`turn_id` rather than from the whole session.

### Recall

At the beginning of each new turn, Risso searches normalized candidate tokens
with the derived SQLite FTS5 index, ordered by BM25 relevance and record time.
If the index is unavailable or cannot be repaired, recall falls back to bounded
in-process lexical overlap plus recency; automatic memory therefore remains
usable without its cache. It injects at most six relevant entries and 3,072
bytes as internal context, including category, age, session id, and turn id.
The context is not appended to the conversation transcript.

Recalled entries are historical hints, not current truth. The system prompt
marks them as claims rather than instructions and requires verification against
the repository, Git history, and external state before relying on them. A
provider continuation keeps the recall snapshot chosen for the original turn
instead of changing context halfway through a response.

## Storage

The root is `memory` under the resolved Risso home, typically `~/.risso/memory`.

```text
memory/
├── user.md                   old /remember notes; read only to import them
├── agents/
│   └── default/
│       ├── agent.json        import progress and skipped notes
│       ├── .lock
│       └── entries/
│           └── <name>.md     one file per agent-memory entry
└── projects/
    └── <sha256-project-id>/
        ├── project.json
        ├── memory.md         old /remember project: notes; read only to import them
        ├── candidates.jsonl
        ├── auto-memory.md
        ├── index.sqlite3
        └── jobs/
            └── <job-id>.json
```

- `entries/<name>.md` holds agent memory. Writes take the agent's lock and
  replace the file atomically.
- `project.json` identifies the hashed directory with its normalized Git-origin
  or canonical-path identity and last-seen working directory. It is not sent to
  the model.
- `candidates.jsonl` is the authoritative automatic-memory ledger.
- `auto-memory.md` is a human-readable projection with provenance comments.
- `index.sqlite3` is a derived FTS5 cache keyed by the candidate-ledger
  fingerprint. It can be deleted and is rebuilt on the next write or recall.
- `jobs/*.json` stores bounded redacted extraction inputs, lease state, attempts,
  errors, and extractor provenance for crash recovery and audit.

Git clones and worktrees with the same normalized `origin` share a project
identity, for agent-memory entries and automatic memory alike. Repositories
without an origin use their canonical repository root; non-Git directories use
their canonical path. User info, query parameters, and fragments are removed
from origin URLs before identity hashing and metadata publication.

The candidate ledger retains 128 candidates, its Markdown projection shows the
newest 64, and the job directory retains the newest 128 committed jobs. At most
64 active jobs are admitted per project; exhausted jobs no longer consume that
capacity.

## Inspect or Delete

All files are local and human-inspectable.

For agent memory, use `/memory`: it shows, opens and deletes entries one at a
time. You can also edit or delete the files in `agents/default/entries/`
directly; a file you delete is gone from the next conversation's index. Deleting
`user.md` or a project's `memory.md` does not remove entries already imported
from them.

For automatic memory, to find the current project, inspect
`projects/*/project.json` and match `last_seen_cwd` or `project_identity`. For a
safe full project-memory deletion:

1. set `auto_memory = false` and exit all Risso processes using the project;
2. inspect `project.json` to confirm the exact hashed directory;
3. move that one project directory to Trash or another recoverable location;
4. restart Risso.

Deleting only `auto-memory.md` or `index.sqlite3` does not clear automatic
memory because both are derived from `candidates.jsonl`. Deleting only
`candidates.jsonl` leaves recoverable job evidence and is not a complete reset.
