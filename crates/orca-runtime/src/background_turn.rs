use orca_core::provider_types::{ProviderResponse, ProviderStep};
use orca_core::thread_identity::TurnId;

use crate::model_response::RuntimeModelResponse;
use crate::tasks::TaskRegistry;

#[derive(Clone, Debug)]
pub struct ApprovedBackgroundTurnContinuation {
    pub response: RuntimeModelResponse,
    pub preapproved_tool_call_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RuntimeTurnContinuation {
    pub response: RuntimeModelResponse,
    pub preapproved_tool_call_id: Option<String>,
    /// The kind of call the preapproved call was committed as, when it is
    /// known: the Allow stands only while the call is still that kind.
    pub preapproved_kind: Option<crate::surface::SurfaceToolAction>,
}

impl ApprovedBackgroundTurnContinuation {
    pub fn into_runtime_turn_continuation(self) -> RuntimeTurnContinuation {
        RuntimeTurnContinuation {
            response: self.response,
            preapproved_tool_call_id: self.preapproved_tool_call_id,
            preapproved_kind: None,
        }
    }
}

impl RuntimeTurnContinuation {
    pub fn from_response(response: ProviderResponse, turn_id: TurnId) -> Self {
        Self {
            response: RuntimeModelResponse::new(response, turn_id),
            preapproved_tool_call_id: None,
            preapproved_kind: None,
        }
    }

    pub fn preapproved_tool_call_id(&self) -> Option<&str> {
        self.preapproved_tool_call_id.as_deref()
    }
}

pub fn take_approved_background_turn_continuation(
    task_registry: &TaskRegistry,
    task_id: &str,
) -> Result<Option<ApprovedBackgroundTurnContinuation>, String> {
    let Some(response) = task_registry.take_approved_pending_provider_response(task_id)? else {
        return Ok(None);
    };
    let preapproved_tool_call_id = provider_response_first_tool_call_id(&response.response);
    Ok(Some(ApprovedBackgroundTurnContinuation {
        response,
        preapproved_tool_call_id,
    }))
}

fn provider_response_first_tool_call_id(response: &ProviderResponse) -> Option<String> {
    response
        .steps
        .iter()
        .find_map(|step| match step {
            ProviderStep::ToolCall(request) => Some(request.id.clone()),
            _ => None,
        })
        .or_else(|| {
            response
                .tool_calls
                .first()
                .map(|tool_call| tool_call.id.clone())
        })
}

/// Sessions whose turns in the background cannot park their calls, as if
/// the runtime refused, every time, to record a call waiting for approval:
/// for tests of what a turn does then. Keyed by session, so tests that run
/// side by side do not meet each other's refusals.
#[cfg(any(test, feature = "test-utils"))]
static PARKING_REFUSED: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// From now on, the runtime refuses to park any call of the session
/// `session_id`, as a rule that never changes its mind would.
#[cfg(any(test, feature = "test-utils"))]
pub fn refuse_parking_for_test(session_id: &str) {
    PARKING_REFUSED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id.to_string());
}

/// Whether a test made the runtime refuse to park the calls of the session
/// `session_id` ([`refuse_parking_for_test`]).
pub(crate) fn parking_refused_for_test(session_id: &str) -> bool {
    #[cfg(any(test, feature = "test-utils"))]
    {
        PARKING_REFUSED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(session_id)
    }
    #[cfg(not(any(test, feature = "test-utils")))]
    {
        let _ = session_id;
        false
    }
}

#[cfg(test)]
mod tests {
    use orca_core::approval_types::ActionKind;
    use orca_core::provider_types::{ProviderResponse, ProviderStep};
    use orca_core::thread_identity::TurnId;
    use orca_core::tool_types::{ToolName, ToolRequest};

    use super::ApprovedBackgroundTurnContinuation;
    use crate::model_response::RuntimeModelResponse;

    #[test]
    fn approved_background_continuation_converts_to_runtime_turn_continuation() {
        let response = ProviderResponse {
            steps: vec![ProviderStep::ToolCall(ToolRequest {
                id: "shell-1".to_string(),
                name: ToolName::Bash,
                action: ActionKind::Shell,
                target: Some("echo hi".to_string()),
                raw_arguments: None,
            })],
            assistant_content: None,
            assistant_reasoning: None,
            tool_calls: Vec::new(),
            usage: None,
        };

        let continuation = ApprovedBackgroundTurnContinuation {
            response: RuntimeModelResponse::new(response, TurnId::new()),
            preapproved_tool_call_id: Some("shell-1".to_string()),
        }
        .into_runtime_turn_continuation();

        assert_eq!(continuation.preapproved_tool_call_id(), Some("shell-1"));
    }
}
