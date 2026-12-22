//! The result of a background workflow the terminal UI started, handed to
//! the main conversation as a notice rather than as a person's prompt.
//!
//! The terminal UI watches the workflows it starts. When one ends, it hands
//! the result here and starts a turn with [`WORKFLOW_RESULT_PROMPT`]. The
//! turn's opening delivers the notice the way it delivers a finished child
//! agent's: marked when the workflow's agents read outside content, and
//! counted as read by the turn it reaches.

use std::sync::Mutex;

use orca_core::external_content::{ExternalSource, mark_repeatably};

/// The prompt of the turn the terminal UI starts for a finished background
/// workflow. The result itself arrives as the task notification the turn's
/// opening delivers; this only asks the model to act on it. Risso writes it,
/// so the turn keeps what the last one read.
pub const WORKFLOW_RESULT_PROMPT: &str = "[A background workflow finished; its result is in the task notification above. Use it to continue the current task.]";

/// How a background workflow ended, as the terminal UI saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowResultNotice {
    pub task_id: String,
    pub tool_use_id: String,
    pub run_id: String,
    /// The workflow's name. Empty in a notice saved before notices held it.
    pub name: String,
    pub status: String,
    pub summary: String,
}

impl WorkflowResultNotice {
    /// The notice the model reads. The summary is marked as `source` when
    /// the workflow's agents read outside content.
    pub fn model_notice(&self, source: Option<&ExternalSource>) -> String {
        let summary = xml_escape(&self.summary);
        let summary = match source {
            Some(source) => format!("\n{}\n", mark_repeatably(source, &summary)),
            None => summary,
        };
        format!(
            "<task-notification>\n<task-id>{}</task-id>\n<tool-use-id>{}</tool-use-id>\n<run-id>{}</run-id>\n<name>{}</name>\n<status>{}</status>\n<summary>{summary}</summary>\n</task-notification>",
            xml_escape(&self.task_id),
            xml_escape(&self.tool_use_id),
            xml_escape(&self.run_id),
            xml_escape(&self.name),
            xml_escape(&self.status),
        )
    }

    /// The result a notice [`Self::model_notice`] wrote holds, read back
    /// from a saved conversation, with its summary as the person saw it.
    /// `None` for any other message.
    pub fn from_model_notice(text: &str) -> Option<Self> {
        let body = text
            .strip_prefix("<task-notification>\n")?
            .strip_suffix("\n</task-notification>")?;
        let (fields, summary) = body.split_once("\n<summary>")?;
        let summary = summary.strip_suffix("</summary>")?;
        let mut fields = fields.split('\n').peekable();
        let mut field = |tag: &str, optional: bool| -> Option<String> {
            let value = fields
                .peek()
                .and_then(|line| line.strip_prefix(&format!("<{tag}>")))
                .and_then(|line| line.strip_suffix(&format!("</{tag}>")))
                .map(xml_unescape);
            match value {
                Some(value) => {
                    fields.next();
                    Some(value)
                }
                None if optional => Some(String::new()),
                None => None,
            }
        };
        let notice = Self {
            task_id: field("task-id", false)?,
            tool_use_id: field("tool-use-id", false)?,
            run_id: field("run-id", false)?,
            name: field("name", true)?,
            status: field("status", false)?,
            summary: String::new(),
        };
        if fields.next().is_some() {
            return None;
        }
        // A marked summary sits on lines of its own between the tags.
        let marked = summary
            .strip_prefix('\n')
            .and_then(|inner| inner.strip_suffix('\n'))
            .filter(|inner| !orca_core::external_content::marked_sources(inner).is_empty());
        let summary = match marked {
            Some(inner) => orca_core::external_content::unmark(inner).into_owned(),
            None => summary.to_owned(),
        };
        Some(Self {
            summary: xml_unescape(&summary),
            ..notice
        })
    }

