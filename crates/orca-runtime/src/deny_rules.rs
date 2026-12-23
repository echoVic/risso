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
pub fn meets_deny_rules_itself(tool: &str) -> bool {
    [ToolName::Schedule, ToolName::MemoryWrite]
        .iter()
        .any(|known| known.as_str() == tool)
}

/// What a rule is matched against, besides the call's own target, for
/// `request`, a call the gate asks the policy about, which runs in `cwd`. For
/// `write_file`, `edit` and a patch that changes the files `patched`: each
/// file written, relative to the workspace, and the path as the call wrote it
/// with `.` and `..` taken out (see [`orca_tools::write_rule_targets`]). For
/// `read_document`, which reaches out and reads a file too: that file, as
/// for the other reads ([`rule_targets`]). Empty for any other call. A deny
/// or prompt rule that matches one of them holds for the call; an allow rule
/// still has to match the call's own target
/// ([`ApprovalPolicy::resolve_for_tool_named`]).
pub(crate) fn gate_rule_targets(
    config: &RunConfig,
    cwd: &Path,
    request: &ToolRequest,
    patched: &[&str],
) -> Vec<String> {
    if is_one_of(&request.name, &[ToolName::ReadDocument]) {
        return rule_targets(config, cwd, request);
    }
    let written = if is_one_of(&request.name, &[ToolName::WriteFile, ToolName::Edit]) {
        request.target.as_deref().into_iter().collect()
    } else {
        patched.to_vec()
    };
    let targets = written
        .into_iter()
        .filter_map(|path| orca_tools::write_rule_targets(cwd, Some(path)))
        .flatten()
        .collect();
    with_paths_in(cwd, targets)
}

/// `targets`, and each of them that is a path in the workspace as an
/// absolute path in `cwd`, the folder as the session has it, for a rule
/// written with that path: it may go through a link, and the tools resolve
/// it.
fn with_paths_in(cwd: &Path, mut targets: Vec<String>) -> Vec<String> {
    if cwd.is_absolute() {
        let paths = targets
            .iter()
            .filter(|target| Path::new(target).is_relative() && !target.starts_with("../"))
            .filter_map(|target| {
                let path = match target.as_str() {
                    "." => cwd.to_path_buf(),
                    target => cwd.join(target),
                };
                orca_tools::absolute_rule_target(&path)
            })
            .collect::<Vec<_>>();
        targets.extend(paths);
    }
    targets
}

/// What a rule is matched against for `request`, a call to a tool that
/// reads a path of the workspace: the path as the tool resolves it,
/// relative to the workspace, and as the call wrote it where that differs
/// (see [`orca_tools::read_rule_targets`]). For `grep`, whose target is its
/// search pattern, that is the file or folder in its `path`, the workspace
/// when it names none. For `glob`, it is the folder the listing begins in
/// (see [`glob_folder`]), and for `list_files`, which reads no pattern, the
/// folder in its `path`. A folder that one of these three searches or lists
/// is also named with a `/` at its end, which a rule for what the folder
/// holds, such as `vault/**` or `vault/*`, matches. Empty for any other
/// call, and for a path that does not resolve; the call's own target is
/// matched then.
fn rule_targets(config: &RunConfig, cwd: &Path, request: &ToolRequest) -> Vec<String> {
    let arguments = || {
        request
            .raw_arguments
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .unwrap_or_default()
    };
    let root = read_root(config, cwd);
    let searches = is_one_of(
        &request.name,
        &[ToolName::Grep, ToolName::Glob, ToolName::ListFiles],
    );
    let (path, targets) = if is_one_of(&request.name, &[ToolName::Grep]) {
        let path = arguments()["path"].as_str().unwrap_or(".").to_owned();
        let targets = orca_tools::read_rule_targets(&root, Some(&path));
        (path, targets)
    } else if searches {
        let arguments = arguments();
        let base = arguments["path"].as_str().unwrap_or(".");
        let folder = if is_one_of(&request.name, &[ToolName::ListFiles]) {
            base.to_owned()
        } else {
            glob_folder(base, &arguments)
        };
        match orca_tools::read_rule_targets(&root, Some(&folder)) {
            Some(targets) => (folder, Some(targets)),
            None => (
                base.to_owned(),
                orca_tools::read_rule_targets(&root, Some(base)),
            ),
        }
    } else if is_one_of(&request.name, &[ToolName::ReadFile, ToolName::ReadDocument]) {
        // A read without a path reads the workspace, as the tools do.
        let path = request.target.clone().unwrap_or_else(|| ".".into());
        let targets = orca_tools::read_rule_targets(&root, Some(&path));
        (path, targets)
    } else {
        return Vec::new();
    };
    let mut targets = with_paths_in(cwd, targets.unwrap_or_default());
    if searches && root.join(&path).is_dir() {
        let folders = targets
            .iter()
            .filter(|target| target.as_str() != ".")
            .map(|target| format!("{target}/"))
            .collect::<Vec<_>>();
        targets.extend(folders);
    }
    targets
}

