# Risso Testing Architecture and Principles

This document establishes the binding engineering standards for tests, contract validators, and CI gates across Risso. It exists to keep verification fast, deterministic, and non-redundant as the codebase scales.

## Measured Baseline (2026-12-12)

| Dimension | Baseline Measurement |
|---|---|
| Rust source vs. test LOC | 837,851 Rust LOC total; 440,315 test LOC (**52.6%**), plus 26,558 LOC of JS/Python/Shell tests & validators |
| Integration test binaries | **83** separate binaries (`tests/` 38 + `crates/*/tests/` 45, ~99K LOC); **32** have < 250 LOC (smallest: 16 LOC / 1 test) |
| Local debug artifact footprint | `target/` **42 GB** (`target/debug/deps/` **21 GB**) |
| Single-job CI wall-clock time | Linux **45.9 min** (`linux-full`), Windows x64 **74.4 min**, Windows ARM64 **71.6 min** |
| Static validator self-test | `test-validate-runtime-surface-contract.mjs` re-scans the full repo 78× (**250–317 s** per CI job, ~120 s locally) |
| Nextest serialization patches | **27** single-test/binary `threads-required = 2` overrides in `.config/nextest.toml`, plus whole-crate `ci-serial` for `orca-tui` (2,708 tests) |
| Monolithic inline test files | `runtime_host.rs` (54,009 LOC: 26K prod / 27.8K test), `ui.rs` (17,621 LOC), `renderer_input_router.rs` (9,214 LOC), `hosted_child.rs` (10,386 LOC), `acp/supervisor.rs` (7,775 LOC) |

---

## Seven Binding Testing Principles

### 1. Test Pyramid Discipline
- **Unit & in-process tests own logic**: State machines, parsers, projections, config migrations, and error matrices belong in fast, zero-I/O unit or in-process tests.
- **Black-box binary & PTY tests own wiring**: `CARGO_BIN_EXE_*` subprocess tests and PTY tests exist strictly to prove process startup, signal/process-tree reaping, stdio/IPC framing, terminal rendering/raw-mode behavior, and cross-process crash/restart recovery.
- **No multi-layer combinatorial duplication**: Never test the same decision matrix exhaustively at unit, crate integration, CLI subprocess, and static-validator layers simultaneously.

### 2. Grouped Integration Test Binaries
- **Domain-grouped entrypoints**: Integration tests must be organized into domain-grouped binaries (`tests/<domain>/main.rs` + submodules) sharing `tests/common` / `crates/<crate>/tests/common` fixtures rather than dozens of one-off `tests/*.rs` files.
- **Reserve standalone binaries for OS-process isolation**: A standalone 1-test or 2-test integration binary is justified only when testing process-global state that cannot coexist with other tests in the same process (e.g., process-wide TLS configuration or environment mutation on startup).
- **Consolidate fixtures**: Shared helpers (`test_config`, home/cwd guards, scripted executors, mock servers) belong in a shared test-support module, not copy-pasted across binaries.

### 3. Deterministic Time & Injectable Budgets
- **Never wait on production timeouts in tests**: Tests must not sleep or block for real production grace periods (e.g., 30 s shutdown grace) or full production iteration caps (e.g., 20 sequential unattended turns).
- **Inject clocks, budgets, and thresholds**: Production code exposes narrow test-only or `#[doc(hidden)]` hooks for time/grace/count limits so tests verify exact state transitions in milliseconds, alongside a fast constant/unit assertion covering the production default.

### 4. Targeted Isolation Over Blanket Serialization
- **Parallel by default**: Pure unit suites must run concurrently. Never lock an entire crate's unit suite (such as `orca-tui`'s 2,700+ unit tests, >80% of which finish in <100 ms) into single-threaded execution because of a few process-spawning or git-creating tests.
- **Isolate only the actual contenders**: When a test mutates process-global state or spawns heavy subprocesses/git fixtures, isolate that specific module or binary in `.config/nextest.toml` using `threads-required = 2` or `test-groups`.

### 5. Run Every Test Once per CI Gate
- **Zero duplicate reruns**: Never rerun a binary serially at the end of a workflow after `cargo nextest run` already executed it; encode serial scheduling directly in `.config/nextest.toml`.
- **Fail-closed inventory without double execution**: Required platform smoke/behavior test names are verified to exist via fast `cargo nextest list` inventory checks (or single pass), and executed once inside the full suite.
- **Parallelize independent CI legs**: Split multi-minute platform workflows into independent parallel jobs rather than running everything in a single 45–75 minute job.

