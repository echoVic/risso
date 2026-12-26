//! The view after a conversation rewind or Esc. The runtime removes the
//! items of the turns the rewind cut from the surface; the view is then read
//! from the surface again, the way a switch back to the conversation reads
//! it, so the live view, a switch back and a conversation reopened later
//! show the same rows. No view matches a row to a saved message by counting:
//! what the saved conversation adds to the rows, the images sent with a
//! prompt and the note of a finished workflow, comes from the messages saved
//! in the row's own turn. (Only a delivery saved before deliveries carried a
//! surface position is still placed by counting the rows before it.)
//!
//! The live view had rows that are not read back from the surface: notices,
//! errors, goal notices, the prompt of a message given while a turn ran and
//! the plan updates shown as they came. They go, as a switch back loses
//! them. What the person opened or the rows hold only live, a tool's output
//! or diff, whether a row was expanded and an image's pixels, is carried
//! over to the same row of a kept turn. What is not a row stays as it was:
//! the queue, which a rewind leaves alone in the runtime too.

use std::collections::HashMap;

use orca_core::rewind::{RewindMode, RewindOutcome};

use crate::subagent_lines::AnnouncedAgentLines;
use crate::transcript_state::ChatMessage;
use crate::types::AppState;
use orca_core::plan_types::PlanItem;

/// Whether an applied rewind cut the conversation: a truncate. A summarize
/// keeps every row, and a rewind of files only leaves the conversation.
pub(crate) fn cuts_conversation(outcome: &RewindOutcome) -> bool {
    let mode = RewindMode::parse(&outcome.report.mode);
    let kind = outcome
        .report
        .conversation
        .as_ref()
        .map(|conversation| conversation.kind.as_str());
    let summarized = mode.is_some_and(RewindMode::is_summarize)
        || matches!(kind, Some("summarize_from" | "summarize_up_to"));
    let touches_conversation =
        mode.is_some_and(RewindMode::includes_conversation) || kind == Some("truncate");
    touches_conversation && !summarized
}

impl AppState {
    /// Shows a conversation read again from the surface after a switch back
    /// to it. The queue's copy goes: the runtime sends it again when the
    /// conversation is bound.
    pub(crate) fn show_reprojected_conversation(
        &mut self,
        agent_lines: AnnouncedAgentLines,
        messages: Vec<ChatMessage>,
        plan: Option<(Option<String>, Vec<PlanItem>)>,
    ) {
        self.transcript.pending_deliveries.clear();
        self.reset_queued_user_messages();
        self.show_conversation_rows(agent_lines, messages, plan);
    }

    /// Shows the conversation a rewind or Esc kept, read again from the
    /// surface after the runtime removed the turns it cut. The notices of
    /// messages that came back to the composer go with the rows they
    /// followed. The queue is the runtime's and a rewind changes nothing in
    /// it, so its copy here stays as it is; deliveries held back until a
    /// reply ended are shown now, since the rows are read again.
    pub(crate) fn show_rewound_conversation(
        &mut self,
        agent_lines: AnnouncedAgentLines,
        mut messages: Vec<ChatMessage>,
        plan: Option<(Option<String>, Vec<PlanItem>)>,
    ) {
        self.returned_queue_notices.clear();
        carry_over_live_details(&self.transcript.messages, &mut messages);
        let held = std::mem::take(&mut self.transcript.pending_deliveries);
        self.show_conversation_rows(agent_lines, messages, plan);
        for delivery in held {
            if !self.delivery_already_visible(&delivery.id) {
                self.push_message(ChatMessage::Delivery(delivery));
            }
        }
        self.transcript.finalized_count = self.transcript.messages.len();
    }

    fn show_conversation_rows(
        &mut self,
        agent_lines: AnnouncedAgentLines,
        messages: Vec<ChatMessage>,
        plan: Option<(Option<String>, Vec<PlanItem>)>,
    ) {
        self.transcript.awaiting_conversation = false;
        self.announced_subagent_batches = agent_lines.batches;
        self.announced_subagent_terminals = agent_lines.terminals;
        self.replace_rows(messages);
        for text in self.returned_queue_notices.clone() {
            self.push_message(ChatMessage::System {
                text,
                expanded: false,
            });
        }
        self.settle_restored_command_rows();
        self.restore_plan(plan);
        self.transcript.finalized_count = self.transcript.messages.len();
    }
}

