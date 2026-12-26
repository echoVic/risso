use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::PathBuf;

use orca_platform::fs::{AtomicWritePolicy, atomic_write, atomic_write_with};

use super::{OVERLAP_REASON, Outcome, RunRecord};

/// Beside a task's `notes.md`: what the run that wrote them had read from
/// outside the workspace, one label.
const NOTES_READ: &str = "notes-read.txt";

pub(super) struct TaskFiles {
    root: Option<PathBuf>,
    notes: HashMap<String, String>,
    notes_reads: HashMap<String, String>,
    runs: HashMap<String, Vec<RunRecord>>,
    failed_writes: HashSet<String>,
}

impl TaskFiles {
    pub(super) fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            notes: HashMap::new(),
            notes_reads: HashMap::new(),
            runs: HashMap::new(),
            failed_writes: HashSet::new(),
        }
    }

    pub(super) fn notes(&self, id: &str) -> io::Result<String> {
        let Some(root) = &self.root else {
            return Ok(self.notes.get(id).cloned().unwrap_or_default());
        };
        match fs::read_to_string(root.join(id).join("notes.md")) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            result => result,
        }
    }

    /// What the run that wrote the notes had read from outside the
    /// workspace, when it had.
    pub(super) fn notes_read(&self, id: &str) -> io::Result<Option<String>> {
        let Some(root) = &self.root else {
            return Ok(self.notes_reads.get(id).cloned());
        };
        match fs::read_to_string(root.join(id).join(NOTES_READ)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Ok(read) if read.trim().is_empty() => Ok(None),
            result => result.map(|read| Some(read.trim().to_owned())),
        }
    }

    /// Writes the notes and what their writer read. A crash between the two
    /// files leaves the notes counted as read, never the other way round:
    /// the read is written before the notes, and removed after them.
    pub(super) fn write_notes(
        &mut self,
        id: &str,
        text: &str,
        read: Option<&str>,
    ) -> io::Result<()> {
        if let Some(root) = &self.root {
            let dir = root.join(id);
            fs::create_dir_all(&dir)?;
            if let Some(read) = read {
                atomic_write(
                    &dir.join(NOTES_READ),
                    read.as_bytes(),
                    AtomicWritePolicy::NoFollow,
                )
                .map_err(io::Error::other)?;
            }
            atomic_write(
                &dir.join("notes.md"),
                text.as_bytes(),
                AtomicWritePolicy::NoFollow,
            )
            .map_err(io::Error::other)?;
            if read.is_none() {
                match fs::remove_file(dir.join(NOTES_READ)) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
        } else {
            self.notes.insert(id.to_owned(), text.to_owned());
            match read {
                Some(read) => self.notes_reads.insert(id.to_owned(), read.to_owned()),
                None => self.notes_reads.remove(id),
            };
        }
        Ok(())
    }

    pub(super) fn runs(&self, id: &str, limit: usize) -> io::Result<Vec<RunRecord>> {
        self.runs_page(id, None, limit)
    }

    pub(super) fn runs_page(
        &self,
        id: &str,
        before: Option<&str>,
        limit: usize,
    ) -> io::Result<Vec<RunRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut recent = VecDeque::new();
        let mut reached_cursor = false;
        self.visit_runs(id, |record| {
            if reached_cursor {
                return;
            }
            if before == Some(record.run_id.as_str()) {
                reached_cursor = true;
                return;
            }
            if recent.len() == limit {
                recent.pop_front();
            }
            recent.push_back(record);
        })?;
        if before.is_some() && !reached_cursor {
            return Ok(Vec::new());
        }
        Ok(recent.into_iter().rev().collect())
    }

    pub(super) fn visit_runs(&self, id: &str, mut visit: impl FnMut(RunRecord)) -> io::Result<u64> {
        self.visit_run_lines(id, |record, _| visit(record))
    }

    pub(super) fn visit_run_lines(
        &self,
        id: &str,
        mut visit: impl FnMut(RunRecord, u64),
    ) -> io::Result<u64> {
        let Some(root) = &self.root else {
            self.runs
                .get(id)
                .into_iter()
                .flatten()
                .cloned()
                .for_each(|record| visit(record, 0));
            return Ok(0);
        };
        let file = match File::open(root.join(id).join("runs.jsonl")) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        scan_records(&file, &mut visit)?;
        Ok(file.metadata()?.len())
    }

    pub(super) fn remove_runs(&mut self, id: &str, removed: &HashSet<String>) -> io::Result<()> {
        if removed.is_empty() {
            return Ok(());
        }
        let Some(root) = &self.root else {
            if let Some(records) = self.runs.get_mut(id) {
                records.retain(|record| !removed.contains(&record.run_id));
            }
            return Ok(());
        };
        let path = root.join(id).join("runs.jsonl");
        let mut reader = BufReader::new(File::open(&path)?);
        atomic_write_with(&path, AtomicWritePolicy::NoFollow, |output| {
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line)? != 0 {
                let remove = line.last() == Some(&b'\n')
                    && serde_json::from_slice::<RunRecord>(&line)
                        .is_ok_and(|record| removed.contains(&record.run_id));
                if !remove {
                    output.write_all(&line)?;
                }
                line.clear();
            }
            Ok(())
        })
        .map_err(io::Error::other)
    }

    pub(super) fn run(&self, id: &str, run_id: &str) -> io::Result<Option<RunRecord>> {
        let Some(root) = &self.root else {
            return Ok(self
                .runs
                .get(id)
                .and_then(|runs| runs.iter().find(|row| row.run_id == run_id))
                .cloned());
        };
        let file = File::open(root.join(id).join("runs.jsonl"))?;
        let mut found = None;
        scan_records(&file, |row, _| {
            if found.is_none() && row.run_id == run_id {
                found = Some(row);
            }
        })?;
        Ok(found)
    }

    /// The terminal line wins if retrying after the append but before the snapshot.
    /// Also return the latest previous overlap, which may be ahead of the snapshot.
    pub(super) fn record_runs(
        &mut self,
        id: &str,
        records: Vec<RunRecord>,
    ) -> io::Result<(Vec<RunRecord>, Option<i64>)> {
        let result = self.append_runs(id, records);
        match &result {
            Ok(_) => {
                self.failed_writes.remove(id);
            }
            Err(error) if self.failed_writes.insert(id.to_owned()) => {
                eprintln!("risso: failed to write recurring task {id} history: {error}");
            }
            Err(_) => (),
        }
        result
    }

    fn append_runs(
        &mut self,
        id: &str,
        mut records: Vec<RunRecord>,
    ) -> io::Result<(Vec<RunRecord>, Option<i64>)> {
        let mut pending: HashMap<_, _> = records
            .iter()
            .enumerate()
            .map(|(i, record)| (record.run_id.clone(), i))
            .collect();
        let mut last_overlap = None;
        let mut keep = |record: RunRecord| {
            let overlap = record.last_overlap_at_ms.or_else(|| {
                (record.outcome == Outcome::Skipped
                    && record.reason.as_deref() == Some(OVERLAP_REASON))
                .then_some(record.due_at_ms)
            });
            last_overlap = last_overlap.max(overlap);
            if let Some(index) = pending.remove(&record.run_id) {
                records[index] = record;
            }
        };
        if let Some(root) = &self.root {
            let dir = root.join(id);
            fs::create_dir_all(&dir)?;
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(dir.join("runs.jsonl"))?;
            let complete_len = scan_records(&file, |record, _| keep(record))?;
            if file.metadata()?.len() != complete_len {
                file.set_len(complete_len)?;
            }
            file.seek(SeekFrom::Start(complete_len))?;
            for record in &records {
                if pending.contains_key(&record.run_id) {
                    let mut line = serde_json::to_vec(record).map_err(io::Error::other)?;
                    line.push(b'\n');
                    file.write_all(&line)?;
                }
            }
            file.sync_data()?;
        } else {
            let history = self.runs.entry(id.to_owned()).or_default();
            for record in history.iter().cloned() {
                keep(record);
            }
            history.extend(
                records
                    .iter()
                    .filter(|record| pending.contains_key(&record.run_id))
                    .cloned(),
            );
        }
        Ok((records, last_overlap))
    }
}

