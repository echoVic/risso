//! OS-level interrupt for the command the TUI is currently showing.
//!
//! Esc must be able to stop a shell that is blocked in an uninterruptible
//! syscall even when the JSONL/session persistence layer is broken. This
//! handle shares the runtime's registration so the waiter can distinguish
//! a user's stop from a process that failed on its own.

pub(crate) use orca_tools::process::ProcessInterruptHandle;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_is_scoped_to_the_current_process_group() {
        let handle = ProcessInterruptHandle::new();
        handle.register(41);
        assert_eq!(handle.current(), Some(41));
        handle.clear(42);
        assert_eq!(handle.current(), Some(41), "another pid cannot clear it");
        handle.clear(41);
        assert_eq!(handle.current(), None);
    }

    #[test]
    fn force_kill_without_a_registration_is_a_no_op() {
        let handle = ProcessInterruptHandle::new();
        assert!(!handle.force_kill());
    }
}
