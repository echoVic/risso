Implemented Task 5, the Orca → Risso home migration engine, on `feat/rename-risso` at `714cacff`. All nine changed files are unstaged and uncommitted. Task 6 remains pending.

### Changes by file

- Added migration status, dry-run planning, dismissal, journaled migration and rollback, legacy links, and post-migration repair. [home_migration.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/home_migration.rs)
- Added transactional session-index rewrites and atomic task-file updates. R12 is documented at the rewrite sites, and integration tests confirm that migration and repair preserve recorded working directories even when they point under `.orca`. [rewrite.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/home_migration/rewrite.rs)
- Added Linux, macOS, and Windows process listing with tests for the name filter and command-output parsers. [processes.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/home_migration/processes.rs)
- Exported the migration module, reused the existing storage-identity helper, and added a test-only wrapper around the production index initializer. [lib.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/lib.rs), [thread_store.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/thread_store.rs), [session_index.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/thread_store/session_index.rs)
- Added integration coverage for forward migration, rollback, interruption recovery, conflicts, read-only planning, and idempotent repair. Fixtures initialize the index through the production session writer. [tests/home_migration.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/tests/home_migration.rs)
- Added `repair` to the Task 5 Interfaces block and recorded the platform-specific operations in the Windows boundary manifest. [Rename plan](/Users/bytedance/Documents/GitHub/blade-deepseek/docs/superpowers/plans/2026-12-03-rename-to-risso.md), [Windows boundary manifest](/Users/bytedance/Documents/GitHub/blade-deepseek/docs/superpowers/specs/2026-07-28-native-windows-platform-foundation.manifest.json)

**Public API** under `orca_runtime::home_migration` includes `migration_status`, `migration_status_in`, `plan`, `dismiss`, `migrate`, `rollback`, `repair`, and `list_system_processes`. It exports `MigrationPaths`, `MigrationStatus`, `MigrationDirection`, `MigrationStep`, `MigrationEvent`, `RunningProcess`, `MigrationReport`, `MigrationPlan`, `MigrationError`, and `ProcessLister`, plus `JOURNAL_FILE`, `MARKER_FILE`, and `DISMISSED_FILE`.

### Verification

The initial test-first builds failed at compile time on the missing migration API and helpers. Two subsequent conflict regressions failed their assertions before the fixes and passed in the final integration run.

Cargo commands ran through `/tmp/orca-between/task5-guard.Px3e5q/cargo-guard` using an isolated home under `target/` and the default profile. Total load wait was **60 seconds**. All builds used four jobs.

| Command | Result |
|---|---|
| `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib home_migration` | 7 passed. The macOS linker warned about the `__eh_frame` size. |
| `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --test home_migration` | 17 passed, 1 ignored for the sandbox-denied process-table call. |
| `cargo clippy --workspace --all-targets --locked -j 4` | Passed with existing workspace warnings. Fixed the sole warning in a changed file, `manual_is_multiple_of`. The final run reported zero warnings in changed files. |
| `cargo fmt --all -- --check` | Passed. |
| `node scripts/validate-windows-platform-boundaries.mjs` and `node scripts/test-validate-windows-platform-boundaries.mjs` | Passed. |
| `node scripts/validate-runtime-surface-contract.mjs` and `node scripts/test-validate-runtime-surface-contract.mjs` | Passed. |
| `node scripts/validate-execution-broker-boundary.mjs` and `node scripts/test-validate-execution-broker-boundary.mjs` | Passed. |
| `node scripts/validate-http-client-boundary.mjs` and `node scripts/test-validate-http-client-boundary.mjs` | Passed. |
| `rustup target list --installed` | Confirmed `x86_64-pc-windows-msvc` is installed. |
| `cargo check -j 4 -p orca-runtime --target x86_64-pc-windows-msvc` | Stopped in `ring v0.17.14` with `fatal error: 'assert.h' file not found`. The host lacked the MSVC C headers, so Windows compilation of the migration code remains unverified. |
| `git diff --check` | Passed. The index is empty and HEAD is still `714cacff`. |

### Implementation decisions and limitations

- Status checks for a journal on either side of the rename so an interruption before the move is recoverable. `migrate` resumes the direction recorded in the journal, which lets Task 7 use the same entry point for an interrupted rollback.
- `plan` uses a private SQLite snapshot when WAL sidecars are absent, avoiding writes to the home during a dry run. If both path spellings index the same session, repair keeps the newer cached row and prefers the Risso spelling on a tie.
- The status check follows Task 5’s rule that either nonempty home variable yields `NotNeeded`. This can differ from the current home resolver when `RISSO_HOME` is empty and `ORCA_HOME` is set, or when the override contains only whitespace.
- A persistent rewrite error such as malformed `tasks.json` leaves the forward journal in place. Correcting the file lets migration resume. Starting rollback requires a completed migration marker.

### Run outside the sandbox

```sh
cd /Users/bytedance/Documents/GitHub/blade-deepseek
zsh /tmp/orca-between/task5-guard.Px3e5q/outside-cargo-guard nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --test home_migration --run-ignored only real_process_lister_includes_current_process
zsh /tmp/orca-between/task5-guard.Px3e5q/outside-cargo-guard nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime
```

With the MSVC C toolchain and headers available, rerun the Windows check from the repository root.

```sh
zsh /tmp/orca-between/task5-guard.Px3e5q/cargo-guard check -j 4 -p orca-runtime --target x86_64-pc-windows-msvc
```

DONE_WITH_CONCERNS