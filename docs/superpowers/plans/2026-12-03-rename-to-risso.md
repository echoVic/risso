# Rename Orca to Risso (v0.6.0) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship v0.6.0 under the name Risso (`risso` command, `@blade-ai/risso`, `~/.risso`, rissoagent.dev). Keep the GitHub repository and its stars. Move every existing Orca user over with a one-click, interactive migration that shows its progress, without losing configuration, sessions, history, tasks, goals or memory.

**Architecture:** Product names live in one new module, `orca_platform::brand`. The binary resolves the new name first and the legacy name second: for the home directory, project directories, environment variables, helper executables and the npm package. A new migration engine in `orca-runtime` does three things. It renames `~/.orca` to `~/.risso` in place, with no copy. It leaves a link at the old path. It rewrites the few files that store absolute home paths. The interactive TUI offers the migration at startup, before anything opens the home, and shows each step as it runs. `risso migrate` does the same from the command line. The old npm package `@blade-ai/orca` becomes a bridge that depends on `@blade-ai/risso`. Every 0.5.x client already polls that package for updates, so the bridge is what carries existing users across.

**Tech Stack:** Rust workspace (crossterm, rusqlite, serde_json, clap), Node ESM npm launchers, GitHub Actions release and Pages workflows, POSIX sh and PowerShell installers, Cloudflare DNS and Redirect Rules.

**Spec:** No separate spec. The Rulings section below records the decisions made with the user on 2026-12-03 (the name is Risso, the domain is rissoagent.dev, the repo and its stars stay, no trademark work, a one-click migration with interactive TUI progress, release as 0.6.x). Probe results amend the rulings in place, as the stage 2 recurring-tasks plan did.

## Status and handoff (2026-12-06)

The work moves to another computer here. Everything below is on `origin/feat/rename-risso` (the repo is `echoVic/risso`; see R1).

**Done.** Tasks 1-6 are committed:
- Task 1 (probes P1-P5): `43b53dd5`, `d9ac211e`, `20550872`, `367fb522`.
- Task 2 (brand module, `RISSO_` before `ORCA_`): `1ed50990`.
- Task 3 (`~/.risso` and project `.risso` resolution, sandbox deny lists): `c755cf0b`.
- Task 4 (child env under both names, secret scrub, update channel): `905b3ef8`.
- Task 5 (migration engine `orca_runtime::home_migration`, with `repair`): `743175d7`.
- The repo-name fix (`echoVic/risso`): `55fcfdf5`.
- Task 6 (`orca migrate` and the doctor row): `fbc455a5`.
- R12 (recorded working directories keep their values) was decided during Task 5.

**Decisions made in Task 6, beyond the plan:**
- A `RISSO_HOME` or `ORCA_HOME` override bypasses `migrate` entirely, even when that home holds `migrated-from-orca.json` (R3). Rollback under an override says to unset it first.
- A repair run follows the same confirmation rules as a migration. With nothing to repair it prints `Nothing to migrate…` plus the migration date and exits 0.
- A link the engine couldn't create is printed as `… not done (see the warning above)`, and the run ends with a line saying Orca 0.5.x won't find the data.

**Not verified yet. Do these first on the new machine:**
1. **Windows compilation.** Nothing in Tasks 5-6 has been compiled for Windows: `cargo check --target x86_64-pc-windows-msvc` failed in `ring` on the old Mac (no MSVC C headers). The Windows-only code is the junction link and its removal in `home_migration.rs`, `tasklist` parsing in `home_migration/processes.rs`, and `step_error`'s Windows messages. Run `gh workflow run windows-ci.yml --ref feat/rename-risso` (a branch push triggers no CI; only PRs to `main` and manual dispatch do) and read the result.
2. **The whole suite.** So far each task ran only the tests it touched, plus a few root-package contracts. Run `cargo nextest run --workspace --all-targets --locked --no-fail-fast --build-jobs 4 --test-threads 4` with a throwaway `HOME` outside `/tmp` (about 20 minutes). Task 3 changed the expectations in `tests/subagent_contract.rs`, `tests/workflow_runtime_contract.rs` and `tests/runtime_lifecycle_contract.rs` (fresh projects write `.risso`) without running them.
3. **The migrate command by hand.** With a throwaway home (`export HOME=$(mktemp -d …)`, unset `RISSO_HOME` and `ORCA_HOME`, `mkdir $HOME/.orca`), run `target/debug/orca migrate --dry-run`, `migrate --yes`, `migrate` (nothing to do), `doctor`, then `migrate --rollback --yes`. The exact commands are at the end of `.superpowers/sdd/2026-12-03-rename-to-risso/rename-task6.last.md`.

**Next.** Do Tasks 7-11 in order:
- Task 7: TUI startup prompt with live progress. Verify it in a real terminal (pty plus pyte), not only with synthetic key events.
- Task 8: binary name, alias notice, helper names.
- Task 9: distribution. This covers npm `@blade-ai/risso` and the `@blade-ai/orca` bridge (both with `repository.url` `echoVic/risso`), release archives, installers and Pages.
- Task 10: user-visible rebrand. Fix these nits from Task 6 there: `1 session index rows`, `1 task files`, and progress lines printed every 100 rows.
- Task 11: operations. The user does the account steps. Seven new npm packages need placeholders and trusted publishers on `echoVic/risso`, and Cloudflare needs DNS and a redirect for rissoagent.dev and orcaagent.dev.

**How the tasks were run.**
- Each task went to Codex (`codex exec -m auto/gpt-6.2-sol -s workspace-write`, with `.git` and the cargo home in `writable_roots`), using a brief. The briefs and Codex's final reports are in `.superpowers/sdd/2026-12-03-rename-to-risso/`; reuse their shape: scope, rulings made in advance, machine rules, verification list, stop conditions and report format.
- Codex doesn't commit. The reviewer reads the diff, then outside Codex's sandbox runs the tests it can't (Seatbelt live tests, `ps` and real process listing, the CRLF edit case). Then the reviewer commits.
- The machine rules in the briefs (load below 8, `-j 4`, an 8 GiB disk floor, deleting `target/debug/incremental` when disk runs short) were for the old Mac. Adjust them to the new machine.

**Releasing from `main` before this branch merges.** Change `npm/orca/package.json`'s `repository.url` to `https://github.com/echoVic/risso` first, or npm rejects the publish (R1).

## Global Constraints

- Branch: `feat/rename-risso`, cut from `origin/main` at `f624e862` (2026-12-04) and rebased on 2026-12-05 onto `feat/recurring-tasks` at `d0145cf3`. Pull requests merge with a merge commit, so once that branch merges, `git rebase origin/main` only drops the shared commits. Work happens in the worktree `~/Documents/GitHub/blade-deepseek-rename`, which has its own `target/`.
  - Disk: about 25 GiB is free and the main repository's `target/` is 21 GiB. In the worktree, set `CARGO_PROFILE_DEV_DEBUG=line-tables-only` and build or test only the crates the task touches. Stop and report if free space drops below 8 GiB (`df -h ~`).
  - Load: the 0.5.34 release checks run in the main repository. Start a build only while the 1-minute load (`uptime`) is below 8.
  - 2026-12-06: Tasks 2-4 are committed in the worktree (head `9a56a799`), and free disk fell to 8.6 GiB. Task 5 onward waits for `feat/recurring-tasks` (v0.5.34) to merge. (Done: v0.5.34 shipped on 2026-12-06, the worktree is gone, and work continues in the main checkout; see Status and handoff.) Then delete the worktree's `target/`, rebase onto `origin/main`, and continue in the main repository with its `target/`.
  - Add new commits only; never amend or force-push.