/// The folder a `glob` call with `arguments` lists, inside `base`, its
/// `path`: `base` joined to the part of the glob pattern before the
/// folder its first wildcard is in, `vault` for `vault/*.txt` and
/// `vault/inner` for `vault/inner/**`, or the file a pattern without a
/// wildcard names. Just `base` for a pattern that begins with a wildcard
/// and for a fuzzy search, which lists all of `base`.
fn glob_folder(base: &str, arguments: &serde_json::Value) -> String {
    let pattern = match arguments["pattern"].as_str() {
        Some(pattern) if arguments["mode"].as_str() != Some("fuzzy") => pattern,
        _ => return base.to_owned(),
    };
    // On Windows `\` is between two folders, as `/` is; elsewhere it takes
    // the meaning from the character after it.
    let slashed;
    let pattern = if cfg!(windows) {
        slashed = pattern.replace('\\', "/");
        &slashed
    } else {
        pattern
    };
    let start = match pattern.find(['*', '?', '[', '{', '\\']) {
        None => pattern,
        Some(wildcard) => pattern[..wildcard]
            .rfind('/')
            .map_or("", |slash| &pattern[..slash]),
    };
    if start.is_empty() {
        return base.to_owned();
    }
    Path::new(base).join(start).to_string_lossy().into_owned()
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
    if meets_deny_rules_itself(request.name.as_str()) {
        return None;
    }
    let tool = request.name.as_str();
    let mut names = rule_targets(config, cwd, request);
    let mut written = Some(request.target.as_deref());
    if !names.is_empty() && !is_one_of(&request.name, &[ToolName::Grep]) {
        // The path as written is one more name of the file or folder, so
        // that an absolute one meets only a rule written as an absolute
        // path. The target of a `grep` is its search pattern.
        names.extend(request.target.clone());
        written = None;
    }
    names
        .iter()
        .find_map(|name| policy.deny_rule_for_name(approval, tool, name))
        .or_else(|| policy.deny_rule_for_tool(approval, tool, written?))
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
        let resolution = parked_call_resolution(policy, config, workspace, call);
        return (resolution.decision == ApprovalDecision::Deny).then_some(resolution.reason);
    }
    deny_rule_refusal(policy, config, workspace, &approval, &request)
        .map(|resolution| resolution.reason)
}

/// How `policy` resolves `call`, which a background turn parked in
/// `workspace`, as the approval gate resolves it when the call goes on: a
/// rule also meets the file a write or a `read_document` names
/// ([`gate_rule_targets`]). A surface lets the call go on by itself only
/// where this allows it, since the gate does not ask again about a call
/// let go on.
pub fn parked_call_resolution(
    policy: &ApprovalPolicy,
    config: &RunConfig,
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
        &gate_rule_targets(config, workspace, &request, &[]),
    )
}
