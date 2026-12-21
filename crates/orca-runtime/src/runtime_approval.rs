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

    /// Asks the person to confirm a call to an MCP tool whose definition
    /// changed since they last approved it. Where nobody can be asked, a
    /// handler answers with [`crate::child_refusal::RefusedWithoutAsking`]
    /// rather than failing or parking the run: the call is refused, and the
    /// run goes on without it.
    fn resolve_changed_mcp_definition(
        &self,
        approval: &ApprovalRequest,
        request: &ToolRequest,
    ) -> io::Result<ApprovalResolution> {
        self.resolve_interactive(approval, request)
    }
}

pub struct RuntimeConfigApprovalHandler<'a> {
    config: &'a RunConfig,
}

pub(crate) struct RuntimeToolApprovalPolicy<'a> {
    policy: &'a ApprovalPolicy,
    permission_overlay: &'a mut TurnPermissionOverlay,
    changed_mcp_definition: bool,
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
        }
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
        self.resolve_with_targets(approval, request, &[], None)
    }

    pub(crate) fn resolve_with_targets(
        &mut self,
        approval: ApprovalRequest,
        request: &ToolRequest,
        targets: &[&str],
        prepared_patch: Option<&orca_tools::apply_patch::PreparedPatch>,
    ) -> RuntimeApprovalDecision {
        let preapproved = self
            .permission_overlay
            .consume_preapproved_tool_call_id(&request.id);
        if self.changed_mcp_definition {
            let tool = approval
                .tool
                .clone()
                .unwrap_or_else(|| request.name.as_str().to_string());
            let target = approval.target.clone().or_else(|| request.target.clone());
            let decision =
                resolve_for_request(self.policy, &approval, targets, &tool, target.as_deref());
            if decision.decision == ApprovalDecision::Deny {
                let result = ToolResult::denied(request, decision.reason.clone());
                return RuntimeApprovalDecision::Denied {
                    resolution: decision,
                    result,
                };
            }
            return RuntimeApprovalDecision::Ask(approval);
        }
        if preapproved && targets.is_empty() {
            return RuntimeApprovalDecision::Allowed(ApprovalResolution {
                id: approval.id,
                decision: ApprovalDecision::Allow,
                reason: "approved background continuation".to_string(),
            });
        }

        // Rules match what the invocation resolved: the approval carries the
        // normalized tool and the target derived from its arguments, which a
        // streaming provider's raw request lacks.
        let tool = approval
            .tool
            .clone()
            .unwrap_or_else(|| request.name.as_str().to_string());
        let target = approval.target.clone().or_else(|| request.target.clone());
        let decision =
            resolve_for_request(self.policy, &approval, targets, &tool, target.as_deref());
        if preapproved && decision.decision != ApprovalDecision::Deny {
            let approved = self.permission_overlay.preapproved_patch_fingerprint.take();
            if approved.is_some()
                && approved == prepared_patch.and_then(|patch| patch.approval_fingerprint())
            {
                return RuntimeApprovalDecision::Allowed(ApprovalResolution {
                    id: approval.id,
                    decision: ApprovalDecision::Allow,
                    reason: "approved background continuation".to_string(),
                });
            }
            return RuntimeApprovalDecision::Ask(approval);
        }
        if self.permission_overlay.strict_auto_review()
            && decision.decision == ApprovalDecision::Allow
        {
            return RuntimeApprovalDecision::Ask(approval);
        }

        match decision.decision {
            ApprovalDecision::Allow => RuntimeApprovalDecision::Allowed(decision),
            ApprovalDecision::Ask => RuntimeApprovalDecision::Ask(approval),
            ApprovalDecision::Deny => {
                let result = ToolResult::denied(request, decision.reason.clone());
                RuntimeApprovalDecision::Denied {
                    resolution: decision,
                    result,
                }
            }
        }
    }
}

pub(crate) fn resolve_for_request(
    policy: &ApprovalPolicy,
    approval: &ApprovalRequest,
    targets: &[&str],
    tool: &str,
    target: Option<&str>,
) -> ApprovalResolution {
    if !targets.is_empty() {
        return targets
            .iter()
            .map(|path| policy.resolve_for_tool(approval, tool, Some(path)))
            .max_by_key(|resolution| match resolution.decision {
                ApprovalDecision::Deny => 2,
                ApprovalDecision::Ask => 1,
                ApprovalDecision::Allow => 0,
            })
            .unwrap_or_else(|| policy.resolve_for_tool(approval, tool, None));
    }
    policy.resolve_for_tool(approval, tool, target)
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

    fn resolve_changed_mcp_definition(
        &self,
        approval: &ApprovalRequest,
        request: &ToolRequest,
    ) -> io::Result<ApprovalResolution> {
        if self.config.output_format == orca_core::config::OutputFormat::Jsonl {
            return crate::child_refusal::RefusingApprovalHandler
                .resolve_interactive(approval, request);
        }
        crate::approval_resolution::resolve_changed_mcp_definition(approval, request)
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
                .resolve_with_targets(approval.clone(), &request, &targets, Some(patch));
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
