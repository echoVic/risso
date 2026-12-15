use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::time::{Duration, Instant};

use super::{RunRecord, ScheduleError, ScheduleStore, SchedulesRecord};
use crate::thread_store::{delete_session, find_session_path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordsSize {
    pub runs: usize,
    pub journal_bytes: u64,
    pub conversations: usize,
    pub conversation_bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleared {
    pub records: usize,
    pub conversations: usize,
    pub stayed: usize,
}

pub(crate) struct HistoryClear {
    task_id: String,
    records: HashMap<String, (Option<String>, u64)>,
    sessions: HashSet<String>,
}

impl HistoryClear {
    pub(crate) fn removes_session(&self, session: &str) -> bool {
        self.sessions.contains(session)
    }
}

impl ScheduleStore {
    pub fn run_record(&self, id: &str, run_id: &str) -> Result<Option<RunRecord>, ScheduleError> {
        let state = self.state.lock().expect("schedule state lock");
        state.snapshot.index(id)?;
        match state.files.run(id, run_id) {
            Ok(record) => Ok(record),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn runs_page(
        &self,
        id: &str,
        before: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunRecord>, ScheduleError> {
        let state = self.state.lock().expect("schedule state lock");
        state.snapshot.index(id)?;
        Ok(state.files.runs_page(id, before, limit)?)
    }

    pub fn records_size(&self, id: &str) -> Result<RecordsSize, ScheduleError> {
        let (mut size, sessions) = {
            let state = self.state.lock().expect("schedule state lock");
            state.snapshot.index(id)?;
            let mut size = RecordsSize::default();
            let mut sessions = HashSet::new();
            size.journal_bytes = state.files.visit_runs(id, |record| {
                size.runs += 1;
                sessions.extend(record.run_session);
            })?;
            (size, sessions)
        };
        for session in sessions {
            if let Some(bytes) = conversation_bytes(&session)? {
                size.conversations += 1;
                size.conversation_bytes = size.conversation_bytes.saturating_add(bytes);
            }
        }
        Ok(size)
    }

    pub fn run_conversation_bytes(session: &str) -> Result<Option<u64>, ScheduleError> {
        Ok(conversation_bytes(session)?)
    }

    pub fn clear_history_preview(&self, id: &str) -> Result<RecordsSize, ScheduleError> {
        let (mut size, sessions) = {
            let state = self.state.lock().expect("schedule state lock");
            state.ensure_writable()?;
            let clear = self.history_clear_candidates(&state, id)?;
            let mut size = RecordsSize::default();
            for (session, bytes) in clear.records.values() {
                if session
                    .as_ref()
                    .is_none_or(|id| clear.removes_session(id) && uuid::Uuid::parse_str(id).is_ok())
                {
                    size.runs += 1;
                    size.journal_bytes = size.journal_bytes.saturating_add(*bytes);
                }
            }
            (size, clear.sessions)
        };
        for session in sessions {
            if let Some(bytes) = conversation_bytes(&session)? {
                size.conversations += 1;
                size.conversation_bytes = size.conversation_bytes.saturating_add(bytes);
            }
        }
        Ok(size)
    }

    pub fn clear_history(&self, id: &str) -> Result<Cleared, ScheduleError> {
        let clear = self.prepare_history_clear(id)?;
        self.finish_history_clear(clear)
    }

    pub(crate) fn prepare_history_clear(&self, id: &str) -> Result<HistoryClear, ScheduleError> {
        let state = self.state.lock().expect("schedule state lock");
        state.ensure_writable()?;
        self.history_clear_candidates(&state, id)
    }

    fn history_clear_candidates(
        &self,
        state: &super::StoreState,
        id: &str,
    ) -> Result<HistoryClear, ScheduleError> {
        let kept = kept_run_ids(&state.snapshot, id)?;
        let live = self.updates.borrow();
        let (mut sessions, mut protected, mut records) =
            (HashSet::new(), HashSet::new(), HashMap::new());
        protected.extend(live.live.iter().filter_map(|run| run.thread_id.clone()));
        protected.extend(
            state
                .snapshot
                .pending_deliveries
                .iter()
                .filter_map(|pending| pending.run_session.clone()),
        );
        state.files.visit_run_lines(id, |record, bytes| {
            if kept.contains(record.run_id.as_str()) {
                protected.extend(record.run_session);
            } else {
                sessions.extend(record.run_session.clone());
                let entry = records
                    .entry(record.run_id)
                    .or_insert((record.run_session, 0_u64));
                entry.1 = entry.1.saturating_add(bytes);
            }
        })?;
        sessions.retain(|session| !protected.contains(session));
        Ok(HistoryClear {
            task_id: id.to_owned(),
            records,
            sessions,
        })
    }

    pub(crate) fn finish_history_clear(
        &self,
        clear: HistoryClear,
    ) -> Result<Cleared, ScheduleError> {
        self.finish_history_clear_after_shutdown(clear, None)
    }

    pub(crate) fn finish_history_clear_after_shutdown(
        &self,
        clear: HistoryClear,
        closed_session: Option<&str>,
    ) -> Result<Cleared, ScheduleError> {
        let mut state = self.state.lock().expect("schedule state lock");
        state.ensure_writable()?;
        let id = &clear.task_id;
        let kept = kept_run_ids(&state.snapshot, id)?;
        let mut protected: HashSet<_> = self
            .updates
            .borrow()
            .live
            .iter()
            .filter_map(|run| run.thread_id.clone())
            .collect();
        protected.extend(
            state
                .snapshot
                .pending_deliveries
                .iter()
                .filter_map(|pending| pending.run_session.clone()),
        );
        let mut candidates = Vec::new();
        state.files.visit_runs(id, |record| {
            if !clear.records.contains_key(&record.run_id) || kept.contains(record.run_id.as_str())
            {
                protected.extend(record.run_session);
            } else {
                candidates.push(record);
            }
        })?;

        let mut result = Cleared::default();
        let mut sessions = HashMap::new();
        let mut removed = HashSet::new();
        for record in candidates {
            if let Some(session) = record.run_session {
                let deleted = sessions.entry(session.clone()).or_insert_with(|| {
                    if protected.contains(&session) || !clear.removes_session(&session) {
                        return false;
                    }
                    match remove_conversation(&session, closed_session == Some(session.as_str())) {
                        Ok(removed) => {
                            result.conversations += usize::from(removed);
                            true
                        }
                        Err(error) => {
                            tracing::warn!(%error, session_id = session, "could not clear a recurring task's run conversation");
                            false
                        }
                    }
                });
                if !*deleted {
                    result.stayed += 1;
                    continue;
                }
            }
            removed.insert(record.run_id);
        }
        state.files.remove_runs(id, &removed)?;
        result.records = removed.len();
        Ok(result)
    }
}

fn kept_run_ids<'a>(
    snapshot: &'a SchedulesRecord,
    id: &str,
) -> Result<HashSet<&'a str>, ScheduleError> {
    let task = snapshot.live_task(id)?;
    let pending = snapshot
        .pending_deliveries
        .iter()
        .filter(|pending| pending.task_id == id)
        .map(|pending| pending.run_id.as_str());
    Ok(pending
        .chain(task.in_flight.iter().map(|run| run.run_id.as_str()))
        .collect())
}

fn conversation_bytes(session: &str) -> io::Result<Option<u64>> {
    if uuid::Uuid::parse_str(session).is_err() {
        return Ok(None);
    }
    let Some(path) = find_session_path(session, true)? else {
        return Ok(None);
    };
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.len())),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn remove_conversation(session: &str, after_shutdown: bool) -> io::Result<bool> {
    uuid::Uuid::parse_str(session)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut removed = false;
    loop {
        match delete_session(session) {
            Ok(_) => removed = true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // A move or a competing cleanup can invalidate the path resolved by delete_session.
                if find_session_path(session, true)?.is_none() {
                    return Ok(removed);
                }
                return Err(error);
            }
            Err(error)
                if after_shutdown
                    && error
                        .get_ref()
                        .and_then(|source| source.downcast_ref::<orca_platform::PlatformError>())
                        .is_some_and(|error| {
                            matches!(error, orca_platform::PlatformError::LockContended { .. })
                        }) =>
            {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(error);
                }
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
            Err(error) => return Err(error),
        }
    }
}
