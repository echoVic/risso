## Summary

<!-- Briefly describe what this pull request changes and why. -->

## Approach

<!-- Explain the implementation approach and any important tradeoffs. -->

## Related Issue

<!-- Write `Closes #...` or `Not required`. -->

## Case list changes

<!-- Cases added, changed, or removed in `docs/testing/cases/`, by ID, or "None". -->

## Product changes

<!-- Behavior this pull request changes for users, each with its line in `docs/releases/unreleased.md`, or "None". -->

## Verification

<!-- List the exact commands run and their results. Call out any checks not run or remaining gaps. -->

## Impact

- Public protocol/CLI:
- Persisted data/migration:
- Security/permissions:
- Dependencies:
- Documentation:

## User Interface

<!-- Add screenshots or recordings for user interface changes, or write "Not applicable." -->

## Checklist

- [ ] The change is focused and contains no unrelated refactors.
- [ ] New behavior and bug fixes start as a case in `docs/testing/cases/`, listed under "Case list changes".
- [ ] `cargo fmt --all -- --check` passes.
- [ ] `cargo nextest run --workspace --all-targets --locked --profile ci --retries 0` passes, and on Linux or macOS so does `cargo nextest run --test tui_pty_contract --locked --profile ci-serial --retries 0`.
- [ ] If credentials, platform limits, or external services block the full test gate, the Verification section lists the largest relevant test subset run and explains the blocker.
- [ ] `cargo clippy --workspace --all-targets --locked` passes.
- [ ] If credentials, platform limits, or external services block the full clippy gate, the Verification section lists the largest relevant subset run and explains the blocker.
- [ ] Public behavior changes are reflected in documentation.
- [ ] No secrets or sensitive data are included.
- [ ] No version or release artifacts are included unless explicitly requested by a maintainer.
