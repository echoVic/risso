# Risso rename probes P1 and P2

The `feat/rename-risso` worktree started at `fa17e5a5`. During the run, HEAD advanced to `1ff602a4`, a P5 plan update. The P1 launchers and P2 source were identical across those two revisions. P1 ran on Darwin arm64. P2 is a static source trace. The report and probe files are in the Git-ignored scratch directory.

## P1. npm bridge

The three fixtures are version `0.6.0`. The bridge launcher is copied byte-for-byte from Task 9. The Risso fixture uses the existing ESM lookup and spawn structure with the single platform payload at `bin/risso`, as specified in the brief. `verdaccio.yaml` uses scratch-local storage, allows anonymous publishing for `@blade-ai/*`, and proxies other names to npmjs.

The environment wrapper sets the cache to `target/risso-probes/npm-cache`, uses scratch-local npm configuration, and gives child processes a scratch-local home. The transcript retains the commands and relevant output. `[exit …]` is the command exit status.

```sh
source target/risso-probes/env-p1.sh && cd "$probe_dir"
probe_run node --version
probe_run npm --version
probe_run npx --yes --registry https://registry.npmjs.org verdaccio@6 --listen 127.0.0.1:4873 --config ./verdaccio.yaml
```

```text
v22.23.1
10.9.2
warn --- you are using Node.js v22.23.1, Verdaccio recommends Node.js v24 or higher, please consider upgrading your Node.js distribution
warn --- http address - http://127.0.0.1:4873/ - verdaccio/6.11.4
```

Not run on Windows. The brief supplies a Darwin arm64 fixture and the global layouts below were exercised on that platform.

### Legacy baseline

The existing public package installed and launched successfully.

```text
$ probe_run npm install -g --prefix /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix @blade-ai/orca@0.5.32 --registry https://registry.npmjs.org

added 2 packages in 11s
[exit 0]
$ probe_run /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/bin/orca --version
orca 0.5.32
[exit 0]
```

### Publish fixtures

`npm publish` returned `ENEEDAUTH` before the registry request. npm 10 checks for credentials before calling `libnpmpublish` (`/opt/homebrew/lib/node_modules/npm/lib/commands/publish.js:131`, `:149`, `:162`). `npm pack` produced all three tarballs. The local publisher used that same npm library to send the standard anonymous registry PUT. All three returned HTTP 201. The helper is `publish-anonymous.cjs` in the scratch directory.

```text
$ probe_run npm publish ./risso-darwin-arm64 --registry http://127.0.0.1:4873 --access public
npm error code ENEEDAUTH
npm error need auth This command requires you to be logged in to http://127.0.0.1:4873/
npm error need auth You need to authorize this machine using `npm adduser`
[exit 1]


$ probe_run npm pack ./risso-darwin-arm64
blade-ai-risso-darwin-arm64-0.6.0.tgz
[exit 0]
$ probe_run node ./publish-anonymous.cjs ./risso-darwin-arm64 ./blade-ai-risso-darwin-arm64-0.6.0.tgz
PUT http://127.0.0.1:4873/@blade-ai%2frisso-darwin-arm64 -> 201
[exit 0]
$ probe_run npm pack ./risso
blade-ai-risso-0.6.0.tgz
[exit 0]
$ probe_run node ./publish-anonymous.cjs ./risso ./blade-ai-risso-0.6.0.tgz
PUT http://127.0.0.1:4873/@blade-ai%2frisso -> 201
[exit 0]
$ probe_run npm pack ./orca
blade-ai-orca-0.6.0.tgz
[exit 0]
$ probe_run node ./publish-anonymous.cjs ./orca ./blade-ai-orca-0.6.0.tgz
PUT http://127.0.0.1:4873/@blade-ai%2forca -> 201
[exit 0]
```

### (a) Legacy update and launcher, also (e) managed root

The in-place upgrade exited 0 without `EEXIST`. `orca` reached the platform script with both bridge variables set. The managed package root was the nested `@blade-ai/risso` launcher package.

