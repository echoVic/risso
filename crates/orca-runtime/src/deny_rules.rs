//! A deny rule refuses every call it covers, a read included. The approval
//! gate asks the approval mode only about calls that change something or
//! reach out; a person who writes a deny rule for a read expects it to hold
//! all the same. So every path a call runs through meets the rules here: a
//! call of its own, a batch of reads (which ends before the call a rule
//! denies, so that call meets the gate alone), the calls of a script, and a
//! call a background turn parked.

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
    !matches!(tool, ToolName::RequestPermissions | ToolName::Schedule)
        && crate::agent_common::requires_approval(action)
}

/// What a rule is matched against for `request`, a call to a tool that
/// reads a path of the workspace: the path as the tool resolves it,
/// relative to the workspace, and as the call wrote it where that differs,
/// as write_file's are (see [`orca_tools::read_rule_targets`]). Empty for
/// any other call, and for a path that does not resolve; the call's own
/// target is matched then.
fn rule_targets(config: &RunConfig, cwd: &Path, request: &ToolRequest) -> Vec<String> {
    if !matches!(
        request.name,
        ToolName::ReadFile | ToolName::ReadDocument | ToolName::ListFiles | ToolName::Glob
    ) {
        return Vec::new();
    }
    // The root the read tools resolve a path from.
    let root = match config.tools.workspace_read_root.as_deref() {
        Some(root) => root.to_path_buf(),
        None => match cwd.canonicalize() {
            Ok(root) => root,
            Err(_) => return Vec::new(),
        },
    };
    orca_tools::read_rule_targets(&root, request.target.as_deref()).unwrap_or_default()
}

/// The refusal of a deny rule of `policy` that covers `request`, the call
/// `approval` is about, if one does, whatever the mode: matched against
/// each path the call reads, when it reads one in the workspace, and
/// against its target otherwise. `cwd` is where the call runs.
pub(crate) fn deny_rule_refusal(
    policy: &ApprovalPolicy,
    config: &RunConfig,
    cwd: &Path,
    approval: &ApprovalRequest,
    request: &ToolRequest,
) -> Option<ApprovalResolution> {
    let tool = request.name.as_str();
    let targets = rule_targets(config, cwd, request);
    if targets.is_empty() {
        return policy.deny_rule_for_tool(approval, tool, request.target.as_deref());
    }
    targets
        .iter()
        .find_map(|target| policy.deny_rule_for_tool(approval, tool, Some(target)))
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
        let resolution = policy.resolve_for_tool(&approval, &call.name, call.target.as_deref());
        return (resolution.decision == ApprovalDecision::Deny).then_some(resolution.reason);
    }
    deny_rule_refusal(policy, config, workspace, &approval, &request)
        .map(|resolution| resolution.reason)
}
