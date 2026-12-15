use super::*;

impl ThreadActor {
    pub(super) fn dispatch_clear_schedule_history(
        &mut self,
        id: &str,
        reply: SyncSender<Result<Cleared, ScheduleError>>,
    ) {
        let Some(store) = self.handle.schedules() else {
            let _ = reply.send(Err(ScheduleError::NotAttached));
            return;
        };
        let clear = match store.prepare_history_clear(id) {
            Ok(clear) => clear,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        let kept = self.agent_controller.clone().and_then(|controller| {
            let threads = &mut self.schedule_runs.ended_threads;
            if threads
                .get(id)
                .is_some_and(|child| clear.removes_session(child))
            {
                threads.remove(id).map(|child| (controller, child))
            } else {
                None
            }
        });

        tokio::task::spawn_blocking(move || {
            let closed = kept.map(|(controller, child)| {
                thread_actor_schedules::close_ended_thread(&controller, child.clone());
                child
            });
            let _ = reply.send(store.finish_history_clear_after_shutdown(clear, closed.as_deref()));
        });
    }
}
