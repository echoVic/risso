# Contributing to Risso

Thank you for contributing to Risso. Bug fixes, documentation improvements, tests,
and focused features are welcome.

## Before You Start

Open an Issue before working on a large feature or a change to the architecture,
public protocol, persisted format, security boundary, or dependencies. This lets
maintainers confirm the direction and avoid duplicated work.

Do not report vulnerabilities in a public Issue. Follow [SECURITY.md](SECURITY.md)
to report them privately.

## Development Setup

1. Fork and clone the repository.
2. Create a branch from `main`.
3. Install stable Rust, [ripgrep](https://github.com/BurntSushi/ripgrep), and
   [cargo-nextest](https://nexte.st/), the test runner CI uses.
4. Build the workspace:

   ```sh
   cargo build --workspace
   ```

Node.js is needed only for workflows, site tooling, release scripts, or the
static validators under `scripts/`. When it is needed, use the Node.js version
declared in the relevant GitHub workflow.

Normal tests must not require a real `DEEPSEEK_API_KEY`. Never commit API keys,
tokens, private source code, or sensitive logs.

## Change Guidelines

- Follow existing module and contract boundaries.
- Follow the [Testing Principles](docs/architecture/testing-principles.md) when
  adding, changing, or deleting tests.
- New behavior and bug fixes start as a case in their block's list under
  [`docs/testing/cases/`](docs/testing/cases/), and the case then gets its
  test; the testing principles say which layer and how it is named, and what
  to do where the harness cannot run the case yet. List the changes under
  "Case list changes" in the pull request.
- Keep pull requests focused on one concern.
- Update contracts and documentation when behavior or interfaces change.
- Include screenshots for visible TUI changes.
- Do not change versions, create releases or tags, or publish artifacts unless a
  maintainer explicitly requests it.

## Verification

Run the full contribution gate before submitting a pull request. The test
commands are the ones CI runs, with retries off: a test that passes only when
retried has failed.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked
cargo nextest run --workspace --all-targets --locked --profile ci --retries 0
```

On Linux and macOS, also run the terminal (PTY) suite, which runs one test at a
time:

```sh
cargo nextest run --test tui_pty_contract --locked --profile ci-serial --retries 0
```

While you work, this runs the test of every E2E and interface case in
`docs/testing/cases/` and the check that each such case has exactly one test:

```sh
cargo nextest run --test e2e --test interface --locked --retries 0
```

That check reads the tests compiled for the machine it runs on. CI runs the
full suite on Linux and Windows, but on macOS only these two test binaries, in
a job releases do not wait for; if you gate a test or a code path to macOS,
run the gate on a Mac.

CI also runs the static validators under `scripts/`. They pin baselines; a
change that moves one updates it in the same commit:

```sh
node scripts/test-validate-runtime-surface-contract.mjs && node scripts/validate-runtime-surface-contract.mjs
node scripts/test-validate-windows-platform-boundaries.mjs && node scripts/validate-windows-platform-boundaries.mjs
node scripts/test-validate-execution-broker-boundary.mjs && node scripts/validate-execution-broker-boundary.mjs
node scripts/test-validate-http-client-boundary.mjs && node scripts/validate-http-client-boundary.mjs
```

If you change a workflow, an installer, or the eval tooling, also run the
matching steps of `.github/workflows/runtime-contract.yml`.

If credentials, a platform limitation, or an external service prevents the full
gate from running, run the largest relevant subset and disclose in the pull
request exactly what was not run and why.

## Commits

Use concise Conventional Commit-style messages. Examples:

```text
fix(runtime): preserve event publication order
docs: clarify server protocol
test(tools): cover sandbox denial
```

## Pull Requests

Describe the problem and solution, link any relevant Issue when one exists
(especially for changes that required prior discussion), list verification
performed, and call out compatibility, security, or migration risks. Fill in the
template's "Case list changes" and "Product changes" sections, or write "None".
Keep review feedback in scope and ensure the branch is ready for maintainers to
reproduce.

By contributing, you agree that your contribution is licensed under the
[MIT License](LICENSE).

## Release Process

See [docs/release-process.md](docs/release-process.md) for the full release
checklist, including version bumps, site updates, tagging, and post-publish
verification.
