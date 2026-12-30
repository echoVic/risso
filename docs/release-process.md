# Release Process

## Checklist

Every release must complete these steps in order.

### 1. Integrate code changes

Develop and verify changes on a branch. Merge through a reviewed pull request;
do not version or tag from an unintegrated branch. Before tagging, local
`main`, `origin/main`, and the intended release commit must match.

### 2. Bump versions

Update the version in **all package and lockfile locations** — they must match:

- `Cargo.toml` — `version = "x.y.z"`
- `npm/risso/package.json` — `"version": "x.y.z"` and the same version prefix on each platform dependency
- `npm/orca/package.json` — `"version": "x.y.z"` and an exact `@blade-ai/risso` dependency at that version
- `Cargo.lock` — updated automatically by `cargo build` or `cargo check`

Commit these files together:

```sh
cargo check  # updates Cargo.lock
git add Cargo.toml npm/risso/package.json npm/orca/package.json Cargo.lock
git commit -m "release: prepare vX.Y.Z"
```

### 3. Write release notes

Create `docs/releases/vX.Y.Z.md` following the format of an existing release note.
Include: summary sentence, Changes, Compatibility, Verification commands, Upgrade commands.

```sh
git add docs/releases/vX.Y.Z.md
git commit -m "docs: add vX.Y.Z release notes"  # or include in step 2 commit
```