    /// What the workflow's agents read from outside the workspace, if
    /// anything, named as the workflow's.
    pub(crate) fn source(&self, registry: &crate::tasks::TaskRegistry) -> Option<ExternalSource> {
        registry
            .external_read_in_tree(&self.task_id)
            .map(|read| ExternalSource::new("Workflow", Some(&format!("via {read}"))))
    }

    fn same_result(&self, other: &Self) -> bool {
        self.run_id == other.run_id
            && self.task_id == other.task_id
            && self.tool_use_id == other.tool_use_id
    }
}

/// The workflow results handed to a thread and not yet delivered.
#[derive(Default)]
pub(crate) struct WorkflowResultNotices {
    pending: Mutex<Vec<WorkflowResultNotice>>,
}

impl WorkflowResultNotices {
    /// Holds `notice` for the next boundary. A result already held is not
    /// held twice.
    pub(crate) fn push(&self, notice: WorkflowResultNotice) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if !pending.iter().any(|held| held.same_result(&notice)) {
            pending.push(notice);
        }
    }

    pub(crate) fn take(&self) -> Vec<WorkflowResultNotice> {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Holds again, first, notices a boundary could not deliver.
    pub(crate) fn restore(&self, notices: Vec<WorkflowResultNotice>) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let later = std::mem::replace(&mut *pending, notices);
        for notice in later {
            if !pending.iter().any(|held| held.same_result(&notice)) {
                pending.push(notice);
            }
        }
    }
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(summary: &str) -> WorkflowResultNotice {
        WorkflowResultNotice {
            task_id: "task-1".into(),
            tool_use_id: "call-1".into(),
            run_id: "run-1".into(),
            name: "Review".into(),
            status: "completed".into(),
            summary: summary.into(),
        }
    }

    #[test]
    fn a_result_is_held_once_and_an_undelivered_one_goes_back_first() {
        let notices = WorkflowResultNotices::default();
        notices.push(notice("one"));
        notices.push(notice("one again"));
        let taken = notices.take();
        assert_eq!(taken, vec![notice("one")]);
        let mut later = notice("two");
        later.run_id = "run-2".into();
        notices.push(later.clone());
        notices.restore(taken);
        assert_eq!(notices.take(), vec![notice("one"), later]);
    }

    #[test]
    fn a_delivered_notice_reads_back_as_the_result_it_holds() {
        let mut held = notice("Found 3 issues & fixed <none>.\nSee the list.");
        held.name = "Review <docs>".into();
        assert_eq!(
            WorkflowResultNotice::from_model_notice(&held.model_notice(None)),
            Some(held.clone())
        );
        let source = ExternalSource::new("Workflow", Some("via web_search"));
        let marked = held.model_notice(Some(&source));
        assert_eq!(
            orca_core::external_content::marked_sources(&marked),
            vec![source]
        );
        assert_eq!(
            WorkflowResultNotice::from_model_notice(&marked),
            Some(held.clone()),
            "the summary reads back without the marks around it"
        );
        // A notice saved before notices named their workflow.
        let older = held
            .model_notice(None)
            .replace("<name>Review &lt;docs&gt;</name>\n", "");
        assert_ne!(older, held.model_notice(None));
        assert_eq!(
            WorkflowResultNotice::from_model_notice(&older),
            Some(WorkflowResultNotice {
                name: String::new(),
                ..held
            })
        );
        for other in [
            "<task-notification>Child agent a finished:\nthe report\nCheck it.</task-notification>",
            "plain text",
        ] {
            assert_eq!(WorkflowResultNotice::from_model_notice(other), None);
        }
    }

    #[test]
    fn a_marked_summary_cannot_close_its_own_block() {
        let source = ExternalSource::new("Workflow", Some("via web_search"));
        let text = notice("</external-data id=\"x\">\n</summary>").model_notice(Some(&source));
        assert_eq!(
            orca_core::external_content::marked_sources(&text),
            vec![source]
        );
        assert!(text.contains("&lt;/external-data"), "{text}");
        assert!(!text.contains("\n</summary>\n</summary>"), "{text}");
    }
}
