use std::io;

use orca_approval::ApprovalPolicy;
use orca_core::approval_types::{ApprovalDecision, ApprovalRequest, ApprovalResolution};
use orca_core::config::RunConfig;
use orca_core::tool_types::{ToolRequest, ToolResult};

use crate::runtime_permission::TurnPermissionOverlay;

#[derive(Clone, Debug)]
pub enum RuntimeApprovalDecision {
    NotRequired,
    Allowed(ApprovalResolution),
    Ask(ApprovalRequest),
    Denied {
        resolution: ApprovalResolution,
        result: ToolResult,
    },
}

pub trait RuntimeApprovalHandler {
    fn resolve_interactive(
        &self,
        approval: &ApprovalRequest,
        request: &ToolRequest,
    ) -> io::Result<ApprovalResolution>;

    /// Asks only when a person can answer here. Where nobody can, fails
    /// before anything is recorded, with an error the runtime recognizes as
    /// "nobody to confirm", so the call is denied and the run goes on. Used
    /// for a call Risso recognized as irreversible and for a call to an MCP
    /// tool whose definition changed; `why` says which, so a surface can
    /// tell the person.
    fn resolve_interactive_if_answerable(
        &self,
        approval: &ApprovalRequest,
        request: &ToolRequest,
        _why: NeedsPerson,
    ) -> io::Result<ApprovalResolution> {
        self.resolve_interactive(approval, request)
    }
}

/// Why a call asks only a person who can answer here, and is denied where
/// nobody can.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeedsPerson {
    /// Risso recognized the call as irreversible, and only the mode would
    /// allow it.
    IrreversibleCall,
    /// The call is to an MCP tool whose definition changed since the person
    /// last confirmed it. The surface is told, so that no earlier allowance
    /// answers for the person.
    ChangedMcpDefinition,
}

impl NeedsPerson {
    /// Whether the surface that asks must say the MCP tool changed.
    pub fn mcp_definition_changed(self) -> bool {
        self == Self::ChangedMcpDefinition
    }
}

/// Marks an approval nobody can answer where the call runs: `risso exec`, a
/// scheduled run, a background or detached agent.
#[derive(Debug)]
pub(crate) struct NobodyToConfirm;

impl std::fmt::Display for NobodyToConfirm {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("nobody can confirm this call here")
    }
}

impl std::error::Error for NobodyToConfirm {}

pub(crate) fn nobody_to_confirm() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, NobodyToConfirm)
}

pub(crate) fn is_nobody_to_confirm(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<NobodyToConfirm>())
}

pub struct RuntimeConfigApprovalHandler<'a> {
    config: &'a RunConfig,
}

pub(crate) struct RuntimeToolApprovalPolicy<'a> {
    policy: &'a ApprovalPolicy,
    permission_overlay: &'a mut TurnPermissionOverlay,
    changed_mcp_definition: bool,
    target_names: Vec<String>,
}

impl<'a> RuntimeToolApprovalPolicy<'a> {
    pub(crate) fn new(
        policy: &'a ApprovalPolicy,
        permission_overlay: &'a mut TurnPermissionOverlay,
    ) -> Self {
        Self {
            policy,
            permission_overlay,
            changed_mcp_definition: false,
            target_names: Vec::new(),
        }
    }

    /// Other names of the call's target that deny and prompt rules match as
    /// well, such as the file a write reaches
    /// ([`crate::deny_rules::gate_rule_targets`]). They never let a call
    /// run that would have asked.
    pub(crate) fn with_target_names(mut self, names: Vec<String>) -> Self {
        self.target_names = names;
        self
    }

    /// Marks the call as one to an MCP tool whose definition changed since
    /// the person last confirmed it. Until they confirm the new one, the
    /// call asks in every mode: neither its `readOnlyHint`, nor an allow
    /// rule, nor an earlier approval stands in for that. A deny rule, and
    /// plan's limit on writes, still refuse it.
    pub(crate) fn with_changed_mcp_definition(mut self, changed: bool) -> Self {
        self.changed_mcp_definition = changed;
        self
    }