### 6. Compiler Boundaries Over Regex Scanners (and Memoized Validators)
- **Prefer Rust's type system**: Enforce module encapsulation, sealed constructor/authority invariants, and visibility rules via Rust privacy (`pub(crate)`, private modules, `#[doc(hidden)]`, `compile_fail` doctests) whenever possible instead of regex-parsing `.rs` files in external scripts.
- **Memoize static validators**: Where external source/manifest validators are retained, cache unchanged repository file lists and per-file analysis keyed by exact file content so validator self-tests run in seconds rather than minutes.

### 7. Cross-Platform Symmetry
- **Gate `#[cfg(...)]` symmetrically**: Every `#[cfg(unix)]`, `#[cfg(windows)]`, or `#[cfg(target_os = "...")]` function or test must also gate its exclusive `use` imports, constants, and helper functions.
- **Scope dependencies accurately**: Platform-only crates belong under `[target.'cfg(...)'.dependencies]` or `[target.'cfg(...)'.dev-dependencies]`, and test-only crates under `[dev-dependencies]`, keeping Linux, macOS, and Windows builds zero-warning under `cargo check` and `cargo::unused_dependencies`.

---

## Phased Optimization Roadmap and Target Budgets

| Phase | Scope | Target Outcome |
|---|---|---|
| **P0 — Immediate Wins** | Memoize `validate-runtime-surface-contract.mjs` scans; inject bounded timings into top wall-clock slow tests (`computer-use` shutdown, `alarm_firing`, `subagent_recovery`); remove duplicate CI reruns and unlock fast `orca-tui` unit-test parallelism | Validator self-test **< 10 s** (from 4–5 min); Top slow tests cut by **> 3 min**; Linux & Windows CI stop running duplicate passes |
| **P1 — Structural Slimming** | Merge 83 integration binaries into ~10–15 domain-grouped binaries with shared fixtures; shard Linux & Windows CI into parallel jobs | ~65–70 fewer heavy binary links; smaller `target/`; PR CI wall-clock **< 15–20 min** |
| **P2 — Long-Term Maintainability** | Extract monolithic inline `mod tests` out of oversized source files (`runtime_host.rs`, `ui.rs`, `renderer_input_router.rs`, `hosted_child.rs`, `acp/supervisor.rs`, `server.rs`, `orca-tools/src/registry.rs`); trim redundant cross-layer black-box tests; migrate Rust-expressible checks out of JS scanners | Faster incremental `cargo check`/`test` edits; single-responsibility source files; minimal static-scanner maintenance |

---

## Completed Optimization Results (P0–P2)

| Dimension | Baseline | After P0–P2 |
|---|---|---|
| Static contract validator self-test (`test-validate-runtime-surface-contract.mjs`) | ~120 s local (250–317 s CI) | **~6.2 s** local via content-keyed memoization (`validate-runtime-surface-contract.mjs`: **~1.4 s**) |
| Top slow wall-clock tests | `computer-use` drop **37.1 s**; 2 `alarm_firing` limit tests **82.1 s**; `subagent_recovery` **103.1 s** CPU | **0.19 s** (`computer-use` drop); **26.8 s** (all 18 `alarm_firing` tests); **48.8 s** (`subagent_recovery`) |
| Integration test binaries | **83** separate binaries | **27** domain-grouped binaries (**-56 binaries / -67%**) with shared fixtures (`parse_jsonl`, `test_home_guard`, `tests/support/`) |
| CI execution & sharding | Duplicate TUI gate, trailing serial reruns, 18 duplicate Windows filter runs, single-job serial walls (45.9 / 74.4 / 71.6 min) | Single pass per gate via `.config/nextest.toml`, fail-closed `nextest list` inventory checks, concurrent `orca-tui` unit suite, Linux 3-way (`linux-full`) & Windows 2-way (`native-x64` / `native-arm64`) parallel shards |
| Monolithic inline `#[cfg(test)]` files | Top 12 source files held ~92K inline test LOC (e.g. `runtime_host.rs` 54,009 LOC, `ui.rs` 17,621 LOC) | **92,091 LOC** extracted into sibling `*_tests.rs` / `tests.rs` modules (0 tests changed across all 9,074 nextest cases), plus memoized `git --version` probe in `console::review` |
