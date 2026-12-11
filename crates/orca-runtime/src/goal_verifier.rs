use std::fmt;

use orca_core::cancel::CancelToken;
use orca_core::config::ProviderKind;
use orca_core::conversation::Conversation;
use orca_core::goal_runtime::{
    BlockerKind, BlockerSummary, EvidenceItem, EvidenceKind, GoalGap, GoalRequestedState,
    GoalState, GoalUpdateIntent, GoalUsage, GoalVerificationResult,
};
use orca_core::provider_types::{ProviderResponse, ProviderStep};
use orca_platform::fs::{AtomicWritePolicy, atomic_write_private};
use orca_provider::ProviderConfig;
use serde::{Deserialize, Serialize};
use serde_json::json;

const MAX_EVIDENCE_ITEMS: usize = 32;
const MAX_EVIDENCE_SUMMARY_CHARS: usize = 2_000;
const MAX_VERIFIER_INPUT_CHARS: usize = 24_000;
const INVALID_VERDICT_MESSAGE: &str = "The goal verifier did not return a usable verdict. Review the goal and resume it to try again.";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GoalVerifierError {
    MissingEvidence,
    MissingBlocker,
    OversizedEvidence,
    ActiveWorkflow,
    MissingTerminalToolResult,
    InFlight,
    BudgetExhausted,
    InvalidBlocker(String),
    InvalidResponse(String),
    Indeterminate(String),
    CancelledBeforeRequest,
}

impl fmt::Display for GoalVerifierError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEvidence => formatter.write_str("terminal verification requires evidence"),
            Self::MissingBlocker => formatter.write_str("blocked verification requires a blocker"),
            Self::OversizedEvidence => {
                formatter.write_str("terminal verification evidence is too large")
            }
            Self::ActiveWorkflow => formatter
                .write_str("terminal verification is unavailable while a workflow is active"),
            Self::MissingTerminalToolResult => formatter
                .write_str("terminal verification requires a committed terminal tool result"),
            Self::InFlight => {
                formatter.write_str("terminal verification requires a closed outer turn")
            }
            Self::BudgetExhausted => formatter.write_str("goal token budget is exhausted"),
            Self::InvalidBlocker(message) => write!(formatter, "invalid blocker: {message}"),
            Self::InvalidResponse(message) => {
                write!(formatter, "invalid verifier response: {message}")
            }
            Self::CancelledBeforeRequest => {
                formatter.write_str("verifier cancelled before provider request")
            }
            Self::Indeterminate(message) => {
                write!(formatter, "terminal verification indeterminate: {message}")
            }
        }
    }
}

impl std::error::Error for GoalVerifierError {}

impl GoalVerifierError {
    pub fn failure(&self) -> GoalVerifierFailure {
        match self {
            Self::CancelledBeforeRequest => GoalVerifierFailure::CancelledBeforeRequest,
            _ => GoalVerifierFailure::Preflight,
        }
    }
}

#[derive(Clone)]
struct GoalVerificationContext {
    session_id: String,
    goal_id: String,
    outer_turn_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GoalVerificationRequest {
    pub objective: String,
    pub intent: GoalUpdateIntent,
    pub goal_state: GoalState,
    pub active_workflow: bool,
    pub terminal_tool_result: bool,
    pub outer_turn_in_flight: bool,
    pub budget_remaining: Option<i64>,
    pub viable_model_fixable_gaps: Vec<GoalGap>,
    pub last_model_response: Option<String>,
}

impl GoalVerificationRequest {
    pub fn new(objective: impl Into<String>, intent: GoalUpdateIntent) -> Self {
        Self {
            objective: objective.into(),
            intent,
            goal_state: GoalState::Active,
            active_workflow: false,
            terminal_tool_result: true,
            outer_turn_in_flight: false,
            budget_remaining: None,
            viable_model_fixable_gaps: Vec::new(),
            last_model_response: None,
        }
    }

