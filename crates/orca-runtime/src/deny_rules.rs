//! A deny rule refuses every call it covers, a read included. The approval
//! gate asks the approval mode only about calls that change something or
//! reach out; a person who writes a deny rule for a read expects it to hold
//! all the same. So every path a call runs through meets the rules here: a
//! call of its own, a batch of reads (which ends before the call a rule
//! denies, so that call meets the gate alone), the calls of a script, and a
//! call a background turn parked. `schedule` and `memory_write` meet the
//! rules themselves and are left to it.

use std::path::Path;

use orca_approval::ApprovalPolicy;
use orca_core::approval_types::{
    ActionKind, ApprovalDecision, ApprovalRequest, ApprovalResolution,
};
use orca_core::config::RunConfig;
use orca_core::task_types::PendingToolCallSummary;
use orca_core::tool_types::{ToolName, ToolRequest};

/// Whether the approval gate asks `policy` about a call to `tool` of kind
/// `action`, its mode as well as its rules: a call that changes something or
/// reaches out. `request_permissions` and `schedule` ask the person
/// themselves, so the gate leaves them to do it.
pub(crate) fn gate_asks_the_policy(tool: &ToolName, action: ActionKind) -> bool {
    !is_one_of(tool, &[ToolName::RequestPermissions, ToolName::Schedule])
        && crate::agent_common::requires_approval(action)
}

/// Whether `tool` is one of `tools`, by name: the name of a parked call is
/// a string, which [`ToolName::plain`] does not make into each built-in
/// tool (`schedule` stays an external name).
fn is_one_of(tool: &ToolName, tools: &[ToolName]) -> bool {
    tools.iter().any(|known| known.as_str() == tool.as_str())
}

/// Whether `tool` meets deny rules itself, against what the call would
/// save: `schedule` against the task's name and `memory_write` against
/// the memory's, each refusing the call as a failed call, so that the turn
/// goes on. The gate leaves such a call to the tool.
fn meets_deny_rules_itself(tool: &ToolName) -> bool {
    is_one_of(tool, &[ToolName::Schedule, ToolName::MemoryWrite])
}

/// What a rule is matched against, besides the call's own target, for
/// `request`, a `write_file` or `edit` call that runs in `cwd`: the file it
/// writes, relative to the workspace, and the path as the call wrote it with
/// `.` and `..` taken out (see [`orca_tools::write_rule_targets`]). Empty
/// for any other call. A deny or prompt rule that matches one of them holds
/// for the call; an allow rule still has to match the call's own target
/// ([`ApprovalPolicy::resolve_for_tool_named`]).
pub(crate) fn written_rule_targets(cwd: &Path, request: &ToolRequest) -> Vec<String> {
    if !is_one_of(&request.name, &[ToolName::WriteFile, ToolName::Edit]) {
        return Vec::new();
    }
    orca_tools::write_rule_targets(cwd, request.target.as_deref()).unwrap_or_default()
}

/// What a rule is matched against for `request`, a call to a tool that
/// reads a path of the workspace: the path as the tool resolves it,
/// relative to the workspace, and as the call wrote it where that differs
/// (see [`orca_tools::read_rule_targets`]). For `grep`, whose target is its
/// search pattern, that is the file or folder in its `path`, the workspace
/// when it names none. Empty for any other call, and for a path that does
/// not resolve; the call's own target is matched then.
fn rule_targets(config: &RunConfig, cwd: &Path, request: &ToolRequest) -> Vec<String> {
    let path = if is_one_of(&request.name, &[ToolName::Grep]) {
        let arguments = request
            .raw_arguments
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
        Some(
            arguments
                .as_ref()
                .and_then(|arguments| arguments.get("path")?.as_str())
                .unwrap_or(".")
                .to_owned(),
        )
    } else if is_one_of(
        &request.name,
        &[
            ToolName::ReadFile,
            ToolName::ReadDocument,
            ToolName::ListFiles,
            ToolName::Glob,
        ],
    ) {
        request.target.clone()
    } else {
        return Vec::new();
    };
    orca_tools::read_rule_targets(&read_root(config, cwd), path.as_deref()).unwrap_or_default()
}

/// The root the read tools resolve a path from, for a call run in `cwd`.
fn read_root(config: &RunConfig, cwd: &Path) -> std::path::PathBuf {
    match config.tools.workspace_read_root.as_deref() {
        Some(root) => root.to_path_buf(),
        None => cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf()),
    }
}

/// The refusal of a deny rule of `policy` that covers `request`, the call
/// `approval` is about, if one does, whatever the mode: matched against
/// each path the call reads, when it reads one in the workspace, relative
/// and absolute, and against its target as written. `cwd` is where the call
/// runs. None for a call to a tool that meets the rules itself.
pub(crate) fn deny_rule_refusal(
    policy: &ApprovalPolicy,
    config: &RunConfig,
    cwd: &Path,
    approval: &ApprovalRequest,
    request: &ToolRequest,
) -> Option<ApprovalResolution> {
    if meets_deny_rules_itself(&request.name) {
        return None;
    }
    let tool = request.name.as_str();
    let targets = rule_targets(config, cwd, request);
    targets
        .iter()
        .map(|target| Some(target.as_str()))
        .chain([request.target.as_deref()])
        .find_map(|target| policy.deny_rule_for_tool(approval, tool, target))
}

/// Why the approval gate denies `call`, which a background turn parked in
/// `workspace`, without asking anyone, if it does: a deny rule of `policy`
/// covers it, or `policy` denies a call the gate asks it about. A surface
/// says such a call does not run only then; any other call `policy` would
/// deny waits for the person, since the gate would not deny it.
pub fn parked_call_gate_denial(
    policy: &ApprovalPolicy,
    config: &RunConfig,
    workspace: &Path,
    call: &PendingToolCallSummary,
) -> Option<String> {
    let request = ToolRequest {
        id: call.id.clone(),
        name: ToolName::plain(call.name.clone()),
        action: call.action,
        target: call.target.clone(),
        raw_arguments: Some(call.arguments.clone()),
    };
    let approval = ApprovalRequest {
        id: call.id.clone(),
        action: call.action,
        description: String::new(),
        tool: Some(call.name.clone()),
        target: call.target.clone(),
        preview: None,
    };
    if gate_asks_the_policy(&request.name, call.action) {
        let resolution = parked_call_resolution(policy, workspace, call);
        return (resolution.decision == ApprovalDecision::Deny).then_some(resolution.reason);
    }
    deny_rule_refusal(policy, config, workspace, &approval, &request)
        .map(|resolution| resolution.reason)
}

/// How `policy` resolves `call`, which a background turn parked in
/// `workspace`, as the approval gate resolves it when the call goes on:
/// for a write, a rule also meets the file it writes
/// ([`written_rule_targets`]). A surface lets the call go on by itself only
/// where this allows it, since the gate does not ask again about a call
/// let go on.
pub fn parked_call_resolution(
    policy: &ApprovalPolicy,
    workspace: &Path,
    call: &PendingToolCallSummary,
) -> ApprovalResolution {
    let request = ToolRequest {
        id: call.id.clone(),
        name: ToolName::plain(call.name.clone()),
        action: call.action,
        target: call.target.clone(),
        raw_arguments: Some(call.arguments.clone()),
    };
    let approval = ApprovalRequest {
        id: call.id.clone(),
        action: call.action,
        description: String::new(),
        tool: Some(call.name.clone()),
        target: call.target.clone(),
        preview: None,
    };
    policy.resolve_for_tool_named(
        &approval,
        &call.name,
        call.target.as_deref(),
        &written_rule_targets(workspace, &request),
    )
}