/// Copies to the rows read back what only the live rows hold: a tool's
/// output and diff where the row read back has none, whether the row was
/// expanded, and an image's pixels. Tool rows are matched by call id; images
/// by label, in order.
fn carry_over_live_details(live: &[ChatMessage], projected: &mut [ChatMessage]) {
    let mut tools = HashMap::new();
    let mut images: HashMap<&str, Vec<_>> = HashMap::new();
    for row in live {
        match row {
            ChatMessage::ToolCall {
                id,
                output,
                diff,
                expanded,
                ..
            } => {
                tools.insert(id.as_str(), (output, diff, *expanded));
            }
            ChatMessage::Image(image) => images
                .entry(image.label.as_str())
                .or_default()
                .push(&image.encoded),
            _ => {}
        }
    }
    let mut images_seen: HashMap<String, usize> = HashMap::new();
    for row in projected {
        match row {
            ChatMessage::ToolCall {
                id,
                output,
                diff,
                expanded,
                ..
            } => {
                if let Some((live_output, live_diff, live_expanded)) = tools.get(id.as_str()) {
                    if output.is_none() {
                        output.clone_from(live_output);
                    }
                    if diff.is_none() {
                        diff.clone_from(live_diff);
                    }
                    *expanded |= *live_expanded;
                }
            }
            ChatMessage::Image(image) => {
                let seen = images_seen.entry(image.label.clone()).or_default();
                if image.encoded.is_none()
                    && let Some(encoded) = images
                        .get(image.label.as_str())
                        .and_then(|encoded| encoded.get(*seen))
                {
                    image.encoded = (*encoded).clone();
                }
                *seen += 1;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer_images::TuiImage;

    fn tool(id: &str, output: Option<&str>, diff: Option<&str>, expanded: bool) -> ChatMessage {
        ChatMessage::ToolCall {
            id: id.into(),
            name: "bash".into(),
            target: None,
            memory_heading: None,
            status: "done".into(),
            output: output.map(Into::into),
            diff: diff.map(Into::into),
            kind: None,
            expanded,
        }
    }

    fn image(label: &str, encoded: Option<&[u8]>) -> ChatMessage {
        ChatMessage::Image(TuiImage {
            label: label.into(),
            media_type: "image/png".into(),
            encoded: encoded.map(Into::into),
            width: 1,
            height: 1,
            source_name: None,
        })
    }

    #[test]
    fn a_kept_row_keeps_what_only_the_live_row_held() {
        let live = [
            image("[Image #1]", Some(b"first")),
            tool("a", Some("live output"), Some("live diff"), true),
            image("[Image #1]", Some(b"second")),
            tool("b", None, None, false),
        ];
        let mut projected = [
            image("[Image #1]", None),
            tool("a", None, None, false),
            image("[Image #1]", None),
            tool("b", Some("read back"), None, false),
            tool("c", None, None, false),
        ];
        carry_over_live_details(&live, &mut projected);
        assert_eq!(
            format!("{projected:?}"),
            format!(
                "{:?}",
                [
                    image("[Image #1]", Some(b"first")),
                    tool("a", Some("live output"), Some("live diff"), true),
                    image("[Image #1]", Some(b"second")),
                    tool("b", Some("read back"), None, false),
                    tool("c", None, None, false),
                ]
            )
        );
    }

    #[test]
    fn only_a_truncate_cuts_the_view() {
        use orca_core::rewind::{ConversationRewindReport, RewindReport};
        let outcome = |mode: &str, kind: Option<&str>| RewindOutcome {
            report: RewindReport {
                mode: mode.into(),
                conversation: kind.map(|kind| ConversationRewindReport {
                    kind: kind.into(),
                    kept_messages: 1,
                }),
                ..RewindReport::default()
            },
            prompt: None,
            prompt_untyped: false,
            user_ordinal: 0,
        };
        assert!(cuts_conversation(&outcome(
            "conversation",
            Some("truncate")
        )));
        assert!(cuts_conversation(&outcome("both", Some("truncate"))));
        assert!(!cuts_conversation(&outcome("files", None)));
        assert!(!cuts_conversation(&outcome(
            "summarize_from",
            Some("summarize_from")
        )));
        assert!(!cuts_conversation(&outcome(
            "summarize_up_to",
            Some("summarize_up_to")
        )));
    }
}
