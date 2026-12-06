# TUI Command Surfaces, Phase 3c (Work Location) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The user can start a conversation in a git worktree of the project, or back in the project folder, from a Work location page. While that conversation is current, the console and the status bar follow its folder.

**Architecture:**
- The runtime already starts a thread in whatever folder its config names, and a resumed conversation gets its saved folder back (`hydrate_run_config_from_surface_settings` applies `SetCwd`).
- The TUI is what is fixed. `state.workspace_path` is set once at launch (`app.rs`) and serves two roles: the project used to group and gate conversations, and the folder that Review, the top bar and the status bar show.
- 3c splits those roles. `project_path` stays the launch folder. `workspace_path` follows each conversation the controller installs.
- Worktrees are created, listed and removed by TUI git calls on worker threads, the way Review's writes work in 3a.
- Starting a conversation in a folder is a new `UserAction::NewSessionIn { cwd }`, handled next to `/new`.
- A new command page, **Work location**, brings it together.

**Tech Stack:** Rust, ratatui. Crates `orca-runtime` (Task 1) and `orca-tui`.

**Spec:** `docs/superpowers/specs/2026-11-29-tui-command-surfaces-design.md`.
- Read these parts of §7.3:
  - the top bar, "分支或 worktree ▾";
  - the center's option row, "工作位置 ▾（local / worktree）";
  - Threads, where other projects are preview only and "这一版不做切换工作区".