    #[cfg(test)]
    pub(crate) fn resolve(
        &mut self,
        approval: ApprovalRequest,
        request: &ToolRequest,
    ) -> RuntimeApprovalDecision {
        self.resolve_with_targets(approval, request, &[], None, &[])
            .decision
    }

    /// Resolves a call's approval. `irreversible` lists the parts of the
    /// call Risso recognized as irreversible: where the approval would allow
    /// it but no allow rule names each part, a person must confirm it
    /// ([`ToolApprovalGate::irreversible_ask`]).
    pub(crate) fn resolve_with_targets(
        &mut self,
        approval: ApprovalRequest,
        request: &ToolRequest,
        targets: &[&str],
        prepared_patch: Option<&orca_tools::apply_patch::PreparedPatch>,
        irreversible: &[crate::irreversible_command::Irreversible],
    ) -> ToolApprovalGate {
        let gate = |decision| ToolApprovalGate {
            decision,
            irreversible_ask: false,
        };
        let preapproved = self
            .permission_overlay
            .consume_preapproved_tool_call_id(&request.id);
        // A changed MCP tool asks even when a person approved this call in
        // the background: only a deny refuses it without asking.
        if self.changed_mcp_definition {
            let tool = approval
                .tool
                .clone()
                .unwrap_or_else(|| request.name.as_str().to_string());
            let target = approval.target.clone().or_else(|| request.target.clone());
            let decision = resolve_for_request(
                self.policy,
                &approval,
                targets,
                &tool,
                target.as_deref(),
                &self.target_names,
            );
            if decision.decision == ApprovalDecision::Deny {
                let result = ToolResult::denied(request, decision.reason.clone());
                return gate(RuntimeApprovalDecision::Denied {
                    resolution: decision,
                    result,
                });
            }
            return gate(RuntimeApprovalDecision::Ask(approval));
        }
        // Rules match what the invocation resolved: the approval carries the
        // normalized tool and the target derived from its arguments, which a
        // streaming provider's raw request lacks.
        let tool = approval
            .tool
            .clone()
            .unwrap_or_else(|| request.name.as_str().to_string());
        let target = approval.target.clone().or_else(|| request.target.clone());
        let decision = resolve_for_request(
            self.policy,
            &approval,
            targets,
            &tool,
            target.as_deref(),
            &self.target_names,
        );
        // A person, or the mode, already approved this call in the
        // background; a deny, of a rule or of plan, still wins, as it does
        // in the foreground.
        if preapproved && targets.is_empty() && decision.decision != ApprovalDecision::Deny {
            return gate(RuntimeApprovalDecision::Allowed(ApprovalResolution {
                id: approval.id,
                decision: ApprovalDecision::Allow,
                reason: "approved background continuation".to_string(),
            }));
        }
        if preapproved && decision.decision != ApprovalDecision::Deny {
            let approved = self.permission_overlay.preapproved_patch_fingerprint.take();
            if approved.is_some()
                && approved == prepared_patch.and_then(|patch| patch.approval_fingerprint())
            {
                return gate(RuntimeApprovalDecision::Allowed(ApprovalResolution {
                    id: approval.id,
                    decision: ApprovalDecision::Allow,
                    reason: "approved background continuation".to_string(),
                }));
            }
            return gate(RuntimeApprovalDecision::Ask(approval));
        }
        if !irreversible.is_empty()
            && decision.decision == ApprovalDecision::Allow
            && crate::irreversible_command::needs_confirmation(self.policy, &tool, irreversible)
        {
            return ToolApprovalGate {
                decision: RuntimeApprovalDecision::Ask(approval),
                irreversible_ask: true,
            };
        }
        if self.permission_overlay.strict_auto_review()
            && decision.decision == ApprovalDecision::Allow
        {
            return gate(RuntimeApprovalDecision::Ask(approval));
        }

        gate(match decision.decision {
            ApprovalDecision::Allow => RuntimeApprovalDecision::Allowed(decision),
            ApprovalDecision::Ask => RuntimeApprovalDecision::Ask(approval),
            ApprovalDecision::Deny => {
                let result = ToolResult::denied(request, decision.reason.clone());
                RuntimeApprovalDecision::Denied {
                    resolution: decision,
                    result,
                }
            }
        })
    }
}