- Version: `0.6.0` (Cargo.toml, Cargo.lock root package, `npm/risso/package.json`, `npm/orca/package.json`, the bridge's dependency pin). Release candidates are `0.6.0-rc.N`.
- Rust crate names (`orca-*`, `orca_*`), the root Cargo package name `orca-agent` and every internal Rust identifier stay as they are. Only what users see changes.
- Frozen identifiers. They must not change, because changing them strands user state:
  - ACP `_meta` keys `dev.orca.*`
  - Windows AppContainer `PROFILE_NAME` `"Orca.WindowsSandbox.v1"` (`crates/orca-windows-sandbox/src/security.rs:209`)
  - `SETUP_HELPER_VERSION` `"orca-windows-sandbox-setup-v1"` (`crates/orca-windows-sandbox/src/capabilities.rs:16`)
  - MCP OAuth `client_id` `"orca"` (`crates/orca-tui/src/mcp_server_actions.rs:374`), which stored OAuth tokens are keyed by
  - the test home group `orca-th`
  - test-only environment variables
- Every legacy name keeps working through 0.6.x: the `orca` command, `ORCA_*` variables, `ORCA_HOME`, `~/.orca`, project `.orca/` directories, `@blade-ai/orca`, `orcaagent.dev`, and `orca-<target>` release archives.
- No test reads or writes the real `~/.orca` or `~/.risso`. Engine functions take the account home as a parameter. Tests that spawn the binary set `HOME` (and on Windows `USERPROFILE`) to a temp directory, or set `RISSO_HOME`.
- CPU: `cargo … -j 4`; nextest takes `--build-jobs 4 --test-threads 4` (its `-j` means test threads). Never run load generators.
- Clippy runs the way CI does: `cargo clippy --workspace --all-targets --locked -j 4`, without `-D warnings`, because main already has warnings. A task adds no new warning in a file it touches.
- A whole-suite nextest run uses a `HOME` outside `/tmp` (a throwaway directory under `~/Library/Caches`); otherwise 17 Seatbelt cases fail.
- Before every push, run the four validators and their tests:
  - `node scripts/validate-windows-platform-boundaries.mjs`
  - `node scripts/validate-runtime-surface-contract.mjs`
  - `node scripts/validate-execution-broker-boundary.mjs`
  - `node scripts/validate-http-client-boundary.mjs`
  - `node scripts/test-validate-*.mjs`
- New direct platform calls (`std::os::unix::fs::symlink`, `/proc` reads, `cmd /C mklink /J`, `tasklist`) are recorded in `docs/superpowers/specs/2026-07-28-native-windows-platform-foundation.manifest.json`. A new `orca_runtime::surface` export or TUI entrypoint updates the surface contract manifest and its digest chain.
- UI copy is English. Historical documents under `docs/superpowers/plans/` and `docs/superpowers/specs/` are not rewritten; only this plan and new specs mention Risso.
- Verify the TUI prompt in a real terminal (pty plus pyte), not only with synthetic key events.

---

## Rulings

**R1. Repository.** Rename `echoVic/orca-agent` to `echoVic/risso` in GitHub Settings. The rename keeps stars, watchers, issues, PRs and releases, and GitHub redirects the old web, git and API URLs. Never create a new repository named `orca-agent` afterwards; that would break every redirect. Update local remotes with `git remote set-url`.
- 2026-12-06: the user had already renamed the repo, to `echoVic/risso` (not `risso-agent`; this plan now uses `echoVic/risso` throughout). v0.5.34 was tagged after that rename, and two checks refused its npm publish. First, npm's trusted-publisher exchange returned 404, because the OIDC claim names the repo's current name. The user then added `echoVic/risso` to `@blade-ai/orca`'s trusted publishers, keeping `echoVic/orca-agent`. Second, npm rejected the provenance with E422, because `repository.url` in the built package.json still named `orca-agent`. So the repo was renamed back to `orca-agent` for the rerun of v0.5.34's npm job, then renamed to `risso` again.
- **Rule from that:** every package.json that a release publishes must have a `repository.url` naming the repo's name at the time of the release. Any release cut from `main` before this branch merges needs `npm/orca/package.json` changed to `echoVic/risso` first.

**R2. Home move.** Migration renames `~/.orca` to `~/.risso` within the same parent directory. A rename is atomic and copies nothing (the home is 2.4 GB on the author's machine). It then creates a link at `~/.orca` pointing to `.risso`: a relative symlink on Unix, a junction (`mklink /J`) on Windows. It rewrites the absolute home paths that P3 finds and writes `~/.risso/migrated-from-orca.json`. A journal makes an interrupted migration resumable. `risso migrate --rollback` reverses all of it.

**R3. Home resolution order.**
1. the per-thread override (tests)
2. `RISSO_HOME`
3. `ORCA_HOME`
4. `~/.risso` if it is a directory with a Risso home marker (`.risso-home` from a fresh home claim or `migrated-from-orca.json` from migration)
5. `~/.orca` if it resolves to a directory other than the Risso compatibility link
6. `~/.risso` as the default path for a fresh home

If either variable names the home, migration is not needed and the prompt never shows, because the path does not change.

Changed during execution (2026-12-09): The December 7 decision keeps `~/.orca` active when `~/.risso` lacks a marker. Migration merges a stray `~/.risso` into the active home, moves files with no clash, and lists clashing paths while saving their incoming versions in `<home>/merge-backups/<YYYYMMDD-HHMMSS>[-N]`.

**R4. When and how the prompt appears.**
- Only on the interactive TUI launch (the `None` command branch in `src/cli.rs`), before `prepare_interactive` opens the home, and only when stdin and stdout are terminals.
- It offers **Migrate now**, **Remind me next time** and **Don't ask again**; Ctrl+C or Ctrl+D quits.
- While migrating it shows a checklist of steps, with a bar and counts for the step in progress.
- If another `orca` or `risso` process is running, it lists them and offers **r** retry or **l** later.
- Headless modes (`exec`, `acp`, `app-server`, `daemon`, workers) never prompt.
- `risso migrate [--yes] [--dry-run] [--rollback]` and a `risso doctor` check cover every other case.

**R5. npm.**
- New package: `@blade-ai/risso` (bin `risso` only). The six platform builds publish as versions `@blade-ai/risso@<ver>-<plat>` and install under npm alias keys `@blade-ai/risso-<plat>` via `npm:@blade-ai/risso@<ver>-<plat>`, as in 0.5.x. The platforms are `darwin-arm64`, `darwin-x64`, `linux-arm64`, `linux-x64`, `win32-arm64`, and `win32-x64`.
- `@blade-ai/orca@0.6.x` becomes a bridge. It is published in lockstep and pins `"@blade-ai/risso": "<same version>"` exactly. Its only bin is `orca`, which runs Risso's launcher with `RISSO_INVOKED_AS=orca` and `RISSO_NPM_BRIDGE=1`.
- A 0.5.x client runs `npm install -g @blade-ai/orca@latest` for its update and lands on the bridge. To switch from the bridge, the product tells users to run `npm install -g @blade-ai/risso@0.6`, then `npm uninstall -g @blade-ai/orca`. A failed install leaves the bridge working. The `@0.6` pin is for the migration-time switch and its docs. Plain installs use `npm i -g @blade-ai/risso`.
- The two packages never both claim the same bin name, so npm never fails with EEXIST. P1 confirms all of this.
- npm cannot rename or transfer a package, so download counts stay with `@blade-ai/orca`, and `@blade-ai/risso` starts from zero. Installs that arrive through the bridge's dependency do count toward `@blade-ai/risso`.
- Do not `npm deprecate` `@blade-ai/orca` during 0.6.x, because every bridge update would print the warning.

Changed during execution (2026-12-09): Platform payloads use alias versions of the same package. The migration switch uses the `@0.6` pin and gives two commands that work in every supported shell.

**R6. The `orca` command** stays through 0.6.x via the npm bridge or a native upgrade. A native upgrade creates or refreshes a symlink in `install.sh` and a hardlink or copy in `install.ps1`, unless `RISSO_NO_ORCA_ALIAS=1`. Fresh native installs expose `risso` only. The installer only replaces an Orca-owned `orca` file. When the interactive TUI is launched as `orca` and stderr is a terminal, one line goes to stderr: ``note: Orca is now Risso. `orca` keeps working through 0.6.x; use `risso` from now on.``

Changed during execution (2026-12-09): Native aliases are for upgrades, with ownership checked before replacing an existing command.

**R7. Environment variables.** Read `RISSO_<X>` first, then `ORCA_<X>`, then any existing `DEEPSEEK_<X>` fallback. A set but empty `RISSO_<X>` still wins. Child processes (hooks, external tools, sandboxed shells) get both `RISSO_<X>` and `ORCA_<X>`. The secret scrub covers both `RISSO_API_KEY` and `ORCA_API_KEY`.

**R8. Project directories.**
- Reads look in `.risso/` and then `.orca/`, and `.risso/` wins when the same file name appears in both.
- Writes go to `.risso/`, unless only `.orca/` exists, in which case they go to `.orca/` so a project never ends up split across two directories.
- Never rename a project's directory automatically. Rewind and workspace observation exclude both names.

**R9. Release artifacts.**
- Each 0.6.x release ships `risso-<target>.{tar.gz,zip}` (`risso`, `risso-windows-runner.exe`, `risso-windows-sandbox-setup.exe`).
- It also ships the legacy `orca-<target>.{tar.gz,zip}`. These carry the same build under the old member names, so old scripts and `releases/latest/download/orca-…` URLs keep working.
- The binary looks for its Windows helpers under the new names first, then the old ones.

**R10. Site and domains.**
- Pages serves rissoagent.dev.
- On Cloudflare, orcaagent.dev is proxied and a Redirect Rule sends a 301 that keeps the path and query, `https://orcaagent.dev/*` → `https://rissoagent.dev/*`. Old clients' `curl -fsSL …/install.sh` (follows redirects) and `Invoke-WebRequest …/install.ps1` (follows redirects) then run the new installers.
- The new installers keep every legacy input and fall back to the `orca-<target>` archive when a release has no `risso-<target>` one.

**R11. `storageIdentity` (decided by P2: recompute).** It hashes the session's absolute path (`crates/orca-runtime/src/thread_store/local.rs:686`). The filesystem fallback lookup (`local.rs:1004`), pending-delete recovery (`retention.rs:40`) and index repair (`session_index.rs:286`) all recompute it from the current path, so an old value would go stale. The migration therefore recomputes it in the `storage_identity` column and in `summary_json`.
- A session without usable metadata uses the hash as its `session_id`; that moves too, in both the column and the JSON. On the author's machine that was 178 of 6515 rows, all quarantined, and nothing else references them.
- The release note says: path-derived `storageIdentity` values change once; session UUIDs from metadata do not.

**R12. Working directories stay as recorded (2026-12-06, from Task 5's audit).** Two more fields can hold a path under the old home: `sessions.summary_json.cwd` (with `runtime_workspace_roots` and `additional_working_directories` beside it) and `tasks.json` `<task>.subagent_launch_intent.cwd`. The migration leaves them, and every other field except those R11 names, unchanged.
- A session's `cwd` comes from the metadata line of its own file, which the migration does not rewrite; `summary_json` only caches it. Rewriting the cache alone would disagree with the file, and index repair would put the old value back.
- A working directory inside the product home is not a supported workspace: both homes are on the sandbox's denied roots (Task 3). It happens only when a user starts Orca inside `~/.orca` by hand.
- The legacy link keeps such a path resolvable, so a queued subagent recovered after the migration still loads its instructions and memory from it.
- Known effect: after the migration, `--resume` filtered by the current directory doesn't list a session started inside `~/.orca/…` when the user now stands in `~/.risso/…`. The unfiltered list still shows it.

**R12. Rebrand scope.**
- Change user-facing text: CLI help and errors, TUI copy, the system prompt identity, READMEs in all languages, the site, user docs, the changelog, `docs/public-cli-manifest.json`, and the ACP `agent_info` and MCP `clientInfo` names.
- Leave the frozen identifiers and historical plans and specs alone.

**R13. Sandbox.** The Seatbelt profile and the Linux sandbox deny both `~/.risso` and `~/.orca`. P4 records what a still-installed 0.5.x binary does once `~/.orca` is a symlink; the release note says it.

---

## What users see

**npm users on 0.5.x**
1. They launch `orca`, which shows "Update available! 0.5.32 -> 0.6.0".
2. **Update now** runs `npm install -g @blade-ai/orca@latest` and installs the bridge, then asks them to restart.
3. On restart, `orca` starts the Risso binary. Before the TUI opens, the migration screen appears:

```
Orca is now Risso.
Your Orca data in ~/.orca (settings, sessions, history, tasks, goals, memory)
can move to ~/.risso. It is moved, not copied, and ~/.orca stays as a link
so older versions still find it.

> 1. Migrate now
  2. Remind me next time
  3. Don't ask again (run `risso migrate` any time)

Use Up/Down or j/k, then Enter
```

4. They choose **Migrate now**:

```
Migrating ~/.orca -> ~/.risso
  ✓ Check that no Orca or Risso is running
  ✓ Move ~/.orca to ~/.risso
  ✓ Link ~/.orca to ~/.risso
  ▸ Update the session index  [██████████░░░░░░░░░░]  812/1630
    Update task sessions
    Switch npm package to @blade-ai/risso
    Finish
```

5. Two endings:
   - On macOS and Linux, bridge installs finish the npm switch and print ``Done. Start Risso with `risso`.`` On Windows, Risso prints “Upgrade started.” and exits while the installer finishes in the same console. Keep the window open until npm prints its result, then run `risso`.
   - Other installs print "Done. Press Enter to start Risso." and the TUI opens.

Changed during execution (2026-12-09): The Windows npm switch stays attached to the console after Risso exits.

**Blocked:**

```
Can't migrate while these are running:
  4182  orca
  5120  orca
Quit them, then press r to retry or l to do it later.
```

**Standalone installs (install.sh / install.ps1):**
- On macOS and Linux, the 0.5.x update fetches `orcaagent.dev/install.sh`, which redirects to the new script.
- On Windows, Orca 0.5.x may fail to start the new installer. Run `irm https://rissoagent.dev/install.ps1 | iex` in PowerShell to upgrade.
- These scripts install `risso` and keep the `orca` alias on upgrades as described in R6.
- Launch `risso` or the retained `orca` alias to see the migration screen without the npm step.

Changed during execution (2026-12-09): The Windows standalone upgrade uses a manual PowerShell command because starting the new installer from 0.5.x is unverified.

**Failure:**
- Show the error and where the data is now.
- Offer `risso migrate` to finish and `risso migrate --rollback` to undo.
- Enter continues with whatever the home resolves to; q quits.

---

## File Structure

| Path | Responsibility |
|---|---|
| `crates/orca-platform/src/brand.rs` (new) | Product names, legacy names, env lookups for both names, legacy-invocation detection |
| `crates/orca-core/src/home.rs` | Home resolution order R3 |
| `crates/orca-core/src/project_dirs.rs` (new) | `.risso`/`.orca` lookup for project files (R8) |
| `crates/orca-core/src/config/file.rs` | Env overrides read both names; project config path |
| `crates/orca-runtime/src/home_migration.rs` (new) | Status, migrate, rollback, dismiss, dry-run plan, journal |
| `crates/orca-runtime/src/home_migration/rewrite.rs` (new) | Path rebasing in JSON files and the session index |
| `crates/orca-runtime/src/home_migration/processes.rs` (new) | Finding running Orca/Risso processes |
| `crates/orca-runtime/src/update_check.rs` | New URLs, `SwitchNpmPackage` action |
| `crates/orca-runtime/src/diagnostics.rs` | `check_home_migration` doctor check |
| `crates/orca-tui/src/migration_prompt.rs` (new) | Startup prompt, progress screen, blocked and failure screens |
| `src/cli.rs` | `migrate` subcommand; prompt and alias notice before `prepare_interactive`; clap name |
| `crates/orca-tools/src/sandbox/seatbelt.rs`, `crates/orca-tools/src/sandbox/mod.rs` | Deny both homes |
| `npm/risso/` (moved from `npm/orca/`) | Main package and launcher |
| `npm/orca/` (new contents) | Bridge package |
| `npm/platform-package.json`, `scripts/release/*.mjs`, `.github/workflows/release.yml`, `.github/workflows/pages.yml` | Packaging, archives, publishing, CNAME |
| `install.sh`, `install.ps1` | New names, legacy inputs, fallback archives, `orca` alias |

---

### Task 1: Probes (no product code)

Five probes, each settling a question the later tasks depend on. Record the results under **Probe results** at the end of this file. If a result contradicts a ruling, amend the ruling in the same commit and name the task it changes.

**Files:**
- Modify: `docs/superpowers/plans/2026-12-03-rename-to-risso.md` (Probe results section)
- Create (scratch, not committed): `$TMPDIR/risso-probes/…`

- [x] **Step 1: P1, the npm bridge**

Run a throwaway local registry, then publish fake packages that mirror the real layout into it:
- `@blade-ai/risso@0.6.0`: bin `risso` → `bin/risso.js`, which `spawn`s a platform binary.
- `@blade-ai/risso-darwin-arm64@0.6.0`: a shell script named `risso` that prints `RISSO_INVOKED_AS`, `RISSO_NPM_BRIDGE` and `$0`.
- `@blade-ai/orca@0.6.0`: the bridge, with bin `orca` → `bin/orca.js` and dependency `"@blade-ai/risso": "0.6.0"`.

```bash
mkdir -p "$TMPDIR/risso-probes/p1" && cd "$TMPDIR/risso-probes/p1"
npx --yes verdaccio@6 --listen 4873 --config ./verdaccio.yaml &   # config: storage ./storage, uplinks npmjs, packages '@blade-ai/*' publish $anonymous, proxy npmjs for everything else
export PREFIX="$PWD/prefix"
npm install -g --prefix "$PREFIX" @blade-ai/orca@0.5.32 --registry https://registry.npmjs.org
# publish the three fake packages to http://localhost:4873
npm install -g --prefix "$PREFIX" @blade-ai/orca@latest --registry http://localhost:4873
"$PREFIX/bin/orca"
npm install -g --prefix "$PREFIX" @blade-ai/risso@latest --registry http://localhost:4873
npm uninstall -g --prefix "$PREFIX" @blade-ai/orca
ls -la "$PREFIX/bin"; "$PREFIX/bin/risso"
```

Changed during execution (2026-12-09): Show the probe's install and uninstall as separate commands, keeping its original fixture versions.

Answer each with the command output:
- (a) Does updating 0.5.32 to the bridge succeed without EEXIST, and does `orca` reach the risso binary with `RISSO_INVOKED_AS=orca` and `RISSO_NPM_BRIDGE=1`?
- (b) Does the switch command leave `risso` and remove `orca`, with no EEXIST?
- (c) Are the dependency's optional platform packages installed under the bridge?
- (d) Does the bridge's `import(require.resolve("@blade-ai/risso/bin/risso.js"))` resolve both when npm hoists and when it nests?
- (e) Is the package-root env (`RISSO_MANAGED_PACKAGE_ROOT`) the bridge's root or risso's root?

Repeat (a) and (b) on the Windows cloud VM if it is reachable that day; otherwise record "not run on Windows" and run it in Task 10's rc check.

- [x] **Step 2: P2, `storage_identity` consumers**

```bash
git grep -n 'storage_identity\|storageIdentity' -- crates src | grep -v '/tests/'
```

For every hit, record whether it reads the stored column or recomputes the value from a path and compares. List which protocol responses expose `storageIdentity` and whether any client request accepts it as a selector (`crates/orca-runtime/src/thread_store/local.rs:1004`, server.rs:2275/2316/2649/7631). Decide R11: recompute, or keep the old value. Record the decision.

- [x] **Step 3: P3, files that store the absolute home path**

Use a throwaway account home so the default `~/.orca` layout is real. Do not copy the user's own home. Copy only `~/.orca/auth.json` and `config.toml` into it, following `reference_orca_exec_eval_runs`.

```bash
ACCT="$HOME/Library/Caches/risso-p3/acct"; mkdir -p "$ACCT/.orca"
cp ~/.orca/auth.json ~/.orca/config.toml "$ACCT/.orca/"
cd "$(mktemp -d)" && git init -q .
HOME="$ACCT" ./target/release/orca exec "create hello.txt with one line" < /dev/null
HOME="$ACCT" ./target/release/orca exec "start a background task that runs 'sleep 5; echo done'" < /dev/null
# also: one goal, one alarm (v0.5.31), one workflow run, one rewind checkpoint, one memory write, a recurring schedule if feat/recurring-tasks has merged
grep -rl --binary-files=text "$ACCT/.orca" "$ACCT/.orca" | sort
for db in $(find "$ACCT/.orca" -name '*.sqlite3'); do echo "== $db"; sqlite3 "$db" .dump | grep -c "$ACCT/.orca"; done
```

Record each file, and each table and column, that contains the home path. The author's real home showed only:
- `sessions-index.sqlite3` → `sessions.path` (plus `storage_identity`, derived from it)
- `task-sessions/*/tasks.json`
- `task-sessions/*/continuations/*.json`

Anything new goes into Task 5's rewrite list. Re-run P3 on `main` right before Task 5 if `feat/recurring-tasks` has merged by then.

- [x] **Step 4: P4, a 0.5.32 binary with a symlinked home**

```bash
ACCT="$HOME/Library/Caches/risso-p4/acct"; mkdir -p "$ACCT"
cp -R "$HOME/Library/Caches/risso-p3/acct/.orca" "$ACCT/.risso"
ln -s .risso "$ACCT/.orca"
npm install -g --prefix "$ACCT/npm" @blade-ai/orca@0.5.32 --registry https://registry.npmjs.org
cd "$(mktemp -d)" && git init -q .
HOME="$ACCT" "$ACCT/npm/bin/orca" exec "run: cat ~/.orca/config.toml; cat ~/.risso/config.toml" < /dev/null
HOME="$ACCT" "$ACCT/npm/bin/orca" exec --resume "<id from P3>" "say ok" < /dev/null
```

Record:
- Does 0.5.32 resume a session and write new ones through the link?
- Does its Seatbelt sandbox deny the read through `~/.orca`, and through `~/.risso`?

Find out how `append_access_deny_rule` treats a symlinked path (canonicalized or literal). Run the same two commands against a Task 3 build once one exists. If a Linux host or container is available, repeat the read checks there; otherwise rely on Task 3's unit tests and record that.

- [x] **Step 5: P5, Windows home move (cloud VM via ego, see `reference_windows_vm_testing_via_ego`)**

In `cmd`:

```bat
mkdir %USERPROFILE%\probe-orca && echo x > %USERPROFILE%\probe-orca\a.txt
move %USERPROFILE%\probe-orca %USERPROFILE%\probe-risso
mklink /J %USERPROFILE%\probe-orca %USERPROFILE%\probe-risso
type %USERPROFILE%\probe-orca\a.txt
mklink /H %TEMP%\orca-alias.exe C:\Windows\System32\where.exe
```

Repeat the `move` while another `cmd` holds `a.txt` open (`type con >> a.txt`) and record the error text and code. Record whether a junction needs admin rights, and whether `std::fs::rename` gives the same result (a 10-line Rust program built on the VM). Also check whether an existing AppContainer grant on `.orca\windows-capabilities` still applies after the rename.

- [x] **Step 6: Commit the probe results**

```bash
git add docs/superpowers/plans/2026-12-03-rename-to-risso.md
git commit -m "docs: record rename probe results"
```

---

### Task 2: Brand module and environment variables under both names

**Files:**
- Create: `crates/orca-platform/src/brand.rs`
- Modify: `crates/orca-platform/src/lib.rs` (`pub mod brand;`)
- Modify: `crates/orca-core/src/lib.rs` (`pub use orca_platform::brand;`)
- Modify: `crates/orca-core/src/config/file.rs:389-410` (`environment_overrides`)
- Modify: every production read of `ORCA_SHELL`, `ORCA_STRICT_TOOLS`, `ORCA_DISABLE_FILE_HISTORY`, `ORCA_REWIND_DISABLE_OBSERVE`, `ORCA_PRICING_URL`, `ORCA_SUMMARY_DEBUG`, `ORCA_MANAGED_BY_NPM`, `ORCA_NODE`, `ORCA_NODE_PATH`, `ORCA_MANAGED_PACKAGE_ROOT` (find them with `git grep -nE 'var(_os)?\("ORCA_' -- crates src ':!*/tests/*'`)
- Modify: `crates/orca-runtime/src/diagnostics.rs` `check_credentials`: the doctor checks `RISSO_API_KEY`, `ORCA_API_KEY`, `DEEPSEEK_API_KEY` in that order and names the one it found. Some of the variables above are read through named constants (`SUMMARY_DEBUG_ENV`, rewind's `DISABLE_ENV`, pricing's `URL_ENV`) or an injected getter (`update_check`), which the grep misses.
- Test: `crates/orca-platform/src/brand.rs` (unit tests), `crates/orca-core/src/config/file.rs` (existing test module)

**Interfaces:**
- Produces (used by every later task):
  - `orca_platform::brand::{PRODUCT_NAME, LEGACY_PRODUCT_NAME, COMMAND_NAME, LEGACY_COMMAND_NAME, HOME_DIR_NAME, LEGACY_HOME_DIR_NAME, PROJECT_DIR_NAME, LEGACY_PROJECT_DIR_NAME, NPM_PACKAGE, LEGACY_NPM_PACKAGE, GITHUB_REPO, SITE_URL}` (all `&'static str`)
  - `env_name(&str) -> String`, `legacy_env_name(&str) -> String`
  - `env_var_os_with(&str, impl Fn(&str) -> Option<OsString>) -> Option<OsString>`, `env_var_os(&str) -> Option<OsString>`, `env_var(&str) -> Option<String>`
  - `child_env_names(&str) -> [String; 2]`
  - `invoked_as_legacy_command_with(Option<&OsStr>, Option<OsString>) -> bool`, `invoked_as_legacy_command() -> bool`
  - All of it is re-exported as `orca_core::brand`.

- [x] **Step 1: Write the failing tests**

```rust
// crates/orca-platform/src/brand.rs, bottom
#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{OsStr, OsString};

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| OsString::from(value))
    }

    #[test]
    fn risso_name_wins_over_the_legacy_name() {
        let get = env(&[("RISSO_MODEL", "new"), ("ORCA_MODEL", "old")]);
        assert_eq!(env_var_os_with("MODEL", get), Some(OsString::from("new")));
    }

    #[test]
    fn legacy_name_is_read_when_the_new_one_is_unset() {
        let get = env(&[("ORCA_MODEL", "old")]);
        assert_eq!(env_var_os_with("MODEL", get), Some(OsString::from("old")));
    }

    #[test]
    fn an_empty_risso_value_still_wins() {
        let get = env(&[("RISSO_SHELL", ""), ("ORCA_SHELL", "/bin/zsh")]);
        assert_eq!(env_var_os_with("SHELL", get), Some(OsString::new()));
    }

    #[test]
    fn children_get_both_names() {
        assert_eq!(child_env_names("HOOK_EVENT"), ["RISSO_HOOK_EVENT".to_string(), "ORCA_HOOK_EVENT".to_string()]);
    }

    #[test]
    fn legacy_invocation_comes_from_the_bridge_flag_or_argv0() {
        assert!(invoked_as_legacy_command_with(Some(OsStr::new("node")), Some("orca".into())));
        assert!(!invoked_as_legacy_command_with(Some(OsStr::new("/x/orca")), Some("risso".into())));
        #[cfg(unix)]
        {
            assert!(invoked_as_legacy_command_with(Some(OsStr::new("/usr/local/bin/orca")), None));
            assert!(!invoked_as_legacy_command_with(Some(OsStr::new("/usr/local/bin/risso")), None));
        }
        #[cfg(windows)]
        {
            assert!(invoked_as_legacy_command_with(Some(OsStr::new(r"C:\bin\orca.exe")), None));
            assert!(!invoked_as_legacy_command_with(Some(OsStr::new(r"C:\bin\risso.exe")), None));
        }
    }
}
```

In `crates/orca-core/src/config/file.rs`, use the env guard the existing tests at lines ~880-925 use:

```rust
#[test]
fn risso_env_overrides_win_over_orca_and_deepseek() {
    // set RISSO_MODEL=a, ORCA_MODEL=b, DEEPSEEK_MODEL=c → model a
    // unset RISSO_MODEL → b; unset ORCA_MODEL → c
}
```

Write the body against the guard's actual API. Assert all three steps.

- [x] **Step 2: Run the tests and confirm they fail**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-platform brand && cargo nextest run --build-jobs 4 --test-threads 4 -p orca-core risso_env_overrides`
Expected: compile error (`brand` not found), then the core test FAILS.

- [x] **Step 3: Implement**

```rust
//! Product names. Risso was called Orca before 0.6.0. Every legacy name stays
//! readable through 0.6.x, so an Orca install keeps working until it migrates.

use std::ffi::{OsStr, OsString};
use std::path::Path;

pub const PRODUCT_NAME: &str = "Risso";
pub const LEGACY_PRODUCT_NAME: &str = "Orca";
pub const COMMAND_NAME: &str = "risso";
pub const LEGACY_COMMAND_NAME: &str = "orca";
pub const HOME_DIR_NAME: &str = ".risso";
pub const LEGACY_HOME_DIR_NAME: &str = ".orca";
pub const PROJECT_DIR_NAME: &str = ".risso";
pub const LEGACY_PROJECT_DIR_NAME: &str = ".orca";
pub const NPM_PACKAGE: &str = "@blade-ai/risso";
pub const LEGACY_NPM_PACKAGE: &str = "@blade-ai/orca";
pub const GITHUB_REPO: &str = "echoVic/risso";
pub const SITE_URL: &str = "https://rissoagent.dev";

const ENV_PREFIX: &str = "RISSO_";
const LEGACY_ENV_PREFIX: &str = "ORCA_";

pub fn env_name(suffix: &str) -> String {
    format!("{ENV_PREFIX}{suffix}")
}

pub fn legacy_env_name(suffix: &str) -> String {
    format!("{LEGACY_ENV_PREFIX}{suffix}")
}

/// `RISSO_<suffix>` when it is set (even to an empty value), else `ORCA_<suffix>`.
pub fn env_var_os_with(suffix: &str, get: impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
    get(&env_name(suffix)).or_else(|| get(&legacy_env_name(suffix)))
}

pub fn env_var_os(suffix: &str) -> Option<OsString> {
    env_var_os_with(suffix, |name| std::env::var_os(name))
}

pub fn env_var(suffix: &str) -> Option<String> {
    env_var_os(suffix).and_then(|value| value.into_string().ok())
}

/// Both names a child process gets for one variable, new name first.
pub fn child_env_names(suffix: &str) -> [String; 2] {
    [env_name(suffix), legacy_env_name(suffix)]
}

/// Whether this process was started as `orca`: through the npm bridge, which
/// sets `RISSO_INVOKED_AS=orca`, or through the `orca` link or copy the
/// installers put beside `risso`.
pub fn invoked_as_legacy_command_with(argv0: Option<&OsStr>, invoked_as: Option<OsString>) -> bool {
    if let Some(name) = invoked_as {
        return name == LEGACY_COMMAND_NAME;
    }
    argv0
        .and_then(|arg| Path::new(arg).file_stem())
        .is_some_and(|stem| stem == LEGACY_COMMAND_NAME)
}

pub fn invoked_as_legacy_command() -> bool {
    let argv0 = std::env::args_os().next();
    invoked_as_legacy_command_with(argv0.as_deref(), std::env::var_os("RISSO_INVOKED_AS"))
}
```

In `environment_overrides()`, replace each `std::env::var("ORCA_X").ok().or_else(|| std::env::var("DEEPSEEK_X").ok())` with:

```rust
fn product_or_deepseek_env(suffix: &str) -> Option<String> {
    crate::brand::env_var(suffix).or_else(|| std::env::var(format!("DEEPSEEK_{suffix}")).ok())
}
```

Keep `normalize_base_url_override` on BASE_URL exactly as it is. Replace every other production `ORCA_<X>` read listed under **Files** with `orca_core::brand::env_var("<X>")` or `env_var_os("<X>")`, or `orca_platform::brand::…` in crates that do not depend on orca-core. Leave test-only variables alone.

- [x] **Step 4: Run the tests and confirm they pass**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-platform -p orca-core`
Expected: PASS.

- [x] **Step 5: Commit**

```bash
git add crates/orca-platform crates/orca-core crates/orca-runtime crates/orca-tools crates/orca-tui src
git commit -m "feat: read RISSO_ environment variables before ORCA_ ones"
```

---

### Task 3: Home resolution, project directories and sandbox deny lists

**Files:**
- Modify: `crates/orca-core/src/home.rs` (module doc, `RISSO_HOME_ENV`, `home_from_environment`, `user_default_home` at line 79)
- Create: `crates/orca-core/src/project_dirs.rs`; add `pub mod project_dirs;` in `crates/orca-core/src/lib.rs`
- Modify the project `.orca` call sites:
  - `crates/orca-core/src/agent_definition.rs:156`
  - `crates/orca-core/src/config/file.rs:373`
  - `crates/orca-rewind/src/path.rs:60`
  - `crates/orca-runtime/src/goal_store.rs:5502`
  - `crates/orca-runtime/src/instructions.rs:15`
  - `crates/orca-runtime/src/mentions.rs:437`, `:1065`
  - `crates/orca-runtime/src/runtime_special.rs:595`
  - `crates/orca-runtime/src/workflow/command.rs:329`, `:950`
  - `crates/orca-runtime/src/workflow/script.rs:72`, `:259`, `:343`
  - `crates/orca-runtime/src/workspace_observation.rs:11`
  - `crates/orca-runtime/src/worktree.rs:26`
  - `crates/orca-tools/src/skills.rs:154`
  - `crates/orca-tui/src/commands/mod.rs:465`
  - Re-run `git grep -nE '"\.orca' -- crates src ':!*/tests/*'` to catch sites added since 2026-12-03.
- Modify: `crates/orca-tools/src/sandbox/seatbelt.rs:386-388`, `crates/orca-tools/src/sandbox/mod.rs:624`
- Test: unit tests in `home.rs`, `project_dirs.rs`, and the existing seatbelt and sandbox test modules

**Interfaces:**
- Consumes: `orca_core::brand::{HOME_DIR_NAME, LEGACY_HOME_DIR_NAME, PROJECT_DIR_NAME, LEGACY_PROJECT_DIR_NAME}`
- Produces:
  - `orca_core::home::RISSO_HOME_ENV: &str = "RISSO_HOME"` (`ORCA_HOME_ENV` stays)
  - `orca_core::home::default_home_in(account_home: &Path) -> PathBuf`
  - `orca_core::project_dirs::project_state_dir(root: &Path) -> PathBuf` (for writes)
  - `orca_core::project_dirs::project_state_dirs_for_read(root: &Path) -> Vec<PathBuf>` (existing dirs, `.risso` first)
  - `orca_core::project_dirs::PROJECT_DIR_NAMES: [&str; 2]`

- [x] **Step 1: Write the failing tests**

```rust
// home.rs tests
#[test]
fn default_home_prefers_risso_and_falls_back_to_an_unmigrated_orca() {
    let account = tempfile::tempdir().unwrap();
    assert_eq!(default_home_in(account.path()), account.path().join(".risso"));
    std::fs::create_dir(account.path().join(".orca")).unwrap();
    assert_eq!(default_home_in(account.path()), account.path().join(".orca"));
    std::fs::create_dir(account.path().join(".risso")).unwrap();
    assert_eq!(default_home_in(account.path()), account.path().join(".risso"));
}

#[test]
fn risso_home_wins_over_orca_home() {
    // Use the module's existing env-isolation helper for ORCA_HOME tests.
    // RISSO_HOME=/a, ORCA_HOME=/b → /a; only ORCA_HOME=/b → /b.
}

// project_dirs.rs tests
#[test]
fn project_writes_go_to_risso_unless_only_orca_exists() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(project_state_dir(root.path()), root.path().join(".risso"));
    std::fs::create_dir(root.path().join(".orca")).unwrap();
    assert_eq!(project_state_dir(root.path()), root.path().join(".orca"));
    std::fs::create_dir(root.path().join(".risso")).unwrap();
    assert_eq!(project_state_dir(root.path()), root.path().join(".risso"));
}

#[test]
fn project_reads_list_existing_dirs_risso_first() {
    let root = tempfile::tempdir().unwrap();
    assert!(project_state_dirs_for_read(root.path()).is_empty());
    std::fs::create_dir(root.path().join(".orca")).unwrap();
    std::fs::create_dir(root.path().join(".risso")).unwrap();
    assert_eq!(
        project_state_dirs_for_read(root.path()),
        vec![root.path().join(".risso"), root.path().join(".orca")]
    );
}
```

In the seatbelt test module:

```rust
#[test]
fn profile_denies_both_product_homes() {
    // Build the profile the way the existing deny-rule tests do and assert the
    // generated text denies home/.risso and home/.orca, alongside home/.ssh.
}
```

For each read-side call site (rules, skills, agents, plugins, workflows), add one test in that module's existing test file. A file present only in `.orca/` is found. When the same name sits in both, `.risso/` wins.

- [x] **Step 2: Run the tests and confirm they fail**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-core -p orca-tools default_home project_ profile_denies_both`
Expected: FAIL / compile errors.

- [x] **Step 3: Implement**

```rust
// home.rs
/// The environment variable that names the Risso home. `ORCA_HOME` is still
/// read when it is unset.
pub const RISSO_HOME_ENV: &str = "RISSO_HOME";

/// `~/.risso` once it exists, or when neither exists. `~/.orca` while only
/// it exists, which means an Orca install that has not migrated yet.
pub fn default_home_in(account_home: &Path) -> PathBuf {
    let current = account_home.join(crate::brand::HOME_DIR_NAME);
    let legacy = account_home.join(crate::brand::LEGACY_HOME_DIR_NAME);
    if !current.exists() && legacy.is_dir() { legacy } else { current }
}

fn user_default_home() -> Option<PathBuf> {
    dirs::home_dir().map(|account| default_home_in(&account))
}
```

`home_from_environment` checks `RISSO_HOME_ENV` first, then `ORCA_HOME_ENV`, with the same empty-value handling it already uses for `ORCA_HOME`. Update the module doc comment to describe order R3. Test builds keep their temp-dir default unchanged.

```rust
// project_dirs.rs
//! Where a project keeps its Risso files: `.risso/`, or `.orca/` from before 0.6.0.

use std::path::{Path, PathBuf};

use crate::brand::{LEGACY_PROJECT_DIR_NAME, PROJECT_DIR_NAME};

pub const PROJECT_DIR_NAMES: [&str; 2] = [PROJECT_DIR_NAME, LEGACY_PROJECT_DIR_NAME];

/// The directory new project files go to: `.risso/`, unless only `.orca/`
/// exists, so a project never ends up split across both.
pub fn project_state_dir(root: &Path) -> PathBuf {
    let current = root.join(PROJECT_DIR_NAME);
    let legacy = root.join(LEGACY_PROJECT_DIR_NAME);
    if !current.exists() && legacy.is_dir() { legacy } else { current }
}

/// The project directories that exist, highest precedence first.
pub fn project_state_dirs_for_read(root: &Path) -> Vec<PathBuf> {
    PROJECT_DIR_NAMES
        .into_iter()
        .map(|name| root.join(name))
        .filter(|dir| dir.is_dir())
        .collect()
}
```

Call sites:
- **Writes** (worktrees, workflow sessions, the goal_store fallback, the project config write path) use `project_state_dir(root).join(…)`.
- **Reads** of rules, skills, agents, plugins and workflows walk `project_state_dirs_for_read(root)`. They keep the first file found for each name, so `.risso` wins.
- **Exclusion lists** (`orca-rewind/src/path.rs:60` `EXCLUDED_DIRECTORIES`, `workspace_observation.rs:11`) list both names.
- **Per-session state stays where it was created** (decided 2026-12-05, implemented in `13b0c16c`). A workflow session found under `.orca/workflow-sessions` keeps that directory on restart, resume and listing, and in verified directory access. The launcher passes `--session-dir` to the worker. Only a new session uses `project_state_dir`. Otherwise a project that gains `.risso/` would split one session across both directories.
- The internal temporary-file prefix `.orca-<pid>-<seq>.tmp` (`orca-platform/src/fs/atomic.rs`, `fs/confined.rs`) stays.
- `goal_store.rs`'s relative fallback, used when no home resolves, is an account-home fallback: `default_home_in(Path::new(""))`.
- **`config/file.rs:373`**: the project config is `.risso/config.toml`, else `.orca/config.toml`. Keep the first one that exists; if neither exists, use `.risso`.

Sandbox:

```rust
// seatbelt.rs:386
if let Some(home) = dirs::home_dir() {
    append_access_deny_rule(&mut profile, "SSH_DENY", &home.join(".ssh"), false);
    append_access_deny_rule(&mut profile, "ORCA_DENY", &home.join(orca_core::brand::LEGACY_HOME_DIR_NAME), false);
    append_access_deny_rule(&mut profile, "RISSO_DENY", &home.join(orca_core::brand::HOME_DIR_NAME), false);
}
```

```rust
// sandbox/mod.rs:624
vec![
    home.join(".ssh"),
    home.join(orca_core::brand::LEGACY_HOME_DIR_NAME),
    home.join(orca_core::brand::HOME_DIR_NAME),
]
```

If P4 found that `append_access_deny_rule` takes paths literally and Seatbelt checks the real path, the `RISSO_DENY` rule is what protects reads through the `~/.orca` link. Note that in a comment next to the rule. Check that a path which does not exist yet still yields a valid profile; the existing `~/.orca` rule shows how.

- [x] **Step 4: Run the tests and confirm they pass**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-core -p orca-tools -p orca-rewind -p orca-runtime`
Expected: PASS. Run the Seatbelt cases outside the Codex sandbox (nested Seatbelt).

- [x] **Step 5: Validators and commit**

```bash
node scripts/validate-windows-platform-boundaries.mjs && node scripts/validate-runtime-surface-contract.mjs
git add crates
git commit -m "feat: resolve ~/.risso and project .risso before the Orca names"
```

---

### Task 4: Child environment, secret scrub and update channel

**Files:**
- Modify: hooks env at `crates/orca-runtime/src/hooks.rs:135-193`
- Modify: external tool env at `crates/orca-tools/src/external.rs:197-207` (adjust the path if `git grep -n 'ORCA_TOOL_ARGS'` shows a different crate)
- Modify: `ORCA_SANDBOX` in `shell_session.rs:603` and `seatbelt.rs` (find both with `git grep -n '"ORCA_SANDBOX"'`)
- Modify: `crates/orca-platform/src/process.rs:126` (scrub)
- Modify: `crates/orca-runtime/src/subagent_async_worker.rs`, the two production `env_remove("ORCA_API_KEY")` calls (about lines 1740 and 1798), which also remove `RISSO_API_KEY`. Find any others with `git grep -n 'env_remove("ORCA_' -- crates src`.
- Modify: `crates/orca-runtime/src/update_check.rs`
- Test: existing test modules of those files

**Interfaces:**
- Consumes: `orca_core::brand::{child_env_names, env_var, NPM_PACKAGE, LEGACY_NPM_PACKAGE, GITHUB_REPO, SITE_URL}`
- Produces:
  - `orca_runtime::update_check::UpdateAction::SwitchNpmPackage` (new variant)
  - `orca_runtime::update_check::current_update_action() -> UpdateAction`, existing; it now returns `SwitchNpmPackage` under the bridge
  - `UpdateAction::command_display(&self) -> String`, existing, with the new variant covered

- [x] **Step 1: Write the failing tests**

```rust
// hooks.rs tests: a hook command that prints its env sees both names
#[test]
fn hooks_see_risso_and_orca_variables() {
    // Run a hook through the existing test helper with a command that echoes
    // $RISSO_HOOK_EVENT and $ORCA_HOOK_EVENT; assert both carry the event name.
}

// process.rs tests
#[test]
fn child_environment_scrubs_both_api_key_names() {
    // Build the scrubbed env the way the existing ORCA_API_KEY scrub test does,
    // with RISSO_API_KEY and ORCA_API_KEY set; assert neither reaches the child.
}

// update_check.rs tests
#[test]
fn npm_channel_is_the_risso_package() {
    assert!(NPM_REGISTRY_URL.ends_with("/@blade-ai/risso/latest"));
    assert!(RELEASES_URL.contains("/repos/echoVic/risso/"));
    assert!(UpdateAction::NpmGlobalLatest.command_display().contains("@blade-ai/risso@latest"));
}

#[test]
fn bridge_installs_switch_packages() {
    // update_action_from_env_and_exe with RISSO_MANAGED_BY_NPM=1 and
    // RISSO_NPM_BRIDGE=1 → SwitchNpmPackage. Its command_display installs
    // @blade-ai/risso@0.6 before it uninstalls @blade-ai/orca.
    let display = UpdateAction::SwitchNpmPackage.command_display();
    let install = display.find("install -g @blade-ai/risso@0.6").unwrap();
    let uninstall = display.find("uninstall -g @blade-ai/orca").unwrap();
    assert!(install < uninstall);
}

#[test]
fn legacy_npm_flag_still_marks_npm_installs() {
    // ORCA_MANAGED_BY_NPM=1 alone (a 0.5.x launcher env) → NpmGlobalLatest.
}

#[test]
fn standalone_installer_comes_from_rissoagent_dev() {
    // Unix command_display mentions https://rissoagent.dev/install.sh and RISSO_NON_INTERACTIVE=1.
    // Windows command mentions https://rissoagent.dev/install.ps1 and still passes
    // -InstallDir, -WaitForPid and -NonInteractive (update the test near line 509).
}
```

Changed during execution (2026-12-09): Check for the migration switch's `@0.6` pin in the bridge display.

- [x] **Step 2: Run the tests and confirm they fail**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-runtime -p orca-platform -p orca-tools hooks_see npm_channel bridge_installs legacy_npm standalone_installer scrubs_both`
Expected: FAIL.

- [x] **Step 3: Implement**

- At every child-env site, replace `.env("ORCA_X", value)` with:

```rust
for name in orca_core::brand::child_env_names("X") {
    command.env(name, &value);
}
```

  Use the builder type each site already has. Keep the old name in the list; hooks written for Orca still work.
- The scrub list gains `RISSO_API_KEY` next to `ORCA_API_KEY`.
- `update_check.rs`:

```rust
const RELEASES_URL: &str = "https://api.github.com/repos/echoVic/risso/releases/latest";
const NPM_REGISTRY_URL: &str = "https://registry.npmjs.org/@blade-ai/risso/latest";
```

  Change the remaining strings as follows:
  - User-Agent: `"risso-update-check"`.
  - `NpmGlobalLatest`: `npm install -g @blade-ai/risso@latest --registry https://registry.npmjs.org`.
  - `SwitchNpmPackage` prints the two-command guidance in R5. The updater runs the install first on each platform and removes the bridge only when the install exits 0. On Windows, it runs in the same console after waiting for Risso to exit.
  - Standalone on Unix: `https://rissoagent.dev/install.sh` with `RISSO_NON_INTERACTIVE=1`.
  - Standalone on Windows: `https://rissoagent.dev/install.ps1`, keeping the `-InstallDir`, `-WaitForPid` and `-NonInteractive` parameters.
  - `update_action_from_env_and_exe` reads `brand::env_var("MANAGED_BY_NPM")`; when `brand::env_var("NPM_BRIDGE").as_deref() == Some("1")` it returns `SwitchNpmPackage`.
  - User-facing strings in `crates/orca-tui/src/cli.rs` change from "Updating Orca via" and "Please restart orca" to "Updating Risso via" and "Please restart risso".

Changed during execution (2026-12-09): The switch display uses two commands. The updater retains its install-success check.

- [x] **Step 4: Run the tests and confirm they pass**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-runtime -p orca-platform -p orca-tools -p orca-tui`
Expected: PASS.

- [x] **Step 5: Commit**

```bash
git add crates
git commit -m "feat: give children both env names and move the update channel to Risso"
```

---

### Task 5: Migration engine

**Files:**
- Create: `crates/orca-runtime/src/home_migration.rs` (status, migrate, rollback, dismiss, plan, journal)
- Create: `crates/orca-runtime/src/home_migration/rewrite.rs` (`rebase`, JSON and SQLite rewrites)
- Create: `crates/orca-runtime/src/home_migration/processes.rs` (process listing)
- Modify: `crates/orca-runtime/src/lib.rs` (`pub mod home_migration;`)
- Modify: `crates/orca-runtime/src/thread_store/local.rs:686` (expose `storage_identity_for_path` to the migration module as `pub(crate)`; it already is)
- Modify: `docs/superpowers/specs/2026-07-28-native-windows-platform-foundation.manifest.json` (symlink, `/proc` read, `mklink`, `tasklist`, `ps`)
- Test: unit tests in each new file; integration test `crates/orca-runtime/tests/home_migration.rs`

**Interfaces:**
- Consumes:
  - `orca_core::brand::{HOME_DIR_NAME, LEGACY_HOME_DIR_NAME, env_var_os_with}`
  - `orca_core::home::{RISSO_HOME_ENV, ORCA_HOME_ENV}`
  - `thread_store::local::storage_identity_for_path(&Path) -> String`
  - `orca_platform::fs::atomic::{atomic_write_private, AtomicWritePolicy::ReplaceDestination}`
- Produces (used by Tasks 6 and 7):

```rust
pub struct MigrationPaths { pub from: PathBuf, pub to: PathBuf }

pub enum MigrationStatus {
    NotNeeded,
    Pending(MigrationPaths),
    Dismissed(MigrationPaths),
    /// A migration or rollback stopped part-way; running it again finishes it.
    Incomplete { paths: MigrationPaths, direction: MigrationDirection },
    /// `~/.orca` is a real directory and `~/.risso` is a non-empty directory.
    Conflict(MigrationPaths),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MigrationDirection { Forward, Rollback }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationStep { CheckProcesses, MoveHome, LinkLegacy, RewriteSessionIndex, RewriteTaskSessions, Finish }

pub enum MigrationEvent {
    StepStarted(MigrationStep),
    Progress { step: MigrationStep, done: u64, total: u64 },
    StepFinished(MigrationStep),
    Warning(String),
}

pub struct RunningProcess { pub pid: u32, pub name: String }

pub struct MigrationReport { pub sessions_rewritten: u64, pub task_files_rewritten: u64, pub linked_legacy: bool, pub warnings: Vec<String> }

pub struct MigrationPlan { pub paths: MigrationPaths, pub sessions_to_rewrite: u64, pub task_files_to_rewrite: u64 }

pub enum MigrationError {
    Running(Vec<RunningProcess>),
    Conflict(PathBuf),
    NotMigrated,
    Io { step: MigrationStep, error: std::io::Error },
}

pub type ProcessLister = fn() -> std::io::Result<Vec<(u32, String)>>;

pub fn migration_status() -> MigrationStatus;                       // production: dirs::home_dir() + process env
pub fn migration_status_in(account_home: &Path, env: &dyn Fn(&str) -> Option<OsString>) -> MigrationStatus;
pub fn plan(paths: &MigrationPaths) -> std::io::Result<MigrationPlan>;
pub fn migrate(paths: &MigrationPaths, list: ProcessLister, on_event: &mut dyn FnMut(MigrationEvent)) -> Result<MigrationReport, MigrationError>;
/// After migration, recreate a missing legacy link and rewrite records still under `from`.
pub fn repair(paths: &MigrationPaths, list: ProcessLister, on_event: &mut dyn FnMut(MigrationEvent)) -> Result<MigrationReport, MigrationError>;
pub fn rollback(account_home: &Path, list: ProcessLister, on_event: &mut dyn FnMut(MigrationEvent)) -> Result<MigrationReport, MigrationError>;
pub fn dismiss(paths: &MigrationPaths) -> std::io::Result<()>;
pub fn list_system_processes() -> std::io::Result<Vec<(u32, String)>>;
pub const JOURNAL_FILE: &str = ".risso-migration.json";
pub const MARKER_FILE: &str = "migrated-from-orca.json";
pub const DISMISSED_FILE: &str = ".risso-migration-dismissed";
```

How the status is decided, in `migration_status_in`:
1. If `RISSO_HOME` or `ORCA_HOME` is set and non-empty → `NotNeeded`.
2. If `to/JOURNAL_FILE` exists with direction `Forward`, or `from/JOURNAL_FILE` exists with direction `Rollback` → `Incomplete`.
3. If `from` is missing, or is a symlink or junction (`symlink_metadata`) → `NotNeeded`.
4. If `from` is a real directory and `to` exists and is non-empty → `Conflict`.
5. If `from/DISMISSED_FILE` exists → `Dismissed`.
6. Otherwise → `Pending`.

How it moves, in one shared routine `move_home(from, to, direction, list, on_event)`:
1. **CheckProcesses**: `list()`, keep names whose file stem (lower-cased, `.exe` stripped) is `orca` or `risso`, drop `std::process::id()`. Any left → `Err(Running)`.
2. Write the journal `{"from","to","direction","startedAtMs"}` into `from`. It travels with the directory.
3. **MoveHome**: if `to` is an empty directory, remove it, then `std::fs::rename(from, to)`. Skip this step when `from` is already gone and `to` holds the journal, which is the resume case.
4. **LinkLegacy** (forward only):
   - Unix: `std::os::unix::fs::symlink(HOME_DIR_NAME, from)`, a relative link.
   - Windows: `cmd /C mklink /J <from> <to>`.
   - A failure is a `Warning`, not an error.
   - Rollback runs with `from = ~/.risso` and `to = ~/.orca`. It removes the `~/.orca` link (only if it is a symlink or junction) before MoveHome, and skips LinkLegacy.
5. **RewriteSessionIndex**: in one transaction, every row in `to/sessions-index.sqlite3` whose `path` is under `from` moves under `to`.
   - Rebase the `path` column and the `path` field inside `summary_json`; P3 found that field in every row.
   - Recompute `storage_identity` per R11, and only when it was non-empty.
   - Report progress every 100 rows.
6. **RewriteTaskSessions**: walk `to/task-sessions/*/tasks.json`. Continuation files are skipped: P3 found the home path in them only inside conversation text and error messages, never as a reference.
   - Parse each file as JSON and rebase only string values stored under a key named `path`. P3 found these at `<task>.budget_reservation.path` and `<task>.subagent_launch_intent.request.budget_reservation.path`, pointing to `<home>/operations/turn_<uuid>.children.json`.
   - Never rewrite free text that mentions a path, such as errors, results or messages.
   - Write a file back with `atomic_write_private(…, ReplaceDestination)` only when something changed.
   - Report progress per file. The author's home has about 9.5k task-session directories, of which 8 needed a change.
7. **Finish**:
   - forward: rename the journal to `MARKER_FILE` with `"state":"done"` and `"migratedAtMs"`.
   - rollback: delete the journal and the marker, and write `DISMISSED_FILE` so the prompt does not reappear.

Rewrites are idempotent: a path already under `to` no longer strips the `from` prefix, so re-running after a crash is safe.

- [x] **Step 1: Write the failing unit tests (`rewrite.rs`)**

```rust
#[test]
fn rebase_moves_paths_under_the_old_home_only() {
    let from = Path::new("/u/.orca");
    let to = Path::new("/u/.risso");
    assert_eq!(rebase("/u/.orca/sessions/a.jsonl", from, to).as_deref(), Some("/u/.risso/sessions/a.jsonl"));
    assert_eq!(rebase("/u/.orca", from, to).as_deref(), Some("/u/.risso"));
    assert_eq!(rebase("/u/.orcanot/x", from, to), None);
    assert_eq!(rebase("relative/.orca/x", from, to), None);
    assert_eq!(rebase("/u/.risso/x", from, to), None);
}

#[test]
fn json_rewrite_moves_path_fields_only() {
    let mut value = serde_json::json!({
        "task-1": {
            "budget_reservation": {"id": "b1", "path": "/u/.orca/operations/turn_1.children.json"},
            "subagent_launch_intent": {"request": {"budget_reservation": {"path": "/u/.orca/operations/turn_1.children.json"}}},
            "error": "/u/.orca/task-sessions/t1 is locked by another process",
            "cwd": "/work/project"
        },
        "items": [{"path": "/elsewhere/x"}, 3, null]
    });
    let changed = rebase_json_path_fields(&mut value, Path::new("/u/.orca"), Path::new("/u/.risso"));
    assert_eq!(changed, 2);
    assert_eq!(value["task-1"]["budget_reservation"]["path"], "/u/.risso/operations/turn_1.children.json");
    assert_eq!(
        value["task-1"]["subagent_launch_intent"]["request"]["budget_reservation"]["path"],
        "/u/.risso/operations/turn_1.children.json"
    );
    assert_eq!(value["task-1"]["error"], "/u/.orca/task-sessions/t1 is locked by another process");
    assert_eq!(value["items"][0]["path"], "/elsewhere/x");
}

#[test]
fn session_index_rewrite_updates_path_and_identity() {
    // Create a sqlite db with the production schema (call the crate's
    // initialize function, or copy its CREATE TABLE from session_index.rs:600),
    // insert two rows under /u/.orca (summary_json = {"path": <same path>, "title": "t"})
    // and one under /elsewhere, run rewrite_session_index, assert two rows moved,
    // their summary_json path field moved with them while "title" is unchanged,
    // their storage_identity (column and summary_json field) equals
    // storage_identity_for_path(new path), and the third row is untouched.
    // Add a fourth, quarantined row under /u/.orca whose session_id equals its
    // storage_identity: afterwards both session_id copies equal the new identity,
    // while a metadata-backed row keeps its UUID session_id.
}
```

`processes.rs` unit tests:

```rust
#[test]
fn product_processes_match_names_not_substrings_and_skip_self() {
    let all = vec![
        (10, "/usr/local/bin/orca".to_string()),
        (11, "risso".to_string()),
        (12, "ORCA.EXE".to_string()),
        (13, "orca-windows-runner.exe".to_string()),
        (14, "/usr/bin/python3".to_string()),
        (15, "orca".to_string()),
    ];
    let found = product_processes(all, 15);
    assert_eq!(found.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![10, 11, 12]);
}

#[test]
fn parse_ps_and_tasklist_output() {
    assert_eq!(parse_ps("  10 /usr/local/bin/orca\n 11 risso\n"), vec![(10, "/usr/local/bin/orca".into()), (11, "risso".into())]);
    assert_eq!(parse_tasklist("\"risso.exe\",\"4182\",\"Console\",\"1\",\"52,000 K\"\r\n"), vec![(4182, "risso.exe".into())]);
}
```

Name resolution by platform:
- On Linux, `list_system_processes` reads the file name of `/proc/<pid>/exe` and skips processes it cannot read, so GNOME's `orca` screen reader (a Python process) never blocks the migration.
- On macOS it runs `ps -A -o pid= -o comm=`.
- On Windows it runs `tasklist /FO CSV /NH`.

- [x] **Step 2: Write the failing integration tests (`crates/orca-runtime/tests/home_migration.rs`)**

Every test builds a fake account home in a tempdir. A helper `fixture(account)` writes:
- `.orca/config.toml`
- `.orca/history.jsonl`
- `.orca/sessions/2026/12/01/s1.jsonl`
- `sessions-index.sqlite3` with one row for `s1`
- `.orca/task-sessions/s1/tasks.json`, with `budget_reservation.path` = `<account>/.orca/operations/turn_1.children.json` and an `error` text that starts with `<account>/.orca/`
- `.orca/task-sessions/s1/continuations/c1.json`, whose message content mentions `<account>/.orca/config.toml`

```rust
fn no_processes() -> std::io::Result<Vec<(u32, String)>> { Ok(vec![]) }
fn an_orca_is_running() -> std::io::Result<Vec<(u32, String)>> { Ok(vec![(4182, "orca".into())]) }
fn no_env(_: &str) -> Option<OsString> { None }

#[test]
fn pending_until_migrated_then_not_needed() { /* status Pending → migrate → NotNeeded */ }

#[test]
fn migrate_moves_links_rewrites_and_marks() {
    // After migrate:
    // - <account>/.risso/config.toml exists
    // - <account>/.orca is a symlink (unix) to .risso and reading .orca/config.toml works
    // - the index row path starts with <account>/.risso
    // - tasks.json's budget_reservation.path is under <account>/.risso, while its error text and
    //   c1.json are byte-for-byte unchanged
    // - .risso/migrated-from-orca.json exists
    // - the report counts 1 session and 1 task file
    // - events arrive in step order CheckProcesses..Finish
}

#[test]
fn running_process_blocks_and_changes_nothing() {
    // migrate with an_orca_is_running → Err(Running([4182 orca])); .orca still a real dir; no .risso.
}

#[test]
fn interrupted_migration_is_incomplete_and_finishes_on_rerun() {
    // Simulate a crash after MoveHome: rename .orca → .risso by hand and put the
    // journal in .risso. Status is Incomplete{Forward}; migrate completes; the
    // marker exists; the rewrites happened once.
}

#[test]
fn rollback_restores_the_orca_home() {
    // migrate, then rollback: .orca is a real directory again with original
    // paths in the index and task files, .risso is gone, the dismissed marker
    // exists, and the status is Dismissed.
}

#[test]
fn env_homes_never_need_migration() {
    // migration_status_in(account, |n| (n == "ORCA_HOME").then(|| "/x".into())) → NotNeeded
}

#[test]
fn non_empty_risso_with_real_orca_is_a_conflict_and_migrate_refuses() { }

#[test]
fn empty_risso_dir_does_not_block() { }

#[test]
fn dismiss_marks_and_status_reports_dismissed() { }

#[test]
fn plan_counts_without_touching_anything() { }
```

Write each body out fully, following the comments; the fixture helper keeps each one short.

- [x] **Step 3: Run the tests and confirm they fail**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-runtime home_migration`
Expected: compile errors / FAIL.

- [x] **Step 4: Implement**

```rust
// rewrite.rs
pub(crate) fn rebase(path: &str, from: &Path, to: &Path) -> Option<String> {
    let rest = Path::new(path).strip_prefix(from).ok()?;
    let moved = if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) };
    Some(moved.to_string_lossy().into_owned())
}

/// Rebase string values stored under a `path` key, the only place P3 found the
/// home path used as a reference. Text that only mentions a path (errors,
/// results, conversation content) is history and stays as written.
pub(crate) fn rebase_json_path_fields(value: &mut serde_json::Value, from: &Path, to: &Path) -> u64 {
    use serde_json::Value;
    match value {
        Value::Object(map) => map
            .iter_mut()
            .map(|(key, item)| match item {
                Value::String(text) if key == "path" => match rebase(text, from, to) {
                    Some(moved) => { *text = moved; 1 }
                    None => 0,
                },
                _ => rebase_json_path_fields(item, from, to),
            })
            .sum(),
        Value::Array(items) => items.iter_mut().map(|item| rebase_json_path_fields(item, from, to)).sum(),
        _ => 0,
    }
}

pub(crate) fn rewrite_session_index(
    home: &Path,
    from: &Path,
    to: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
) -> rusqlite::Result<u64> {
    let db = home.join("sessions-index.sqlite3");
    if !db.exists() {
        return Ok(0);
    }
    let mut connection = rusqlite::Connection::open(&db)?;
    let transaction = connection.transaction()?;
    let rows: Vec<(String, String, String, String)> = transaction
        .prepare("SELECT path, storage_identity, session_id, summary_json FROM sessions")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let total = rows.len() as u64;
    let mut moved = 0;
    for (index, (old, old_identity, old_session_id, summary)) in rows.iter().enumerate() {
        if let Some(new) = rebase(old, from, to) {
            let identity = if old_identity.is_empty() {
                String::new()
            } else {
                crate::thread_store::local::storage_identity_for_path(Path::new(&new))
            };
            // A session without usable metadata uses its storage identity as its
            // session id (local.rs:640), so that id moves with the path (P2).
            let session_id = if !old_identity.is_empty() && old_session_id == old_identity {
                identity.clone()
            } else {
                old_session_id.clone()
            };
            // A summary that does not parse is left as it is; index repair rebuilds it.
            let summary = match serde_json::from_str::<serde_json::Value>(summary) {
                Ok(mut value) => {
                    rebase_json_path_fields(&mut value, from, to);
                    if let Some(object) = value.as_object_mut() {
                        object.insert("storage_identity".into(), identity.clone().into());
                        object.insert("session_id".into(), session_id.clone().into());
                    }
                    value.to_string()
                }
                Err(_) => summary.clone(),
            };
            transaction.execute(
                "UPDATE sessions SET path = ?1, storage_identity = ?2, session_id = ?3, summary_json = ?4 WHERE path = ?5",
                rusqlite::params![new, identity, session_id, summary, old],
            )?;
            moved += 1;
        }
        if index % 100 == 0 || index as u64 + 1 == total {
            on_progress(index as u64 + 1, total);
        }
    }
    transaction.commit()?;
    Ok(moved)
}
```

If P2 decided to keep identities, drop the recompute and keep `identity` as is. If P3 found more columns, extend the `UPDATE`.

`home_migration.rs` implements status, `move_home`, `migrate` (forward: `from = ~/.orca`, `to = ~/.risso`), `rollback` (`from = ~/.risso`, `to = ~/.orca`: remove the `~/.orca` link first, and do no `LinkLegacy`), `dismiss`, and `plan` (counts only), all following the rules above. Wrap each I/O error as `MigrationError::Io { step, error }`. Map Windows sharing violations to an `Io` error whose message says to close programs that use files in the home; P5 gives the error code. `migration_status()` uses `dirs::home_dir()` and `std::env::var_os`. In test builds of this crate it returns `NotNeeded`, so no unit test can see the real home.

Record the new platform calls in the Windows platform foundation manifest, following the pattern of commit 1602f122.

- [x] **Step 5: Run the tests and confirm they pass**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-runtime` (the whole crate; do not filter by module, see `feedback_merge_proof_whole_crate`)
Expected: PASS.

- [x] **Step 6: Validators and commit**

```bash
node scripts/validate-windows-platform-boundaries.mjs && node scripts/test-validate-windows-platform-boundaries.mjs
git add crates/orca-runtime docs/superpowers/specs/2026-07-28-native-windows-platform-foundation.manifest.json
git commit -m "feat: migrate ~/.orca to ~/.risso in place, resumable and reversible"
```

---

### Task 6: `risso migrate` and the doctor check

**Files:**
- Modify: `src/cli.rs` (new `Command::Migrate(MigrateArgs)` and its dispatch)
- Create: `crates/orca-runtime/src/command/migrate.rs`; add `pub mod migrate;` in `crates/orca-runtime/src/command/mod.rs`
- Modify: `crates/orca-runtime/src/diagnostics.rs` (`check_home_migration`, pushed after `check_folder_trust` at about line 196)
- Modify: `docs/public-cli-manifest.json`, `site/src/docs/md/en/cli-reference.mdx`
- Test: unit tests in `command/migrate.rs`, `diagnostics.rs`, and the CLI parse tests in `src/cli.rs`

**Interfaces:**
- Consumes: Task 5's `home_migration::*`
- Produces: `orca_runtime::command::migrate::{MigrateRequest { yes: bool, dry_run: bool, rollback: bool }, run(MigrateRequest) -> i32}`

Behaviour:
- `risso migrate`:
  - Prints the plan ("Move ~/.orca to ~/.risso (rename, no copy); rewrite N session index rows and M task files; link ~/.orca to ~/.risso").
  - Asks `Proceed? [y/N]` when stdin is a terminal and `--yes` was not given.
  - Then runs it, printing `[k/6] <step>… ok` lines and `done/total` for the two rewrite steps.
  - Exit codes: 0 on success. 2 when stdin is not a terminal and `--yes` was not given. 3 when processes are running (listed). 1 on any other error.
- `--dry-run`: print the plan and exit 0.
- `--rollback`: reverse the migration with the same confirmation rules.
- `NotNeeded` without the marker: print "Nothing to migrate: Risso uses <home>." and exit 0.
- `NotNeeded` with `~/.risso/migrated-from-orca.json` present: this is a repair run. Recreate the `~/.orca` link if it is missing, then re-run RewriteSessionIndex and RewriteTaskSessions (`from = ~/.orca`, `to = ~/.risso`). P4 showed that a 0.5.x binary still in use after migration records new sessions under `~/.orca/…`, the link form, and this run moves them. Report what changed and exit 0.
- Dismissal never stops `risso migrate`.
- `Conflict`: exit 1, explaining that both directories exist and which one Risso uses.

Doctor `check_home_migration`:

| Status | Level | Text |
|---|---|---|
| `NotNeeded` + marker | ok | `migrated from ~/.orca on <date>` |
| `NotNeeded` + marker, legacy link missing | warn | ``~/.orca link is missing; Orca 0.5.x will not find your data. Run `risso migrate` to recreate it`` (migrate recreates a missing link when the marker exists) |
| `NotNeeded` + marker, index rows still under `~/.orca` (`SELECT COUNT(*) FROM sessions WHERE path LIKE '<legacy>/%'`) | warn | ``N sessions were recorded through ~/.orca by an older Orca; run `risso migrate` to update them`` |
| `NotNeeded`, no marker | ok | `home <path>` |
| `Pending` / `Dismissed` | warn | ``Orca data is still in ~/.orca; run `risso migrate` `` |
| `Incomplete` | error | ``a migration stopped part-way; run `risso migrate` to finish`` |
| `Conflict` | warn | `both ~/.orca and ~/.risso exist; Risso uses ~/.risso and leaves ~/.orca untouched` |

- [x] **Step 1: Write the failing tests.** Cover:
  - CLI parse of `migrate --dry-run`, `--yes` and `--rollback`
  - `migrate::run_in(account_home, request, list, stdin_is_terminal, out: &mut Vec<u8>)`, the testable core, for: the plan text, the non-terminal refusal (exit 2), the running-process refusal (exit 3), success output with step lines, and the rollback path
  - each doctor row above, through a `check_home_migration_in(account_home, env)` helper

- [x] **Step 2: Run the tests and confirm they fail**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-runtime migrate check_home_migration && cargo nextest run --build-jobs 4 --test-threads 4 -p orca-agent migrate`
Expected: FAIL.

- [x] **Step 3: Implement** the command, the doctor check, the manifest entry and the CLI reference section.

- [x] **Step 4: Run the tests and confirm they pass**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-runtime -p orca-agent`
Expected: PASS.

- [x] **Step 5: Commit**

```bash
git add src/cli.rs crates/orca-runtime docs/public-cli-manifest.json site/src/docs/md/en/cli-reference.mdx
git commit -m "feat: add risso migrate and a doctor check for the home move"
```

---

### Task 7: The TUI startup prompt with live progress

**Files:**
- Create: `crates/orca-tui/src/migration_prompt.rs`; add `pub mod migration_prompt;` in `crates/orca-tui/src/lib.rs`
- Modify: `src/cli.rs` (the `None =>` branch at about line 1345, before `prepare_interactive`)
- Modify: the surface contract manifest and digest if `validate-runtime-surface-contract.mjs` lists the new TUI entrypoint (follow `feedback_run_validators_before_push`)
- Test: unit tests in `migration_prompt.rs`; pty check in Step 6

**Interfaces:**
- Consumes:
  - Task 5's `home_migration::{migration_status, migrate, list_system_processes, dismiss, MigrationStatus, MigrationEvent, MigrationStep, MigrationError, RunningProcess, MigrationReport}`
  - Task 4's `update_check::{current_update_action, run_update, UpdateAction::SwitchNpmPackage, UpdateRunOutcome}`
  - Task 2's `brand::invoked_as_legacy_command`
- Produces: `orca_tui::migration_prompt::run_before_launch() -> Option<i32>`. `None` means go on launching. `Some(code)` means exit with `code` (130 for quit, 0 after an npm switch).

Design. The logic is pure and the terminal shell around it is thin, mirroring `crates/orca-tui/src/cli.rs` `prompt_for_update`, `write_update_prompt_body` and `RawModeGuard`:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OfferChoice { MigrateNow, RemindLater, DontAskAgain }

#[derive(Debug, PartialEq, Eq)]
enum OfferKey { Move(OfferChoice), Choose(OfferChoice), Quit, Ignore }

fn offer_key(highlighted: OfferChoice, key: KeyEvent) -> OfferKey;   // Up/k, Down/j wrap; 1/2/3 choose; Enter chooses highlighted; Esc → RemindLater; Ctrl+C/Ctrl+D → Quit

#[derive(Debug, Clone, PartialEq, Eq)]
enum StepState { Waiting, Running { done: u64, total: u64 }, Done, Skipped, Failed }

struct ProgressView { steps: Vec<(MigrationStep, StepState)>, include_npm_switch: bool, npm_switch: StepState, warnings: Vec<String> }

impl ProgressView {
    fn new(include_npm_switch: bool) -> Self;
    fn apply(&mut self, event: &MigrationEvent);
}

fn write_offer(out: &mut impl Write, from: &Path, to: &Path, highlighted: OfferChoice) -> io::Result<()>;
fn write_progress(out: &mut impl Write, from: &Path, to: &Path, view: &ProgressView) -> io::Result<()>;
fn write_blocked(out: &mut impl Write, processes: &[RunningProcess]) -> io::Result<()>;
fn write_failed(out: &mut impl Write, error: &MigrationError, from: &Path, to: &Path) -> io::Result<()>;
fn progress_bar(done: u64, total: u64, width: usize) -> String;   // "[██████░░░░]"
fn display_home(path: &Path) -> String;                            // "~/.orca" when under the account home
```

Flow of `run_before_launch`:
1. If stdin or stdout is not a terminal → `None`.
2. Call `crate::stdio_guard::clear_stdio_nonblocking()` (the npm wrapper flips `O_NONBLOCK`).
3. If `invoked_as_legacy_command()` and stderr is a terminal → print the R6 note.
4. Match `migration_status()`:
   - `Pending` or `Incomplete` (Incomplete skips the offer and goes straight to progress, titled "Finishing the migration"): continue.
   - Anything else → `None`.
5. Install the termination-signal guard as `cli.rs` does for the update prompt, then enter raw mode with a `RawModeGuard`.
6. Offer loop. RemindLater → `None`. DontAskAgain → `dismiss` (on failure print a warning) → `None`. Quit → `Some(130)`.
7. Progress:
   - Run `migrate` on a worker thread that sends each `MigrationEvent` over an `mpsc` channel.
   - The main loop redraws on every event: move to column 0, clear from the cursor down, `write_progress`.
   - While the worker runs, ignore key presses except Ctrl+C. Ctrl+C prints "Finishing the current step…" and the worker is not interrupted; every step is short and the journal makes a stop safe either way.
8. `Err(Running)` → blocked screen: `r` re-runs from CheckProcesses, `l` → `None`, Ctrl+C → `Some(130)`.
9. Any other `Err` → failed screen: Enter → `None`, `q` → `Some(1)`.
10. On success:
    - Bridge installs: if `current_update_action() == UpdateAction::SwitchNpmPackage`, mark the npm step Running, leave raw mode, and run `run_update(&action)` so npm's output shows. `Updated` → print ``Done. Start Risso with `risso`.`` → `Some(0)`. `Started` (Windows) → print "The package switch finishes after this window closes. Start Risso with `risso` afterwards." → `Some(0)`. `Failed`, `StartFailed` → print the command to run by hand → `None` (the data is migrated; carry on).
    - Otherwise: "Done. Press Enter to start Risso." → `None`.

Wiring in `src/cli.rs`:

```rust
None => {
    if let Some(code) = orca_tui::migration_prompt::run_before_launch() {
        return code;
    }
    let resume_without_selector = cli.resume.as_deref() == Some("");
    // … unchanged …
}
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn offer_keys_move_choose_and_quit() {
    use OfferChoice::*;
    assert_eq!(offer_key(MigrateNow, key(KeyCode::Down)), OfferKey::Move(RemindLater));
    assert_eq!(offer_key(MigrateNow, key(KeyCode::Up)), OfferKey::Move(DontAskAgain));
    assert_eq!(offer_key(RemindLater, key(KeyCode::Char('k'))), OfferKey::Move(MigrateNow));
    assert_eq!(offer_key(RemindLater, key(KeyCode::Enter)), OfferKey::Choose(RemindLater));
    assert_eq!(offer_key(MigrateNow, key(KeyCode::Char('3'))), OfferKey::Choose(DontAskAgain));
    assert_eq!(offer_key(MigrateNow, key(KeyCode::Esc)), OfferKey::Choose(RemindLater));
    assert_eq!(offer_key(MigrateNow, ctrl('c')), OfferKey::Quit);
    assert_eq!(offer_key(MigrateNow, ctrl('d')), OfferKey::Quit);
}

#[test]
fn offer_screen_text() {
    let mut out = Vec::new();
    write_offer(&mut out, Path::new("~/.orca"), Path::new("~/.risso"), OfferChoice::MigrateNow).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Orca is now Risso."));
    assert!(text.contains("> 1. Migrate now"));
    assert!(text.contains("  2. Remind me next time"));
    assert!(text.contains("  3. Don't ask again (run `risso migrate` any time)"));
    assert!(text.lines().all(|line| !line.contains('\n')));
    assert!(text.contains("\r\n"));
}

#[test]
fn progress_view_follows_events() {
    let mut view = ProgressView::new(false);
    view.apply(&MigrationEvent::StepStarted(MigrationStep::CheckProcesses));
    view.apply(&MigrationEvent::StepFinished(MigrationStep::CheckProcesses));
    view.apply(&MigrationEvent::StepStarted(MigrationStep::RewriteSessionIndex));
    view.apply(&MigrationEvent::Progress { step: MigrationStep::RewriteSessionIndex, done: 812, total: 1630 });
    let mut out = Vec::new();
    write_progress(&mut out, Path::new("~/.orca"), Path::new("~/.risso"), &view).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("✓ Check that no Orca or Risso is running"));
    assert!(text.contains("▸ Update the session index"));
    assert!(text.contains("812/1630"));
    assert!(!text.contains("Switch npm package"));
}

#[test]
fn npm_switch_row_only_for_bridge_installs() {
    let view = ProgressView::new(true);
    let mut out = Vec::new();
    write_progress(&mut out, Path::new("~/.orca"), Path::new("~/.risso"), &view).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("Switch npm package to @blade-ai/risso"));
}

#[test]
fn progress_bar_is_bounded() {
    assert_eq!(progress_bar(0, 0, 10), "[░░░░░░░░░░]");
    assert_eq!(progress_bar(5, 10, 10), "[█████░░░░░]");
    assert_eq!(progress_bar(12, 10, 10), "[██████████]");
}

#[test]
fn blocked_screen_lists_processes_and_keys() {
    let mut out = Vec::new();
    write_blocked(&mut out, &[RunningProcess { pid: 4182, name: "orca".into() }]).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("4182  orca"));
    assert!(text.contains("press r to retry or l to do it later"));
}
```

`key()` and `ctrl()` build `KeyEvent`s the way the existing `cli.rs` tests at about line 300 do.

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-tui migration_prompt`
Expected: FAIL.

- [ ] **Step 3: Implement** `migration_prompt.rs` and the `src/cli.rs` wiring as designed above.

- [ ] **Step 4: Run the tests and confirm they pass, then run the validators**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-tui && node scripts/validate-runtime-surface-contract.mjs && node scripts/test-validate-runtime-surface-contract.mjs`
Expected: PASS. Fix the contract manifest and digest chain if the validator lists the new entrypoint.

- [ ] **Step 5: Commit**

```bash
git add crates/orca-tui src/cli.rs docs/superpowers/specs
git commit -m "feat: offer the Risso home migration at startup with live progress"
```

- [ ] **Step 6: Real-terminal check (pty plus pyte, per `feedback_verify_tui_in_real_terminal`)**

```bash
cargo build -j 4
ACCT="$HOME/Library/Caches/risso-pty/acct"; rm -rf "$ACCT"; mkdir -p "$ACCT"
cp -R "$HOME/Library/Caches/risso-p3/acct/.orca" "$ACCT/.orca"
python3 - <<'PY'
import os, pty, time, pyte, select
acct = os.path.expanduser("~/Library/Caches/risso-pty/acct")
screen = pyte.Screen(100, 30); stream = pyte.ByteStream(screen)
pid, fd = pty.fork()
if pid == 0:
    os.environ["HOME"] = acct
    os.execv("target/debug/risso", ["orca"])          # argv0 "orca" → legacy note
def pump(t=1.5):
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.1)
        if r:
            try: stream.feed(os.read(fd, 65536))
            except OSError: return
pump(); print("\n".join(screen.display)); os.write(fd, b"\r"); pump(4); print("\n".join(screen.display))
os.write(fd, b"\r"); pump(3); print("\n".join(screen.display)); os.write(fd, b"\x03"); pump(1)
PY
ls -la "$ACCT"
sqlite3 "$ACCT/.risso/sessions-index.sqlite3" 'select path from sessions limit 3'
```

Expected:
- the offer screen
- the checklist with every step ticked
- "Done. Press Enter to start Risso."
- then the TUI
- `.orca -> .risso`
- index paths under `.risso`

Then relaunch with `--resume` in the pty and confirm the old sessions are listed. Repeat once with a second `target/debug/risso` already running in another pty and confirm the blocked screen, `r` after quitting it, and `l`. Paste the screens into the task report.

---

### Task 8: Binary name, alias notice and helper names

**Files:**
- Modify: `Cargo.toml` (`[[bin]] name = "risso"`; the package stays `orca-agent`)
- Modify: `crates/orca-windows-runner/Cargo.toml`, `crates/orca-windows-sandbox-setup/Cargo.toml` (bin names `risso-windows-runner`, `risso-windows-sandbox-setup`)
- Modify: `crates/orca-runtime/src/subagent_async_worker.rs:1775`, plus every lookup found by `git grep -nE 'windows-runner|windows-sandbox-setup' -- crates src ':!*/tests/*'` (new name first, then the legacy name)
- Modify: `src/cli.rs` (`#[command(name = "risso")]`, about text, `"orca: "` error prefixes → `"risso: "`)
- Modify: the 29 files with 181 `CARGO_BIN_EXE_orca` references → `CARGO_BIN_EXE_risso`
- Modify: scripts that call `target/{debug,release}/orca` (`git grep -nE 'target/(debug|release)/orca\b' -- scripts .github`)
- Test: existing CLI tests (they now spawn `risso`), plus one helper-lookup unit test

**Interfaces:**
- Consumes: `brand::{COMMAND_NAME, LEGACY_COMMAND_NAME}`
- Produces: `fn windows_helper_path(dir: &Path, stem: &str) -> Option<PathBuf>`, which tries `risso-<stem>.exe` and then `orca-<stem>.exe`. It is used by the runner and setup lookups.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn windows_helpers_prefer_the_risso_name_and_fall_back() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(windows_helper_path(dir.path(), "windows-runner"), None);
    std::fs::write(dir.path().join("orca-windows-runner.exe"), b"").unwrap();
    assert_eq!(windows_helper_path(dir.path(), "windows-runner"), Some(dir.path().join("orca-windows-runner.exe")));
    std::fs::write(dir.path().join("risso-windows-runner.exe"), b"").unwrap();
    assert_eq!(windows_helper_path(dir.path(), "windows-runner"), Some(dir.path().join("risso-windows-runner.exe")));
}
```

- [ ] **Step 2: Run it and confirm it fails**

Run: `cargo nextest run --build-jobs 4 --test-threads 4 -p orca-runtime windows_helpers_prefer`
Expected: FAIL.

- [ ] **Step 3: Implement**
  - Rename the bins.
  - `sed` `CARGO_BIN_EXE_orca` → `CARGO_BIN_EXE_risso` across the 29 files.
  - Change the clap name and about text: "Risso: a DeepSeek-native terminal coding agent."
  - Update every error prefix and the test assertions that match them.
  - Add the helper lookup.
  - Update the scripts.

- [ ] **Step 4: Run the whole suite**

Run (about 18 minutes; HOME outside /tmp):

```bash
H="$HOME/Library/Caches/risso-suite-home-$(date +%s)"; mkdir -p "$H"
HOME="$H" cargo nextest run --build-jobs 4 --test-threads 4 --workspace
```

Expected: PASS. Any failure that also fails on `main` gets recorded, not fixed here.

- [ ] **Step 5: Commit**

```bash
git add -A Cargo.toml Cargo.lock crates src scripts .github
git commit -m "feat: ship the binary as risso and keep orca helper names as a fallback"
```

---

### Task 9: Distribution (npm, release archives, installers, Pages)

**Files:**
- Move: `npm/orca/` → `npm/risso/` (`git mv`), then edit:
  - `package.json`: name `@blade-ai/risso`, bin `{ "risso": "bin/risso.js" }`, optionalDependencies `@blade-ai/risso-<platform>`
  - `bin/orca.js` → `bin/risso.js`
  - `TARGETS`: packageName `@blade-ai/risso-…`, binaryName `risso`
  - env set for the child: `RISSO_MANAGED_BY_NPM`, `RISSO_MANAGED_PACKAGE_ROOT`, `RISSO_NODE_PATH`, plus the legacy `ORCA_*` copies of each so the scripts of a 0.5.x-era hook keep working
- Create: `npm/orca/package.json` (bridge), `npm/orca/bin/orca.js`, `npm/orca/README.md`
- Modify: `npm/platform-package.json`
- Modify: `scripts/release/stage-npm.mjs`, `verify-version-sync.mjs` (+ its test), `verify-published.mjs`, `smoke-npm.mjs`
- Modify: `.github/workflows/release.yml`
- Modify: `install.sh`, `install.ps1`
- Modify: `.github/workflows/pages.yml` (CNAME), plus the release-gate logic so prereleases never deploy the site
- Test: `node scripts/release/test-*.mjs`, a local `npm pack` smoke, `sh -n install.sh`, and PowerShell parse on the Windows VM

Bridge `npm/orca/package.json`:

```json
{
  "name": "@blade-ai/orca",
  "version": "0.6.0",
  "description": "Orca is now Risso. This package keeps the `orca` command working and installs @blade-ai/risso.",
  "license": "<same as npm/risso>",
  "repository": { "type": "git", "url": "git+https://github.com/echoVic/risso.git" },
  "type": "module",
  "bin": { "orca": "bin/orca.js" },
  "files": ["bin", "README.md"],
  "dependencies": { "@blade-ai/risso": "0.6.0" },
  "engines": "<same as npm/risso>"
}
```

Bridge `npm/orca/bin/orca.js`:

```js
#!/usr/bin/env node
// Orca is now Risso. Run Risso's launcher and tell it how it was started.
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const require = createRequire(import.meta.url);
process.env.RISSO_INVOKED_AS = "orca";
process.env.RISSO_NPM_BRIDGE = "1";
await import(pathToFileURL(require.resolve("@blade-ai/risso/bin/risso.js")).href);
```

If P1(d) showed that `require.resolve` fails for a subpath, add `"exports": { "./bin/risso.js": "./bin/risso.js", "./package.json": "./package.json" }` to `npm/risso/package.json`. If P1(e) showed the package root points at the wrong package, fix that in `risso.js`.

`release.yml`:
- Archive `dist/risso-${target}.tar.gz` / `.zip` containing `risso` (or `risso.exe` and both `risso-windows-*.exe` helpers).
- Also archive `dist/orca-${target}.tar.gz` / `.zip` with the same binaries under the old member names (`orca`, `orca.exe`, `orca-windows-runner.exe`, `orca-windows-sandbox-setup.exe`). Each gets a `.sha256`.
- npm publishes in order: the six `@blade-ai/risso@<ver>-<plat>` versions tagged `native`, then `@blade-ai/risso`, then the bridge `@blade-ai/orca`.
- For an rc, the launcher and bridge publish with `--tag next`, so `latest` only tracks stable releases.

Changed during execution (2026-12-09): Publish platform payloads as alias versions of `@blade-ai/risso` under `native`.

`install.sh`:
- Release inputs, first non-empty wins: `RISSO_REPO`, then `ORCA_REPO` (default `echoVic/risso`), and `RISSO_VERSION`, then `ORCA_VERSION` (default `latest`). The script also accepts `RISSO_NON_INTERACTIVE`, then `ORCA_NON_INTERACTIVE`, and `INSTALL_DIR`.
- Download `risso-${target}.tar.gz`.
  - On a 404, fall back to `orca-${target}.tar.gz` (a pre-0.6 release) and install it as `orca`, exactly as before.
  - On success, install `${INSTALL_DIR}/risso`. An upgrade has either an Orca-owned file at `${INSTALL_DIR}/orca` or an `orca` elsewhere on `PATH` that reports `orca 0.`. An Orca-owned file is a symlink resolving to the installed `risso` or a file whose first `--version` line starts with `orca 0.` or `risso `.
  - On an upgrade, create or refresh the relative `orca` symlink, replacing only an Orca-owned file. Leave an unrelated `orca` in place and report its path. Skip creating the alias when `RISSO_NO_ORCA_ALIAS=1`. Report the path and version if `orca` elsewhere on `PATH` still runs an older Orca.
- The closing message names `risso`.

Changed during execution (2026-12-09): Alias creation is upgrade-only. Match an existing command by its link target or version before replacing it.

`install.ps1`:
- Keep the parameters `-InstallDir`, `-WaitForPid`, `-NonInteractive`.
- Env inputs mirror `install.sh`.
- Default install dir: `%LOCALAPPDATA%\Programs\Risso\bin`, unless `%LOCALAPPDATA%\Programs\Orca\bin\orca.exe` exists. Then use that directory, so a machine keeps one install on PATH.
- Install `risso.exe` and both `risso-windows-*.exe` helpers. On an upgrade, keep `orca.exe` as a hardlink to `risso.exe`, or a copy when the hardlink fails (P5), using the same backup-move replacement. Apply the same version checks, `PATH` notice, and opt-out as `install.sh`.
- The 404 fallback to the `orca-` zip works as in `install.sh`.
- Resolve the `windows-capabilities` state home using R3, including its marker check.

Changed during execution (2026-12-09): The Windows installer follows the same upgrade-only rule and reads release overrides as non-empty values.

`pages.yml`: write `rissoagent.dev` to `site/dist/CNAME`. Make the release gate open only for a published, non-prerelease GitHub Release of the version on `main`.

- [ ] **Step 1: Write the failing tests**

In `scripts/release/test-verify-version-sync.mjs`:
- add cases where `npm/orca` (bridge) and its `@blade-ai/risso` dependency pin each disagree with Cargo.toml; expected: fail

In `test-stage-npm.mjs`, or the existing stage test, assert the staged tarballs are:
- `blade-ai-risso-0.6.0.tgz`
- six `blade-ai-risso-0.6.0-<platform>.tgz` for the alias versions
- `blade-ai-orca-0.6.0.tgz`
- and that the bridge's `package.json` pins `@blade-ai/risso` exactly

Changed during execution (2026-12-09): Staging names the platform tarballs by version first, then platform.

- [ ] **Step 2: Run them and confirm they fail**

Run: `node scripts/release/test-verify-version-sync.mjs && node scripts/release/test-stage-npm.mjs`
Expected: FAIL.

- [ ] **Step 3: Implement** everything above. Bump the version to `0.6.0` in all places.

- [ ] **Step 4: Verify locally**

```bash
node scripts/release/test-verify-version-sync.mjs && node scripts/release/verify-version-sync.mjs
sh -n install.sh
# Local smoke with the P1 verdaccio registry: stage the packages with this
# machine's binary, publish them to localhost:4873, then:
#  - fresh: npm i -g --prefix P1 @blade-ai/risso → `risso --version` prints 0.6.0
#  - upgrade: 0.5.32 from npmjs, then @blade-ai/orca@latest from local → `orca` shows the migration offer (HOME=throwaway)
#  - switch: run the SwitchNpmPackage command against local → `risso` exists, `orca` gone
INSTALL_DIR="$(mktemp -d)" RISSO_VERSION=v0.5.32 sh install.sh   # exercises the orca- fallback against the real 0.5.32 release
```

Expected: every command succeeds as described.

- [ ] **Step 5: Commit**

```bash
git add -A npm scripts/release .github/workflows install.sh install.ps1
git commit -m "feat: publish @blade-ai/risso with an @blade-ai/orca bridge and dual-named archives"
```

---

### Task 10: User-visible rebrand

**Files:**
- Modify: user-facing strings in `crates/orca-tui/src/**` (welcome, status line, titles, `/help`, update prompt), `crates/orca-runtime/src/**` (the system prompt identity "You are Orca…" and doctor text), `src/cli.rs` (help)
- Modify: the ACP `agent_info` (`crates/orca-runtime/src/acp/agent.rs:3119`), ACP `client_info` (`crates/orca-runtime/src/acp/client.rs:300`) and MCP `clientInfo` (`crates/orca-mcp/src/transport.rs:220`) names
- Modify: golden and snapshot files that capture those strings (update them through each crate's existing golden-update path)
- Modify: `README.md` and its six translations; user docs under `docs/` other than `docs/superpowers/{plans,specs}`; `site/**` text, install commands and `orcaagent.dev`/`echoVic/orca-agent` links; `site/package.json` name; the changelog entry for 0.6.0
- Test: the whole workspace suite and the site build

Rules:
- Use `rg -n '\bOrca\b|\borca\b' crates/orca-tui/src crates/orca-runtime/src src --type rust` and change only string literals and doc text that a user sees. Leave Rust paths (`orca_core::…`), crate names, frozen identifiers, test env names and `orca-th` alone.
- In the system prompt, change the identity to Risso. Expect one prompt-cache miss per session on upgrade; mention it in the release note.
- Every README gets a line under the title: "Formerly Orca. Existing installs move over on first launch; see Migrating from Orca." Add a "Migrating from Orca" section covering: what moves, `risso migrate`, `--rollback`, env variables, project `.risso/`, and the `orca` alias through 0.6.x.
- The changelog and release-note draft for 0.6.0 cover:
  - the rename
  - the one-click migration
  - path-derived `storageIdentity` values (and the synthetic IDs of quarantined sessions) changing once; session UUIDs do not change
  - a 0.5.x binary still installed after migrating (P4): it keeps working through the `~/.orca` link. Its sandbox does not protect `~/.risso`, because Seatbelt matches the path as written. Sessions it creates are recorded under `~/.orca/…` until `risso migrate` is run again. Advise removing it.
  - the npm switch
  - the `orca` alias through 0.6.x
  - the GitHub repo URL change (old URLs redirect)

- [ ] **Step 1:** Change the strings and update goldens and snapshots.
- [ ] **Step 2:** Run the whole suite as in Task 8, Step 4, plus `cd site && npm ci && npm run build`. Expected: PASS.
- [ ] **Step 3:** Run all four validators and their tests. Expected: PASS.
- [ ] **Step 4: Commit**

```bash
git add -A crates src README* docs site CHANGELOG* 2>/dev/null
git commit -m "docs: rebrand user-facing text to Risso"
```

---

### Task 11: Release 0.6.0 (operations; the user does the account steps)

No code. Run the steps in this order; each one leaves old clients working.

- [x] **Step 1a (user):** Buy rissoagent.dev in Cloudflare. Done 2026-12-04 03:08 UTC; RDAP shows it expires 2027-12-04. Leave its DNS empty until Step 7: GitHub Pages serves one custom domain per repo, so adding rissoagent.dev in Pages now would take orcaagent.dev, and with it `orcaagent.dev/install.sh`, offline.- [x] **Step 2 (user):** Rename the GitHub repo to `echoVic/risso` in Settings → General. Done by the user before 2026-12-06 (see R1); the local remote still needs the `set-url` below. Then:

```bash
git remote set-url origin https://github.com/echoVic/risso.git
curl -sI https://github.com/echoVic/orca-agent | grep -i location
```

Expect `location: https://github.com/echoVic/risso`.

- [ ] **Step 3 (user):** npm trusted publishing.
  - For the existing `@blade-ai/orca`, edit its trusted publisher to repository `echoVic/risso` and the release workflow. The OIDC claim carries the new repo name, so the bridge publish fails without this edit. Done 2026-12-06: the user added `echoVic/risso` beside `echoVic/orca-agent` (R1).
  - Add the trusted publisher for `@blade-ai/risso` (repo `echoVic/risso`, workflow `release.yml`). The `0.0.1` placeholder reserves the package name for the launcher and all six platform versions. Deprecate it with `npm deprecate @blade-ai/risso@0.0.1 "placeholder"` after the rc publishes.

  Changed during execution (2026-12-09): One package needs a new trusted publisher. The platform versions share it, and the `0.0.1` placeholder is deprecated after the rc publishes.

- [ ] **Step 4:** Prepare version `0.6.0-rc.1` in the release branch and merge `feat/rename-risso` to `main` through a PR. Wait for Linux and Windows CI to go green on that SHA (`project_release_process`).

  Changed during execution (2026-12-09): Put the rc version on the merge SHA that will be tagged.

- [ ] **Step 5:** Release candidate.
  1. Tag `v0.6.0-rc.1` on the Step 4 merge SHA as soon as its main checks pass. CI publishes the launcher and bridge under `next` and creates a GitHub prerelease. Pages waits for the final release.
  2. Run `verify-release.yml` with `version=0.6.0-rc.1` once the rc is published.
  3. Verify on macOS:
     - npm upgrade path: install 0.5.32, then `npm i -g @blade-ai/orca@next`, launch `orca`, migrate, switch, run `risso`
     - standalone: `INSTALL_DIR=… RISSO_VERSION=v0.6.0-rc.1 sh install.sh` over a 0.5.32 install
  4. Verify on the Windows VM:
     - npm path
     - `install.ps1 -InstallDir …` over 0.5.32, then the migration prompt in `cmd` (code page 936)
     - an AppContainer-sandboxed command after the migration
  5. Fix anything found and cut `rc.2` if needed.

  Changed during execution (2026-12-09): Tag the rc from the merge and run the verifier against that published version.

- [ ] **Step 6:** Set the version to `0.6.0`, merge, wait for green CI, and tag `v0.6.0`. CI publishes the launcher and bridge under `latest` and creates the GitHub Release. Pages then deploys with CNAME `rissoagent.dev`. Run `verify-release.yml` with `version=0.6.0` once it is published.

  Changed during execution (2026-12-09): Verify the final published version as well as the rc. Platform payloads publish under `native`.

- [ ] **Step 7 (user and me together, minutes apart):**
  1. In repo Settings → Pages, set the custom domain to `rissoagent.dev`.
  2. Point the rissoagent.dev DNS at GitHub Pages and wait for HTTPS: `curl -sI https://rissoagent.dev/install.sh` returns 200.
  3. On the orcaagent.dev zone: proxy the records and add a Redirect Rule. Use the dynamic expression `concat("https://rissoagent.dev", http.request.uri.path)`, status 301, with the query string preserved.
  4. Check it:

```bash
curl -sI https://orcaagent.dev/install.sh | grep -iE '^(HTTP|location)'        # 301 → https://rissoagent.dev/install.sh
curl -fsSL https://orcaagent.dev/install.sh | head -3                         # the new script
```

   Between steps 1 and 3, `orcaagent.dev/install.sh` is down. Do these steps back to back, at a quiet hour.
- [ ] **Step 8:** Run the verification matrix on the published release and record the results here:
  - fresh `npm i -g @blade-ai/risso` (macOS, Linux container if available, Windows VM)
  - 0.5.32 npm user via the in-app update
  - 0.5.32 standalone user via the in-app update on macOS and via `irm https://rissoagent.dev/install.ps1 | iex` in PowerShell on Windows
  - `curl -fsSL https://rissoagent.dev/install.sh | sh` fresh
  - `risso doctor` after migrating
  - `risso migrate --rollback`, then `risso migrate` again

  Changed during execution (2026-12-09): Verify the documented manual Windows standalone upgrade.

- [ ] **Step 9:** Publish the release note, update the website, and post the rename notice where Orca was announced (V2EX thread `reference_v2ex_launch_post`).

---

## After 0.6.x (not in this plan)

- 0.7.0 could:
  - drop the `orca` alias and stop publishing the bridge
  - run `npm deprecate @blade-ai/orca "Orca is now Risso: npm i -g @blade-ai/risso"`
  - stop shipping `orca-<target>` archives
- Keep reading `ORCA_*`, `~/.orca` and project `.orca/` for longer than that; reading them costs little.
- Keep orcaagent.dev and its redirect for at least a year after 0.7.0.

## Sequencing with other work

Decided 2026-12-04 that `feat/recurring-tasks` (stage 2) merges first. On 2026-12-05, with that branch in its final checks, the rename branch was rebased onto it and work starts in the worktree. The two checks the first decision asked for, run against `d0145cf3`:
- Recurring schedules store no absolute home path:
  - The task list lives in the session file (name, rule, prompt, model). `run_session` there and in `runs.jsonl` is a thread id. `grants` is carried but never set.
  - Per-task files sit at `task-sessions/<session>/schedules/<task>/{notes.md,runs.jsonl}`. `tasks::scheduled_task_dir` derives that directory from the home at run time, so it moves with the home.
  - `notes.md` is model-written free text, which R11 leaves alone. Retention's `kept_scheduled_runs` is a report and is not stored.
  - Task 5's rewrite list is unchanged.
- No new production `ORCA_` read or `".orca"` literal. The new names (`ORCA_TEST_*`, `ORCA_*_ESCAPE_HOLDER`, `ORCA_SEATBELT_SOCKET_CLIENT`, `ORCA_OUTPUT_TEST_*`, `ORCA_UPDATE_GOLDEN`, `ORCA_CUSTOM_AGENT_WORKER_FIXTURE`) are test-only and stay. `ORCA_BASE_URL` and `ORCA_REASONING_EFFORT` are read in `environment_overrides`, which Task 2 already covers.

Do Task 10, the mass string change, last and close to the release, to keep the conflict window short.

## Probe results

**P1 (npm bridge), 2026-12-04, Codex, Darwin arm64, node 22.23.1 / npm 10.9.2.** Fake packages laid out like the real launcher, served from a local Verdaccio. Full transcript: `target/risso-probes/report-p1-p2.md` in the worktree (not committed).
- (a) Global `@blade-ai/orca@0.5.32` from npmjs, then `npm install -g @blade-ai/orca@latest` from the local registry, which is the 0.5.x update. Exit 0, no EEXIST. `orca` reached the risso platform binary with `RISSO_INVOKED_AS=orca` and `RISSO_NPM_BRIDGE=1`.
- (b) `npm install -g @blade-ai/risso@latest`, then `npm uninstall -g @blade-ai/orca`. Both exit 0, no EEXIST. Only the `risso` bin is left, and it runs.
- (c) The platform package installs under the bridge: `@blade-ai/orca/node_modules/@blade-ai/risso-darwin-arm64`.
- (d) `require.resolve("@blade-ai/risso/bin/risso.js")` from the bridge works without an `exports` field. npm 10 global installs use the shallow strategy (Arborist forces it), which nests risso under the bridge; `--install-strategy=nested` gives the same layout.
- (e) Under the bridge, `RISSO_MANAGED_PACKAGE_ROOT` is the nested `@blade-ai/orca/node_modules/@blade-ai/risso`. This is harmless: `UpdateAction` decides on `RISSO_NPM_BRIDGE`, not on the root.
- (f) A fresh `@blade-ai/risso` install exposes only `risso`.
- (g) Installing the bridge where `@blade-ai/risso` is already global: no EEXIST, and both bins work.
- R5 holds as written. Task 9 needs no `exports` field. Windows was not run; it is covered by the rc check (Task 11 Step 5).
- Note for local smoke tests: `npm publish` to Verdaccio needs auth, so the probe published `npm pack` tarballs with an anonymous PUT helper.

Changed during execution (2026-12-09): Describe the historical switch as two commands and preserve its tested `@latest` input.

**P2 (`storage_identity` consumers), 2026-12-04, Codex, source trace.** Decision: **recompute** (R11 amended above).
- It is recomputed from the current path by the filesystem fallback lookup (`thread_store/local.rs:1004`), pending-delete recovery (`thread_store/retention.rs:40`), and index repair (`thread_store/session_index.rs:286`, which compares the cached `summary_json` identity with a rescan). It is read from the column by the SQLite selector (`session_index.rs:505`).
- It is cached twice: in the column and in `summary_json.storage_identity`. Sessions without metadata also use it as `session_id` (`local.rs:640`). On the author's index that is 178 of 6515 rows, all `quarantined`; no task-session, goal or history entry references those IDs.
- Task sessions, goals, rewind and continuations key on `session_id` (UUID), never on `storage_identity`.
- It is exposed by app-server `thread/list`, `thread/search` and `thread/read`, and `thread/read` accepts it as `threadId`. ACP has no dedicated field. No shipped client (TUI attach, ACP bridge) persists it across restarts.
- Task 5's index rewrite therefore updates `path`, `storage_identity`, `session_id` (only when it equals the old identity) and the same three values inside `summary_json`, together in one transaction.

**P3 (files that store the absolute home path), 2026-12-04.** This was a read-only scan of the author's real `~/.orca` (2.4 GB, 6515 indexed sessions, about 9.5k task-session directories) with `grep -rlF --binary-files=text "$HOME/.orca"`; 15 files matched. Because the real home is a superset of a synthetic one, no synthetic run was needed. Alarms (v0.5.31) live inside the session file, and the TUI Review feature merged in f624e862 only adds test-only variables.
- `sessions-index.sqlite3`: the `sessions.path` column in all 6515 rows, and the top-level `path` field of `sessions.summary_json` in all 6515 rows. `storage_identity` is non-empty in all 6515. `source_fingerprint` and `health_issue_json` never contain it. `index_meta` holds `schema_version=6` and `backfill_complete=1`, with no paths.
- `task-sessions/<id>/tasks.json`, in 8 files: references exist only at `<task>.budget_reservation.path` and `<task>.subagent_launch_intent.request.budget_reservation.path`, as `<home>/operations/turn_<uuid>.children.json`. Every other hit is free text (`<task>.error`, `<task>.result`).
- `task-sessions/<id>/continuations/*.json`, in 4 files: free text only (`checkpoint.conversation.messages[].content`, `reasoning_content`, `tool_calls[].arguments`, `terminal.error`, `terminal.result`). No references.
- `sessions/**/*.jsonl`, in 2 files: free text only (tool-call arguments, a lock error message).
- No hits in `goals.sqlite3` (and its WAL), `history.jsonl`, `config.toml`, `operations/`, `rewind/`, `memory/`, `task-index.json`, `agent-events.jsonl`, `logs/`.
- Ruling: the rewrite is key-aware. Only JSON string values under a `path` key that start with the old home move (Task 5, Steps 5–6). Continuations and transcripts are not touched.

**P4 (0.5.32 through a symlinked home), 2026-12-04, macOS.**
- Seatbelt: `append_access_deny_rule` passes the path through `path_parameter` literally, with no canonicalization. A direct `sandbox-exec` test with `~/.orca -> .risso`:
  - `deny (subpath ~/.orca)` blocks `cat ~/.orca/canary.txt` but allows `cat ~/.risso/canary.txt`.
  - `deny (subpath ~/.risso)` blocks both.
  - So 0.6 must deny both paths (Task 3, already planned). A 0.5.x binary run after migrating leaves `~/.risso` readable to sandboxed commands, which goes in the release note.
- Behaviour: the released 0.5.32 (npm) with `HOME` set to a throwaway account whose `~/.orca` is a symlink to `.risso` ran `orca exec "Reply with exactly: ok"` and exited 0. It read `auth.json` through the link and wrote its session, task-session, memory and pricing files into `.risso`. It recorded the session in `sessions-index.sqlite3` under `<acct>/.orca/…`, the link form. Hence the repair run (Task 6) and the doctor warning row.
- Linux was not run (no Linux host available); Task 3's unit tests cover the Linux deny list.

**P5 (Windows), 2026-12-04: code reading now, VM run deferred.**
- `crates/orca-windows-sandbox/src/capabilities.rs`: the state under `<home>\windows-capabilities` (`capabilities.json`, `setup-receipt.json`) stores capability SIDs keyed by the *workspace* path identity, plus the setup workspace. It never stores the home path, so moving the home does not invalidate it. Access-control entries stay on the file objects across a rename.
- No design decision waits on the VM:
  - Junctions and hardlinks are documented as not needing admin rights, and a link failure is only a warning (Task 5).
  - The `orca.exe` hardlink falls back to a copy (Task 9).
  - Any rename failure maps to "close programs that use files in ~/.orca, then retry" (Task 5).
- The VM steps from Task 1 Step 5 now run with the real `risso.exe` during Task 11 Step 5 (rc on the Windows VM): rename with a file held open (record the error code and text in code page 936), junction from a non-elevated `cmd`, hardlink alias, and an AppContainer-sandboxed command after migrating. If the recorded error code is not covered by Task 5's mapping, fix it before 0.6.0.
