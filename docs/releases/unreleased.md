# Unreleased

Risso now notices when an MCP tool's definition changes, and asks before the changed tool runs until you confirm it.

## Changes

- **A changed MCP tool asks first.** Risso remembers each MCP tool's definition (name, description, input schema, and the `readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint` and `title` annotations) the first time it sees it, in `mcp-tool-definitions.json` in the Risso home. The first definition is trusted without asking. When a server later offers a different one, every call to the tool asks first, in every mode including `full-auto`, and its `readOnlyHint`, saved allow rules and session allowances do not skip the prompt. A background session's call to it waits for you instead of going on by itself. The approval says what changed, for example `Changed since 2026-12-21: description, input schema, readOnlyHint added.` Approving the call confirms the new definition; denying it leaves the tool changed. Where nobody can confirm (`risso exec`, scheduled tasks, subagents), the call is denied with `Denied: the definition of mcp__docs__search changed since it was approved. Ask the person to review it in /mcp.` and the run goes on. In `/mcp`, the `tools` tab marks a changed tool, and `Ctrl+A` accepts its new definition after a confirmation.

## Compatibility

- The first session after upgrading records every MCP tool's definition without asking. From then on, a tool whose definition changes asks before it runs, even in `full-auto`, even when it says it is read-only, and even when a saved rule allows it.
- In plan mode, a changed tool that says it is read-only now asks instead of running.
- In `risso exec`, a call to a changed tool is denied and the run goes on to finish with `success`, where an ordinary call that needs approval stops the run with `approval_required`.
- If `mcp-tool-definitions.json` cannot be read, Risso warns once, checks no tool for changes, and leaves the file as it is.

## Verification

Unit tests cover the fingerprint (stable when JSON keys are reordered, different for each field), the store (first sight is recorded, the same definition is quiet, a change is reported until it is confirmed, an unreadable store is reported once and left alone), the approval policy (a changed read-only tool asks in plan, suggest, auto-edit and full-auto; a saved allow rule does not skip the ask; a confirmed tool is back to normal), the tool gate (full-auto asks and shows what changed, denying leaves the tool changed, a call nobody can confirm is denied and the run goes on), scheduled runs (the changed call is refused and the run is not cancelled), and the terminal UI (the `/mcp` mark, the confirmation, accepting clears the mark, and neither a session allowance nor a parked background call answers for a changed tool, even when the approval arrives before the `/mcp` list has heard of the change). A `risso exec` contract test runs a scripted MCP server whose description changes between two runs and checks that the changed call is denied with the reason while the run ends with `success`.