/// How the approval gate goes on with one call.
#[derive(Debug)]
pub(crate) struct ToolApprovalGate {
    pub(crate) decision: RuntimeApprovalDecision,
    /// The call is irreversible and no allow rule names each irreversible
    /// part, so it asks a person: where nobody can answer, it is denied and
    /// the run goes on.
    pub(crate) irreversible_ask: bool,
}

/// How `policy` resolves a call to `tool` with `target`: against each of
/// `targets`, the files a patch names, the strictest winning, or against
/// `target`; deny and prompt rules also against the other `names` of what the
/// call reaches.
pub(crate) fn resolve_for_request(
    policy: &ApprovalPolicy,
    approval: &ApprovalRequest,
    targets: &[&str],
    tool: &str,
    target: Option<&str>,
    names: &[String],
) -> ApprovalResolution {
    if !targets.is_empty() {
        return targets
            .iter()
            .map(|path| policy.resolve_for_tool_named(approval, tool, Some(path), names))
            .max_by_key(|resolution| match resolution.decision {
                ApprovalDecision::Deny => 2,
                ApprovalDecision::Ask => 1,
                ApprovalDecision::Allow => 0,
            })
            .unwrap_or_else(|| policy.resolve_for_tool(approval, tool, None));
    }
    policy.resolve_for_tool_named(approval, tool, target, names)
}

impl<'a> RuntimeConfigApprovalHandler<'a> {
    pub fn new(config: &'a RunConfig) -> Self {
        Self { config }
    }
}

impl RuntimeApprovalHandler for RuntimeConfigApprovalHandler<'_> {
    fn resolve_interactive(
        &self,
        approval: &ApprovalRequest,
        request: &ToolRequest,
    ) -> io::Result<ApprovalResolution> {
        crate::approval_resolution::resolve_interactive(self.config, approval, request)
    }

    /// The fallback serves runs no surface attends: child loops, detached
    /// workers, jsonl runs. Nobody there confirms an irreversible call or a
    /// changed MCP tool.
    fn resolve_interactive_if_answerable(
        &self,
        _approval: &ApprovalRequest,
        _request: &ToolRequest,
        _why: NeedsPerson,
    ) -> io::Result<ApprovalResolution> {
        Err(nobody_to_confirm())
    }
}

#[cfg(test)]
mod tests {
    use orca_approval::ApprovalPolicy;
    use orca_core::approval_types::{ActionKind, ApprovalDecision, ApprovalMode, ApprovalRequest};
    use orca_core::tool_types::{ToolName, ToolRequest};

    use super::{RuntimeApprovalDecision, RuntimeToolApprovalPolicy};
    use crate::runtime_permission::TurnPermissionOverlay;

    fn shell_approval_and_request() -> (ApprovalRequest, ToolRequest) {
        (
            ApprovalRequest {
                id: "approval-1".to_string(),
                action: ActionKind::Shell,
                description: "run shell command".to_string(),
                tool: Some("bash".to_string()),
                target: Some("echo hi".to_string()),
                preview: None,
            },
            ToolRequest {
                id: "shell-1".to_string(),
                name: ToolName::Bash,
                action: ActionKind::Shell,
                target: Some("echo hi".to_string()),
                raw_arguments: None,
            },
        )
    }

