# PowerShell installer contract fix

## Change

Updated `tests/install_ps1_contract.test.mjs` to normalize Rust string continuations before extracting the Windows updater command. The normalization removes indentation and the backslash-newline continuation, so the check remains independent of Rust source formatting while preserving `{name}` substitution and the existing assertion that every updater `-Name` has a matching `install.ps1` parameter. Option 1 was chosen because it keeps this repository-level contract in the existing Node test and requires no workflow or Rust test changes.

## Red run

Temporarily removed `[switch]$NonInteractive` from `install.ps1` and ran:

```text
env -u NODE_OPTIONS node --test tests/install_ps1_contract.test.mjs
```

Exit code: `1`. The test failed with `AssertionError: missing -NonInteractive`. The installer line was restored before verification and is not part of the final change.

## Verification

Outputs below are trimmed while retaining each command's result.

- `env -u NODE_OPTIONS node --test tests/install_ps1_contract.test.mjs` — exit `0`; 2 passed, 0 failed.
- `env -u NODE_OPTIONS node scripts/test-validate-runtime-surface-contract.mjs` — exit `0`; runtime surface validator self-tests passed.
- `env -u NODE_OPTIONS node scripts/validate-runtime-surface-contract.mjs` — exit `0`; runtime surface contract validated.
- `env -u NODE_OPTIONS node scripts/test-validate-execution-broker-boundary.mjs` — exit `0`; 2 passed, 0 failed.
- `env -u NODE_OPTIONS node scripts/validate-execution-broker-boundary.mjs` — exit `0`; execution broker boundary passed.
- `env -u NODE_OPTIONS node scripts/test-validate-http-client-boundary.mjs` — exit `0`; 78 passed, 0 failed.
- `env -u NODE_OPTIONS node scripts/validate-http-client-boundary.mjs` — exit `0`; HTTP client boundary passed.
- `/bin/bash /Users/qingyun/Library/Caches/risso-verify/i3/cargo-guard.sh metadata --locked --format-version 1` — exit `0`; cargo metadata JSON emitted successfully.
- `/bin/bash /Users/qingyun/Library/Caches/risso-verify/i3/cargo-guard.sh test -p orca-tui runtime_surface_contract --lib --locked -j 8` — exit `0`; 1 passed, 0 failed.
- `python3 -m unittest discover -s terminal_bench -p 'test_*.py' -v` — exit `0`; 24 tests, OK.
- `python3 -m unittest discover -s scripts/eval/computer_use -p test_environment.py` — exit `0`; 2 tests, OK.
- `env -u NODE_OPTIONS node scripts/test-repository-hygiene.mjs` — exit `0`; 1 passed, 0 failed.
- `env -u NODE_OPTIONS node --test tests/npm_launcher_contract.test.mjs tests/release_workflow_contract.test.mjs tests/install_sh_contract.test.mjs tests/install_ps1_contract.test.mjs tests/source_home.test.mjs tests/pages_workflow_contract.test.mjs` — exit `0`; 40 passed, 0 failed, 11 skipped because `wget` is unavailable.
- `env -u NODE_OPTIONS node scripts/validate-windows-platform-boundaries.mjs` — exit `0`; Windows platform boundary contract passed.
- `env -i PATH="$PATH" HOME=/Users/qingyun/Library/Caches/risso-verify/contract-fix/home TMPDIR=/Users/qingyun/Library/Caches/risso-verify/contract-fix/tmp python3 -m unittest scripts/eval/test_repo_task.py terminal_bench/test_orca_agent.py scripts/eval/code_mode/test_expected.py scripts/eval/code_mode/test_run.py` — exit `0`; 94 tests, OK.
- `env -i PATH="$PATH" HOME=/Users/qingyun/Library/Caches/risso-verify/contract-fix/home TMPDIR=/Users/qingyun/Library/Caches/risso-verify/contract-fix/tmp npm_config_offline=true npm_config_registry=http://127.0.0.1:1/ npm_config_prefix=/Users/qingyun/Library/Caches/risso-verify/contract-fix/prefix npm_config_cache=/Users/qingyun/Library/Caches/risso-verify/contract-fix/cache env -u NODE_OPTIONS node --test --test-concurrency=1 scripts/release/test-smoke-npm.mjs scripts/release/test-verify-version-sync.mjs scripts/release/test-verify-published.mjs scripts/release/test-verify-public-real-api.mjs scripts/release/test-real-api-environment.mjs scripts/release/test-real-api-e2e.mjs scripts/release/test-real-api-acp-surface.mjs scripts/release/test-real-api-server-approval-recovery.mjs scripts/release/test-real-api-tui-approval-recovery.mjs scripts/release/test-stage-npm.mjs` — exit `0`; 15 passed, 0 failed.

The Rust source, workflow, and release contract test were unchanged, so the Rust provider-prefix digest test and `actionlint` were not applicable.