    pub fn estimated_input_chars(&self) -> usize {
        self.objective.chars().count()
            + self
                .last_model_response
                .as_deref()
                .map(str::chars)
                .map(Iterator::count)
                .unwrap_or_default()
            + self
                .intent
                .evidence
                .iter()
                .map(|item| item.summary.chars().count())
                .sum::<usize>()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GoalVerifierOutput {
    pub result: GoalVerificationResult,
    pub usage: GoalUsage,
    pub failure: Option<GoalVerifierFailure>,
    pub provider_retried: bool,
    pub parse_error: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalVerifierFailure {
    Preflight,
    CancelledBeforeRequest,
    Cancelled,
    Provider,
    MissingReply,
    UnexpectedToolCall,
    InvalidReply,
}

pub trait GoalVerifier: Send + Sync {
    fn verify(
        &self,
        request: &GoalVerificationRequest,
    ) -> Result<GoalVerifierOutput, GoalVerifierError>;
}

pub fn deterministic_preflight(request: &GoalVerificationRequest) -> Result<(), GoalVerifierError> {
    if !matches!(request.goal_state, GoalState::Active) {
        return Err(GoalVerifierError::InvalidBlocker(
            "goal is not active".to_string(),
        ));
    }
    if request.active_workflow {
        return Err(GoalVerifierError::ActiveWorkflow);
    }
    if request.outer_turn_in_flight {
        return Err(GoalVerifierError::InFlight);
    }
    if !request.terminal_tool_result {
        return Err(GoalVerifierError::MissingTerminalToolResult);
    }
    if request
        .budget_remaining
        .is_some_and(|remaining| remaining <= 0)
    {
        return Err(GoalVerifierError::BudgetExhausted);
    }
    if request.intent.evidence.is_empty() {
        return Err(GoalVerifierError::MissingEvidence);
    }
    if request.intent.evidence.len() > MAX_EVIDENCE_ITEMS
        || request
            .intent
            .evidence
            .iter()
            .any(|evidence| evidence.summary.chars().count() > MAX_EVIDENCE_SUMMARY_CHARS)
        || request.estimated_input_chars() > MAX_VERIFIER_INPUT_CHARS
    {
        return Err(GoalVerifierError::OversizedEvidence);
    }
    if request.intent.requested_state == GoalRequestedState::Blocked
        && request.intent.blocker.is_none()
    {
        return Err(GoalVerifierError::MissingBlocker);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DeterministicGoalVerifier;

impl GoalVerifier for DeterministicGoalVerifier {
    fn verify(
        &self,
        request: &GoalVerificationRequest,
    ) -> Result<GoalVerifierOutput, GoalVerifierError> {
        deterministic_preflight(request)?;
        let result = match request.intent.requested_state {
            GoalRequestedState::Complete => GoalVerificationResult::Achieved {
                evidence: request.intent.evidence.clone(),
            },
            GoalRequestedState::Blocked => {
                if let Some(gap) = request.viable_model_fixable_gaps.first().cloned() {
                    GoalVerificationResult::NotAchieved { gaps: vec![gap] }
                } else {
                    let blocker = request
                        .intent
                        .blocker
                        .clone()
                        .ok_or(GoalVerifierError::MissingBlocker)?;
                    GoalVerificationResult::Blocked { blocker }
                }
            }
        };
        Ok(GoalVerifierOutput {
            result,
            usage: GoalUsage::default(),
            failure: None,
            provider_retried: false,
            parse_error: None,
        })
    }
}

#[derive(Clone)]
pub struct DeepSeekGoalVerifier {
    context: Option<GoalVerificationContext>,
    provider_config: ProviderConfig,
    cancel: CancelToken,
}

impl DeepSeekGoalVerifier {
    pub fn new(provider_config: ProviderConfig, cancel: CancelToken) -> Self {
        Self {
            context: None,
            provider_config,
            cancel,
        }
    }
    pub(crate) fn with_context(
        mut self,
        session_id: &str,
        goal_id: &str,
        outer_turn_id: &str,
    ) -> Self {
        self.context = Some(GoalVerificationContext {
            session_id: session_id.to_owned(),
            goal_id: goal_id.to_owned(),
            outer_turn_id: outer_turn_id.to_owned(),
        });
        self
    }
}

impl GoalVerifier for DeepSeekGoalVerifier {
    fn verify(
        &self,
        request: &GoalVerificationRequest,
    ) -> Result<GoalVerifierOutput, GoalVerifierError> {
        deterministic_preflight(request)?;
        if self.cancel.is_cancelled() {
            return Err(GoalVerifierError::CancelledBeforeRequest);
        }

        let mut conversation = Conversation::new();
        conversation.add_system(
            "You are a Goal terminal verifier. Return only one JSON object matching this closed schema: "
                .to_string()
                + "{\"outcome\":\"achieved\",\"evidence\":[{\"kind\":\"test|file|command|observation|external\",\"summary\":\"...\",\"target\":\"optional\"}]} or {\"outcome\":\"not_achieved\",\"gaps\":[{\"summary\":\"...\",\"fingerprint\":\"...\",\"model_fixable\":true}]} or {\"outcome\":\"blocked\",\"blocker\":{\"kind\":\"user_decision|missing_authority|external_state|environment_contradiction|unverifiable_requirement\",\"summary\":\"...\",\"fingerprint\":\"...\",\"evidence\":[]}} or {\"outcome\":\"indeterminate\",\"message\":\"...\"}. You have no tools and cannot run commands or read files. Judge only from the JSON you are given, and reply with the JSON object and nothing else."
        );
        conversation.add_user(
            serde_json::to_string(&json!({
                "objective": request.objective,
                "requested_state": request.intent.requested_state,
                "reason": request.intent.reason,
                "evidence": request.intent.evidence,
                "blocker": request.intent.blocker,
                "viable_model_fixable_gaps": request.viable_model_fixable_gaps,
                "last_model_response": request.last_model_response,
            }))
            .map_err(|error| GoalVerifierError::InvalidResponse(error.to_string()))?,
        );

        let mut provider_config = self.provider_config.clone();
        provider_config.tools_override = Some(Vec::new());
        let mut provider_retried = false;
        let response = orca_provider::call_streaming(
            ProviderKind::DeepSeek,
            &conversation,
            &provider_config,
            &self.cancel,
            &mut |step| provider_retried |= matches!(step, ProviderStep::Retry(None)),
        );
        Ok(classify_reply(
            response,
            self.cancel.is_cancelled(),
            provider_retried,
            self.context.as_ref(),
        ))
    }
}

fn classify_reply(
    response: ProviderResponse,
    cancelled: bool,
    provider_retried: bool,
    context: Option<&GoalVerificationContext>,
) -> GoalVerifierOutput {
    let usage = response
        .usage
        .map_or_else(GoalUsage::default, |usage| GoalUsage {
            cache_tokens: i64::try_from(usage.cache_tokens).unwrap_or(i64::MAX),
            verifier_tokens: i64::try_from(usage.input_tokens.saturating_add(usage.output_tokens))
                .unwrap_or(i64::MAX),
            ..GoalUsage::default()
        });
    let content = response.assistant_content.as_deref().unwrap_or_default();
    let result = if cancelled {
        Err((
            GoalVerifierFailure::Cancelled,
            "The goal verification was cancelled. Resume the goal to try again.".to_string(),
            None,
        ))
    } else if let Some(error) = response.error() {
        let detail = bounded_diagnostic(&error.message);
        Err((
            GoalVerifierFailure::Provider,
            format!(
                "The goal verifier's provider request failed. {}. Check your connection and provider settings, then resume the goal.",
                detail.trim_end_matches('.')
            ),
            None,
        ))
    } else if !response.tool_calls.is_empty()
        || response
            .steps
            .iter()
            .any(|step| matches!(step, ProviderStep::ToolCall(_)))
    {
        Err((
            GoalVerifierFailure::UnexpectedToolCall,
            INVALID_VERDICT_MESSAGE.to_string(),
            None,
        ))
    } else if content.trim().is_empty() {
        Err((
            GoalVerifierFailure::MissingReply,
            INVALID_VERDICT_MESSAGE.to_string(),
            None,
        ))
    } else {
        parse_deepseek_verifier_response(content).map_err(|error| {
            (
                GoalVerifierFailure::InvalidReply,
                INVALID_VERDICT_MESSAGE.to_string(),
                Some(error),
            )
        })
    };
    let (result, failure, parse_error) = match result {
        Ok(result) => (result, None, None),
        Err((failure, message, error)) => {
            if matches!(
                failure,
                GoalVerifierFailure::InvalidReply
                    | GoalVerifierFailure::MissingReply
                    | GoalVerifierFailure::UnexpectedToolCall
            ) {
                save_rejected_reply(context, failure, error.as_ref(), content, &usage);
            }
            (
                GoalVerificationResult::Indeterminate { message },
                Some(failure),
                error.as_ref().map(sampler_parse_error),
            )
        }
    };
    GoalVerifierOutput {
        result,
        usage,
        failure,
        provider_retried,
        parse_error,
    }
}

// A reply can repeat private goal evidence, commands or paths. Keep one bounded
// diagnostic under the product home with the same owner-only policy as auth.json.
fn save_rejected_reply(
    context: Option<&GoalVerificationContext>,
    failure: GoalVerifierFailure,
    error: Option<&serde_json::Error>,
    reply: &str,
    usage: &GoalUsage,
) {
    let Some(home) = orca_core::home::orca_home() else {
        return;
    };
    let diagnostic = json!({
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "failure": failure,
        "session_id": context.map(|context| &context.session_id),
        "goal_id": context.map(|context| &context.goal_id),
        "outer_turn_id": context.map(|context| &context.outer_turn_id),
        "error": error.map(|error| bounded_diagnostic(&error.to_string())),
        "reply": bounded_diagnostic(reply),
        "usage": usage,
    });
    if let Err(error) = atomic_write_private(
        &home.join("goal-verifier-rejected-reply.json"),
        diagnostic.to_string().as_bytes(),
        AtomicWritePolicy::NoFollow,
    ) {
        tracing::warn!(%error, "could not save the rejected Goal verifier reply");
    }
}

fn sampler_parse_error(error: &serde_json::Error) -> String {
    let detail = error.to_string();
    if !error.is_data() {
        return detail;
    }
    // Serde's data errors can quote model-supplied values or keys. The sampler
    // needs the class and location only. The private file has the full detail.
    let reason = if detail.starts_with("unknown field ") {
        "unknown field"
    } else {
        "verdict schema mismatch"
    };
    format!(
        "{reason} at line {} column {}",
        error.line(),
        error.column()
    )
}

fn bounded_diagnostic(text: &str) -> String {
    orca_core::redaction::redact_sensitive_text(text)
        .chars()
        .take(512)
        .collect()
}

#[derive(Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
enum DeepSeekVerifierResponse {
    Achieved { evidence: Vec<VerifierEvidence> },
    NotAchieved { gaps: Vec<VerifierGap> },
    Blocked { blocker: VerifierBlocker },
    Indeterminate { message: String },
}

// Keep the model's wire schema closed without changing what older runtime
// records and tool inputs can deserialize.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifierEvidence {
    kind: EvidenceKind,
    summary: String,
    target: Option<String>,
}

impl From<VerifierEvidence> for EvidenceItem {
    fn from(
        VerifierEvidence {
            kind,
            summary,
            target,
        }: VerifierEvidence,
    ) -> Self {
        Self {
            kind,
            summary,
            target,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifierGap {
    summary: String,
    fingerprint: String,
    model_fixable: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifierBlocker {
    question: Option<String>,
    kind: BlockerKind,
    summary: String,
    fingerprint: String,
    #[serde(default)]
    evidence: Vec<VerifierEvidence>,
}

fn parse_deepseek_verifier_response(
    content: &str,
) -> Result<GoalVerificationResult, serde_json::Error> {
    let response: DeepSeekVerifierResponse = serde_json::from_str(content)?;
    Ok(match response {
        DeepSeekVerifierResponse::Achieved { evidence } => GoalVerificationResult::Achieved {
            evidence: evidence.into_iter().map(Into::into).collect(),
        },
        DeepSeekVerifierResponse::NotAchieved { gaps } => GoalVerificationResult::NotAchieved {
            gaps: gaps
                .into_iter()
                .map(|gap| GoalGap {
                    summary: gap.summary,
                    fingerprint: gap.fingerprint,
                    model_fixable: gap.model_fixable,
                })
                .collect(),
        },
        DeepSeekVerifierResponse::Blocked { blocker } => GoalVerificationResult::Blocked {
            blocker: BlockerSummary {
                question: blocker.question,
                kind: blocker.kind,
                summary: blocker.summary,
                fingerprint: blocker.fingerprint,
                evidence: blocker.evidence.into_iter().map(Into::into).collect(),
            },
        },
        DeepSeekVerifierResponse::Indeterminate { message } => {
            GoalVerificationResult::Indeterminate { message }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use orca_core::goal_runtime::{
        BlockerKind, BlockerSummary, EvidenceItem, GoalRequestedState, IntentId,
    };

    fn complete_request() -> GoalVerificationRequest {
        GoalVerificationRequest::new(
            "ship it",
            GoalUpdateIntent {
                intent_id: IntentId::new(),
                requested_state: GoalRequestedState::Complete,
                reason: "done".to_string(),
                evidence: vec![EvidenceItem::observation("tests passed")],
                blocker: None,
            },
        )
    }

    pub(super) fn blocked_request() -> GoalVerificationRequest {
        GoalVerificationRequest::new(
            "ship it",
            GoalUpdateIntent {
                intent_id: IntentId::new(),
                requested_state: GoalRequestedState::Blocked,
                reason: "waiting for authority".to_string(),
                evidence: vec![EvidenceItem::observation("permission denied")],
                blocker: Some(BlockerSummary {
                    question: None,
                    kind: BlockerKind::MissingAuthority,
                    summary: "user must grant permission".to_string(),
                    fingerprint: "authority:write".to_string(),
                    evidence: Vec::new(),
                }),
            },
        )
    }

    #[test]
    fn deterministic_verifier_requires_evidence_before_achieved() {
        let verifier = DeterministicGoalVerifier;
        let mut request = complete_request();
        request.intent.evidence.clear();
        assert_eq!(
            verifier.verify(&request).unwrap_err(),
            GoalVerifierError::MissingEvidence
        );
    }

    #[test]
    fn deterministic_verifier_preserves_typed_terminal_result() {
        let output = DeterministicGoalVerifier
            .verify(&complete_request())
            .unwrap();
        assert!(matches!(
            output.result,
            GoalVerificationResult::Achieved { .. }
        ));
    }

    #[test]
    fn active_workflow_is_rejected_before_verification() {
        let verifier = DeterministicGoalVerifier;
        let mut request = complete_request();
        request.active_workflow = true;
        assert_eq!(
            verifier.verify(&request).unwrap_err(),
            GoalVerifierError::ActiveWorkflow
        );
    }

    #[test]
    fn false_blocked_claim_becomes_model_fixable_gap() {
        let verifier = DeterministicGoalVerifier;
        let mut request = blocked_request();
        request.viable_model_fixable_gaps = vec![GoalGap {
            summary: "try the next roadmap slice".to_string(),
            fingerprint: "roadmap:next-slice".to_string(),
            model_fixable: true,
        }];
        assert!(matches!(
            verifier.verify(&request).unwrap().result,
            GoalVerificationResult::NotAchieved { .. }
        ));
    }

    #[test]
    fn verifier_budget_boundary_rejects_before_provider_request() {
        let verifier = DeterministicGoalVerifier;
        let mut request = complete_request();
        request.budget_remaining = Some(0);
        assert_eq!(
            verifier.verify(&request).unwrap_err(),
            GoalVerifierError::BudgetExhausted
        );
    }

    #[test]
    fn deepseek_response_parser_accepts_only_closed_typed_records() {
        let parsed = parse_deepseek_verifier_response(
            r#"{"outcome":"not_achieved","gaps":[{"summary":"next","fingerprint":"gap:next","model_fixable":true}]}"#,
        )
        .unwrap();
        assert!(matches!(parsed, GoalVerificationResult::NotAchieved { .. }));
        assert!(parse_deepseek_verifier_response(
            r#"{"outcome":"blocked","blocker":{"kind":"external_state","summary":"x","fingerprint":"x","evidence":[]},"extra":true}"#,
        )
        .is_err());
    }

    #[test]
    fn deepseek_response_parser_rejects_extra_nested_fields() {
        for content in [
            r#"{"outcome":"achieved","evidence":[{"kind":"observation","summary":"done","extra":true}]}"#,
            r#"{"outcome":"not_achieved","gaps":[{"summary":"missing","fingerprint":"missing","model_fixable":true,"extra":true}]}"#,
            r#"{"outcome":"blocked","blocker":{"kind":"external_state","summary":"x","fingerprint":"x","extra":true}}"#,
            r#"{"outcome":"blocked","blocker":{"kind":"external_state","summary":"x","fingerprint":"x","evidence":[{"kind":"observation","summary":"x","extra":true}]}}"#,
        ] {
            assert!(
                parse_deepseek_verifier_response(content).is_err(),
                "verifier accepted extra nested fields: {content}"
            );
        }
    }

    #[test]
    fn provider_failure_message_keeps_the_provider_reason() {
        let output = classify_reply(
            ProviderResponse {
                steps: vec![ProviderStep::Error(
                    orca_core::provider_types::ProviderError::other(
                        "DeepSeek reports an insufficient account balance",
                    ),
                )],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: Vec::new(),
                usage: None,
            },
            false,
            false,
            None,
        );

        let GoalVerificationResult::Indeterminate { message } = output.result else {
            panic!("a provider failure must remain indeterminate");
        };
        assert!(message.starts_with("The goal verifier's provider request failed"));
        assert!(message.contains("insufficient account balance"));
        assert!(message.contains("Check your connection and provider settings"));
    }

    #[test]
    fn provider_failure_detail_is_bounded_without_losing_the_recovery_hint() {
        let output = classify_reply(
            ProviderResponse {
                steps: vec![ProviderStep::Error(
                    orca_core::provider_types::ProviderError::other(format!(
                        "DeepSeek rejected the API key (HTTP 401). {} END",
                        "界".repeat(600)
                    )),
                )],
                assistant_content: None,
                assistant_reasoning: None,
                tool_calls: Vec::new(),
                usage: None,
            },
            false,
            false,
            None,
        );
        let GoalVerificationResult::Indeterminate { message } = output.result else {
            panic!("provider failure must pause verification");
        };
        assert!(message.contains("HTTP 401"));
        assert!(!message.contains("END"));
        assert!(message.ends_with("then resume the goal."));
        assert!(message.chars().count() < 700);
        assert_eq!(output.failure, Some(GoalVerifierFailure::Provider));
    }
}

#[cfg(test)]
pub(crate) mod http_tests;