```text
$ probe_run npm install -g --prefix /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix @blade-ai/orca@latest --registry http://127.0.0.1:4873

added 2 packages, removed 1 package, and changed 1 package in 4s
[exit 0]
$ probe_run /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/bin/orca
argv0=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso-darwin-arm64/bin/risso
RISSO_INVOKED_AS=orca
RISSO_NPM_BRIDGE=1
RISSO_MANAGED_PACKAGE_ROOT=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso
[exit 0]
```

### (c) Optional platform package after (a)

The platform package was installed under the bridge, as a sibling of the Risso launcher package.

```text
$ find /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/lib/node_modules -type f -path \*/@blade-ai/risso-darwin-arm64/bin/risso -print
/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso-darwin-arm64/bin/risso
[exit 0]
```

### (d) Module resolution and nested strategy

Resolution from the bridge worked on both runs. The default global install and the global install with `--install-strategy=nested` both placed Risso under the bridge. npm 10.9.2 forces `shallow` in global mode in its Arborist implementation (`/opt/homebrew/lib/node_modules/npm/node_modules/@npmcli/arborist/lib/arborist/build-ideal-tree.js:126`). These runs observed no hoisted layout.

```text
$ probe_run node -e const\ \{createRequire\}=require\(\"node:module\"\)\;\ const\ req=createRequire\(process.argv\[1\]\)\;\ console.log\(req.resolve\(\"@blade-ai/risso/bin/risso.js\"\)\)\; /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/lib/node_modules/@blade-ai/orca/bin/orca.js
/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso/bin/risso.js
[exit 0]
$ probe_run npm install --help > npm-install-help.log
$ rg -- --install-strategy npm-install-help.log
[--install-strategy <hoisted|nested|shallow|linked>] [--legacy-bundling]
$ probe_run npm install -g --prefix /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-nested @blade-ai/orca@latest --registry http://127.0.0.1:4873 --install-strategy=nested

added 3 packages in 857ms
[exit 0]
$ probe_run node -e const\ \{createRequire\}=require\(\"node:module\"\)\;\ const\ req=createRequire\(process.argv\[1\]\)\;\ console.log\(req.resolve\(\"@blade-ai/risso/bin/risso.js\"\)\)\; /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-nested/lib/node_modules/@blade-ai/orca/bin/orca.js
/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-nested/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso/bin/risso.js
[exit 0]
$ probe_run /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-nested/bin/orca
argv0=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-nested/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso-darwin-arm64/bin/risso
RISSO_INVOKED_AS=orca
RISSO_NPM_BRIDGE=1
RISSO_MANAGED_PACKAGE_ROOT=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-nested/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso
[exit 0]
```

### (b) Switch packages in the upgraded prefix

The chained install and uninstall both exited 0 without `EEXIST`. The prefix exposed only `risso`. The direct launcher left both bridge variables empty.

```text
$ probe_run npm install -g --prefix /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix @blade-ai/risso@latest --registry http://127.0.0.1:4873

added 2 packages in 2s
[exit 0]
$ probe_run npm uninstall -g --prefix /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix @blade-ai/orca

removed 3 packages in 3s
[exit 0]
$ ls -la /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/bin
total 0
drwxr-xr-x@ 3 bytedance  staff   96 Dec  4 11:19 .
drwxr-xr-x@ 4 bytedance  staff  128 Dec  4 11:17 ..
lrwxr-xr-x@ 1 bytedance  staff   48 Dec  4 11:19 risso -> ../lib/node_modules/@blade-ai/risso/bin/risso.js
[exit 0]
$ probe_run /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/bin/risso
argv0=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/lib/node_modules/@blade-ai/risso/node_modules/@blade-ai/risso-darwin-arm64/bin/risso
RISSO_INVOKED_AS=
RISSO_NPM_BRIDGE=
RISSO_MANAGED_PACKAGE_ROOT=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix/lib/node_modules/@blade-ai/risso
[exit 0]
```

### (f) Fresh Risso-only prefix

The fresh prefix exposed only `risso`, and the launcher exited 0.