- Also read §8 phase 3, §9, §10 and §11.
- The phase-3 code map is at `/Users/qingyun/Documents/GitHub/.orca-fix/dispatch-flaky/phase3-code-map.md`, section 4, "Workspace and worktree". Its line numbers are from b22858e3 and have moved.
- Reference, as Codex desktop does it ([docs](https://learn.chatgpt.com/docs/environments/git-worktrees)):
  - Local or Worktree is chosen under the composer of a new chat, and the worktree is made when you send;
  - a worktree starts on a detached HEAD, and "Create branch here" names a branch;
  - Hand off moves a chat between the two checkouts;
  - the 15 most recent worktrees are kept.

**Phase 3:**
- 3a shipped in v0.5.33.
- 3b is merged into local `main` (53e4a421) but not pushed.
- This plan is 3c, on branch `feat/tui-work-location`, cut from that local `main`.

## Decisions this plan makes

1. **A location belongs to a conversation, so choosing one starts a new conversation there.**
   - The running conversation never moves. Choosing a location is `/new` in that folder, with `/new`'s refusal while work is active.
   - `+ New thread` and `/new` keep the current conversation's folder, so one worktree can hold several conversations in a row.
   - Not in 3c, because each changes files under work in progress and needs its own design:
     - Hand off, which moves a conversation and its uncommitted changes between the project folder and a worktree;
     - choosing a base branch;
     - switching the project folder's branch from the top bar. Spec §7.3 put "切分支" in phase 3, so the user confirms this one.
2. **The Work location page.** It is `SurfaceKind::WorkLocation`, titled `Work location`.
   - Rows, in order:
     - `Local`, with the detail `<project> · <branch>`, or `<sha7>` when detached;
     - `New worktree`, with `from <branch> at <sha7>`, plus ` · uncommitted changes stay in Local` when the project folder has changes;
     - one row per Orca worktree of the project, newest first: the name, then `orca/<name>`, then ` · <n> changed` and ` · <k> commits` when they are nonzero, or ` · missing` when the folder is gone.
   - The current location's detail ends with ` · current`. There is no new glyph.
   - Keys:
     - `Enter` starts a new conversation there. On `New worktree` it creates the worktree first; the row reads `Creating worktree…` until it is ready.
     - `Ctrl+D` removes a worktree (Decision 6).
     - `Esc` closes the page.
   - The details pane (or preview) shows:
     - the folder path and branch;
     - for `New worktree`, the base commit;
     - for any worktree, `Ignored files such as .env are not copied.`
   - Ways to open it:
     - `/worktree`, described as `Choose where the next conversation works`;
     - a click on the option row's location segment. The rest of that row still opens Model & mode.
     - a click on the console top bar's branch label.
   - Outside a git repository, the page lists only `Local` and says `Worktrees need a git repository.` In a repository without commits it says `Worktrees need a first commit.`
   - When Orca doesn't trust `<root>` (Decision 3), the page's last line reads `<root> isn't trusted, so its worktrees aren't either. Run /trust in a worktree conversation to trust it.`
   - When the TUI is attached to another Orca (`state.attached_session`), the page says `Only the Orca that owns this conversation can change where it works.` and nothing acts.
   - Refusals show on the page, where the user acted.
     - While the conversation runs, `Enter` says `The current conversation is still running. Finish or stop it to start one elsewhere.` This is the same test as the New thread notice in `console/threads.rs`.
     - The controller's own check, `current conversation has active work`, still applies after that.
3. **The worktree.**
   - Folder: `<root>/.orca/worktrees/<name>`, where `<root>` is `git rev-parse --show-toplevel` of the project folder.
     - Subagent worktrees already live there (`crates/orca-runtime/src/worktree.rs`).
     - When that top level is itself inside an Orca worktree, `<root>` is that worktree's own `<root>`, so worktrees never nest.
     - Folder trust covers the worktree when Orca trusts `<root>`, because a parent folder's decision applies to everything under it. First-run trust is recorded for the launch folder, so after a first run in a subfolder it doesn't. 3c doesn't change trust; the page says so (Decision 2).
   - Name: `wt-<MMDD>-<4 hex>`, in local time with random hex. It draws again when the folder or the branch `orca/<name>` already exists. Branches are shared by every checkout of the repository.
   - Branch: `orca/<name>` at the project folder's `HEAD`, made with `git worktree add -b orca/<name> <path> HEAD`.
     - Codex starts detached, but 3a's push refuses a detached HEAD. A named branch lets Review commit and push there.
   - The conversation's folder in a worktree is the project folder's place in it: `<worktree>/<prefix>`, where `<prefix>` is `git rev-parse --show-prefix` of the project folder. When that subfolder doesn't exist in the worktree, it is the worktree's root.
   - The project folder's uncommitted and ignored files are not copied.
   - Before the first `worktree add`, write `<root>/.orca/worktrees/.gitignore` containing `*` if it is missing. Then the project's `git status`, Review, `@` search and grep skip every folder under it.
   - Git calls run on a worker with a 120 s timeout, the same as the runtime's worktree helper.
4. **Project and folder.**
   - `state.project_path` is the launch folder and never changes. When the launch folder is inside an Orca worktree (`<root>/.orca/worktrees/<name>/<rest>`), it is `<root>/<rest>` instead. It is used for:
     - Threads grouping and the current-project test: `session_catalog.rs`, `console/threads.rs`, `console/actions.rs`, `console/preview.rs`, `console/catalog_loading.rs` and `surfaces/sessions.rs`;
     - the Work location page's `Local` row.
   - `state.workspace_path` is the current conversation's folder. It is used by:
     - Review and `$EDITOR` (`console/review.rs`, `console/review/keys.rs`);
     - the top bar: its project name is the name of the folder's project (an Orca worktree's project is `<root>/<rest>`, and a conversation opened from `/resume`'s all-projects view shows its own project), then its branch label;
     - the status bar (`state.cwd` and `state.workspace_git`);
     - Skills' mention roots (`surfaces/skills.rs`);
     - Goals & workflows' discovery (`surfaces/goals_workflows.rs`).
   - After any thread is installed (the first one at launch, new, new in a folder, resume, fork, switch), the controller sends `TuiEvent::WorkspaceFolder { path }` with the installed config's `cwd`.
     - `install_hosted_session` fills that config from the started thread's own settings, so a resume reports the saved folder.
   - When the path differs from the current one (compared canonically, because a launch path may not be canonical, such as macOS `/tmp`; what is shown keeps the form it came in):
     - `workspace_path` and `cwd` change;
     - the git identity is read again off the UI thread;
     - Review goes back to not loaded, its `+N −M` is cleared, and it reloads if it is showing;
     - the renderer's own config gets the folder too, so `@` mention roots follow.
   - The option row's last segment reads `local` or `worktree <name>`.
   - The top bar reads `<project>  <branch> ▾` in the project folder and `<project>  worktree <name> ▾` in a worktree.
5. **Orca worktrees belong to their project.**
   - `cache_project_key` gives a canonical path `<root>/.orca/worktrees/<name>/<rest>` the key `<root>/<rest>`, so a worktree conversation started from a subfolder project groups with that subfolder.
     - Conversations that ran there group under the project in Threads and `/resume`.
     - The console resumes them instead of only previewing them.
   - The Threads and Sessions rows of such a conversation show `worktree <name>` in the meta line. It is dropped before the time when space runs out.
   - Worktrees made by hand elsewhere keep their own project, as today.
   - Resuming or forking a conversation whose folder (`SessionMeta.cwd`) no longer exists is refused before anything stops, with `This conversation's folder no longer exists: <path>`. Today the runtime fails with an unavailable error instead.
6. **Removing a worktree** (`Ctrl+D` on its row).
   - The current conversation's folder cannot be removed: `This conversation works here. Start one elsewhere first.`
   - A worktree with no changes is removed at once, with `git worktree remove <path>`, then `git branch -d orca/<name>`.
     - If git keeps the branch because it has commits that aren't merged, the page says `Removed <name>. Kept branch orca/<name> (<k> commits).`
     - Otherwise it says `Removed <name>.`
   - A worktree with changes asks first, with a centered confirmation (spec §11: it cannot be undone):
     - title `Remove <name>`;
     - body `<n> changed files in this worktree are deleted.`, plus `Branch orca/<name> keeps its <k> commits.` when there are commits;
     - confirm label `Remove`.
     - Then it runs `git worktree remove --force`.
   - A missing worktree is removed with `git worktree prune`, then the same branch step.
   - Conversations that ran in a removed worktree stay in Threads. Resuming one is refused (Decision 5).
   - 3c cleans up nothing on its own. From 10 worktrees, the page's first line reads `<n> worktrees · remove the ones you're done with`.
7. **The new conversation's settings.**
   - It starts from the current settings, as `/new` does (`config_for_attachment`). Only the folder changes, through `orca_runtime::config_for_folder` (Task 1), which works like launching with `--cwd`.
   - Project settings loaded at launch carry over: MCP servers and the project config. The worktree's own `.orca/config.toml` is not read again.
   - Instructions (AGENTS.md) come from the worktree's files, because the runtime reads them from the conversation's folder.
   - The first-run disclosure stays a check made at launch.
8. **Reads for the page.**
   - Opening the page starts one worker, with a token, that runs:
     - `rev-parse --show-toplevel` and `rev-parse --show-prefix`;
     - `rev-parse --verify HEAD`;
     - the project's `status --porcelain`;
     - `worktree list --porcelain`;
     - for each Orca worktree, its `status --porcelain` and `rev-list --count HEAD..orca/<name>`, run in the root.
   - Each read has a 10 s timeout.
   - The page's worker also reads whether Orca trusts `<root>` (`TuiHostActions::folder_is_trusted`).
   - `subagent-*` folders and worktrees outside `.orca/worktrees` are not listed. A worktree git reports as `prunable` is listed as missing.
   - A result whose token is stale is dropped.

## Global Constraints

- **Untouched:**
  - the typed surface modules under `crates/orca-runtime/src/runtime_surface/`;
  - ACP, JSONL and the app server;
  - the model's tools and their schemas;
  - the live-subagent entry points;
  - the subagent worktree helper, `crates/orca-runtime/src/worktree.rs`.
- **The contract manifest gets one new TUI action row, `NewSessionIn`, mirroring `NewSession`:**
  - capabilities `ManageSessionLifecycle`;
  - fences `HostIncarnation` and `ThreadOwnerEpoch`;
  - result type `TuiEvent::SessionProjectionReset|TuiEvent::NewSessionStarted|TuiEvent::WorkspaceFolder|OperationRejected`.
  - Regenerate the digest. Then `node scripts/validate-runtime-surface-contract.mjs` and `node scripts/test-validate-runtime-surface-contract.mjs` pass.
  - In the same commit, add the validator's TUI baseline entries for each new place that sends a `UserAction`, and for each new harmless same-name call. Don't rewrite code to get past the scan.
- **The UI thread never runs git.** Every git call in 3c runs on a worker and comes back as an event with a token.
- **Git:**
  - no network operations;
  - `--force` only after Decision 6's confirmation;
  - no branch is touched except `orca/<name>`;
  - every call goes through `git_command.rs`, which strips git's repository-local variables.
  - On Windows, paths given to git go through `orca_platform::fs::ordinary_windows_path`, because git rejects `\\?\`.
  - Tests that need git skip when it is missing (`git_available`).
- **Visual language:**
  - chrome tokens only, with no new glyphs;
  - the new page module joins `ui_sources_do_not_hardcode_ansi_colors`;
  - new click areas are cleared in `clear_painted_hit_targets`;
  - keys pass `known_cross_context_collisions_are_explicitly_classified`.
- **Terminals (spec §5):**
  - tmux, Ghostty, iTerm and Windows Terminal;
  - CJK text is two columns wide, so truncate by display width.
- **Process:**
  - Commit after each task. Never push or rebase.
  - Do not override `TMPDIR` or `HOME`, and never touch `~/.orca`.
  - Use `env -u NODE_OPTIONS` for node and for workspace-wide cargo tests.
  - Generate goldens with `ORCA_UPDATE_GOLDEN=1`, then read every frame for meaning.
  - Before Task 7's checks, merge the latest local `main` with `--no-ff`.

## Review Focus

- **A worktree deleted outside Orca** (`rm -rf`, or `git worktree remove` in a shell), while it is listed or while a saved conversation points at it.
  - Expected: the page lists it as missing and `Ctrl+D` prunes it. Resuming its conversation is refused with the folder message.
  - Tests: `a_worktree_deleted_outside_orca_is_listed_missing_and_can_be_removed` (Task 4) and `resuming_a_conversation_whose_folder_is_gone_is_refused` (Task 3).
- **Creation that fails part way:** the branch name is taken, or git refuses.
  - Expected: the git error shows on the page, no half-made folder or branch is left, and the current conversation keeps working.
  - Tests: `a_failed_creation_reports_git_and_leaves_nothing_behind` (Task 4) and `new_worktree_is_refused_while_the_conversation_runs` (Task 6).
- **The project folder is a hand-made worktree** (like `.orca-fix/*`), a subfolder of the repository, or inside an Orca worktree.
  - Expected: Orca's worktrees go under that checkout's top level and never nest. A subfolder project's worktree conversations start in the same subfolder and group with it.
  - Tests: `a_project_in_a_hand_made_worktree_keeps_its_orca_worktrees_inside_it`, `a_subfolder_project_works_in_the_same_subfolder_of_its_worktree` and `worktrees_of_a_project_inside_an_orca_worktree_do_not_nest` (Task 4), and `a_subfolder_worktree_groups_with_its_subfolder_project` (Task 2).
- **Paths with spaces or CJK characters, and symlinked paths** (macOS `/tmp` is `/private/tmp`).
  - Expected: creation, grouping and resume still match.
  - Tests: `worktree_paths_with_spaces_and_cjk_round_trip` (Task 4) and `a_symlinked_project_path_still_groups_its_worktrees` (Task 2).
- **Changing folder while Review or the terminal drawer is busy.**
  - Expected: a Review result for the previous folder is dropped and Review reloads for the new one; the drawer closes, as on any new conversation.
  - Test: `a_review_result_from_the_previous_folder_is_dropped` (Task 3).

---

### Task 1: Runtime: settings for another folder

**Files:** `crates/orca-runtime/src/command/config.rs`, re-exported from `crates/orca-runtime/src/lib.rs`

**Interfaces:**
```rust
/// The settings of a conversation that works in `folder`, as if Orca had
/// been launched there with `--cwd`. Everything else is kept.
pub fn config_for_folder(config: &RunConfig, folder: &Path) -> io::Result<RunConfig>;
```
- It sets `cwd` and `tools.workspace_read_root` to the canonical folder, as `RuntimeSettingsPatch::SetCwd` does through `accept_workspace`.
- It resets `runtime_workspace_roots` to `None`, as at launch.
- It fails when `folder` is not a directory.

- [ ] **Step 1:** Write the failing tests:
  - `config_for_folder_works_there_like_launching_with_cwd`: checks `cwd`, the read root and the roots, and that the model and approval mode are kept;
  - `config_for_folder_fails_for_a_missing_folder`.
- [ ] **Step 2:** Implement, then run `cargo nextest run -p orca-runtime --lib config_for_folder --locked`.
- [ ] **Step 3:** Commit `feat(runtime): settings for a conversation in another folder`.

### Task 2: Project and folder in the TUI

**Files:**
- `types.rs` and `app.rs`: add `project_path`;
- `session_catalog.rs`;
- `console/threads.rs`, `console/actions.rs`, `console/preview.rs` and `console/catalog_loading.rs`;
- `surfaces/sessions.rs`;
- new: `crates/orca-tui/src/worktrees.rs`, which holds the path logic.

**Interfaces:**
```rust
// types.rs
pub(crate) project_path: String, // the launch folder; never changes
// worktrees.rs
/// Where a canonical path sits when it is inside an Orca worktree
/// `<root>/.orca/worktrees/<name>/<rest>`.
pub(crate) struct OrcaWorktreePlace { pub(crate) root: PathBuf, pub(crate) name: String, pub(crate) rest: PathBuf }
pub(crate) fn orca_worktree_of(path: &Path) -> Option<OrcaWorktreePlace>;
/// The project folder a canonical path belongs to: `<root>/<rest>` inside an Orca worktree, else the path.
pub(crate) fn project_folder_of(path: &Path) -> PathBuf;
```
- Every use listed under "project" in Decision 4 moves to `project_path`.
- `cache_project_key` keys a path by `project_folder_of` its canonical form.
- `app.rs` sets `project_path` to `project_folder_of` the canonical launch folder when the launch folder is inside an Orca worktree, and to the launch folder as given otherwise.
- Rows add `worktree <name>` to their meta.

- [ ] **Step 1:** Write the failing tests:
  - `sessions_in_orca_worktrees_group_under_their_project`;
  - `a_hand_made_worktree_keeps_its_own_project`;
  - `a_symlinked_project_path_still_groups_its_worktrees` (Review Focus);
  - `a_subfolder_worktree_groups_with_its_subfolder_project` (Review Focus);
  - `a_project_launched_inside_an_orca_worktree_uses_the_main_folder`;
  - `threads_group_by_the_project_not_the_folder`: `workspace_path` points into a worktree, and grouping is unchanged;
  - `the_console_resumes_a_conversation_from_an_orca_worktree`;
  - `threads_and_sessions_rows_name_the_worktree`.
- [ ] **Step 2:** Implement, then run `cargo nextest run -p orca-tui --lib --locked -E 'test(/session_catalog|threads|sessions|worktree|preview/)'`.
- [ ] **Step 3:** Commit `feat(tui): group a project's worktree conversations under the project`.

### Task 3: The view follows the conversation's folder

**Files:**
- `protocol.rs`;
- `hosted_session_lifecycle.rs`: send the event after each install, and the missing-folder check in `switch_saved_hosted_session`;
- `state_reducer.rs`, `renderer_runtime.rs` and `workspace_status.rs`;
- `console/review.rs`;
- `console/view.rs`: the option row and the top bar.

**Interfaces:**
```rust
TuiEvent::WorkspaceFolder { path: PathBuf }
TuiEvent::WorkspaceStatusRead { path: PathBuf, status: WorkspaceStatus } // dropped unless `path` is still current
```
- The git identity is read with `workspace_status::snapshot` on a thread named `orca-tui-workspace-status`.
- The renderer applies `config_for_folder` to its own config, and passes the new folder as `sync_composer`'s `workspace_root`.

- [ ] **Step 1:** Write the failing tests:
  - `an_installed_thread_reports_its_folder`, covering the first thread at launch, new, resume and fork;
  - `the_view_follows_the_conversation_folder`: `workspace_path`, `cwd`, the git re-read and a Review reset;
  - `a_review_result_from_the_previous_folder_is_dropped` (Review Focus);
  - `mention_search_follows_the_conversation_folder`;
  - `resuming_a_conversation_whose_folder_is_gone_is_refused` (Review Focus), which also checks that the current conversation is untouched;
  - `the_option_row_and_top_bar_name_the_location`;
  - `the_top_bar_names_the_project_of_a_conversation_from_another_project`;
  - a golden `console-worktree-160x40`.
  - The top bar's new ` ▾` changes the existing console goldens. Regenerate them, and read each one to check that the top bar is the only change.
- [ ] **Step 2:** Implement, then run `cargo nextest run -p orca-tui --lib --locked -E 'test(/folder|review|option_row|top_bar|golden_console/)'`.
- [ ] **Step 3:** Commit `feat(tui): follow the current conversation's folder`.

### Task 4: Worktree git operations

**Files:**
- `worktrees.rs`;
- `git_command.rs`: new `GitWrite` variants.

**Interfaces:**
```rust
GitWrite::AddWorktree { path: &str, branch: &str } // worktree add -b <branch> <path> HEAD
GitWrite::RemoveWorktree { path: &str, force: bool }
GitWrite::PruneWorktrees
GitWrite::DeleteMergedBranch { branch: &str } // branch -d
pub(crate) struct ProjectHead { pub(crate) git: GitIdentity, pub(crate) commit: String }
pub(crate) struct OrcaWorktree { pub(crate) name: String, pub(crate) path: PathBuf, pub(crate) branch: Option<String>, pub(crate) changed: usize, pub(crate) commits: usize, pub(crate) missing: bool }
pub(crate) struct ProjectWorktrees { pub(crate) root: PathBuf, pub(crate) prefix: PathBuf, pub(crate) head: ProjectHead, pub(crate) local_changes: bool, pub(crate) worktrees: Vec<OrcaWorktree> }
pub(crate) enum WorktreeError { NotARepository, NoCommit, Git(String) }
pub(crate) enum Removal { Removed { kept_branch_commits: Option<usize> }, NeedsConfirmation { changed: usize, commits: usize } }
pub(crate) fn read_worktrees(project: &Path) -> Result<ProjectWorktrees, WorktreeError>;
pub(crate) fn new_worktree_name(now: chrono::DateTime<chrono::Local>, taken: &[String]) -> String;
pub(crate) fn create_worktree(project: &Path, name: &str) -> Result<OrcaWorktree, WorktreeError>;
pub(crate) fn remove_worktree(project: &Path, name: &str, force: bool) -> Result<Removal, WorktreeError>;
/// `<worktree>/<prefix>` when that is a folder, else `<worktree>` (Decision 3).
pub(crate) fn conversation_folder(worktree: &Path, prefix: &Path) -> PathBuf;
```
- `WorktreeError` displays as:
  - `Worktrees need a git repository.`
  - `Worktrees need a first commit.`
  - `git <operation> failed: <first stderr line>`
- If `create_worktree` fails after `worktree add`, it removes what it made.

- [ ] **Step 1:** Write the failing tests, in temporary repositories, using the `review/git.rs` fixtures (`git_available`, `repo_git`, the `-c user.*` commit flags):
  - `creating_a_worktree_makes_a_branch_at_head_and_hides_the_folder`: the `.gitignore` holds `*`, and the project's `status --porcelain` stays empty;
  - `a_failed_creation_reports_git_and_leaves_nothing_behind` (Review Focus);
  - `listing_shows_only_orca_worktrees_with_their_state`: `subagent-*` and hand-made worktrees are left out, and the changed and commit counts are right;
  - `a_worktree_deleted_outside_orca_is_listed_missing_and_can_be_removed` (Review Focus);
  - `removing_a_clean_worktree_deletes_its_branch`;
  - `removing_keeps_a_branch_with_commits`;
  - `a_worktree_with_changes_needs_confirmation_then_force_removes`;
  - `a_project_in_a_hand_made_worktree_keeps_its_orca_worktrees_inside_it` (Review Focus);
  - `a_subfolder_project_works_in_the_same_subfolder_of_its_worktree` (Review Focus);
  - `worktrees_of_a_project_inside_an_orca_worktree_do_not_nest` (Review Focus);
  - `worktree_paths_with_spaces_and_cjk_round_trip` (Review Focus);
  - `outside_a_repository_worktrees_are_unavailable`;
  - `a_repository_without_commits_cannot_make_worktrees`;
  - `new_worktree_names_avoid_taken_folders_and_branches`.
- [ ] **Step 2:** Implement, then run `cargo nextest run -p orca-tui --lib --locked -E 'test(/worktree/)'` and `cargo check --target x86_64-pc-windows-msvc --locked -p orca-platform`. Note it if C dependencies stop the Windows check of `orca-tui`.
- [ ] **Step 3:** Commit `feat(tui): create, list and remove a project's worktrees`.

### Task 5: Start a conversation in a folder

**Files:**
- `protocol.rs`;
- `hosted_controller.rs`;
- `hosted_session_lifecycle.rs`;
- the contract manifest and digest under `docs/superpowers/specs/2026-07-21-runtime-owned-typed-surface-private-contract.*`.

**Interfaces:**
```rust
UserAction::NewSessionIn { cwd: PathBuf } // optimistic command: same as NewSession
HostedSessionAction::NewIn { cwd: PathBuf }
fn start_new_hosted_session_in(/* start_new_hosted_session's parameters */, cwd: &Path) -> Result<(SurfaceProjectionState, usize), String>;
```
- It checks switchability first, then builds the config with `config_for_folder(&config_for_attachment(..), cwd)`.
- Its events are the same as `New`'s, plus `WorkspaceFolder` (Task 3).

- [ ] **Step 1:** Write the failing tests:
  - `new_session_in_starts_the_thread_in_that_folder`: the thread's config `cwd` and read root;
  - `new_session_in_is_refused_while_work_is_active`;
  - `new_session_in_a_missing_folder_is_refused`;
  - `slash_new_keeps_the_current_folder`.
- [ ] **Step 2:** Implement, add the manifest row (Global Constraints) and regenerate the digest. Then run:
  - `cargo nextest run -p orca-tui --lib --locked -E 'test(/new_session|slash_new/)'`;
  - both surface-contract scripts;
  - `cargo test -p orca-tui runtime_surface_contract --lib --locked`.
- [ ] **Step 3:** Commit `feat(tui): start a conversation in a chosen folder`.

### Task 6: The Work location page

**Files:**
- `command_surface.rs`: `SurfaceKind::WorkLocation`, and `ConfirmAction::RemoveWorktree { name: String }`;
- new: `surfaces/work_location.rs`;
- `surfaces/mod.rs`;
- `commands/mod.rs` and `slash_command_actions.rs`: `/worktree`;
- `protocol.rs`: the events below;
- `input_event_actions.rs`: the clicks;
- `console/view.rs` and `console/mod.rs`: the painted areas;
- `ui.rs`: the colour guard list;
- `shortcuts.rs`.

**Interfaces:**
```rust
TuiEvent::WorktreesLoaded { token: u64, result: Result<ProjectWorktrees, String>, root_trusted: bool }
TuiEvent::WorktreeCreated { token: u64, result: Result<OrcaWorktree, String> }
TuiEvent::WorktreeRemoved { token: u64, name: String, result: Result<Removal, String> }
pub(crate) fn open(state: &mut AppState); // surfaces/work_location.rs
// painted click areas
state.viewport.option_row_location_area: Option<Rect>
ConsoleState.top_bar_branch_area: Option<Rect>
```
- Workers take tokens from a process-wide counter, as Review's do, and send results on `state.console_event_tx`.
- `Enter` on a worktree row, and a `WorktreeCreated` success, send `UserAction::NewSessionIn` with `conversation_folder(worktree, prefix)`. `Enter` on `Local` sends it with `project_path`.

- [ ] **Step 1:** Write the failing tests:
  - `work_location_lists_local_new_and_the_project_worktrees`;
  - `enter_on_new_worktree_creates_it_then_starts_a_conversation_there`;
  - `enter_on_local_starts_a_conversation_in_the_project_folder`;
  - `new_worktree_is_refused_while_the_conversation_runs` (Review Focus);
  - `ctrl_d_removes_a_clean_worktree_and_confirms_a_changed_one`;
  - `the_current_folder_cannot_be_removed`;
  - `a_click_on_the_option_rows_location_opens_work_location`;
  - `the_rest_of_the_option_row_still_opens_model_and_mode`;
  - `a_click_on_the_top_bars_branch_opens_work_location`;
  - `an_attached_session_cannot_change_location`;
  - `outside_a_repository_only_local_is_offered`;
  - `an_untrusted_top_level_says_its_worktrees_are_untrusted`;
  - `a_stale_worktree_read_is_dropped`.
  - Goldens: `surface-work-location-<w>x<h>` at 80, 120 and 160 columns by 24 and 34 rows (spec §9), and `console-page-work-location-120x34`.
- [ ] **Step 2:** Implement, then run `cargo nextest run -p orca-tui --lib --locked -E 'test(/work_location|option_row|top_bar|known_cross_context|ui_sources_do_not_hardcode/)'`.
- [ ] **Step 3:** Commit `feat(tui): a Work location page for worktrees and the project folder`.

### Task 7: PTY test, real terminal, docs and checks

**Files:**
- `tests/tui_pty_contract.rs`;
- `site/src/docs/md/en/terminal-ui.mdx` and `site/src/docs/md/zh/terminal-ui.mdx`;
- `docs/releases/unreleased.md`.

- [ ] **Step 1:** Write the PTY test `tui_work_location_starts_a_conversation_in_a_new_worktree` (Unix). It runs in a temporary git repository:
  - `/worktree`, then `Enter` on `New worktree`;
  - the option row reads `worktree wt-`, and the status bar shows the worktree path;
  - `/worktree` again, then `Enter` on `Local`;
  - the option row reads `local`.
- [ ] **Step 2 (the controller runs this, not the implementer):** Run a real-terminal pass in tmux at 160x40, then Ghostty, with an isolated `HOME` and `ORCA_HOME`:
  - create a worktree;
  - stage and commit in Review there;
  - go back to Local;
  - resume the worktree conversation from Threads;
  - remove a clean worktree, then a changed one;
  - resume the removed one's conversation (refused).
  - Record what was seen.
- [ ] **Step 3:** Write the docs:
  - a "Work location" section in both languages, covering what is and is not copied, removal, and the `.orca/worktrees` folder;
  - an item in `unreleased.md`.
- [ ] **Step 4:** Run the checks:
  - `cargo fmt --all -- --check`;
  - workspace clippy, with no new warnings on added lines;
  - `cargo check --release --workspace --locked`;
  - `cargo nextest run -p orca-tui --lib --locked --profile ci-serial`;
  - `cargo nextest run --test tui_pty_contract --locked --profile ci-serial`;
  - `env -u NODE_OPTIONS cargo nextest run --workspace --all-targets --locked --profile ci`;
  - all four validators and their tests;
  - the e2e smoke and extended suites;
  - `cd site && npm run build && npm run check:seo`.
- [ ] **Step 5:** Commit `docs: the work location` and any fixes the pass needed.
