//! Measures the production Goal verifier against a captured evidence request.
//! Each sample makes a billed DeepSeek request. Use an isolated Risso home.

use std::error::Error;
use std::io;

use orca_core::cancel::CancelToken;
use orca_core::config::ReasoningEffort;
use orca_core::goal_runtime::{
    BlockerSummary, EvidenceItem, GoalGap, GoalRequestedState, GoalUpdateIntent,
    GoalVerificationResult, IntentId,
};
use orca_core::model::FLASH_MODEL;
use orca_provider::ProviderConfig;
use orca_runtime::goal_verifier::{DeepSeekGoalVerifier, GoalVerificationRequest, GoalVerifier};
use serde::Deserialize;
use serde_json::json;

#[path = "support/goal_realapi.rs"]
mod goal_realapi;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapturedRequest {
    objective: String,
    requested_state: GoalRequestedState,
    reason: String,
    evidence: Vec<EvidenceItem>,
    blocker: Option<BlockerSummary>,
    viable_model_fixable_gaps: Vec<GoalGap>,
    last_model_response: Option<String>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let usage =
        || io::Error::other("Usage: goal_verifier_realapi <request.json> <positive sample count>");
    let path = args.next().ok_or_else(usage)?;
    let count = args
        .next()
        .and_then(|count| count.to_str()?.parse::<u32>().ok())
        .filter(|count| *count > 0)
        .ok_or_else(usage)?;
    if args.next().is_some() {
        return Err(usage().into());
    }
    let captured: CapturedRequest = serde_json::from_slice(&std::fs::read(path)?)?;
    let mut request = GoalVerificationRequest::new(
        captured.objective,
        GoalUpdateIntent {
            intent_id: IntentId::new(),
            requested_state: captured.requested_state,
            reason: captured.reason,
            evidence: captured.evidence,
            blocker: captured.blocker,
        },
    );
    request.viable_model_fixable_gaps = captured.viable_model_fixable_gaps;
    request.last_model_response = captured.last_model_response;
    let api_key = goal_realapi::load_api_key()
        .filter(|key| !key.is_empty())
        .ok_or_else(|| {
            io::Error::other("Supply credentials through the standard provider settings")
        })?;
    let verifier = DeepSeekGoalVerifier::new(
        ProviderConfig {
            api_key: Some(api_key),
            base_url: None,
            model: Some(FLASH_MODEL.into()),
            reasoning_effort: ReasoningEffort::Max,
            tools_override: None,
            mcp_registry: None,
            external_tools: Vec::new(),
            max_output_tokens: None,
        },
        CancelToken::new(),
    );
    for sample in 1..=count {
        let output = match verifier.verify(&request) {
            Ok(output) => output,
            Err(error) => {
                println!(
                    "{}",
                    json!({"sample": sample, "failure": error.failure(), "error": error.to_string(), "retried": false, "usage": null})
                );
                return Err(error.into());
            }
        };
        let verdict = output.failure.is_none().then_some(match output.result {
            GoalVerificationResult::Achieved { .. } => "achieved",
            GoalVerificationResult::NotAchieved { .. } => "not_achieved",
            GoalVerificationResult::Blocked { .. } => "blocked",
            GoalVerificationResult::Indeterminate { .. } => "indeterminate",
        });
        println!(
            "{}",
            json!({
                "sample": sample, "verdict": verdict, "failure": output.failure,
                "error": output.parse_error, "retried": output.provider_retried, "usage": output.usage,
            })
        );
    }
    Ok(())
}