```text
$ probe_run npm install -g --prefix /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso @blade-ai/risso --registry http://127.0.0.1:4873

added 2 packages in 1s
[exit 0]
$ ls -la /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/bin
total 0
drwxr-xr-x@ 3 bytedance  staff   96 Dec  4 11:19 .
drwxr-xr-x@ 4 bytedance  staff  128 Dec  4 11:19 ..
lrwxr-xr-x@ 1 bytedance  staff   48 Dec  4 11:19 risso -> ../lib/node_modules/@blade-ai/risso/bin/risso.js
[exit 0]
$ probe_run /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/bin/risso
argv0=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/lib/node_modules/@blade-ai/risso/node_modules/@blade-ai/risso-darwin-arm64/bin/risso
RISSO_INVOKED_AS=
RISSO_NPM_BRIDGE=
RISSO_MANAGED_PACKAGE_ROOT=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/lib/node_modules/@blade-ai/risso
[exit 0]
```

### (g) Install Orca bridge with Risso already global

Installing the bridge with Risso already global exited 0 without `EEXIST`. Both bins worked. The bridge used its nested copy and the existing `risso` bin kept using the top-level copy.

```text
$ probe_run npm install -g --prefix /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso @blade-ai/orca@latest --registry http://127.0.0.1:4873

added 3 packages in 1s
[exit 0]
$ ls -la /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/bin
total 0
drwxr-xr-x@ 4 bytedance  staff  128 Dec  4 11:19 .
drwxr-xr-x@ 4 bytedance  staff  128 Dec  4 11:19 ..
lrwxr-xr-x@ 1 bytedance  staff   46 Dec  4 11:19 orca -> ../lib/node_modules/@blade-ai/orca/bin/orca.js
lrwxr-xr-x@ 1 bytedance  staff   48 Dec  4 11:19 risso -> ../lib/node_modules/@blade-ai/risso/bin/risso.js
[exit 0]
$ probe_run /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/bin/orca
argv0=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso-darwin-arm64/bin/risso
RISSO_INVOKED_AS=orca
RISSO_NPM_BRIDGE=1
RISSO_MANAGED_PACKAGE_ROOT=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/lib/node_modules/@blade-ai/orca/node_modules/@blade-ai/risso
[exit 0]
$ probe_run /Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/bin/risso
argv0=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/lib/node_modules/@blade-ai/risso/node_modules/@blade-ai/risso-darwin-arm64/bin/risso
RISSO_INVOKED_AS=
RISSO_NPM_BRIDGE=
RISSO_MANAGED_PACKAGE_ROOT=/Users/bytedance/Documents/GitHub/blade-deepseek-rename/target/risso-probes/prefix-fresh-risso/lib/node_modules/@blade-ai/risso
[exit 0]
```

## P2. `storage_identity` consumers

```sh
git grep -n 'storage_identity\|storageIdentity\|storage_identity_for_path' -- crates src
```

For the table, `thread_store/`, `protocol/`, and `server.rs` are under `crates/orca-runtime/src/`. `session_picker_actions.rs` is under `crates/orca-tui/src/`. `READ-STORED` includes consumers that copy or read a supplied summary field, including when an upstream scan just generated that field. `WRITE` includes definitions and assignments on the summary or persistence path.

