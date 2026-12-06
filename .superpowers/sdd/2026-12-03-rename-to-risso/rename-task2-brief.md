# Brief: rename Task 2 (brand module and environment variables under both names)

Repository worktree: `/Users/bytedance/Documents/GitHub/blade-deepseek-rename`, branch `feat/rename-risso`, head `83f5efef`.
Plan: `docs/superpowers/plans/2026-12-03-rename-to-risso.md`. Read **Global Constraints**, **Rulings** and **Task 2** in full before you start, and skim the **Interfaces** blocks of Tasks 3 and 4 so the names you produce match what they consume. The product Orca is being renamed Risso in 0.6.0. Only what users see changes; crate names and internal identifiers stay.

Do **Task 2 only**, following its steps (failing tests first, then implementation, then passing tests, then the commit). Do not start Task 3.

## Machine rules (the user works on this machine)

- Before **every** cargo command, run `uptime`. If the 1-minute load is 8 or more, wait (`sleep 60`) and check again. After 30 minutes of waiting, go ahead with `-j 2` and note it in the report. Another checkout on this machine is running release checks, so don't slow it down.
- `cargo … -j 4` at most, and `--test-threads 4` at most. No load generators, and no loops repeating a test more than 10 times.
- Disk: about 25 GiB free. Export `CARGO_PROFILE_DEV_DEBUG=line-tables-only` for every cargo command so the worktree's `target/` stays small. Before each build, run `df -h ~`. If less than 8 GiB is free, stop and report `BLOCKED`.
- Build or test only the crates the task touches (`-p …`). The one workspace-wide command allowed is the `cargo clippy` step below, because it doesn't generate code.
- Never read or write `~/.orca` or `~/.risso`. The brand tests inject environment lookups (`env_var_os_with`). Any test that sets process environment variables must use the lock the existing test module already uses (see the tests near `crates/orca-core/src/config/file.rs:770`), and must restore what it changed.

## Scope notes

- The list of production reads in Task 2's **Files** was checked again on 2026-12-05 against this head. `ORCA_BASE_URL` and `ORCA_REASONING_EFFORT` live in `environment_overrides` and are covered there. Every other `ORCA_` name the grep shows is test-only (`ORCA_TEST_*`, `ORCA_*_ESCAPE_HOLDER`, `ORCA_SEATBELT_SOCKET_CLIENT`, `ORCA_OUTPUT_TEST_*`, `ORCA_UPDATE_GOLDEN`, `ORCA_CUSTOM_AGENT_WORKER_FIXTURE`, examples). Leave those alone.
- `ORCA_HOME`, child-environment writes (`.env("ORCA_…")`), the API-key scrub and the update channel belong to Tasks 3 and 4. Leave them alone here, even where they sit next to a read you change.
- `.cargo/config.toml` sets `ORCA_PRICING_URL = "off"`. After your change it must still take effect through the legacy fallback. Don't edit that file.
- `orca-platform` must not depend on `orca-core`. In crates that don't depend on `orca-core`, call `orca_platform::brand::…`.

## Verification (all of it, in this order)

1. `cargo nextest run -j 4 --test-threads 4 -p orca-platform -p orca-core`
2. For every other crate you edited, run that crate's tests for the modules you touched, filtered by module path (for example `cargo nextest run -j 4 --test-threads 4 -p orca-runtime update_check`). List the filters you used.
3. `cargo clippy -j 4 --workspace --all-targets -- -D warnings`
4. `cargo fmt --all -- --check`
5. `node scripts/validate-windows-platform-boundaries.mjs && node scripts/validate-runtime-surface-contract.mjs && node scripts/validate-execution-broker-boundary.mjs && node scripts/validate-http-client-boundary.mjs`, then each `node scripts/test-validate-*.mjs`.

If a test fails with `sandbox_apply: Operation not permitted`, or because `/bin/ps` is denied, that's your sandbox, not the code. List the exact command under "Run outside the sandbox" and go on.

## Git

- Commit with the message in Task 2 Step 5. You may split the work into more than one commit if that reads better. Don't amend and don't push.

## Stop and ask (report `NEEDS_CONTEXT`) if

- a production read of an `ORCA_` name isn't on the plan's list and isn't clearly test-only;
- following the plan's interface would make `orca-platform` depend on `orca-core`, or would break another crate's build in a way the plan doesn't anticipate;
- an existing test asserts the old single-name behaviour in a way that looks deliberate.

## Report

End with a final message that has:
- what changed, by file;
- the exact verification commands and their trimmed results;
- any departure from the plan, and why;
- how long you waited on load, if at all;
- "Run outside the sandbox" (or "none");
- one status line: `DONE`, `DONE_WITH_CONCERNS`, `NEEDS_CONTEXT` or `BLOCKED`.

## Rulings (2026-12-05, after your NEEDS_CONTEXT)

1. **`orca doctor` credentials (`crates/orca-runtime/src/diagnostics.rs` `check_credentials`): yes, in Task 2.**
   - Check `RISSO_API_KEY`, then `ORCA_API_KEY`, then `DEEPSEEK_API_KEY`. The first non-empty one passes, and the detail names the variable that matched (`configured via RISSO_API_KEY`). Keep this check's existing rule that an empty value counts as unset.
   - Make it testable without touching process env: split out `check_credentials_with(config_is_usable, get_env: impl Fn(&str) -> Option<OsString>)` and keep `check_credentials` as the thin wrapper. Test all three names and the order.
2. **Reads through named constants are in scope.** The plan's grep pattern only catches `var("ORCA_…")` literals, so search by name too. These are on the Task 2 list and must go through the brand helpers:
   - `crates/orca-provider/src/context.rs` `SUMMARY_DEBUG_ENV`
   - `crates/orca-runtime/src/rewind.rs` `DISABLE_ENV`, `DISABLE_OBSERVE_ENV`
   - `crates/orca-runtime/src/pricing/refresh.rs` `URL_ENV`
   - `crates/orca-runtime/src/update_check.rs:90` `get_env("ORCA_MANAGED_BY_NPM")`. Keep the injected getter: use `env_var_os_with("MANAGED_BY_NPM", &get_env)` or the equivalent, so its tests still inject. Task 4 adds the bridge logic later; don't add it now.
   
   Where a constant names the variable in a user-facing message, keep the message as it is (Task 10 changes copy).
3. **Not in Task 2, leave them alone:**
   - `env_remove("ORCA_API_KEY")` in `subagent_async_worker.rs` (about lines 1740 and 1798): Task 4, the scrub.
   - Every `.env("ORCA_…", …)` child write, and `ORCA_HOME`: Tasks 3 and 4.
   - User-visible strings that mention `ORCA_` names, such as `"ORCA_SHELL must be valid UTF-8"` and `"ORCA_HOME is unavailable"`: Task 10.
4. If you find another production read in the same class as ruling 2 (a name on the Task 2 list, read through a constant or a getter), convert it and list it in the report. Don't stop for it. Stop only for an `ORCA_` name that is **not** on the list and isn't test-only.

Carry on with Task 2 from Step 1.
