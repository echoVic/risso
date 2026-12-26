use orca_core::provider_types::{ProviderResponse, ProviderStep};
use orca_core::thread_identity::TurnId;

use crate::model_response::RuntimeModelResponse;
use crate::tasks::TaskRegistry;

/// A reply stays with its prompt across its own tool rounds and context fragments.
#[doc(hidden)]
pub fn reply_is_separated<'a>(
    prompt_found: bool,
    own_turn: &TurnId,
    reply_turn: &TurnId,
    after_prompt: impl IntoIterator<Item = (Option<&'a TurnId>, bool)>,
) -> bool {
    !prompt_found
        || after_prompt.into_iter().any(|(turn, context_fragment)| {
            !context_fragment && turn != Some(own_turn) && turn != Some(reply_turn)
        })
}

/// Turn ownership and context for a transcript item on the typed surface.
#[doc(hidden)]
pub fn reply_context_item(item: &crate::surface::SurfaceItem) -> (Option<&TurnId>, bool) {
    use crate::surface::{SurfaceItem, SurfaceItemOrigin};
    match item {
        SurfaceItem::UserMessage { turn_id, .. }
        | SurfaceItem::AssistantMessage { turn_id, .. }
        | SurfaceItem::AssistantReasoning { turn_id, .. }
        | SurfaceItem::AssistantPlan { turn_id, .. }
        | SurfaceItem::ToolResultMessage { turn_id, .. } => (Some(turn_id), false),
        SurfaceItem::SystemMessage { origin, .. } => {
            (None, *origin == SurfaceItemOrigin::RuntimeContext)
        }
    }
}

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
/// the runtime refused to record a call waiting for approval: for tests of
/// what a turn does then. Keyed by session, so tests that run side by side
/// do not meet each other's refusals; with how, and how many more times if
/// not for good.
#[cfg(any(test, feature = "test-utils"))]
static PARKING_REFUSED: std::sync::Mutex<
    std::collections::BTreeMap<String, (ParkingRefusalForTest, Option<usize>)>,
> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// How a test makes the runtime refuse to park a call.
#[cfg(any(test, feature = "test-utils"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParkingRefusalForTest {
    /// No permit allows the batch, as a rule that never changes its mind.
    Unauthorized,
    /// The batch is larger than any batch may be.
    Oversized,
    /// The surface takes the batch for an invalid one.
    Invalid,
    /// The thread's owner is lost for a moment.
    OwnerLost,
}

/// From now on, the runtime refuses to park any call of the session
/// `session_id`, as a rule that never changes its mind would.
#[cfg(any(test, feature = "test-utils"))]
pub fn refuse_parking_for_test(session_id: &str) {
    refuse_parking_as_for_test(session_id, ParkingRefusalForTest::Unauthorized, None);
}

/// The runtime refuses to park the calls of the session `session_id` as
/// `refusal` says, `times` more times, or for good.
#[cfg(any(test, feature = "test-utils"))]
pub fn refuse_parking_as_for_test(
    session_id: &str,
    refusal: ParkingRefusalForTest,
    times: Option<usize>,
) {
    PARKING_REFUSED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id.to_string(), (refusal, times));
}

/// The refusal a test asked for, if any, to park a call of the session
/// `session_id` ([`refuse_parking_for_test`]).
pub(crate) fn parking_refused_for_test(
    session_id: &str,
) -> Option<crate::runtime_surface::SurfaceCommitError> {
    #[cfg(any(test, feature = "test-utils"))]
    {
        use crate::runtime_surface::SurfaceCommitError;

        let mut refused = PARKING_REFUSED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (refusal, times) = refused.get_mut(session_id)?;
        let refusal = *refusal;
        match times {
            Some(0) => return None,
            Some(times) => *times -= 1,
            None => {}
        }
        Some(match refusal {
            ParkingRefusalForTest::Unauthorized => SurfaceCommitError::StalePublisherPermit,
            ParkingRefusalForTest::Oversized => SurfaceCommitError::OversizedBatch,
            ParkingRefusalForTest::Invalid => {
                SurfaceCommitError::InvalidBatch(crate::runtime_surface::SurfaceReducerError {
                    code: crate::runtime_surface::SurfaceReducerErrorCode::IllegalTransition,
                    location: crate::runtime_surface::SurfaceReducerErrorLocation::Batch {
                        commit_id: crate::runtime_surface::SurfaceCommitId::try_from_bytes(
                            *uuid::Uuid::now_v7().as_bytes(),
                        )
                        .expect("generated UUID is v7"),
                    },
                    message: crate::runtime_surface::DisplayText::new("refused by a test"),
                })
            }
            ParkingRefusalForTest::OwnerLost => SurfaceCommitError::StaleOwnerEpoch,
        })
    }
    #[cfg(not(any(test, feature = "test-utils")))]
    {
        let _ = session_id;
        None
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