### 4. Run pre-release checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -j 1
node --test scripts/test-validate-runtime-surface-contract.mjs
node scripts/validate-runtime-surface-contract.mjs
node --test scripts/test-validate-windows-platform-boundaries.mjs
node scripts/validate-windows-platform-boundaries.mjs
cargo nextest run -p orca-tui --lib --locked --profile ci-serial --retries 0
cargo nextest run --workspace --all-targets --locked --profile ci --no-fail-fast --retries 0
node scripts/release/test-verify-version-sync.mjs
node scripts/release/test-stage-npm.mjs
node scripts/release/test-verify-published.mjs
npm --prefix site run build
npm --prefix site run check:seo
git diff --check
```

Run this matrix before and after the version commit. Focused latency,
durability, dependency, and Windows behavior gates remain required even when a
broad workspace run passes. Clippy warnings are tracked separately from release
failures; do not hide them with a global allow, and do not turn a patch release
into an unrelated public-API cleanup merely to satisfy a newer toolchain lint.

For a tag-triggered release, `release.yml` verifies that the tagged commit is
the current `origin/main` commit and that the Linux `linux-full` check plus the
Windows `native-x64` and `native-arm64` checks already succeeded for that exact
SHA. These PR/main checks retain the complete runtime, subprocess, SQLite,
filesystem, and platform coverage with framework retries disabled. The tag
workflow reuses that evidence instead of rerunning the same full suites. A
manual `workflow_dispatch` remains the full release dry-run path and executes
every gate above with framework retries disabled.

Check the built-in prices before each release: compare `FLASH_RATES`,
`PRO_RATES`, the peak hours, and the per-use fees for search, fetch, and OCR
(`DEEPSEEK_SEARCH_USD_PER_CALL`, `DEEPSEEK_FETCH_USD_PER_CALL`,
`DEEPSEEK_OCR_USD_PER_PAGE`) in `crates/orca-runtime/src/pricing/rates.rs`
with https://api-docs.deepseek.com/quick_start/pricing. Then move
`builtin_as_of`, the date its test expects, and the check date in the fees'
comment to the day you checked, along with the "last verified" date in
`site/src/docs/md/en/models.mdx` and `site/src/docs/md/zh/models.mdx`. If a
fee changed, also update the prices in the web search section of both
`configuration.mdx` pages. After the State Council publishes the
next year's holiday schedule (usually in November), add that year's weekday
days off to `WEEKDAY_HOLIDAYS`.

### 5. Update the website

- In `site/src/shared.ts`, set `releaseVersion` to `"vX.Y.Z"`. Add the entry
  at the top of `releases`, or update it if it already exists, and set its
  `date` to the actual release date during release prep (the v0.6.0 entry for
  this release).
- In `site/src/changelog/Changelog.tsx`, add or update the `"vX.Y.Z": "..."`
  entry in both the English and Chinese `summaries` objects.
- Update the release metadata in these files.
  - In `site/public/sitemap.xml`, set all seven `<lastmod>` values to the
    release date. The entries cover `/`, `/docs/`, `/changelog/`, and the four
    intent pages `/terminal-coding-agent/`, `/deepseek-coding-agent/`,
    `/github/`, and `/mcp/`.
  - In `site/index.html`, set `SoftwareApplication.softwareVersion` to `X.Y.Z`.

Verify the site builds:

```sh
npm --prefix site run build
npm --prefix site run check:seo
```

Commit:

```sh
git add site/src/shared.ts site/src/changelog/Changelog.tsx site/public/sitemap.xml site/index.html
git commit -m "chore(site): add vX.Y.Z to changelog and release list"
```

### 6. Push, merge, and tag

```sh
git push -u origin <release-branch>
# open the pull request, wait for required Linux and Windows checks, then merge
git switch main
git pull --ff-only origin main
```

#### Run the live DeepSeek checks manually before tagging

Run these commands from the release checkout on macOS or Linux with Node.js,
Cargo, Python 3 for the TUI PTY, and a DeepSeek API key with credit. The harnesses
look for `RISSO_API_KEY`, `ORCA_API_KEY`, then `DEEPSEEK_API_KEY`, followed by
`DEEPSEEK_API_KEY` in the resolved Risso home's `auth.json`. Use a live credential
and clear `ORCA_RELEASE_FAKE_SCENARIO` before running the checks.

Build the release binary once. Each harness uses that binary and makes billed
requests. The e2e harness also runs
`cargo run -p orca-provider --example summary_render_realapi`,
`cargo run -p orca-provider --example vision_realapi`, and
`cargo run -p orca-runtime --example goal_mode_realapi -- --max-budget 0.02`
in temporary homes. The e2e run covers all three, so skip separate runs. If you
run one on its own, create a directory with `mktemp -d`, set `RISSO_HOME` and
`ORCA_HOME` to that directory for the command, and pass the key as an environment
variable such as `RISSO_API_KEY`.

```sh
cargo build --release --locked --bin risso
risso_bin="$PWD/target/release/risso"
node scripts/release/real-api-e2e.mjs --skip-build --orca-bin "$risso_bin"
node scripts/release/real-api-acp-daemon.mjs "$risso_bin"
node scripts/release/real-api-acp-surface.mjs --bin "$risso_bin"
node scripts/release/real-api-custom-agent.mjs "$risso_bin"
node scripts/release/real-api-server-approval-recovery.mjs --bin "$risso_bin"
node scripts/release/real-api-tui-approval-recovery.mjs --bin "$risso_bin"
eval_out="$(mktemp -d)"
python3 scripts/eval/capability/run.py --provider deepseek --binary "$risso_bin" \
  --scenarios K-1-web-search,K-2-web-fetch,K-3-read-document-ocr,B-l2-three-files --out "$eval_out"