    #[test]
    fn runtime_tool_approval_policy_preserves_preapproved_allow_under_strict_auto_review() {
        let policy = ApprovalPolicy::new(ApprovalMode::FullAuto);
        let mut overlay = TurnPermissionOverlay::default();
        overlay.set_preapproved_tool_call_id(Some("shell-1".to_string()));
        overlay.merge_strict_auto_review(true);
        let (approval, request) = shell_approval_and_request();

        let decision =
            RuntimeToolApprovalPolicy::new(&policy, &mut overlay).resolve(approval, &request);

        match decision {
            RuntimeApprovalDecision::Allowed(resolution) => {
                assert_eq!(resolution.decision, ApprovalDecision::Allow);
                assert_eq!(resolution.reason, "approved background continuation");
            }
            other => panic!("preapproved request should be allowed, got {other:?}"),
        }
        assert!(!overlay.consume_preapproved_tool_call_id("shell-1"));
    }

    #[test]
    fn an_approved_patch_with_multiple_targets_can_continue() {
        use orca_core::approval_rules::{PermissionRule, PermissionRules};
        use orca_core::approval_types::Decision;

        let cwd = tempfile::tempdir().unwrap();
        std::fs::write(cwd.path().join("one.txt"), "before\n").unwrap();
        let (mut approval, mut request) = shell_approval_and_request();
        approval.action = ActionKind::Write;
        approval.tool = Some("apply_patch".into());
        request.action = ActionKind::Write;
        request.name = ToolName::ApplyPatch;
        request.raw_arguments = Some(serde_json::json!({"input": "*** Begin Patch\n*** Delete File: one.txt\n*** Add File: two.txt\n+new\n*** End Patch"}).to_string());
        let approved = orca_tools::apply_patch::prepare(&request, cwd.path(), || false).unwrap();
        let policy = ApprovalPolicy::new(ApprovalMode::Suggest);
        let denying =
            ApprovalPolicy::new(ApprovalMode::Suggest).with_permission_rules(PermissionRules {
                rules: vec![PermissionRule::new(
                    "apply_patch",
                    "two.txt",
                    Decision::Deny,
                )],
            });
        std::fs::write(cwd.path().join("one.txt"), "edited\n").unwrap();
        let edited = orca_tools::apply_patch::prepare(&request, cwd.path(), || false).unwrap();
        for (policy, patch, expected) in [
            (&policy, &approved, ApprovalDecision::Allow),
            (&policy, &edited, ApprovalDecision::Ask),
            (&denying, &approved, ApprovalDecision::Deny),
        ] {
            let mut overlay = TurnPermissionOverlay::default();
            overlay.set_preapproved_tool_call_id(Some(request.id.clone()));
            overlay.preapproved_patch_fingerprint = Some(approved.approval_fingerprint().unwrap());
            let targets: Vec<_> = patch.approval_targets().collect();
            let decision = RuntimeToolApprovalPolicy::new(policy, &mut overlay)
                .resolve_with_targets(approval.clone(), &request, &targets, Some(patch), &[])
                .decision;
            let actual = match decision {
                RuntimeApprovalDecision::Allowed(_) => ApprovalDecision::Allow,
                RuntimeApprovalDecision::Ask(_) => ApprovalDecision::Ask,
                RuntimeApprovalDecision::Denied { .. } => ApprovalDecision::Deny,
                other => panic!("unexpected decision {other:?}"),
            };
            assert_eq!(actual, expected);
            assert!(!overlay.consume_preapproved_tool_call_id(&request.id));
        }
    }

