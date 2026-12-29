# Break-it check

Before deleting a block's old tests, apply one deliberate regression at a time
and record which listed E2E, interface or unit cases catch it. A failure in a
harness or an old test alone leaves a gap. Keep the patches and raw results
outside the repository. The reviewed record goes in `docs/testing/cases/NN-name.break-it.md`.

Run `scripts/break-it/run.sh <worktree> <patch-dir> <suites-file> [patch-id ...]`
from the working checkout. **Always use a separate, clean, detached scratch worktree**
created with `git worktree add --detach`, never the working checkout. The runner sets
`CARGO_TARGET_DIR` to the scratch worktree's own `target/`. Give each run
exclusive use of that worktree and results directory.

- Store each Git diff as `<patch-dir>/<id>.patch`. Use letters, digits, `-` and
  `_` for IDs and suite names. Reserve `baseline` for an unpatched run. In the
  optional `index.md` table, column one is the ID (optionally with `.patch`)
  and column three describes the breakage.
- The suites file has one `name<TAB>arguments` row per suite. Blank lines are
  ignored. `#` starts a comment only at the start of a line, after optional
  whitespace. Quote arguments containing spaces as in a shell.
  Each suite runs `env -u NODE_OPTIONS cargo nextest run --locked --profile ci --retries 0 --no-fail-fast`
  followed by its arguments.
- Pass one or more case lists to `python3 -I scripts/break-it/classify.py <patch-dir> --lists <list> ... [--fates <file>]`.
  Rows start with `| BLOCK-E-001 |` (also `I`, `U` and `L`). Test names like
  `commands::cmd_e_003_run` map to the listed ID. The optional fates file has
  one `test_name<TAB>fate` row per old test. Each name must be unique and can
  be a nextest path (`module::test`) or a bare function name (`test`). The path
  takes precedence. Use `keep:CMD-U-002` for a U row in the supplied lists,
  `delete` for a test to remove or `other:turn` for another block.
  Unmapped failures appear as `unknown` and `harness_*` as `harness`.

## List B example

From the repository root, point `patches` at the folder containing the diffs
and `fates.tsv`. Adjust the suites to match the old tests in the inventory.
Include the approved draft for unit rows until they land in the case list.
The `ci` profile runs two test threads and gives a hung test 120 seconds
before termination. As in the pilot, each suite uses `--test-threads 10` so
other tests can make progress when a breakage leaves several tests hanging.

```bash
scratch=$(mktemp -d)
tree=$scratch/worktree
patches=/path/to/list-b-patches
git worktree add --detach "$tree" HEAD
printf '%s\t%s\n' \
    new '--test-threads 10 --test e2e --test interface' \
    libs '--test-threads 10 -p orca-tools -p orca-runtime -p orca-platform -p orca-core --lib' \
    old '--test-threads 10 --test cli_contracts' > "$scratch/suites.tsv"

scripts/break-it/run.sh "$tree" "$patches" "$scratch/suites.tsv" baseline
cat "$patches"/results/baseline.*.rc   # Check every suite returned 0 before continuing.
scripts/break-it/run.sh "$tree" "$patches" "$scratch/suites.tsv"
python3 -I scripts/break-it/classify.py "$patches" --lists \
    docs/testing/cases/03-commands-web.md \
    docs/superpowers/plans/2026-12-27-block2-tools/03-commands-web.md \
    --fates "$patches/fates.tsv"
```

Each run saves `results/<id>.<suite>.log` and `.rc` (exit code), `<id>.secs`
(elapsed seconds), `<id>.err` on apply failure and `<id>.done` on completion.
Omit IDs to resume unfinished patches. Supply IDs to rerun them explicitly.
After editing the suites file, rerun `baseline` and every ID explicitly or
clear `results/` and start again. Completion markers contain no suite settings.

A stop signal (SIGTERM, SIGINT, SIGHUP) stops the running suite first: the
runner waits up to about 15 seconds for nextest to stop its tests, then kills
what is left. If the suite still does not stop, the runner exits and keeps the
patch and the lock, as a hard kill does.

If a hard kill (or that case) leaves a patch or lock behind, first check that the runner
and its suite processes have stopped. Run `scripts/break-it/run.sh --restore "$tree"`
to remove patch additions and newly created empty folders, restore tracked
files with `git checkout -- .` and release the lock. Resume with the original
runner command. Recovery discards any tracked edits in that scratch tree.

The classifier writes `results/summary.md` and counts each patch once.
It lists baseline failures separately and excludes them from catches by binary
and test path. Exit 101 marks a build failure. Exit 100 requires a parsed
failure. Other nonzero codes and unparsed failures appear in the row's note
and the printed totals. Build failures take precedence over unexpected results,
then catches. Check the affected logs and rerun those IDs after fixing them.
Remove the scratch checkout with `git worktree remove "$tree"` when finished.

Run the tool self-test with `python3 -I scripts/break-it/selftest.py`.
