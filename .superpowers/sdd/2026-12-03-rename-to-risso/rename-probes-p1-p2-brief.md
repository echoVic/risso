# Brief: rename probes P1 and P2 (read-only research, no product code)

Repository worktree: `/Users/bytedance/Documents/GitHub/blade-deepseek-rename` (branch `feat/rename-risso`).
Read first: `docs/superpowers/plans/2026-12-03-rename-to-risso.md`. Read the Rulings (R5 and R11 matter here) and Task 1 Steps 1-2. The product Orca is being renamed Risso in 0.6.0.

You run two probes and write one report. You change no file under `crates/`, `src/`, `npm/`, `scripts/` or `docs/`, and you make no commits.

## Constraints

- Scratch space: `<worktree>/target/risso-probes/` only (`target/` is git-ignored). Create it.
- Never read or write `~/.orca`, `~/.risso` or `~/.npm`. For every npm/npx command, set `npm_config_cache=<worktree>/target/risso-probes/npm-cache`. Install global packages only into a prefix under the scratch dir (`--prefix`), never the real global prefix.
- No `cargo build` is needed. If you think one is, stop and ask. Do not run anything CPU-heavy.
- Do not push, do not amend, do not commit.
- Finish with one status line: `DONE`, `DONE_WITH_CONCERNS`, `NEEDS_CONTEXT` or `BLOCKED`. For anything you could not run inside your sandbox (for example a local registry that cannot bind a port), write the exact commands into the report under "Run outside the sandbox", stop there, and report `BLOCKED` instead of improvising another method.

## P1: npm bridge behaviour

Question: does the bridge design in R5 work with real npm? Specifically, a 0.6.x `@blade-ai/orca` that pins `@blade-ai/risso` exactly and exposes only an `orca` bin, plus an `@blade-ai/risso` that exposes only a `risso` bin.

1. Look at the real launcher `npm/orca/bin/orca.js`, `npm/orca/package.json` and `npm/platform-package.json` so the fakes mirror them: an ESM launcher, an optionalDependency per platform, a binary inside the platform package. Only the darwin-arm64 platform package is needed.
2. Build three fake packages, all version `0.6.0`:
   - `@blade-ai/risso-darwin-arm64`: contains `bin/risso`, a shell script that prints `argv0=$0`, `RISSO_INVOKED_AS=$RISSO_INVOKED_AS`, `RISSO_NPM_BRIDGE=$RISSO_NPM_BRIDGE` and `RISSO_MANAGED_PACKAGE_ROOT=$RISSO_MANAGED_PACKAGE_ROOT`.
   - `@blade-ai/risso`: bin `{ "risso": "bin/risso.js" }`, optionalDependencies on the platform package. `bin/risso.js` is a trimmed copy of the real launcher's lookup-and-spawn logic. It sets `RISSO_MANAGED_PACKAGE_ROOT` to its own package root, the way the real one sets `ORCA_MANAGED_PACKAGE_ROOT`.
   - `@blade-ai/orca` (the bridge): bin `{ "orca": "bin/orca.js" }`, dependencies `{ "@blade-ai/risso": "0.6.0" }`. Its `bin/orca.js` is exactly the bridge launcher in the plan's Task 9.
3. Start a local registry with `npx --yes verdaccio@6` on `127.0.0.1:4873`. Store its data under the scratch dir. Proxy everything except `@blade-ai/*` to `https://registry.npmjs.org`. Allow anonymous publishing of `@blade-ai/*`, so the real `@blade-ai/orca@0.5.32` is not proxied for that scope. For that scope, install 0.5.32 straight from npmjs in step 4.
4. In a fresh prefix `P`:
   - `npm install -g --prefix P @blade-ai/orca@0.5.32 --registry https://registry.npmjs.org`, then run `P/bin/orca --version`.
   - Publish the three fakes to the local registry.
   - (a) `npm install -g --prefix P @blade-ai/orca@latest --registry http://127.0.0.1:4873`, the update every 0.5.x npm client performs. Record whether it succeeds without EEXIST and what `P/bin/orca` now prints.
   - (b) `npm install -g --prefix P @blade-ai/risso@latest --registry http://127.0.0.1:4873 && npm uninstall -g --prefix P @blade-ai/orca`. Record success or failure, `ls -la P/bin`, and what `P/bin/risso` prints.
   - (c) After (a), was the platform package installed under the bridge? Give its path.
   - (d) Did `require.resolve("@blade-ai/risso/bin/risso.js")` from the bridge work? Was risso hoisted or nested under the bridge? Repeat once with `--install-strategy=nested` if that flag exists in this npm version.
   - (e) Under the bridge, which package root does `RISSO_MANAGED_PACKAGE_ROOT` point to?
   - Also: (f) a fresh prefix with only `npm install -g @blade-ai/risso` from the local registry. Does `risso` work and is there no `orca` bin? (g) Installing the bridge into a prefix that already has `@blade-ai/risso` installed globally: any EEXIST?
5. Record `node --version` and `npm --version`.

## P2: who consumes `storage_identity`

Question: when a session file's absolute path changes (`~/.orca/...` becomes `~/.risso/...`), can the stored `storage_identity` value keep its old value, or does something recompute it from the path and compare?

1. `git grep -n 'storage_identity\|storageIdentity\|storage_identity_for_path' -- crates src`. Production code first; tests only where they reveal intent.
2. Classify every production hit as one of:
   - **WRITE**: computes the value and stores it.
   - **READ-STORED**: reads the stored column or field.
   - **RECOMPUTE-COMPARE**: recomputes the value from a path and compares it with a stored value, or uses the recomputed value as a lookup key.
   - **EXPOSE**: sends it to a protocol client (ACP, app-server, JSONL).
   - **SELECTOR**: accepts it from a client to find a session.
3. Answer these, citing file:line for each:
   - Would a row whose `path` was rewritten but whose `storage_identity` kept the old value still be found by every lookup?
   - Would anything rebuild or "repair" the index and overwrite it?
   - Do task-sessions, goals, rewind checkpoints or continuations store a storage identity that would go stale?
   - Which client-facing responses expose it, and does any shipped client (the TUI attach path, the ACP bridge) persist it across restarts?
4. Recommend one of: **keep** (no recompute during migration) or **recompute** (rewrite it, and say so in the release note). Give the reason.

## Report

Write `<worktree>/target/risso-probes/report-p1-p2.md`. For each P1 sub-question, give the exact commands and the trimmed output. Give P2's classification table and the answers. End with the status line. Keep it factual; mark anything you inferred rather than observed as "inferred".
