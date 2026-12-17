<p align="center"><img src="https://rissoagent.dev/risso-mark.svg" alt="Risso, a friendly blue dolphin" width="120" height="120"></p>

# Risso Agent

Formerly Orca. Existing installs move over on first launch; see [Migrating from Orca](#migrating-from-orca).

[![Latest release](https://img.shields.io/github/v/release/echoVic/risso)](https://github.com/echoVic/risso/releases/latest)
[![npm](https://img.shields.io/npm/v/@blade-ai/risso)](https://www.npmjs.com/package/@blade-ai/risso)
[![MIT license](https://img.shields.io/github/license/echoVic/risso)](LICENSE)
[![Linux CI](https://img.shields.io/github/actions/workflow/status/echoVic/risso/runtime-contract.yml?branch=main&label=linux)](https://github.com/echoVic/risso/actions/workflows/runtime-contract.yml)
[![Windows CI](https://img.shields.io/github/actions/workflow/status/echoVic/risso/windows-ci.yml?branch=main&label=windows)](https://github.com/echoVic/risso/actions/workflows/windows-ci.yml)
[![GitHub stars](https://img.shields.io/github/stars/echoVic/risso)](https://github.com/echoVic/risso/stargazers)

Risso Agent is a DeepSeek-native coding agent for your terminal.

Give Risso Agent a task and it reads code, edits files, runs commands, verifies the
result, and keeps working until the task is done or it needs you. Use the TUI
for interactive work or `risso exec` for scripts and CI. Risso is built in Rust,
runs locally, and is MIT licensed.

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja-JP.md) · [Tiếng Việt](README.vi.md) · [한국어](README.ko-KR.md) · [Español](README.es-419.md) · [Português](README.pt-BR.md)

> **Naming.** Risso Agent is unrelated to projects that share its former name, "Orca", including the stablyai/orca desktop agent orchestrator, Plotly's `orca` package, and the GNOME Orca screen reader. This repository is the DeepSeek-native terminal coding agent at [rissoagent.dev](https://rissoagent.dev/).

[Website](https://rissoagent.dev/) · [Changelog](https://rissoagent.dev/changelog/) · [Releases](https://github.com/echoVic/risso/releases/latest) · [npm](https://www.npmjs.com/package/@blade-ai/risso)

![Risso Agent's first run: trust the workspace, then enter a DeepSeek API key](docs/demo.gif)

## Install

```bash
npm i -g @blade-ai/risso
```

Or install the native binary directly:

```bash
curl -fsSL https://rissoagent.dev/install.sh | sh
```

On Windows PowerShell:

```powershell
irm https://rissoagent.dev/install.ps1 | iex
```

When a native installer upgrades an existing Orca install, it keeps an `orca` command that runs Risso. Set `RISSO_NO_ORCA_ALIAS=1` before running the installer to skip creating the alias.

From a project directory, provision its restricted sandbox capability with:

```powershell
& ([scriptblock]::Create((irm https://rissoagent.dev/install.ps1))) -SetupSandbox
```

The npm package supports macOS, Linux, and Windows on ARM64 and x64. Prebuilt
archives are also available from [GitHub Releases](https://github.com/echoVic/risso/releases/latest).

Risso checks HTTPS certificates against the operating system's trust store, so a
company proxy's CA works once it is installed there. A minimal Linux system, such
as a slim container image, needs the `ca-certificates` package: with no CA
certificates at all, Risso cannot make any network request, plain HTTP included.
[Configuration](https://rissoagent.dev/docs/#configuration) covers `SSL_CERT_FILE`
and `SSL_CERT_DIR`.

On Windows, Risso prefers PowerShell 7 and detects its standard installation
path even when it is absent from `PATH`. Restricted sessions fall back to
`cmd.exe` when PowerShell 7 is unavailable. Windows PowerShell 5.1 remains an
explicit option only for modes that do not require AppContainer isolation.
Protocol command arrays are launched as native Windows argv without shell
re-parsing; legacy string commands use the resolved shell dialect.

## Migrating from Orca

On the first interactive launch after upgrading, choose **Migrate now** when prompted. Risso moves the default `~/.orca` directory to `~/.risso`, including settings, credentials, sessions, history, tasks, goals, and memory. It leaves a compatibility link at `~/.orca`. An explicit `RISSO_HOME` or `ORCA_HOME` keeps your configured home in use.

Run `risso migrate` to start manually, resume an interrupted move, or repair a migrated home. Use `risso migrate --dry-run` to preview the move and `risso migrate --rollback` to move the default home back. Use `risso migrate --yes` for scripted migration with non-interactive input.

With no explicit override, `<home>` is `~/.risso` once Risso has created or migrated it. Otherwise it is `~/.orca` while it resolves to a directory other than Risso’s compatibility link, and `~/.risso` otherwise. An override uses `RISSO_HOME` first, or `ORCA_HOME` if `RISSO_HOME` is unset. A blank override selects the default.

If an unmarked `~/.risso` contains files, migration merges them into the Orca home before moving it. If `~/.risso` is already a Risso home and an older Orca has left a real `~/.orca` directory, migration merges the other way. The active home wins at each clashing path. The command prints each clashing relative path and stores the losing entries in `<home>/merge-backups/<YYYYMMDD-HHMMSS>[-N]`. Rollback leaves the backup in place. If a file or unsupported link blocks `~/.risso`, close Risso, move a blocking file or link to a safe location, or fix the directory permissions, then retry the migration.

If you still have the npm bridge, run `orca migrate`. `--rollback` records a dismissal so the startup offer does not return. To go back to the 0.5.x npm package, first run `orca migrate --rollback` or `risso migrate --rollback`, whichever command you have. Then run `npm install -g @blade-ai/orca@0.5`. To stop 0.5.x from offering the bridge again, set `update_check = false` in `~/.orca/config.toml`.

After you choose **Migrate now** through the npm bridge, Risso starts the package switch once migration succeeds. On macOS and Linux, it exits with “Done. Start Risso with `risso`.” after the switch completes. On Windows, it prints “Upgrade started.” The installer finishes in the same window after Risso exits. Keep the window open until npm prints its result, then run `risso`. `orca migrate` leaves the npm package in place. Use the two commands below to switch manually.

If you installed Orca 0.5.x on Windows with the standalone installer, run `irm https://rissoagent.dev/install.ps1 | iex` in PowerShell to upgrade. The update offered inside Orca 0.5.x may fail to start the new installer.

If you installed Orca 0.5.x with npm, use the switch commands below in place of the plain install command. A leftover 0.5.x binary can still run through the compatibility link. Remove it after upgrading.

A project with only `.orca/` keeps writing new project files there. Rename that folder to `.risso/` to switch.

- In 0.6.x, `RISSO_*` variables take precedence and `ORCA_*` variables are still read as fallbacks.
- Use `.risso/` for project state. Risso still reads `.orca/` for compatibility.
- The `orca` alias works through 0.6.x when installed by a native installer or the npm bridge. Start new scripts with `risso`.
- To switch npm packages manually, install the new package first. Removing the bridge also removes the npm-provided `orca` alias.

```sh
npm install -g @blade-ai/risso@0.6
npm uninstall -g @blade-ai/orca
```

## Use

```bash
export DEEPSEEK_API_KEY=sk-...

risso                                      # open the terminal UI (Full Access by default)
risso --yolo                               # start with Full Access (full-auto)
risso --yolo --continue                    # resume the latest session with Full Access
risso exec "fix the failing test"          # run headlessly
risso exec --yolo "finish the task"        # run headlessly with Full Access
printf '%s' "$INSTRUCTION" | risso exec   # keep arbitrary prompt text out of argv
risso exec --verifier "cargo test" "fix it" # verify before finishing
risso exec resume SESSION_ID "continue"    # resume a headless session
risso exec resume --last "continue"        # resume the most recent session
risso exec resume SID --resume-at MID "continue"  # resume up to a message boundary
risso --resume [SESSION_ID]                # resume a saved conversation
risso --fork SESSION_ID                    # fork a saved conversation
risso rewind --at MID --dry-run            # preview a file/conversation rollback
risso acp                                  # connect an ACP client
risso app-server                           # serve the JSON-RPC app protocol
risso --plan exec --json -C ./project "inspect it"  # read-only JSONL run
risso doctor                               # check the key, trust, and sandbox locally
risso doctor --online                      # also ask the provider whether it accepts the key
```

On Windows PowerShell, set the key with `$env:DEEPSEEK_API_KEY = "sk-..."`;
the `risso` commands are the same. The positional prompt form remains
supported. When the prompt may contain tokens that a task later searches for or
kills in the process table, pipe it on stdin so it is not exposed in `risso`'s
command line.

Risso also offers opt-in [shared ACP sessions](docs/acp-daemon.md) on Unix
(`risso daemon`, `risso attach`, and `risso acp-bridge`),
[file-defined subagents](docs/subagents.md), and
[persistent terminal output pages](docs/architecture/adr/0006-unified-exec-terminal-service.md).

### The terminal UI

Run `risso` in a project. The first run in a folder asks you to trust it or
continue untrusted: trust lets Risso load the project's configuration,
instructions, skills, agents, and workflows, and never enables or bypasses the
OS sandbox. Then type a task and press `Enter`.

New TUI sessions default to Full Access (`full-auto`, also called yolo) when no
mode is configured. An explicit `--mode`, `RISSO_MODE`, or user config mode takes
precedence. Resuming keeps the conversation’s saved mode; use `--yolo` to force
Full Access on resume. Headless `exec` and shared daemons default to `auto-edit`.

- **Mention and command.** `@` mentions files, skills, plugins, and MCP
  resources; `$` inserts a skill; `/` opens the command menu; `?` lists every
  key. `Ctrl+V` attaches a clipboard image.
- **Follow along.** Replies are marked `●`, reasoning collapses to one
  `⋯ thinking` line, and each tool call shows its output under a `│` rail.
  `Ctrl+O` expands the latest collapsed output and `Ctrl+Shift+O` all of them.
  The status bar shows the approval mode, the model and reasoning effort, the
  context left, and usage.
- **Steer a running turn.** `Esc` first closes an open slash menu or
  `@` mention popup. It interrupts the turn only when neither is open. `Enter` queues a follow-up for
  the next turn, `Ctrl+Enter` sends it into the running turn (in terminals
  with the kitty keyboard protocol), and `Ctrl+B` moves the turn to the
  background unless it has subagents running inside the TUI.
- **Approve tool calls.** A call that needs approval turns the input into an
  approval panel: allow once, allow this exact call, allow the tool for the
  session, or deny. `Esc` denies; once a computer call has run in the turn, it
  stops the whole turn instead. On a window panel, press `4` to keep the
  window and let Risso continue. An MCP tool can also be always
  allowed, alone or with its whole server, as a rule saved to your config. `Shift+Tab` cycles
  `suggest` → `auto-edit` → `full-auto` → `plan`. While waiting for approval,
  `Shift+Tab` opens Full Access confirmation directly. Confirming applies
  `full-auto` without waiting for the turn to finish; answer the original
  pending request once to continue. The next tool call uses the new policy,
  while tools already admitted and subagents already launched keep their
  original policy. Mode changes are recorded in the current conversation and restored on resume;
  they do not change the default mode in your config.
- **Background work.** `/tasks` shows the tasks dock under the conversation,
  where background turns, subagents, commands, monitors, and workflow children
  appear. In `/agents`, press `Enter` to open an in-process subagent's
  conversation. While it runs, `Enter` queues a message for it and
  `Ctrl+Enter` tries to steer its current turn. Finished conversations are
  read-only. Press `s` in `/agents` to stop a running subagent. Other tasks offer
  a transcript and controls such as resume or retry when available. Risso
  can continue with background subagent results while you are idle.
  `/workflows` keeps the workflow run tree.
- **MCP servers.** The servers in your config connect in the background as
  soon as the TUI opens. `/mcp` shows how each stands, with its tools and
  prompts, and reconnects, logs in, or logs out; each MCP prompt runs as a
  slash command, `/mcp__<server>__<prompt>`.
- **Computer use on macOS.** On macOS 14 or later, the main TUI session can
  inspect and operate other apps to check a UI or work without a command-line
  interface, or work in an app you name. App grants work for one call, the
  session, or future sessions. Outside `full-auto`, windows you already had
  open ask separately; app grants do not cover them. Press `4` to keep a
  window and let Risso continue (Esc can stop the whole turn). Password entry
  asks separately unless a qualifying whole-tool rule preapproves it. Window titles appear only for apps used
  this session. See
  [Computer Use](https://rissoagent.dev/docs/#computer-use) for system permissions
  and foreground switching.
- **Plan, goals, and recap.** `/plan` investigates read-only and ends with a
  plan to approve; `/goal` sets a persistent objective; `/recap` summarizes the
  session, and Risso writes one itself when you return after a quiet spell;
  `/side` opens a side conversation for a quick question.
- **Sessions.** `/new` and `/clear` start a conversation and show the centred
  welcome. Open or close the console with `Ctrl+T` or `/console`.
  `Ctrl+S` searches conversations in Threads when the console is visible and in
  Sessions when it is hidden,
  unless an open command page uses `Ctrl+S` itself, as Goals & workflows does to stop a run.
  `/resume` also opens Threads search in the console. With the console hidden,
  it opens Sessions for the current project, with fork, rename, archive, delete, and copy ID.
  `Ctrl+A` shows all projects. Other commands include `/fork [name]`, `/rename [name]`, `/model`,
  `/config`, and `/copy [N]`. Model and reasoning-effort choices are saved to
  the user `config.toml`, so new sessions use them too. `/status` reports the effective execution profile,
  shell sandbox, and permission profile. `Ctrl+L` clears the screen but keeps
  the conversation, and on exit Risso prints the `risso --resume <SESSION_ID>` (or `orca --resume <SESSION_ID>` on a legacy launch)
  command.
  Use `risso --resume <id>` to reopen an archived conversation, even if it is
  compressed. You can reopen the same archive more than once. `/compact`
  compacts the model's context and leaves the visible conversation history in
  place.
- **Rewind.** `/rewind` (alias `/checkpoint`, or `risso rewind --at MID`)
  lists the session's user turns and can restore files to their state before a
  chosen turn, rewind only the conversation, do both, or replace one side of the
  boundary with a model-written summary. Before each `edit` / `write_file`
  Risso stores the file's pre-image in a content-addressed checkpoint; the most
  recent 100 stay file-restorable, edits made by bash or other processes are
  reported as untracked and never restored, and an interrupted restore can be
  rolled back from its journal.

The [Terminal UI guide](https://rissoagent.dev/docs/#terminal-ui) walks through
the screen and every key.

The agent keeps its own memory across conversations: it saves your
preferences, corrections and project decisions with `memory_write`, every
conversation starts with an index of the entries that apply, and `/memory`
lists, opens and deletes them. `/remember` saves an entry yourself, and
automatic project memory stays on for recorded sessions. See
[Memory](docs/memory.md) for capture, recall, storage, privacy, and deletion.

### Alarms

Send Risso a message like “Check this CI run in 10 minutes.” The main agent uses
its `alarm` tool to set a one-time reminder for itself with a note and a time
from 1 minute to 7 days ahead. A conversation can have up to 20 pending alarms.

When an alarm fires, you see an `Alarm due` row with its note. If the alarm
wakes an idle conversation, the agent is asked to say first which alarm fired.
During a running turn, the agent gets the alarm at its next step. Alarms run
only in conversations open in the terminal UI. If you quit or switch
conversations with alarms pending, Risso shows how many it paused. When you
resume, an overdue alarm wakes the conversation after its history appears. If
you open it by title at startup, it waits for your first message.

The tasks dock shows the next alarm or recurring task, for example
`◷ 14:32 · note · 2 more`. Open `/schedule` to list both, type to search,
or use `Ctrl+D` to cancel an alarm with confirmation. After 20 alarm wakes
in a row without a message from you, Risso holds alarms until you send a message
or press `Enter` in `/schedule`.
Interrupting a turn with `Esc` also makes due alarms wait for your next message.
Pressing `Enter` in `/schedule` can release that hold too. Notifications for the
20-wake limit follow your existing settings.

Subagents and side conversations cannot set alarms. While a side conversation
is open, alarms cannot start a new main turn. A main turn already running can
still receive them. Alarms are unavailable in `risso exec`, the app server, ACP,
and the daemon. Orca 0.5.25 through 0.5.30 can open conversations saved with
alarms and ignore the alarms. Older versions refuse to open them because they
were saved by a newer version.

### Recurring tasks

Ask Risso to do something on a timetable, such as “Summarize yesterday's local
commits every weekday at 9.” The main agent proposes it with the `schedule`
tool. Set an interval in minutes, hours, or days, or pick a time on chosen days
of the week. Confirm a new task or a proposed change on a card that shows the
name, timetable, next three runs, mode, and prompt. The card opens in every
approval mode, and Risso saves the proposal only when you confirm it.

With `auto-edit`, the run can edit project files in a trusted workspace, and
its shell commands have no network access. A `full-auto` run has full access,
which the card calls out. Each run starts a fresh agent with the task's prompt
and without inheriting the main conversation's history. The agent cannot ask
for input or approval. An operation that needs approval ends the run as failed.
A run cannot start a command with `lifetime: "workspace"`, and anything it
starts in the background is stopped when the run ends.
When there is a report, it appears as a note in the main conversation. The main
agent reads it with its next request, and the note itself starts no turn.

In `/schedule`, select a task and press `Ctrl+S` to pause or resume it,
`Ctrl+R` to run it now if it is idle, or `Ctrl+D` and confirm to delete it.
A running task appears as `<task name> · scheduled` in `/agents`, the dock,
and the console's Overview. You can open its conversation, send it a message,
or stop it like any other agent. By default, a task pauses after three failed
runs in a row, and Risso stops any run that reaches 30 minutes.

A task's detail ends with `Records: <n> runs · <size>`, the size of its
history and its runs' conversations. Press `Enter` on a task to list its runs,
newest first, twenty at a time; the next twenty load when the selection reaches
the end. The selected run's detail shows its due, start, and end times, its
outcome and reason, duration, tokens, and cost, whether it made up a missed
run, how many background commands were stopped when it ended, and the size of
its conversation. Press `Enter` on a run to open its conversation and `Esc` to
come back. A run under way can be written to as in `/agents`; an ended run's
conversation is read-only.

On the runs page, `Ctrl+D` clears the task's history after you confirm. It
removes the run records and their conversations, keeps a run under way and any
report not yet delivered, and leaves the task, its notes, and its state as
they were.

Tasks run only while their conversation is open in the terminal UI. Reopening
the conversation makes up at most one missed run per active task. If the
computer sleeps, a run under way is stopped as interrupted when it wakes, with
the reason `The machine slept for N min`, and each task whose time came during
the sleep runs once to make up for it. A run's time limit counts only waking
time. Switching conversations or quitting stops runs under way. Recurring tasks are unavailable
in `risso exec`, the app server, ACP, and the daemon.

### Use Risso from Pilion Browser

[Pilion Browser](https://github.com/echoVic/pilion-browser) is a desktop browser that works as an ACP client. The built-in **Orca** preset forwards `DEEPSEEK_API_KEY` and exposes its own tabs to Risso as MCP tools (`browser_snapshot`, `browser_screenshot`, navigate, click, type) with approval-before-action and human takeover. Installers for macOS, Windows and Linux are on the [Pilion releases page](https://github.com/echoVic/pilion-browser/releases).

When `orca` is available, the built-in **Orca** preset runs `orca --mode=acp`. A native upgrade from Orca can keep that alias. The `@blade-ai/risso` package installs only `risso`, and the npm switch above removes the `@blade-ai/orca` bridge. After switching, in Pilion’s Agent settings, add a custom local command for `risso --mode=acp`: set the command to `risso` (or its absolute path) and the arguments to `["--mode=acp"]`.

Without an `orca` command, Pilion's Orca preset installs and runs its own pinned `@blade-ai/orca@0.4.31`, an older Orca that uses `~/.orca`. Use the custom command above after switching. Pilion forwards only allowlisted environment variables to custom commands and excludes the API key. Keep the key in `<home>/auth.json`, or set it in the command's env field.

## What it does

- Uses DeepSeek's reasoning and tool-use semantics directly, with SSE streaming,
  prefix-cache-friendly prompts, automatic context management, and retry logic.
- Reads, searches, edits, and writes code; runs shell commands; and can verify
  the result with a command you choose. `bash` is the only command entry point,
  and every command it starts belongs to the task rather than to the tool call:
  a long build, a CI watch, or an interactive PTY session keeps running after
  the call returns. `yield_time_ms` bounds only how long the call waits, while
  `timeout_ms` is the sole caller-side execution deadline. `task_read_output`,
  `task_send_input`, `task_wait`, and `task_stop` continue, feed, wait for, and
  stop a command by its `task_id`. A background supervisor settles exited or
  stopped sessions without polling and injects one bounded completion
  notification before the next model turn.
- Asks one to four structured clarification questions in interactive TUI
  sessions, including described choices, optional previews, and multi-select
  answers.
- Gates risky actions with `suggest`, sandboxed `auto-edit`, full-access
  `full-auto`, and read-only `plan` modes, plus per-folder trust.
- Saves local conversations with `--resume` for continuation and `--fork` for
  branching; `risso exec resume <SESSION_ID>` restores a headless session with a
  fresh budget scope, and headless exits print the exact resume command.
- Keeps large MCP, external, and web tool results in recorded sessions so the
  model can page through them with `read_file` or search them with `grep`.
  Set `apply_patch = true` under `[tools]` to enable multi-file patches.
- Gives synchronous subagents, async subagents, and workflow child agents a
  runtime-owned continuation id. A later `subagent` call can pass
  `resume_from` with that continuation id (or the originating task id) to append
  a new prompt to the same durable child conversation. Task/status output on
  TUI, ACP, JSONL, and headless surfaces includes the current attempt,
  checkpoint, resumable, and indeterminate state.
  Use `context: "fork"` on a new `subagent` call to start with the parent's
  completed DeepSeek history.
- Runs direct, nested, Workflow, hosted, continued, and recovered children
  through one durable execution scope per root task tree. The default 32
  execution leases are a capacity ceiling rather than a delegation target;
  accepted overflow queues without creating a worker, and parents waiting for
  children yield their lease before re-entering the fair queue.
- Keeps up to four active child summaries visible in the conversation and up to
  eight durable activity entries per child. `/agents` opens live subagent
  conversations where you can queue or steer messages, and read-only
  conversations for finished subagents. `s` stops one while it runs. Other
  tasks offer resume, retry, or a follow-up where they support it.
- Learns a bounded set of durable project facts after successfully committed
  turns and retrieves only prompt-relevant facts on later turns.
- Runs with no implicit turn ceiling; optional `[budget]` limits
  (`--max-turns`, `--max-tool-calls`, `--max-cost-usd`,
  `--max-wall-time-secs`) bound an operation explicitly, and budget stops
  settle the current tool, create a checkpoint, and exit 4 with a typed
  terminal in the JSONL stream.
- Runs persistent goals without a fixed turn ceiling (a cumulative Goal token
  budget disables automatic continuation when exhausted), plus subagents and
  JavaScript workflows for longer tasks that need continuation or parallel work.
- Loads project instructions, skills, plugins, custom tools, MCP tools, and MCP
  resources after the workspace is trusted. Risso discovers nested `AGENTS.md`
  as files are read or changed and gives the model a catalog of available skills.
- Manages MCP servers with `risso mcp add`, `list`, `get`, `remove`, `login`,
  and `logout`: local stdio servers, and remote ones over streamable HTTP or
  legacy SSE that sign in with OAuth or a bearer token from the environment.
  Set `tool_loading = "on-demand"` on a server to load its tools as needed.
- Exposes stable JSONL, app-server, and Agent Client Protocol (ACP) contracts
  for editors, harnesses, and CI.

Configuration priority is CLI arguments, environment variables, trusted project
configuration, user configuration, then defaults. Run `risso --help` or `risso exec --help` for the full command
surface. User configuration lives at `<home>/config.toml`; trusted projects
can also provide `.risso/config.toml`, `AGENTS.md`, rules, skills, and workflows.

An unset or `auto` model uses `deepseek-flash` (DeepSeek-V4.1-Flash). Choose
`deepseek-v4-pro` with `/model`, `--model`, or `model = "deepseek-v4-pro"` in
`config.toml`; releases before 0.5.0 routed `auto` to Pro. Both models use a
1M-token context window and allow up to 384K output tokens. The retired
`deepseek-v4-flash` and `deepseek-v4-flash-vision-exp` names remain accepted
and normalize to `deepseek-flash`, including Flash pricing. DeepSeek thinking is
enabled explicitly: set `reasoning_effort` to `low`, `high`, or `max` (the
default) in `config.toml`, or use `RISSO_REASONING_EFFORT`.

Cost estimates follow DeepSeek's published prices, including the peak rate
that applies Monday to Friday from 01:00 to 04:00 and from 06:00 to 10:00 UTC
(Chinese public holidays are off-peak all day). Risso ships with the prices
current at release. At session startup, each process checks once whether cached
prices are missing or at least 24 hours old and, if needed, refreshes them from
[models.dev](https://models.dev) in the background. Set `refresh = false` under
`[pricing]` in `<home>/config.toml` to disable pricing refresh. To price a model
yourself, for example one served by another endpoint, set `input_cache_miss`,
`input_cache_hit`, and `output` (US dollars per million tokens) under
`[models."<name>".pricing]`; those prices apply at every hour. Both settings
are read only from the user configuration.

JPEG, PNG, GIF, and WebP inputs are accepted from ACP clients and the TUI with
every model selection. Flash consumes images directly; Pro uses Flash for
task-aware visual analysis before continuing with Pro. In the TUI, use `Ctrl+V`
to attach the current clipboard image (`Alt+V` is also available on Windows),
drag or paste image paths and `file://` URLs, or select an image through
`@file`. Each attachment appears as an atomic `[Image #N]` item that can be
deleted, cleared, queued, edited, and restored after a rejected submission.
`Cmd+V` works when the terminal forwards it as `Super+V`; terminals that
consume `Cmd+V` should use `Ctrl+V`. Clipboard reads run in the background, and
pressing Enter while one is pending waits for the image before submitting.
Place the cursor on an image item and press Enter to open its preview;
submitted images also render in the message area and can be clicked. The viewer
supports `+`/`-` zoom, arrow-key panning, `0` to fit, and Esc to close. Kitty
and Ghostty use the Kitty graphics protocol for native-pixel previews; iTerm2
and WezTerm use the inline-image protocol. Terminals without an image protocol,
including Apple Terminal, fall back to low-resolution true-color cells. SSH
sessions without a graphical clipboard should paste or mention a path on the
remote host. Inline attachments share a 5 MiB total limit. Risso keeps the Chat
Completions transport and fully replays any returned `reasoning_content` across
tool turns as required by DeepSeek.

More detail:

- [Documentation](https://rissoagent.dev/docs/) and the
  [Terminal UI guide](https://rissoagent.dev/docs/#terminal-ui)
- [Persistent Goal Mode](docs/goal-mode.md)
- [Memory](docs/memory.md)
- [Harness and app-server contract](docs/harness-contract.md)
- [Dynamic workflow design](docs/claude-code-workflow-parity.md)
- [Production roadmap](docs/production-roadmap.md)

## Reliability

- TUI, headless, ACP, and JSONL sessions use the same runtime host for turn
  ownership, cancellation, persistence, and terminal results.
- Goal and session storage run outside the async actor loop, so a slow disk or
  busy SQLite database does not freeze unrelated controls such as cancel or
  status.
- Cancelling a foreground turn also stops the subagent task tree it owns;
  unrelated detached work is left alone.
- SIGINT, SIGTERM, and SIGHUP stop a run like an ordinary exit, in
  `risso exec` from the moment it starts and in the TUI: running work and MCP
  servers are stopped, the session records how it ended, and the exit code is
  128 + the signal. Copies of one stop request that arrive together count
  once. On Windows, `risso exec` takes the console's Ctrl+C as SIGINT, and
  Ctrl+Break, a logoff or a shutdown as SIGTERM.
- Escape-driven cancellation commits one terminal child state and ignores late
  activity from the cancelled attempt, so a stopped subagent cannot flood the
  terminal while its parent returns to an interactive prompt.
- Continuation recovery is deliberately fail-closed. Risso restores only a
  digest-verified conversation checkpoint, never a Rust future or process
  stack. A tool admitted with unknown external side effects makes the
  continuation `indeterminate` until a later safe checkpoint covers its
  terminal result. Worktree continuations inherit the original path only while
  it still exists; retryable resumable attempts retain that path, and Risso does
  not silently recreate a missing worktree.
- The durable prompt queue and checkpointable child-agent continuation model
  project the same queued, resumable, indeterminate, and terminal state across
  TUI, ACP, JSONL, and Headless. Large ordinary-chat pastes remain compact in
  the composer but submit their complete text; Goal pastes are materialized
  under `<home>/attachments/<uuid>` in the [Risso home](#migrating-from-orca),
  with path validation and transactional cleanup before the Goal mutation commits. Alt+Up queue editing commits a
  revision-checked runtime delete, failed queue admission restores the prompt,
  and queued previews remain bounded instead of copying the full body per frame.
- Detached background workers never hold the terminal open, and they end once
  their task is gone or their lease is lost.
- Session switches start the replacement before closing the current runtime.
  Rename, fork, archive, and delete commit through revision-checked and durable
  paths, and stale events from a previous attachment are ignored.
- Runtime surface and platform contracts run in CI before release artifacts are
  built for macOS, Linux, and Windows.

## Community

- QQ group: `472309526`
- [Telegram](https://t.me/+11No1w5ZbTMyZTQ1)

## Related projects

- [blade-code](https://github.com/echoVic/blade-code) is a TypeScript coding
  agent with a CLI, a web UI, and a headless mode.
- [boss-skill](https://github.com/echoVic/boss-skill) turns one coding agent
  into an auditable team workflow, from PM through DevOps.
- [blade-agent-sdk](https://github.com/echoVic/blade-agent-sdk) is a
  session-first TypeScript SDK for multi-turn agents, streaming tools, MCP,
  and subagents.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before contributing. Open an issue first
for large or compatibility-sensitive changes.

- [Report a bug](https://github.com/echoVic/risso/issues/new?template=bug_report.yml)
- [Request a feature](https://github.com/echoVic/risso/issues/new?template=feature_request.yml)
- [Ask for help](SUPPORT.md)
- [Report a vulnerability](SECURITY.md)

## License

[MIT](LICENSE)