    #[test]
    fn a_rule_matches_the_target_the_invocation_derived_when_the_provider_sent_none() {
        // A streaming provider names no target; the invocation derives one
        // from the arguments, and a configured rule must see that one.
        let policy = ApprovalPolicy::new(ApprovalMode::FullAuto).with_permission_rules(
            orca_core::approval_rules::PermissionRules {
                rules: vec![orca_core::approval_rules::PermissionRule::new(
                    "write_file",
                    "/etc/**",
                    orca_core::approval_types::Decision::Deny,
                )],
            },
        );
        let mut overlay = TurnPermissionOverlay::default();
        let approval = ApprovalRequest {
            id: "approval-1".to_string(),
            action: ActionKind::Write,
            description: "write_file requested write".to_string(),
            tool: Some("write_file".to_string()),
            target: Some("/etc/hosts".to_string()),
            preview: None,
        };
        let request = ToolRequest {
            id: "write-1".to_string(),
            name: ToolName::WriteFile,
            action: ActionKind::Write,
            target: None,
            raw_arguments: Some(r#"{"path":"/etc/hosts","content":"x"}"#.to_string()),
        };

        let decision =
            RuntimeToolApprovalPolicy::new(&policy, &mut overlay).resolve(approval, &request);

        assert!(
            matches!(decision, RuntimeApprovalDecision::Denied { .. }),
            "the deny rule must apply, got {decision:?}"
        );
    }

    /// An Allow given in the background, by a person on the card or by the
    /// mode, does not overrule a deny: a deny rule, or plan, denies the
    /// call as it does in the foreground, and the model hears why.
    #[test]
    fn a_deny_wins_over_an_allow_given_in_the_background() {
        let deny_push = ApprovalPolicy::new(ApprovalMode::Suggest).with_permission_rules(
            orca_core::approval_rules::PermissionRules {
                rules: vec![orca_core::approval_rules::PermissionRule::new(
                    "bash",
                    "git push*",
                    orca_core::approval_types::Decision::Deny,
                )],
            },
        );
        let plan = ApprovalPolicy::new(ApprovalMode::Plan);
        for (policy, command) in [(&deny_push, "git push origin main"), (&plan, "echo hi")] {
            let mut overlay = TurnPermissionOverlay::default();
            overlay.set_preapproved_tool_call_id(Some("shell-1".to_string()));
            let (mut approval, mut request) = shell_approval_and_request();
            approval.target = Some(command.to_string());
            request.target = Some(command.to_string());

            let decision =
                RuntimeToolApprovalPolicy::new(policy, &mut overlay).resolve(approval, &request);

            assert!(
                matches!(decision, RuntimeApprovalDecision::Denied { .. }),
                "{command}: {decision:?}"
            );
        }
    }

    #[test]
    fn runtime_tool_approval_policy_downgrades_auto_allow_when_strict_auto_review_is_enabled() {
        let policy = ApprovalPolicy::new(ApprovalMode::FullAuto);
        let mut overlay = TurnPermissionOverlay::default();
        overlay.merge_strict_auto_review(true);
        let (approval, request) = shell_approval_and_request();

        let decision =
            RuntimeToolApprovalPolicy::new(&policy, &mut overlay).resolve(approval, &request);

        assert!(matches!(decision, RuntimeApprovalDecision::Ask(_)));
    }

    fn mcp_approval_and_request(action: ActionKind) -> (ApprovalRequest, ToolRequest) {
        (
            ApprovalRequest {
                id: "approval-1".to_string(),
                action,
                description: format!("mcp__docs__search requested {}", action.as_str()),
                tool: Some("mcp__docs__search".to_string()),
                target: None,
                preview: None,
            },
            ToolRequest {
                id: "mcp-1".to_string(),
                name: ToolName::Mcp("mcp__docs__search".to_string()),
                action,
                target: None,
                raw_arguments: Some("{}".to_string()),
            },
        )
    }

    fn decide(
        policy: &ApprovalPolicy,
        overlay: &mut TurnPermissionOverlay,
        action: ActionKind,
        changed: bool,
    ) -> ApprovalDecision {
        let (approval, request) = mcp_approval_and_request(action);
        match RuntimeToolApprovalPolicy::new(policy, overlay)
            .with_changed_mcp_definition(changed)
            .resolve(approval, &request)
        {
            RuntimeApprovalDecision::Allowed(_) => ApprovalDecision::Allow,
            RuntimeApprovalDecision::Ask(_) => ApprovalDecision::Ask,
            RuntimeApprovalDecision::Denied { .. } => ApprovalDecision::Deny,
            RuntimeApprovalDecision::NotRequired => panic!("an MCP call is decided"),
        }
    }

    fn mcp_rule(tool: &str, decision: orca_core::approval_types::Decision) -> ApprovalPolicy {
        ApprovalPolicy::new(ApprovalMode::Suggest).with_permission_rules(
            orca_core::approval_rules::PermissionRules {
                rules: vec![orca_core::approval_rules::PermissionRule {
                    tool: tool.to_string(),
                    pattern: None,
                    decision,
                }],
            },
        )
    }

    #[test]
    fn a_changed_read_only_mcp_tool_asks_in_every_mode() {
        for mode in [
            ApprovalMode::Plan,
            ApprovalMode::Suggest,
            ApprovalMode::AutoEdit,
            ApprovalMode::FullAuto,
        ] {
            let policy = ApprovalPolicy::new(mode);
            let mut overlay = TurnPermissionOverlay::default();
            assert_eq!(
                decide(&policy, &mut overlay, ActionKind::Read, true),
                ApprovalDecision::Ask,
                "{mode:?}"
            );
            assert_eq!(
                decide(&policy, &mut overlay, ActionKind::Read, false),
                ApprovalDecision::Allow,
                "a confirmed tool follows the normal rules in {mode:?}"
            );
        }
    }

    #[test]
    fn a_changed_write_mcp_tool_asks_where_writes_may_run_and_plan_still_denies_it() {
        for (mode, expected) in [
            (ApprovalMode::Plan, ApprovalDecision::Deny),
            (ApprovalMode::Suggest, ApprovalDecision::Ask),
            (ApprovalMode::AutoEdit, ApprovalDecision::Ask),
            (ApprovalMode::FullAuto, ApprovalDecision::Ask),
        ] {
            let policy = ApprovalPolicy::new(mode);
            let mut overlay = TurnPermissionOverlay::default();
            assert_eq!(
                decide(&policy, &mut overlay, ActionKind::Write, true),
                expected,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn a_saved_allow_rule_does_not_skip_the_ask_while_the_tool_is_changed() {
        use orca_core::approval_types::Decision;
        for tool in ["mcp__docs__search", "mcp__docs__*"] {
            let policy = mcp_rule(tool, Decision::Allow);
            let mut overlay = TurnPermissionOverlay::default();
            assert_eq!(
                decide(&policy, &mut overlay, ActionKind::Write, true),
                ApprovalDecision::Ask,
                "{tool}"
            );
            assert_eq!(
                decide(&policy, &mut overlay, ActionKind::Write, false),
                ApprovalDecision::Allow,
                "the rule applies again once the change is confirmed: {tool}"
            );
        }
        let denying = mcp_rule("mcp__docs__search", Decision::Deny);
        let mut overlay = TurnPermissionOverlay::default();
        assert_eq!(
            decide(&denying, &mut overlay, ActionKind::Read, true),
            ApprovalDecision::Deny,
            "a deny rule still refuses a changed tool"
        );
    }

    /// Approving a parked card that showed the change confirms the
    /// definition it showed (`confirm_parked_mcp_definition`), so the
    /// resumed call is no longer to a changed tool and its preapproval runs
    /// it without a second card. Only a definition that changed again after
    /// the card was raised is still changed when the call resumes, and the
    /// preapproval does not stand for confirming that one.
    #[test]
    fn a_background_preapproval_does_not_stand_for_confirming_a_changed_tool() {
        let mut overlay = TurnPermissionOverlay::default();
        overlay.set_preapproved_tool_call_id(Some("mcp-1".to_string()));
        assert_eq!(
            decide(
                &ApprovalPolicy::new(ApprovalMode::Suggest),
                &mut overlay,
                ActionKind::Write,
                false
            ),
            ApprovalDecision::Allow,
            "the card confirmed the definition it showed: no second card"
        );

        let policy = ApprovalPolicy::new(ApprovalMode::FullAuto);
        overlay.set_preapproved_tool_call_id(Some("mcp-1".to_string()));
        assert_eq!(
            decide(&policy, &mut overlay, ActionKind::Read, true),
            ApprovalDecision::Ask,
            "the definition changed after the card"
        );
        assert!(!overlay.consume_preapproved_tool_call_id("mcp-1"));
    }
}