| Production hit | Class | Use |
| --- | --- | --- |
| `thread_store/local.rs:607`, `:641`, `:682`, `:686` | WRITE | Hashes the supplied path and sets the summary field. Without usable metadata, the summary also uses the hash as its synthetic `session_id`. The helper hashes the path string and a fixed domain prefix. |
| `thread_store/local.rs:1004` | RECOMPUTE-COMPARE | Filesystem lookup compares the current path's hash with the requested selector. |
| `thread_store/local.rs:1260` | READ-STORED | Copies the identity from the freshly scanned summary into the read projection. |
| `thread_store/local.rs:1323`, `:1325`, `:1343`, `:1346` | READ-STORED | Reads the identity field for search diagnostic deduplication and projection. The latter pair follows a fresh scan at `:1340`. |
| `thread_store/local.rs:1359` | WRITE | Populates the diagnostic identity with the search hit's `session_id` if a rescan fails. |
| `thread_store/retention.rs:40` | RECOMPUTE-COMPARE | Matches a pending deletion against the hash of its original transcript path with the pending suffix removed. |
| `thread_store/session_index.rs:15` | WRITE | Imports the hash helper used by the two summary writers at `:839` and `:867`. |
| `thread_store/session_index.rs:286` | RECOMPUTE-COMPARE | Compares the cached JSON summary's identity with the rescan's identity to decide whether to repair the index. |
| `thread_store/session_index.rs:505` | SELECTOR | Queries the stored `storage_identity` column or `session_id` using the same input. This lookup reads a stored key. |
| `thread_store/session_index.rs:650`, `:785`, `:797`, `:815` | WRITE | Defines and upserts the SQLite column. The same upsert also writes `summary_json` at `:780`, `:784`, and `:793`. |
| `thread_store/session_index.rs:839`, `:861` | WRITE | Computes and sets the hash for the metadata-only summary fallback. |
| `thread_store/session_index.rs:867`, `:869`, `:898` | WRITE | Computes and sets the hash for an unreadable summary and uses it as the synthetic `session_id`. |
| `thread_store/projection.rs:814` | READ-STORED | Copies the summary field into `StoredThreadSummary`. |
| `thread_store/types.rs:154` | WRITE | Declares the serializable `SessionSummary` field persisted in the cached JSON. |
| `thread_store/types.rs:984`, `:1051`, `:1125` | READ-STORED | Declares the fields carried by the read projection, search diagnostic, and list/search summary. |
| `protocol/events.rs:233`, `:234` | EXPOSE | Serializes the `ThreadRead` event field as `storageIdentity`. |
| `server.rs:2275`, `:2316`, `:2649` | EXPOSE | Emits the search diagnostic, list/search summary, and thread read fields. |
| `session_picker_actions.rs:41`, `:44` | READ-STORED | Reads the identity as the catalog row key, with a fallback to `session_id` if empty. The selector helper at `:48` also uses it for rows whose health blocks mutation. |

### Lookup after a path rewrite

**Inferred from the source.** A row with the new path and old identity would still match the old selector through SQLite while the row exists and the path passes the regular-history-file check. An index miss or unavailable index triggers the filesystem scan, which compares the selector against the new path's hash. The old identity then misses unless another test, such as the filename substring, matches it. Pending-delete recovery computes the hash from the new original path as well. The R2 compatibility symlink does not change the path string passed to the hash when a scan starts at the new home. `thread_store/session_index.rs:500`, `:518`; `thread_store/local.rs:686`, `:951`, `:1004`, `:1054`, `:1087`; `thread_store/retention.rs:28`, `:40`.

The index-free fallback test derives a selector from a corrupt file, resolves it and archives it, then derives a new selector for the archived path. This establishes the intended behavior for files without a usable metadata ID. `thread_store/local.rs:1859`, `:1872`, `:1890`, `:1891`.

### Index repair and rebuild

**Inferred from the source.** A catalog page rescans each returned regular file and compares the computed identity to the deserialized `summary_json` identity. A mismatch queues an upsert that writes both the column and the JSON. If migration updates the JSON identity alone, this specific comparison does not directly detect a stale SQL column. If a scan fails and the old JSON still parses, the page can retain the old cached identity. Outdated-summary refresh also rescans and upserts, and an index rebuilt after corruption or a schema reset gets freshly computed identities from the current paths during backfill. Writer-side metadata upserts also compute the value. The existing `move_path` SQL only updates `path`, `archived`, and `updated_at_ms`. `thread_store/session_index.rs:255`, `:265`, `:282`, `:311`, `:374`, `:396`, `:449`, `:556`, `:611`, `:731`, `:747`, `:776`.

### Task-sessions, goals, rewind and continuations

**Inferred from the source.** These durable records have no `storage_identity` field. The persisted relationships found are:

| Record | Persisted identifier |
| --- | --- |
| Task sessions | Task persistence is keyed by `session_id`. The index maps a task record ID to that session ID. `crates/orca-runtime/src/tasks.rs:1818`, `:6489`, `:6585`, `:6695`, `:7834`. |
| Goals | The goal record and its SQLite schema use `session_id`. `crates/orca-core/src/goal_runtime.rs:325`, `crates/orca-runtime/src/goal_store.rs:2866`, `:3893`, `:3961`. |
| Rewind checkpoints | The transcript's file snapshot records contain `snapshot_id`, `session_id`, and `at_message_id`. The rewind reader reads snapshots from the transcript path and checks the recovery journal with the transcript's session ID. `thread_store/types.rs:394`, `:401`, `crates/orca-runtime/src/rewind.rs:697`, `:711`, `:728`. |
| Continuations | The durable lineage record carries `continuation_id` and `parent_session_id`; its checkpoint carries `checkpoint_id` and `attempt_id`. `crates/orca-runtime/src/agent_continuation.rs:1155`, `:1318`, `:1325`. |

