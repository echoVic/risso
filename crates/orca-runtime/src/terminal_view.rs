//! What the terminal UI reads of a thread's background commands: the commands
//! that outlived their `bash` call, and their output page by page.

use orca_core::task_types::TaskStatus;

use crate::terminal_service::{TerminalPage, TerminalTaskSummary};

/// How a background command stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalTaskState {
    Running,
    Exited { code: Option<i32> },
    Failed { code: Option<i32> },
    Stopped,
    TimedOut,
}

impl TerminalTaskState {
    fn from_parts(status: TaskStatus, exit_code: Option<i32>, timed_out: bool) -> Self {
        if timed_out {
            return Self::TimedOut;
        }
        match status {
            TaskStatus::Completed => Self::Exited { code: exit_code },
            TaskStatus::Failed | TaskStatus::Blocked => Self::Failed { code: exit_code },
            TaskStatus::Stopped | TaskStatus::Cancelled => Self::Stopped,
            TaskStatus::Queued
            | TaskStatus::Running
            | TaskStatus::Paused
            | TaskStatus::Stopping
            | TaskStatus::ApprovalRequired => Self::Running,
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }
}

/// A background command, as the terminal UI lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalTaskView {
    pub task_id: String,
    pub description: String,
    pub started_at_ms: i64,
    pub state: TerminalTaskState,
    pub output_bytes: usize,
}

impl From<TerminalTaskSummary> for TerminalTaskView {
    fn from(task: TerminalTaskSummary) -> Self {
        Self {
            state: TerminalTaskState::from_parts(task.status, task.exit_code, task.timed_out),
            task_id: task.task_id,
            description: task.description,
            started_at_ms: task.started_at_ms,
            output_bytes: task.output_bytes_total,
        }
    }
}

/// One page of a background command's output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalOutputPage {
    pub task_id: String,
    pub text: String,
    /// The offset the page was asked for.
    pub offset: usize,
    /// The offset to ask for next.
    pub next_offset: usize,
    /// Bytes after `offset` that are no longer kept.
    pub omitted_before: usize,
    /// The command has ended and every kept byte was read.
    pub eof: bool,
    pub state: TerminalTaskState,
}

impl From<TerminalPage> for TerminalOutputPage {
    fn from(page: TerminalPage) -> Self {
        Self {
            state: TerminalTaskState::from_parts(page.status, page.exit_code, page.timed_out),
            task_id: page.task_id,
            text: page.text,
            offset: page.offset,
            next_offset: page.next_offset,
            omitted_before: page.omitted_before,
            eof: page.eof,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_follows_status_exit_and_deadline() {
        assert_eq!(
            TerminalTaskState::from_parts(TaskStatus::Running, None, false),
            TerminalTaskState::Running
        );
        assert_eq!(
            TerminalTaskState::from_parts(TaskStatus::Completed, Some(0), false),
            TerminalTaskState::Exited { code: Some(0) }
        );
        assert_eq!(
            TerminalTaskState::from_parts(TaskStatus::Failed, Some(2), false),
            TerminalTaskState::Failed { code: Some(2) }
        );
        assert_eq!(
            TerminalTaskState::from_parts(TaskStatus::Cancelled, None, false),
            TerminalTaskState::Stopped
        );
        assert_eq!(
            TerminalTaskState::from_parts(TaskStatus::Stopped, None, true),
            TerminalTaskState::TimedOut
        );
    }
}
