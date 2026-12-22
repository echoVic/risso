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
    pub(crate) fn is_risso_turn_note(&self) -> bool {
        matches!(self, Self::System { text, .. }
            if text == crate::state_reducer::CHILD_RESULTS_WAKE_NOTE
                || text == crate::state_reducer::ALARM_WAKE_NOTE
                || crate::state_reducer::is_workflow_result_note(text))
    }
}

/// Rows read back from a conversation as the view shows them, and where
/// each turn Risso started begins among them (see
/// [`TranscriptState::risso_turn_starts`]). Such a turn's prompt is read
/// back as its note, which marks where the turn began. An alarm's note next
/// to the alarm it announces is left out, as the live view leaves it out;
/// the turn still begins there.
pub(crate) fn shown_history(
    rows: impl IntoIterator<Item = ChatMessage>,
) -> (Vec<ChatMessage>, Vec<usize>) {
    let mut source = rows.into_iter().peekable();
    let mut shown = Vec::new();
    let mut turn_starts = Vec::new();
    let mut previous_was_alarm = false;
    while let Some(row) = source.next() {
        if row.is_risso_turn_note() {
            turn_starts.push(shown.len());
        }
        let left_out = row.is_alarm_wake_note()
            && (previous_was_alarm || source.peek().is_some_and(ChatMessage::is_alarm_delivery));
        previous_was_alarm = row.is_alarm_delivery();
        if !left_out {
            shown.push(row);
        }
    }
    (shown, turn_starts)
}

#[derive(Default)]
pub(crate) struct TranscriptState {
    pub(crate) messages: Vec<ChatMessage>,
    /// Leading notices received before the conversation had any content.
    pub(crate) welcome_notice_count: usize,
    /// A reset may be followed by history or a fresh-session acknowledgement.
    pub(crate) awaiting_conversation: bool,
    pub(crate) message_revisions: Vec<u64>,
    /// Where each turn Risso started on its own begins, in order: the index
    /// of the first row shown after the turn started. Its prompt is one of
    /// the user messages the runtime counts, but its place is not the row of
    /// any note: a finished workflow's note is shown when the workflow ends,
    /// which can be inside an earlier reply, and an alarm's note is left out
    /// next to the alarm. See [`Self::user_message_start`].
    pub(crate) risso_turn_starts: Vec<usize>,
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
    pub(crate) pending_deliveries: Vec<PresentedDelivery>,
}

impl TranscriptState {
    /// Where the `ordinal`-th user message the runtime counts begins in the
    /// view, and how many turns Risso started come before it. The runtime
    /// counts each prompt the person sent, shown as its `User` row, and the
    /// prompt of each turn Risso started on its own, which begins at its
    /// entry in [`Self::risso_turn_starts`]. A turn that begins where a
    /// `User` row is came first: nothing was shown before that row.
    pub(crate) fn user_message_start(&self, ordinal: usize) -> Option<(usize, usize)> {
        let mut counted = 0;
        let mut turn_starts = 0;
        for index in 0..=self.messages.len() {
            while self
                .risso_turn_starts
                .get(turn_starts)
                .is_some_and(|start| *start <= index)
            {
                if counted == ordinal {
                    return Some((index, turn_starts));
                }
                counted += 1;
                turn_starts += 1;
            }
            if matches!(self.messages.get(index), Some(ChatMessage::User(_))) {
                if counted == ordinal {
                    return Some((index, turn_starts));
                }
                counted += 1;
            }
        }
        None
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
