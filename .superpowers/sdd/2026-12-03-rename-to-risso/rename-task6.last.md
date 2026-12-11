Task 6 is implemented and verified for the default home. One case needs your ruling before I can call it complete. The 11 changed files are uncommitted on `feat/rename-risso` at `55fcfdf5`.

**Which behavior should `orca migrate` use when `RISSO_HOME` or `ORCA_HOME` points to a home that contains `migrated-from-orca.json`?** R3 says a configured home bypasses migration and confirmation. Brief ruling 3 says a marker in the resolved home triggers repair. The current CLI follows R3. Should a marker enable repair when the override points to the account’s `~/.risso`, with custom homes continuing to bypass migration? Task 5’s Unix link creation targets `.risso`, and its rollback operates on the default paths. Supporting a marked custom home would require a separate rule.

### Changes by file

- Added planning, confirmation, progress, process refusal, journal recovery, repair, and rollback. The public API is `orca_runtime::command::migrate::{MigrateRequest { yes, dry_run, rollback }, run, run_in}`. `run_in` takes the account path, environment getter, request, process lister, terminal flag, input, and output, and returns `i32`. [migrate.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/command/migrate.rs)
- Exported the command module and wired the three Clap flags and binary dispatch. The binary is still `orca`, and recovery messages use `risso migrate` as specified. [command/mod.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/command/mod.rs), [src/cli.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/src/cli.rs)
- Added the read-only `home-migration` row immediately after `folder-trust` and exposed `check_home_migration_in(account_home, env) -> DiagnosticCheck`. The row uses the marker’s local date and gives a missing or wrong-target legacy link priority over legacy index rows. [diagnostics.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/diagnostics.rs)
- Removed the carried dismissal file during forward `finish` and added the integration assertion. This was the sole Task 5 engine edit. [home_migration.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/src/home_migration.rs), [engine integration test](/Users/bytedance/Documents/GitHub/blade-deepseek/crates/orca-runtime/tests/home_migration.rs)
- Updated the root help and doctor JSON contracts, the public manifest, and both CLI references. [Help contract](/Users/bytedance/Documents/GitHub/blade-deepseek/tests/cli_architecture_contract.rs), [doctor contract](/Users/bytedance/Documents/GitHub/blade-deepseek/tests/doctor_cli_contract.rs), [manifest](/Users/bytedance/Documents/GitHub/blade-deepseek/docs/public-cli-manifest.json), [English reference](/Users/bytedance/Documents/GitHub/blade-deepseek/site/src/docs/md/en/cli-reference.mdx), [Chinese reference](/Users/bytedance/Documents/GitHub/blade-deepseek/site/src/docs/md/zh/cli-reference.mdx)

### Verification

Every Cargo invocation used `/tmp/orca-between/task5-guard.Px3e5q/cargo-guard` with a throwaway home under `target/` and the default profile. Total load wait was **60 seconds**, all during the initial test-first run. Every build used four jobs and cleared the 8 GiB disk floor.

```sh
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib -E 'test(command::migrate) | test(diagnostics)' --success-output immediate
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --test home_migration
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-agent --bin orca -E 'test(cli::tests::) - test(public_cli_manifest_matches_visible_clap_surface)'
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-agent --test doctor_cli_contract --test cli_architecture_contract
cargo clippy --workspace --all-targets --locked -j 4
cargo fmt --all
cargo fmt --all -- --check
node scripts/validate-windows-platform-boundaries.mjs
node scripts/validate-runtime-surface-contract.mjs
node scripts/validate-execution-broker-boundary.mjs
node scripts/validate-http-client-boundary.mjs
node scripts/test-validate-windows-platform-boundaries.mjs
node scripts/test-validate-runtime-surface-contract.mjs
node scripts/test-validate-execution-broker-boundary.mjs
node scripts/test-validate-http-client-boundary.mjs
cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-agent --bin orca -E 'test(public_cli_manifest_matches_visible_clap_surface)'
git diff --check
```

- Nextest passed **26 runtime, 17 engine, 41 CLI parse, 12 root integration, and 1 manifest test**. `real_process_lister_includes_current_process` stayed ignored as requested. The online doctor test passed against loopback.
- The test-first runs failed on the missing CLI and doctor APIs and on the assertion that forward migration removes `DISMISSED_FILE`. The corresponding tests passed after implementation. [Runtime log](/tmp/orca-between/task6-red-runtime.log), [engine log](/tmp/orca-between/task6-red-engine.log), [CLI log](/tmp/orca-between/task6-red-cli.log)
- Clippy passed with two pre-existing warnings in changed files. `large_enum_variant` flags `Command` at [src/cli.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/src/cli.rs:68), and `redundant_locals` flags `global_cwd` at [src/cli.rs](/Users/bytedance/Documents/GitHub/blade-deepseek/src/cli.rs:728). The macOS linker also warned that `__eh_frame` exceeded its 16 MB compact-unwind encoding limit in the runtime test and root binary builds.
- Formatting, all four validators and their test scripts, and `git diff --check` passed.

### Captured test output

**Dry run, exit 0**

```text
Move ~/.orca to ~/.risso (rename, no copy); rewrite 1 session index rows and 1 task files; link ~/.orca to ~/.risso
```

**Forward migration, exit 0**

```text
Move ~/.orca to ~/.risso (rename, no copy); rewrite 1 session index rows and 1 task files; link ~/.orca to ~/.risso
Proceed? [y/N]
[1/6] Check that no Orca or Risso is running… ok
[2/6] Move ~/.orca to ~/.risso… ok
[3/6] Link ~/.orca to ~/.risso… ok
[4/6] Update the session index… ok (1/1)
[5/6] Update task sessions… ok (1/1)
[6/6] Finish… ok
Migration complete.
```

**Repeat invocation, exit 0**

```text
Nothing to migrate: Risso uses ~/.risso.
Migrated from ~/.orca on 2026-12-06.
```

**Running processes, exit 3**

```text
Move ~/.orca to ~/.risso (rename, no copy); rewrite 1 session index rows and 1 task files; link ~/.orca to ~/.risso
Can't migrate while these are running:
  4182  orca
  5120  risso
Quit them, then retry.
```

**Rollback, exit 0**

```text
Move ~/.risso to ~/.orca (rename, no copy); rewrite 1 session index rows and 1 task files
[1/5] Check that no Orca or Risso is running… ok
[2/5] Move ~/.risso to ~/.orca… ok
[3/5] Update the session index… ok (1/1)
[4/5] Update task sessions… ok (1/1)
[5/5] Finish… ok
Rollback complete.
```

### Run outside the sandbox

Close any running Orca or Risso processes first. These commands use the built binary and a fresh account directory under `target/`. The manual sequence remains unrun.

```sh
(
  set -e
  cd /Users/bytedance/Documents/GitHub/blade-deepseek
  task6_bin="$PWD/target/debug/orca"
  task6_home="$(mktemp -d "$PWD/target/task6-manual-home.XXXXXX")"
  export HOME="$task6_home" USERPROFILE="$task6_home"
  unset RISSO_HOME ORCA_HOME CARGO_MANIFEST_DIR

  mkdir -p "$HOME/.orca"
  printf '# Task 6 migration fixture\n' > "$HOME/.orca/config.toml"

  "$task6_bin" migrate --dry-run
  "$task6_bin" migrate --yes
  "$task6_bin" migrate
  "$task6_bin" doctor
  "$task6_bin" migrate --rollback --yes
)
```

NEEDS_CONTEXT