```

K-1 through K-3 run Risso's web tools against the real services. K-3
shows that DeepSeek still accepts Risso's OCR upload. K-1 passes with any search
backend, so run it with `BRAVE_SEARCH_API_KEY` unset and check in its trajectory
under `$eval_out` that `web_search` was answered by DeepSeek: after a DeepSeek
failure Exa answers, and the result starts with a note saying so. K-2 fetches a
page that answers directly, so it checks `web_fetch` end to end but not
DeepSeek's Fetch API, which Risso calls only when a direct request fails.

`B-l2-three-files` asks DeepSeek to implement `compute_total` in a Rust crate
with three source files. It passes when the fixture's `cargo test --quiet`
succeeds and the tests are unchanged.

The runner exits zero even when a scenario fails. Check that K-1, K-2, K-3
and `B-l2-three-files` each print `attempt 1: pass`. Record all four results
with the others and delete `$eval_out` afterwards.

`real-api-e2e.mjs` bounds each non-Goal command with `--timeout-ms` (default
180000) and the Goal Mode matrix with `--goal-mode-timeout-ms` (default
960000); `--timeout-ms` does not shorten the Goal matrix.

Record the results for the release SHA and resolve any failures before creating
the tag. Run the published-artifact checks in step 8 after CI publishes.

#### Create and push the release tag

```sh
git tag -a vX.Y.Z --cleanup=verbatim -F docs/releases/vX.Y.Z.md
git push origin vX.Y.Z
```

For a release candidate, use the base version's notes for the tag message.

```sh
git tag -a vX.Y.Z-rc.N --cleanup=verbatim -F docs/releases/vX.Y.Z.md
git push origin vX.Y.Z-rc.N
```

**Never force-push `main`, delete a published tag, or recreate an existing
tag.** Resolve the tag and remote target before creating it. If the intended
version already exists or points elsewhere, stop and choose a new version.

### 7. CI publishes automatically

The `release.yml` workflow is the sole publisher. It triggers on the tag push
and:
1. Verifies the tagged SHA already passed the required `main` checks. The `version` job also checks for `docs/releases/<tag>.md`, then `docs/releases/vX.Y.Z.md` for a prerelease. If both paths are missing, the workflow fails before building or publishing.
2. Proves npm trusted publishing works for this workflow (`npm-trust`)
3. Builds binaries for all six targets, including native Windows x64 and ARM64
4. Creates a GitHub Release and sets its body from the notes file selected by `version`, with GitHub-generated notes appended. This replaces the manual release-day body update. It attaches `risso-<target>` and legacy `orca-<target>` archives and SHA-256 checksums. Unix targets use `.tar.gz` and Windows targets use `.zip`.
5. Stages, smoke-tests, and publishes the `@blade-ai/risso` platform builds, the main package, and the `@blade-ai/orca` bridge

npm publishing uses trusted publishing (OIDC); there is no `NPM_TOKEN`
secret. On npmjs.com, both `@blade-ai/risso` and `@blade-ai/orca` must list a trusted publisher for
GitHub Actions with repository `echoVic/risso` and workflow `release.yml`.
`npm-trust` performs the same token exchange as `npm publish` before any public
asset exists, so a missing or wrong trusted publisher fails the run cleanly.
Fix the configuration on npmjs.com, then re-run the failed jobs
(`gh run rerun <run-id> --failed`); never re-tag.

Monitor progress:

```sh
gh run list --repo echoVic/risso --limit 5
```

### 8. Post-publish verification

```sh
node scripts/release/verify-published.mjs \
  --version X.Y.Z \
  --repo echoVic/risso
```

The script checks both npm names, `@blade-ai/risso` and `@blade-ai/orca`.
Run `node scripts/release/verify-public-real-api.mjs --version X.Y.Z` against
the published build as the post-publish real-API check. It uses the same
credential lookup described above.

npm can take over ten minutes to serve a new version everywhere, so the
checks retry for up to 15 minutes. To rerun the release's checks without
re-tagging, including the Windows smokes, dispatch
`gh workflow run verify-release.yml -f version=X.Y.Z`. Once a release is
public, a rerun of its own workflow still uses the tagged commit's scripts.

The Pages workflow serves `install.sh` and `install.ps1` at [rissoagent.dev](https://rissoagent.dev/). The redirect from `orcaagent.dev` preserves the path and query so existing install and update URLs can still reach the scripts.

## Common mistakes

| Mistake | Fix |
|---|---|
| Forgot `Cargo.lock` | `cargo check && git add Cargo.lock && git commit --amend` |
| Forgot site update | Push a follow-up commit to `site/src/` — pages workflow re-deploys automatically |
| Local main differs from origin/main | Stop and reconcile with a non-destructive fast-forward or reviewed PR |
| Version tag already exists or points elsewhere | Do not move it; select a new patch version |
| `npm-trust` fails | Add or correct the trusted publisher on npmjs.com, then re-run the failed jobs |
| `summaries` missing new version in Changelog.tsx | TypeScript build fails — add entry to both EN and ZH summaries objects |
