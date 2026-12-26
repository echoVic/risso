//! Transcript messages, revision tracking, rendering caches, and stream parsers.
//!
//! `AppState` embeds this owner as one aggregate field; transcript-specific
//! invariants do not leak into protocol, viewport, or interaction state.

use std::collections::HashMap;

use orca_core::plan_types::PlanItem;
use orca_core::proposed_plan::ProposedPlanStreamParser;
use orca_runtime::schedules::delivery::{DeliveryKind, PresentedDelivery};

use crate::composer_images::TuiImage;
use crate::diagnostics::TuiDiagnostic;
use crate::streaming_markdown::StreamingMarkdownAssembler;
use crate::transcript_search::TranscriptSearchState;
use crate::transcript_view::TranscriptRenderCache;

#[derive(Debug, Clone)]
pub enum ChatMessage {
    User(String),
    Image(TuiImage),
    Reasoning {
        text: String,
        expanded: bool,
    },
    Assistant(String),
    AssistantCutShort(orca_core::conversation::CutShort),
    AssistantChunk {
        text: String,
        trailing_blank: bool,
    },
    ProposedPlan(String),
    ToolCall {
        id: String,
        name: String,
        target: Option<String>,
        /// An argument-derived heading for a memory tool. Writes show it only on success.
        memory_heading: Option<String>,
        status: String,
        output: Option<String>,
        diff: Option<String>,
        kind: Option<String>,
        expanded: bool,
    },
    PlanUpdate {
        explanation: Option<String>,
        plan: Vec<PlanItem>,
    },
    Diagnostic(TuiDiagnostic),
    Error(String),
    Delivery(PresentedDelivery),
    System {
        text: String,
        expanded: bool,
    },
}

impl ChatMessage {
    pub(crate) fn is_alarm_delivery(&self) -> bool {
        matches!(self, Self::Delivery(delivery) if delivery.kind == DeliveryKind::Alarm)
    }

    pub(crate) fn is_alarm_wake_note(&self) -> bool {
        matches!(self, Self::System { text, .. } if text == crate::state_reducer::ALARM_WAKE_NOTE)
    }

    /// Whether the row is the note a conversation read back shows in place
    /// of the prompt of a turn Risso started on its own: when background
    /// agents finished, an alarm was due, or a background workflow finished.
    #[cfg(test)]
    pub(crate) fn is_risso_turn_note(&self) -> bool {
        matches!(self, Self::System { text, .. }
            if text == crate::state_reducer::CHILD_RESULTS_WAKE_NOTE
                || text == crate::state_reducer::ALARM_WAKE_NOTE
                || crate::state_reducer::is_workflow_result_note(text))
    }
}

/// Rows read back from a conversation as the view shows them. An alarm's
/// note next to the alarm it announces is left out, as the live view leaves
/// it out.
pub(crate) fn shown_history(rows: impl IntoIterator<Item = ChatMessage>) -> Vec<ChatMessage> {
    let mut source = rows.into_iter().peekable();
    let mut shown = Vec::new();
    let mut previous_was_alarm = false;
    while let Some(row) = source.next() {
        let left_out = row.is_alarm_wake_note()
            && (previous_was_alarm || source.peek().is_some_and(ChatMessage::is_alarm_delivery));
        previous_was_alarm = row.is_alarm_delivery();
        if !left_out {
            shown.push(row);
        }
    }
    shown
}

#[derive(Default)]
pub(crate) struct TranscriptState {
    pub(crate) messages: Vec<ChatMessage>,
    /// Leading notices received before the conversation had any content.
    pub(crate) welcome_notice_count: usize,
    /// A reset may be followed by history or a fresh-session acknowledgement.
    pub(crate) awaiting_conversation: bool,
    pub(crate) message_revisions: Vec<u64>,
    pub(crate) tool_call_indices: HashMap<String, usize>,
    /// The parts of each `run_script` row, by tool call id. The row's
    /// `output` is their arrangement (`ScriptRun::body`).
    pub(crate) script_runs: HashMap<String, crate::script_run::ScriptRun>,
    /// Output a tool's record holds, by its call id, that arrived while the
    /// call had no row: a session attached after the call was requested
    /// receives it just before the result that makes the row.
    pub(crate) recorded_output_without_row: Option<(String, String)>,
    pub(crate) next_message_revision: u64,
    pub(crate) render_cache: TranscriptRenderCache,
    pub(crate) welcome_render_cache: TranscriptRenderCache,
    pub(crate) search: TranscriptSearchState,
    pub(crate) finalized_count: usize,
    pub(crate) flushed_count: usize,
    /// Where the current model call's reasoning and reply start: the
    /// messages before it came from earlier calls, even when no row, such as
    /// a tool shown only in a panel, separates them.
    pub(crate) call_start: usize,
    pub(crate) proposed_plan_parser: ProposedPlanStreamParser,
    pub(crate) assistant_stream: StreamingMarkdownAssembler,
    pub(crate) assistant_stream_tail: Option<usize>,
    pub(crate) assistant_reply_open: bool,
    pub(crate) background_reply_snapshot: Option<orca_runtime::surface::SurfaceCursor>,
    pub(crate) shown_background_replies:
        std::collections::HashSet<orca_runtime::surface::SurfaceItemId>,
    pub(crate) handed_off_reply_revisions:
        HashMap<orca_runtime::surface::SurfaceOperationId, std::collections::HashSet<u64>>,
    /// Surface position of each row from a live background reply.
    pub(crate) background_reply_revisions: HashMap<u64, u64>,
    pub(crate) pending_deliveries: Vec<PresentedDelivery>,
}

impl TranscriptState {
    pub(crate) fn is_background_reply_row(&self, index: usize) -> bool {
        self.message_revisions
            .get(index)
            .is_some_and(|revision| self.background_reply_revisions.contains_key(revision))
    }

    pub(crate) fn has_only_welcome_notices(&self) -> bool {
        self.messages.len() == self.welcome_notice_count
    }

    pub(crate) fn new() -> Self {
        Self {
            next_message_revision: 1,
            ..Self::default()
        }
    }
}

#[cfg(test)]
#[path = "transcript_state_tests.rs"]
mod tests;
