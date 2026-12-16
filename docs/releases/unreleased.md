# Unreleased

The Risso 0.6.0 migration, terminal drawer, work location and branch switching changes are in the [v0.6.0 release notes](v0.6.0.md).

## Changes

- **A centred welcome.** The dolphin sits in the middle of the screen with the welcome text centred below it. The welcome also appears for every new conversation (`/new`, `/clear`, or a new thread in the console), not only at startup. A resumed conversation opens without it.
- **The console is easier to find.** The welcome's keys row names `Ctrl+T console`, the status bar shows `Console · Ctrl+T` while the console is closed, and `/console` opens or closes it. None of these appear when the terminal is too small for the console.
- **Recurring tasks and sleep.** When the computer wakes, a run under way is stopped as interrupted with the reason `The machine slept for N min`, and each task whose time came during the sleep runs once to make up for it. Occurrences inside the sleep are no longer recorded as skipped, and a run's time limit counts only waking time.
- **A run's background commands end with it.** Whatever its outcome, a run's background commands that are still running are stopped when it ends, and its record counts them.
- **A task's runs in `/schedule`.** A task's detail ends with `Records: <n> runs · <size>`. `Enter` on a task lists its runs, newest first, twenty at a time, with each run's times, outcome, reason, duration, tokens, cost, whether it made up a missed run, background commands stopped, and conversation size. `Enter` on a run opens its conversation and `Esc` comes back; an ended run's conversation is read-only.
- **Clearing a task's history.** `Ctrl+D` on the runs page, after a confirmation that says what goes, removes the run records and their conversations. A run under way and reports not yet delivered are kept.
- **`risso storage --include-scheduled-runs`.** Runs' conversations, archived or not, become candidates under the same age and quota policy as archived conversations, and are removed only with `--apply`; a run under way is protected. Without the flag none is removed, and the line that counts the kept ones names the flag.

## Fixes

- A conversation's shutdown now answers only after its owner lease is released, so archiving or compressing it right afterwards no longer meets a held lock.
- When the task index cannot be written as a run starts, the run ends at once as failed with the reason `could not write the task index: <error>` and its slot is free; before, it held the task's one run at a time until Risso restarted.
- On Linux and macOS, shell commands run again when the Risso home's path goes through a symlink, for example an account home under a symlinked `/home` or a `RISSO_HOME` that names a link. Since 0.4.27 such a command failed before it started, lately with `shell archiving requires a registry owner`. Links beneath the home are still refused.
- Tests that failed under load now wait for a state they can observe.

## Compatibility

Risso 0.5.34 to 0.6.1 open conversations saved by this version. They ignore the new count of stopped background commands, and a cleared history or a removed run conversation reads as before.
