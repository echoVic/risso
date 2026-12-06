Task 2 is implemented and verified in `feat/rename-risso`. The commit is blocked. Git could not create the linked worktree’s `index.lock`, and the automatic approval request for staging and committing was rejected with `approval request failed`. HEAD is still `83f5efef`.

### Changes by file

| File | Change |
|---|---|
| `orca-platform/src/brand.rs` | Added the brand constants, dual-name environment helpers, legacy invocation detection, and five unit tests. |
| `orca-platform/src/lib.rs`, `orca-core/src/lib.rs` | Exported the brand module and re-exported it through `orca_core::brand`. |
| `orca-core/src/config/file.rs` | Applied `RISSO_` → `ORCA_` → existing `DEEPSEEK_` precedence and tested all three levels. |
| `orca-platform/src/shell/resolve.rs` | Added dual-name shell override lookup. |
| `orca-provider/src/context.rs`, `http_client.rs`, `tool_schema.rs` | Added dual-name lookups for summary debugging and strict tools. |
| `orca-runtime/src/diagnostics.rs` | Added the injected doctor credential check. It reports the first non-empty key in Risso, Orca, DeepSeek order. |
| `orca-runtime/src/pricing/refresh.rs`, `rewind.rs` | Converted the named-constant reads for pricing and both rewind switches. The existing `ORCA_PRICING_URL=off` still applies through the fallback. |
| `orca-runtime/src/update_check.rs`, `workflow/host.rs` | Added dual-name lookups for the npm marker, managed package root, and Node overrides. The npm marker regression test uses an injected getter. |

`ORCA_ACP_STALL_TRACE` and `ORCA_CU_DRIVER_EXE` have only test-build readers at this revision, so those fixtures were left as-is. Nextest used `--build-jobs 4` because this installed version interprets `-j` as test threads and rejects it alongside `--test-threads 4`. Load checks incurred **30 minutes of cumulative wait** across the red and green runs. Every Cargo command started below a one-minute load of 8, so the two-job fallback was unused.

### Verification

Before implementation, the brand tests failed to compile on the missing helpers, the config test selected the Orca value, and the two runtime regression tests failed on the old doctor and npm marker behavior.

| Command | Result |
|---|---|
| `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-platform -p orca-core` | 558 passed |
| `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-provider --lib context::tests:: http_client::tests:: tool_schema::tests::` | 143 passed |
| `cargo nextest run --build-jobs 4 --test-threads 4 --no-fail-fast -p orca-runtime --lib diagnostics::tests:: pricing::refresh::tests:: rewind::tests:: rewind_tests:: update_check::tests:: workflow::host::tests::` | 99 passed. The macOS linker warned that `__eh_frame` exceeded its compact-unwind limit. |
| `cargo clippy -j 4 --workspace --all-targets -- -D warnings` | Stopped on `clippy::match_result_ok` at `crates/orca-platform/src/shell/resolve.rs:154`. The line is present in `83f5efef` and is outside the Task 2 diff. |
| `cargo fmt --all -- --check` and `git diff --check` | Passed |
| `node scripts/validate-windows-platform-boundaries.mjs` and `node scripts/test-validate-windows-platform-boundaries.mjs` | Passed |
| `node scripts/validate-runtime-surface-contract.mjs` and `node scripts/test-validate-runtime-surface-contract.mjs` | Passed |
| `node scripts/validate-execution-broker-boundary.mjs` and `node scripts/test-validate-execution-broker-boundary.mjs` | Passed |
| `node scripts/validate-http-client-boundary.mjs` and `node scripts/test-validate-http-client-boundary.mjs` | Passed |

### Run outside the sandbox

No test reruns are needed for sandbox errors. The remaining Git step, from the rename worktree, is:

```sh
git add -- crates/orca-platform crates/orca-core crates/orca-provider crates/orca-runtime &&
git diff --cached --check &&
git commit -m "feat: read RISSO_ environment variables before ORCA_ ones"
```

`BLOCKED`