use std::time::Duration;

use orca_core::provider_types::{ProviderError, ProviderErrorKind};
use orca_provider::http_client::{RetryBudget, jitter_multiplier};

const DEFAULT_MAX_ATTEMPTS: u32 = 5;
const STREAM_CLOSED_MAX_ATTEMPTS: u32 = 2;
/// An empty reply is asked about once more, so two attempts in all.
const EMPTY_REPLY_MAX_ATTEMPTS: u32 = 2;
const DEFAULT_INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const DEFAULT_MAX_BACKOFF: Duration = Duration::from_secs(8);
const DEFAULT_JITTER_FACTOR: f64 = 0.1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProviderRetryDecision {
    RetryAfter(Duration),
    Stop,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ProviderRetryPolicy {
    max_attempts: u32,
    initial_backoff: Duration,
    max_backoff: Duration,
    jitter_factor: f64,
    /// Whether the runtime asks again after an empty reply. For a turn it does
    /// not: the provider has asked once more by itself, and a second empty
    /// reply ends the turn. The provider never asks again for the bounded
    /// request of the read-only final report, so the policy of that report
    /// sets this.
    retries_empty_reply: bool,
}

impl Default for ProviderRetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            initial_backoff: DEFAULT_INITIAL_BACKOFF,
            max_backoff: DEFAULT_MAX_BACKOFF,
            jitter_factor: DEFAULT_JITTER_FACTOR,
            retries_empty_reply: false,
        }
    }
}

impl ProviderRetryPolicy {
    /// The policy of the read-only final report. The provider asks again after
    /// an empty reply only for a turn, never for the bounded request that
    /// carries this report, so here the runtime asks once more: two sends in
    /// all, as for a turn.
    pub(crate) fn for_final_report() -> Self {
        Self {
            retries_empty_reply: true,
            ..Self::default()
        }
    }

    pub(crate) fn max_attempts(&self, kind: ProviderErrorKind) -> u32 {
        match kind {
            ProviderErrorKind::StreamClosed => STREAM_CLOSED_MAX_ATTEMPTS,
            ProviderErrorKind::EmptyResponse => EMPTY_REPLY_MAX_ATTEMPTS,
            _ => self.max_attempts,
        }
    }

    fn retries(&self, error: &ProviderError) -> bool {
        error.is_retryable()
            || (self.retries_empty_reply && error.kind == ProviderErrorKind::EmptyResponse)
    }

    pub(crate) fn decide(
        &self,
        error: &ProviderError,
        completed_attempts: u32,
    ) -> ProviderRetryDecision {
        let max_attempts = self.max_attempts(error.kind);
        if !self.retries(error) || completed_attempts >= max_attempts {
            return ProviderRetryDecision::Stop;
        }
        ProviderRetryDecision::RetryAfter(self.backoff(completed_attempts - 1))
    }

    pub(crate) fn decide_with_budget(
        &self,
        error: &ProviderError,
        completed_attempts: u32,
        budget: &RetryBudget,
    ) -> ProviderRetryDecision {
        if !budget.can_retry() {
            return ProviderRetryDecision::Stop;
        }
        self.decide(error, completed_attempts)
    }

    fn backoff(&self, retry_index: u32) -> Duration {
        let multiplier = 2_f64.powi(retry_index.min(30) as i32);
        let base = self.initial_backoff.as_secs_f64() * multiplier;
        let capped = base.min(self.max_backoff.as_secs_f64());
        // The HTTP client's jitter, so both retry layers spread waits alike.
        Duration::from_secs_f64((capped * jitter_multiplier(self.jitter_factor)).max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::{ProviderRetryDecision, ProviderRetryPolicy};
    use orca_core::provider_types::{ProviderError, ProviderErrorKind};

    #[test]
    fn transient_errors_retry_until_attempt_budget_is_exhausted_bits_spec_ut() {
        let policy = ProviderRetryPolicy::default();
        for kind in [
            ProviderErrorKind::Transport,
            ProviderErrorKind::Timeout,
            ProviderErrorKind::Server,
            ProviderErrorKind::RateLimit,
        ] {
            let error = ProviderError::new(kind, "transient");
            assert!(matches!(
                policy.decide(&error, 1),
                ProviderRetryDecision::RetryAfter(_)
            ));
            assert_eq!(policy.decide(&error, 5), ProviderRetryDecision::Stop);
        }
    }

    #[test]
    fn permanent_or_unsafe_errors_do_not_retry_bits_spec_ut() {
        let policy = ProviderRetryPolicy::default();
        for kind in [
            ProviderErrorKind::MalformedResponse,
            ProviderErrorKind::ContextExceeded,
            ProviderErrorKind::Cancelled,
            ProviderErrorKind::Other,
        ] {
            assert_eq!(
                policy.decide(&ProviderError::new(kind, "terminal"), 1),
                ProviderRetryDecision::Stop
            );
        }
    }

    #[test]
    fn an_empty_reply_is_not_retried_after_the_providers_own_re_ask() {
        // For a turn, the provider asks once more with a recovery instruction
        // before it reports an empty reply; retrying that error as well would
        // send up to five billed requests for one answer. The bounded final
        // report, which the provider never asks again, has its own policy.
        let policy = ProviderRetryPolicy::default();
        let error = ProviderError::new(ProviderErrorKind::EmptyResponse, "empty");

        assert!(!error.is_retryable());
        assert_eq!(policy.decide(&error, 1), ProviderRetryDecision::Stop);
    }

    #[test]
    fn a_final_report_asks_for_an_empty_reply_once_more_then_stops() {
        let policy = ProviderRetryPolicy::for_final_report();
        let error = ProviderError::new(ProviderErrorKind::EmptyResponse, "empty");

        assert!(matches!(
            policy.decide(&error, 1),
            ProviderRetryDecision::RetryAfter(_)
        ));
        assert_eq!(policy.decide(&error, 2), ProviderRetryDecision::Stop);
    }

    #[test]
    fn a_final_report_treats_every_other_error_as_a_turn_does() {
        let report = ProviderRetryPolicy::for_final_report();
        let turn = ProviderRetryPolicy::default();
        for kind in [
            ProviderErrorKind::Transport,
            ProviderErrorKind::Timeout,
            ProviderErrorKind::StreamClosed,
            ProviderErrorKind::Server,
            ProviderErrorKind::RateLimit,
            ProviderErrorKind::MalformedResponse,
            ProviderErrorKind::ContextExceeded,
            ProviderErrorKind::Cancelled,
            ProviderErrorKind::Other,
        ] {
            let error = ProviderError::new(kind, "same");
            // The wait is jittered, so only whether to stop is compared.
            for completed in 1..=5 {
                assert_eq!(
                    matches!(
                        report.decide(&error, completed),
                        ProviderRetryDecision::Stop
                    ),
                    matches!(turn.decide(&error, completed), ProviderRetryDecision::Stop),
                    "{kind:?} after {completed} attempts"
                );
            }
        }
    }

    #[test]
    fn truncated_streams_retry_once_but_do_not_loop_indefinitely() {
        let policy = ProviderRetryPolicy::default();
        let error = ProviderError::new(ProviderErrorKind::StreamClosed, "truncated");

        assert!(matches!(
            policy.decide(&error, 1),
            ProviderRetryDecision::RetryAfter(_)
        ));
        assert_eq!(policy.decide(&error, 2), ProviderRetryDecision::Stop);
    }
}