fn scan_records(file: &File, mut visit: impl FnMut(RunRecord, u64)) -> io::Result<u64> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut complete_len = 0;
    loop {
        line.clear();
        let bytes = reader.read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Ok(complete_len);
        }
        if let Ok(record) = serde_json::from_slice(&line) {
            visit(record, bytes as u64);
        }
        complete_len += bytes as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    fn store(path: Option<PathBuf>) -> Arc<ScheduleStore> {
        let store = ScheduleStore::restore(None, path);
        store.set_clock(Arc::new(|| 0));
        let draft = TaskDraft {
            name: "Check notes".into(),
            rule: Rule::Every {
                n: 5,
                unit: Unit::Minutes,
            },
            prompt: "Check".into(),
            mode: TaskMode::AutoEdit,
            model: None,
            run_limit_secs: None,
            failure_limit: None,
        };
        store
            .commit(store.normalize(None, draft, &Utc).unwrap())
            .unwrap();
        store
    }

    #[test]
    fn notes_are_empty_when_missing_and_replaced_within_the_byte_limit() {
        let dir = tempfile::tempdir().unwrap();
        for path in [None, Some(dir.path().into())] {
            let store = store(path);
            assert_eq!(store.notes("s1").unwrap(), "");
            let notes = "é".repeat(4096);
            store.write_notes("s1", &notes, None).unwrap();
            assert!(
                store
                    .write_notes("s1", &(notes.clone() + "a"), None)
                    .is_err()
            );
            assert_eq!(store.notes("s1").unwrap(), notes);
            store.write_notes("s1", "replaced", None).unwrap();
            assert_eq!(store.notes("s1").unwrap(), "replaced");
            for bad in ["../s1", "s2", "s1/foo", "s+1", "s01"] {
                assert!(matches!(
                    store.write_notes(bad, "bad", None),
                    Err(ScheduleError::NotFound(_))
                ));
            }
        }
        assert_eq!(
            fs::read_to_string(dir.path().join("s1/notes.md")).unwrap(),
            "replaced"
        );
    }

    #[test]
    fn notes_keep_what_their_writer_read_until_a_run_that_read_nothing_replaces_them() {
        let dir = tempfile::tempdir().unwrap();
        for path in [None, Some(dir.path().to_path_buf())] {
            let store = store(path.clone());
            assert_eq!(store.notes_read("s1").unwrap(), None);
            store
                .write_notes(
                    "s1",
                    "the page said so",
                    Some("web_fetch https://example.com/a?token=abc123"),
                )
                .unwrap();
            assert_eq!(
                store.notes_read("s1").unwrap().as_deref(),
                Some("web_fetch https://example.com/a?token=<redacted>")
            );
            if let Some(path) = path {
                assert_eq!(
                    fs::read_to_string(path.join("s1/notes-read.txt")).unwrap(),
                    "web_fetch https://example.com/a?token=<redacted>"
                );
            }
            store.write_notes("s1", "checked again", None).unwrap();
            assert_eq!(store.notes_read("s1").unwrap(), None);
            assert_eq!(store.notes("s1").unwrap(), "checked again");
        }
        assert!(!dir.path().join("s1/notes-read.txt").exists());
    }

    #[test]
    fn journal_passes_over_an_unreadable_complete_line_without_removing_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(Some(dir.path().into()));
        let path = dir.path().join("s1/runs.jsonl");
        let malformed = b"{unreadable complete line}\n";
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, malformed).unwrap();
        assert!(store.runs("s1", 10).unwrap().is_empty());
        let run = store.run_now("s1", &Utc).unwrap();
        let end = RunEnd::without_usage(Outcome::Interrupted, "test", 10);
        store.settle(&run.run_id, end, &Utc).unwrap();
        assert!(fs::read(&path).unwrap().starts_with(malformed));
        assert_eq!(store.runs("s1", 10).unwrap()[0].run_id, run.run_id);
    }

    #[test]
    fn journal_keeps_complete_lines_after_a_torn_tail_and_returns_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(Some(dir.path().into()));
        let finish = || {
            let run = store.run_now("s1", &Utc).unwrap();
            let end = RunEnd {
                text: None,
                outcome: Outcome::Nothing,
                reason: None,
                ended_at_ms: 10,
                tokens: 0,
                cost: 0.0,
                run_session: None,
            };
            store.settle(&run.run_id, end, &Utc).unwrap();
            run.run_id
        };
        let first = finish();
        let path = dir.path().join("s1/runs.jsonl");
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"run_id\":\"torn")
            .unwrap();
        assert_eq!(store.runs("s1", 10).unwrap()[0].run_id, first);
        let second = finish();
        assert!(!fs::read_to_string(&path).unwrap().contains("torn"));
        let records = store.runs("s1", 10).unwrap();
        assert_eq!(
            records
                .iter()
                .map(|record| &record.run_id)
                .collect::<Vec<_>>(),
            [&second, &first]
        );
        assert_eq!(store.runs("s1", 1).unwrap(), records[..1]);
        assert!(store.runs("s1", 0).unwrap().is_empty());
        assert_eq!(fs::read_to_string(path).unwrap().lines().count(), 2);
    }

    fn record_run(store: &ScheduleStore, outcome: Outcome, session: Option<String>) -> String {
        let run = store.run_now("s1", &Utc).unwrap();
        let mut end = RunEnd::without_usage(outcome, "test", 10);
        end.run_session = session;
        store.settle(&run.run_id, end, &Utc).unwrap();
        run.run_id
    }

    #[test]
    fn runs_page_uses_a_stable_cursor_across_appends_and_unreadable_lines() {
        crate::history::with_redirected_orca_home("schedule-pages", |home| {
            for path in [None, Some(home.join("schedules"))] {
                let store = store(path.clone());
                let mut expected = Vec::new();
                for index in 0..45 {
                    expected.push(record_run(&store, Outcome::Nothing, None));
                    if index == 15
                        && let Some(path) = &path
                    {
                        OpenOptions::new()
                            .append(true)
                            .open(path.join("s1/runs.jsonl"))
                            .unwrap()
                            .write_all(b"{unreadable complete record}\n")
                            .unwrap();
                    }
                }
                expected.reverse();
                let first = store.runs_page("s1", None, 20).unwrap();
                assert_eq!(first.len(), 20);
                let appended = record_run(&store, Outcome::Nothing, None);
                let second = store.runs_page("s1", Some(&first[19].run_id), 20).unwrap();
                assert_eq!(second.len(), 20);
                let third = store.runs_page("s1", Some(&second[19].run_id), 20).unwrap();
                assert_eq!(third.len(), 5);
                assert_eq!(
                    [first, second, third]
                        .into_iter()
                        .flatten()
                        .map(|record| record.run_id)
                        .collect::<Vec<_>>(),
                    expected,
                );
                assert_eq!(store.runs_page("s1", None, 1).unwrap()[0].run_id, appended);
            }
        });
    }

    fn conversation(home: &std::path::Path) -> (String, PathBuf) {
        let writer = SessionWriter::start(home, "mock", None, "run conversation").unwrap();
        (writer.session_id().unwrap(), writer.path().to_owned())
    }

    #[test]
    fn records_size_counts_each_saved_conversation_once_and_ignores_missing_ones() {
        use crate::thread_store::{archive_session, compress_session, delete_session};

        crate::history::with_redirected_orca_home("schedule-size", |home| {
            let root = home.join("schedules");
            let store = store(Some(root.clone()));
            let (plain, plain_path) = conversation(home);
            let (compressed, _) = conversation(home);
            archive_session(&compressed).unwrap();
            let compressed_path = compress_session(&compressed).unwrap();
            let (removed, _) = conversation(home);
            for id in [&plain, &compressed, &plain, &removed] {
                record_run(&store, Outcome::Nothing, Some(id.clone()));
            }
            record_run(&store, Outcome::Skipped, None);
            delete_session(&removed).unwrap();

            let size = store.records_size("s1").unwrap();
            assert_eq!(size.runs, 5);
            assert_eq!(
                size.journal_bytes,
                fs::metadata(root.join("s1/runs.jsonl")).unwrap().len()
            );
            assert_eq!(
                size.conversation_bytes,
                fs::metadata(plain_path).unwrap().len()
                    + fs::metadata(compressed_path).unwrap().len(),
            );
        });
    }

    #[test]
    fn clear_history_removes_only_eligible_records_and_their_conversations() {
        use crate::thread_store::{archive_session, compress_session, delete_session};

        crate::history::with_redirected_orca_home("schedule-clear", |home| {
            let store = store(Some(home.join("schedules")));
            store.write_notes("s1", "notes to keep", None).unwrap();
            let (plain, plain_path) = conversation(home);
            let (compressed, _) = conversation(home);
            archive_session(&compressed).unwrap();
            let compressed_path = compress_session(&compressed).unwrap();
            let (removed, _) = conversation(home);
            let (pending, pending_path) = conversation(home);
            let (running, running_path) = conversation(home);
            let (locked, locked_path) = conversation(home);
            for id in [plain, compressed, removed.clone(), locked.clone()] {
                record_run(&store, Outcome::Nothing, Some(id));
            }
            record_run(&store, Outcome::Skipped, None);
            delete_session(&removed).unwrap();
            let pending_id = record_run(&store, Outcome::Failed, Some(pending));
            let in_flight = store.run_now("s1", &Utc).unwrap();
            store.set_live(LiveRun {
                task_id: "s1".into(),
                task_name: "Check notes".into(),
                run_id: in_flight.run_id,
                agent_task_id: "running".into(),
                thread_id: Some(running),
                started_at_ms: 0,
            });
            store.pause("s1", PausedBy::Person).unwrap();
            let before = store.view();
            let preview = store.clear_history_preview("s1").unwrap();
            let total = store.records_size("s1").unwrap();
            let journal = fs::read(home.join("schedules/s1/runs.jsonl")).unwrap();
            let pending_bytes = journal
                .split_inclusive(|byte| *byte == b'\n')
                .find(|line| {
                    serde_json::from_slice::<RunRecord>(line)
                        .is_ok_and(|record| record.run_id == pending_id)
                })
                .unwrap()
                .len() as u64;
            assert_eq!(
                preview,
                RecordsSize {
                    runs: 5,
                    conversations: 3,
                    journal_bytes: total.journal_bytes - pending_bytes,
                    conversation_bytes: total.conversation_bytes
                        - fs::metadata(&pending_path).unwrap().len(),
                }
            );
            let owner = orca_platform::fs::ExclusiveFileLock::acquire(
                &locked_path.with_extension("surface-owner.lock"),
            )
            .unwrap();
            let cleared = store.clear_history("s1").unwrap();
            assert_eq!(
                (cleared.records, cleared.conversations, cleared.stayed),
                (4, 2, 1)
            );
            assert_eq!(store.view(), before);
            assert_eq!(store.notes("s1").unwrap(), "notes to keep");
            let records = store.runs("s1", 10).unwrap();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].run_id, pending_id);
            assert_eq!(records[1].run_session.as_deref(), Some(locked.as_str()));
            assert_eq!(store.deliverable()[0].text, "test");
            assert!(!plain_path.exists() && !compressed_path.exists());
            assert!(pending_path.exists() && running_path.exists() && locked_path.exists());

            drop(owner);
            store.state.lock().unwrap().read_only = true;
            assert_eq!(store.clear_history("s1"), Err(ScheduleError::ReadOnly));
            assert!(locked_path.exists());
        });
    }

    #[test]
    fn run_settled_during_history_clear_keeps_its_record() {
        crate::history::with_redirected_orca_home("schedule-clear-race", |home| {
            let store = store(Some(home.join("schedules")));
            record_run(&store, Outcome::Nothing, None);
            let flight = store.run_now("s1", &Utc).unwrap();
            let clear = store.prepare_history_clear("s1").unwrap();
            store
                .settle(
                    &flight.run_id,
                    RunEnd::without_usage(Outcome::Nothing, "test", 10),
                    &Utc,
                )
                .unwrap();
            assert_eq!(store.finish_history_clear(clear).unwrap().records, 1);
            let records = store.runs("s1", 10).unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].run_id, flight.run_id);
        });
    }
}