### Protocol responses, selectors and shipped clients

- **App-server JSONL responses.** `thread/list` returns `data[].storageIdentity`. `thread/search` returns `data[].thread.storageIdentity` and `diagnostics[].storageIdentity`. `thread/read` returns `storageIdentity` in the successful `ThreadRead` event. `src/cli.rs:1204`, `crates/orca-runtime/src/command/launch.rs:162`, `server.rs:2221`, `:2265`, `:2275`, `:2316`, `:2649`, `protocol/events.rs:222`.
- **App-server selector.** `thread/read` accepts the value in `params.threadId` on the persisted-thread path. The decoder forwards that string to the read path, which resolves it via `find_session_path`. The quarantined-thread test at `server.rs:7631` exercises that request form and expects a typed health error after resolution. `protocol/wire.rs:650`, `server.rs:2619`, `crates/orca-runtime/src/server/surface_adapter.rs:434`, `thread_store/local.rs:1223`.
- **ACP.** `session/list` serializes `SessionInfo` with the summary's `session_id`, cwd and title. There is no dedicated `storageIdentity` field in this mapping. **Inferred:** for a summary with no usable metadata, its synthetic `session_id` can surface the hash as `sessionId`. Standard stdio `session/load` passes its supplied `sessionId` as the saved-thread selector, so it can reach storage-identity lookup subject to transcript health checks. The shared daemon explicitly requires a canonical UUID and verifies it against transcript metadata. `crates/orca-runtime/src/acp/agent.rs:3217`, `:3242`, `:3416`; `crates/orca-runtime/src/runtime_surface/host.rs:183`; `crates/orca-runtime/src/acp/shared.rs:48`, `:73`; `thread_store/local.rs:640`.
- **Shipped client persistence.** **Inferred from the inspected client paths:** the TUI attach loop and ACP bridge have no restart-persistent storage identity. TUI attach starts with the command-line session argument, sends it as ACP `sessionId`, and retains the (selected or created) `SessionId` in memory for reconnects. The daemon holds the shared threads by session UUID in memory. The local TUI uses the hash as an in-memory catalog key and as an action selector for unhealthy rows. `crates/orca-tui/src/cli.rs:84`, `crates/orca-tui/src/acp_client.rs:1198`, `:1211`, `:1250`, `crates/orca-runtime/src/acp/client.rs:335`, `:344`, `crates/orca-runtime/src/acp/shared.rs:60`, `:102`, `crates/orca-tui/src/session_catalog.rs:63`, `session_picker_actions.rs:40`, `:48`.

### R11 recommendation

**Recompute** during migration and state in the release note that path-derived `storageIdentity` values change when the session home moves. Update the SQLite column and cached JSON together. For a session without usable metadata, keep the synthetic `session_id` in both representations aligned with the new hash. This keeps the index and filesystem selectors consistent and matches ordinary index repair. The metadata-backed session UUID is read from the transcript and remains valid across the move. **Inferred** from `thread_store/local.rs:604`, `:624`, `:640`, `:1004`, `thread_store/retention.rs:40`, and `thread_store/session_index.rs:282`, `:787`.

## Run outside the sandbox

The registry started and all P1 measurements ran inside the sandbox. Cleanup hit `operation not permitted` on process inspection and signaling. The exact commands were:

```sh
ps -p 20125 -o command=
lsof -a -p 20125 -nP -iTCP:4873 -sTCP:LISTEN && kill -TERM 20125
```

```text
zsh:1: operation not permitted: ps
COMMAND   PID      USER   FD   TYPE             DEVICE SIZE/OFF NODE NAME
node    20125 bytedance   16u  IPv4 0xca6ec9feef3ee3b      0t0  TCP 127.0.0.1:4873 (LISTEN)
zsh:kill:1: kill 20125 failed: operation not permitted
```

Confirm `ps` still identifies the probe's Verdaccio process before sending the signal. No product files changed and no commit was made.

BLOCKED
