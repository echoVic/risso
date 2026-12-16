//! Opt-in disk retention, independent of transcript health and replay limits.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use orca_platform::fs::ExclusiveFileLock;
use serde::Serialize;

use super::{assets, local, session_index, types::SessionRecord, writer};

const PENDING_SUFFIX: &str = ".pending-delete";

fn pending_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(PENDING_SUFFIX);
    name.into()
}

pub(super) fn original_path(pending: &Path) -> Option<PathBuf> {
    let name = pending
        .file_name()?
        .to_str()?
        .strip_suffix(PENDING_SUFFIX)?;
    Some(pending.with_file_name(name))
}

pub(super) fn find_pending_delete(selector: &str) -> io::Result<Option<PathBuf>> {
    let mut matches = Vec::new();
    for root in [local::sessions_dir(), local::archive_dir()] {
        if root.exists() {
            local::collect_pending_deletions(&root, &mut |pending| {
                let Some(path) = original_path(pending) else {
                    return;
                };
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(selector))
                    || local::storage_identity_for_path(&path) == selector
                    || writer::read_session_meta(pending)
                        .is_ok_and(|meta| meta.session_id == selector)
                {
                    matches.push(path);
                }
            })?;
        }
    }
    Ok(matches
        .into_iter()
        .max_by(|a, b| a.file_name().cmp(&b.file_name())))
}

/// Called while holding the original transcript's owner and append locks.
pub(super) fn finish_delete(path: &Path) -> io::Result<()> {
    let pending = pending_path(path);
    match fs::symlink_metadata(&pending) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            orca_platform::fs::move_file_for_cleanup(path, &pending)?;
        }
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.file_type().is_file() || path.exists() => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "pending session path already exists",
            ));
        }
        Ok(_) => {
            #[cfg(unix)]
            fs::File::open(pending.parent().unwrap_or_else(|| Path::new(".")))?.sync_all()?;
        }
    }
    let _ = session_index::remove_path(path);
    assets::remove_directory(path)?;
    let spill = super::spill::directory_for_transcript(&pending);
    super::spill::remove(spill.as_deref())?;
    fs::remove_file(pending)
}

fn pending_bytes(path: &Path) -> u64 {
    let pending = pending_path(path);
    // Cleanup may have reached only part of a sidecar directory.
    let regular_bytes = |dir: &Path| {
        if !fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) {
            return 0;
        }
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| fs::symlink_metadata(entry.path()).ok())
            .filter(|meta| meta.is_file())
            .fold(0u64, |total, meta| total.saturating_add(meta.len()))
    };
    fs::symlink_metadata(&pending)
        .map_or(0, |meta| meta.len())
        .saturating_add(regular_bytes(&assets::directory(path)))
        .saturating_add(
            super::spill::directory_for_transcript(&pending)
                .as_deref()
                .map_or(0, regular_bytes),
        )
}

#[derive(Clone, Debug, Default)]
pub struct SessionRetentionPolicy {
    /// Target disk usage across active and archived transcripts plus images.
    /// Archived sessions and opted-in scheduled-run conversations in either
    /// directory are eligible. A quota may remain unmet.
    pub max_bytes: Option<u64>,
    pub older_than_days: Option<u64>,
    pub include_scheduled_runs: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionRetentionCandidate {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionRetentionReport {
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub quota_satisfied: bool,
    pub candidates: Vec<SessionRetentionCandidate>,
    pub deleted: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub kept_scheduled_runs: Vec<PathBuf>,
    pub applied: bool,
}

#[derive(Debug)]
pub struct SessionRetentionError {
    pub report: SessionRetentionReport,
    pub failed_path: PathBuf,
    pub transcript_removed: bool,
    source: io::Error,
}

impl std::fmt::Display for SessionRetentionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for path in &self.report.deleted {
            writeln!(f, "deleted: {}", path.display())?;
        }
        for path in &self.report.skipped {
            writeln!(f, "skipped: {}", path.display())?;
        }
        write!(
            f,
            "retention failed at {} (transcript removed: {}): {}",
            self.failed_path.display(),
            self.transcript_removed,
            self.source
        )
    }
}

impl std::error::Error for SessionRetentionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

fn retention_error(
    report: &SessionRetentionReport,
    path: &Path,
    transcript_removed: bool,
    source: io::Error,
) -> io::Error {
    io::Error::new(
        source.kind(),
        SessionRetentionError {
            report: report.clone(),
            failed_path: path.to_path_buf(),
            transcript_removed,
            source,
        },
    )
}

fn session_bytes(path: &Path) -> io::Result<u64> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(io::Error::other("retention requires a regular transcript"));
    }
    let spill = super::spill::directory_for_transcript(path);
    let mut bytes = metadata
        .len()
        .saturating_add(super::spill::size(spill.as_deref())?);
    let root = assets::directory(path);
    match fs::symlink_metadata(&root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(bytes),
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(io::Error::other(
                "retention refuses a linked asset directory",
            ));
        }
        _ => {}
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Err(io::Error::other("retention refuses non-regular assets"));
        }
        bytes = bytes.saturating_add(entry.metadata()?.len());
    }
    Ok(bytes)
}

pub(super) fn has_scheduled_run_marker(path: &Path) -> io::Result<bool> {
    let mut reader = writer::open_history_reader(path)?;
    let mut line = Vec::new();
    // Retention also handles quarantined sessions. A malformed line cannot hide a later marker.
    while let Some((size, terminated)) =
        writer::read_bounded_line(&mut reader, &mut line, writer::MAX_SESSION_LINE_BYTES)?
    {
        if size > writer::MAX_SESSION_LINE_BYTES {
            if !terminated {
                reader.skip_until(b'\n')?;
            }
        } else if matches!(
            serde_json::from_slice::<SessionRecord>(&line),
            Ok(SessionRecord::ScheduledRunMarker { .. })
        ) {
            return Ok(true);
        }
        line.clear();
    }
    Ok(false)
}

pub(super) fn acquire_idle_owner(
    path: &Path,
) -> io::Result<(ExclusiveFileLock, ExclusiveFileLock)> {
    let plain = if path.extension().and_then(|ext| ext.to_str()) == Some("zst") {
        path.with_extension("")
    } else {
        path.to_path_buf()
    };
    // Older runtimes kept the compressed-path lease after restoring JSONL.
    // Check both identities until all such owners have exited.
    let plain_owner = ExclusiveFileLock::try_acquire(&plain.with_extension("surface-owner.lock"))
        .map_err(io::Error::other)?;
    let compressed_owner =
        ExclusiveFileLock::try_acquire(&plain.with_extension("jsonl.surface-owner.lock"))
            .map_err(io::Error::other)?;
    Ok((plain_owner, compressed_owner))
}

/// Dry-run by default at the call site. Archived sessions and opted-in
/// scheduled-run conversations in either directory are eligible. New deletions
/// require an idle owner and an unchanged transcript.
pub fn retain_sessions(
    policy: &SessionRetentionPolicy,
    apply: bool,
) -> io::Result<SessionRetentionReport> {
    let has_policy = policy.max_bytes.is_some() || policy.older_than_days.is_some();
    if apply && !has_policy {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "retention requires an explicit age or quota policy",
        ));
    }
    let mut entries = Vec::new();
    let mut pending = Vec::new();
    let archive_dir = local::archive_dir();
    for root in [local::sessions_dir(), archive_dir.clone()] {
        if root.exists() {
            local::collect_session_files(&root, &mut |path| entries.push(path.to_path_buf()))?;
            local::collect_pending_deletions(&root, &mut |path| {
                pending.extend(original_path(path))
            })?;
        }
    }
    let mut bytes_before = 0u64;
    let mut candidates = Vec::new();
    let mut skipped = Vec::new();
    let mut kept_scheduled_runs = Vec::new();
    for path in pending {
        let bytes = pending_bytes(&path);
        bytes_before = bytes_before.saturating_add(bytes);
        match has_scheduled_run_marker(&pending_path(&path)) {
            Ok(marked) if !marked || policy.include_scheduled_runs => {}
            Ok(_) => {
                kept_scheduled_runs.push(path);
                continue;
            }
            Err(_) => {
                skipped.push(path);
                continue;
            }
        }
        candidates.push(SessionRetentionCandidate {
            modified_at: fs::metadata(pending_path(&path))?.modified()?.into(),
            path,
            bytes,
        });
    }
    let pending_count = candidates.len();
    let mut sessions = Vec::new();
    for path in entries {
        let bytes = session_bytes(&path)?;
        bytes_before = bytes_before.saturating_add(bytes);
        if has_policy {
            sessions.push(SessionRetentionCandidate {
                modified_at: fs::metadata(&path)?.modified()?.into(),
                path,
                bytes,
            });
        }
    }
    sessions.sort_by(|a, b| a.modified_at.cmp(&b.modified_at).then(a.path.cmp(&b.path)));
    let now = Utc::now();
    let mut projected_bytes = candidates
        .iter()
        .fold(bytes_before, |total, item| total.saturating_sub(item.bytes));
    for entry in sessions {
        let expired = policy.older_than_days.is_some_and(|days| {
            now.signed_duration_since(entry.modified_at)
                .num_seconds()
                .max(0) as u64
                >= days.saturating_mul(86_400)
        });
        if expired
            || policy
                .max_bytes
                .is_some_and(|limit| projected_bytes > limit)
        {
            let archived = entry.path.starts_with(&archive_dir);
            let scheduled_run = if archived {
                has_scheduled_run_marker(&entry.path)
            } else {
                writer::open_history_reader(&entry.path).and_then(writer::catalog_scheduled_run)
            };
            match scheduled_run {
                Ok(false) | Err(_) if !archived => continue,
                Ok(marked) if !marked || policy.include_scheduled_runs => {}
                Ok(_) => {
                    kept_scheduled_runs.push(entry.path);
                    continue;
                }
                Err(_) => {
                    skipped.push(entry.path);
                    continue;
                }
            }
            projected_bytes = projected_bytes.saturating_sub(entry.bytes);
            candidates.push(entry);
        }
    }
    let mut report = SessionRetentionReport {
        bytes_before,
        bytes_after: if apply { bytes_before } else { projected_bytes },
        quota_satisfied: false,
        candidates,
        deleted: Vec::new(),
        skipped,
        kept_scheduled_runs,
        applied: apply,
    };
    if apply {
        for (index, candidate) in report.candidates.iter().enumerate() {
            let resuming = index < pending_count;
            // Same lease used by the hosted runtime; acquiring it here prevents
            // a concurrent resume from racing the retention decision.
            let Ok(_owner) = acquire_idle_owner(&candidate.path) else {
                report.skipped.push(candidate.path.clone());
                continue;
            };
            let _append = writer::acquire_file_lock(&candidate.path)
                .map_err(|error| retention_error(&report, &candidate.path, resuming, error))?;
            let unchanged = if resuming {
                pending_path(&candidate.path).is_file()
            } else {
                fs::metadata(&candidate.path)
                    .and_then(|meta| meta.modified())
                    .is_ok_and(|time| DateTime::<Utc>::from(time) == candidate.modified_at)
                    && session_bytes(&candidate.path).ok() == Some(candidate.bytes)
            };
            if !unchanged {
                report.skipped.push(candidate.path.clone());
                continue;
            }
            // Pending deletions previously only needed an existence check. Inspect the file
            // again under both locks in case another cleanup replaced it after selection.
            if resuming {
                match has_scheduled_run_marker(&pending_path(&candidate.path)) {
                    Ok(marked) if !marked || policy.include_scheduled_runs => {}
                    Ok(_) => {
                        report.kept_scheduled_runs.push(candidate.path.clone());
                        continue;
                    }
                    Err(_) => {
                        report.skipped.push(candidate.path.clone());
                        continue;
                    }
                }
            }
            if let Err(error) = finish_delete(&candidate.path) {
                let removed = !candidate.path.exists();
                let failed_path = candidate.path.clone();
                if removed {
                    report.bytes_after = report
                        .bytes_after
                        .saturating_sub(candidate.bytes)
                        .saturating_add(pending_bytes(&failed_path));
                }
                report.quota_satisfied = policy
                    .max_bytes
                    .is_none_or(|limit| report.bytes_after <= limit);
                return Err(retention_error(&report, &failed_path, removed, error));
            }
            report.bytes_after = report.bytes_after.saturating_sub(candidate.bytes);
            report.deleted.push(candidate.path.clone());
        }
    }
    report.quota_satisfied = policy
        .max_bytes
        .is_none_or(|limit| report.bytes_after <= limit);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread_store::{JsonlThreadStore, SessionWriter};
    use std::io::Write;

    fn saved_session(home: &Path, marked: bool) -> String {
        let writer = SessionWriter::start(home, "mock", None, "retention").unwrap();
        if marked {
            writeln!(
                fs::OpenOptions::new().append(true).open(writer.path()).unwrap(),
                "{}",
                r#"{"type":"runtime.scheduled_run.marker","ignorable":true,"version":1,"owner_session":"owner","task_id":"s1","run_id":"run-1","due_at_ms":1800000000000}"#,
            ).unwrap();
        }
        writer.session_id().unwrap()
    }

    #[test]
    fn retention_skips_unreadable_archived_and_pending_transcripts() {
        for pending in [false, true] {
            crate::history::with_redirected_orca_home("unreadable-retention", |home| {
                let store = JsonlThreadStore::new();
                let age = SessionRetentionPolicy {
                    older_than_days: Some(0),
                    ..Default::default()
                };
                let healthy = store.archive_session(&saved_session(home, false)).unwrap();
                let marked = store.archive_session(&saved_session(home, true)).unwrap();
                let damaged_id = saved_session(home, false);
                store.archive_session(&damaged_id).unwrap();
                let damaged = store.compress_session(&damaged_id).unwrap();
                let damaged_file = if pending {
                    let path = pending_path(&damaged);
                    fs::rename(&damaged, &path).unwrap();
                    path
                } else {
                    damaged.clone()
                };
                fs::write(&damaged_file, b"invalid zstd frame").unwrap();

                let dry_run = retain_sessions(&age, false).unwrap();
                assert_eq!(dry_run.skipped, [damaged.clone()]);
                assert_eq!(dry_run.kept_scheduled_runs, [marked.clone()]);
                assert_eq!(dry_run.candidates.len(), 1);
                assert_eq!(dry_run.candidates[0].path, healthy);

                let applied = retain_sessions(&age, true).unwrap();
                assert_eq!(applied.deleted, [healthy.clone()]);
                assert_eq!(applied.skipped, dry_run.skipped);
                assert_eq!(applied.kept_scheduled_runs, dry_run.kept_scheduled_runs);
                assert_eq!(applied.bytes_after, dry_run.bytes_after);
                assert!(!healthy.exists());
                assert!(marked.exists());
                assert_eq!(fs::read(&damaged_file).unwrap(), b"invalid zstd frame");
            });
        }
    }

    #[test]
    fn include_scheduled_runs_applies_age_and_quota_to_archived_conversations() {
        use crate::schedules::{Outcome, Rule, RunEnd, ScheduleStore, TaskDraft, TaskMode, Unit};
        use std::sync::Arc;

        for (older_than_days, max_bytes) in [(Some(0), None), (None, Some(0))] {
            crate::history::with_redirected_orca_home("include-scheduled-runs", |home| {
                let store = JsonlThreadStore::new();
                let owner = saved_session(home, false);
                let session = saved_session(home, true);
                let archived = store.archive_session(&session).unwrap();
                let active = saved_session(home, true);
                let active_path = local::find_session_path(&active, false).unwrap().unwrap();
                // Windows needs write access to change a file's times.
                fs::OpenOptions::new()
                    .write(true)
                    .open(&active_path)
                    .unwrap()
                    .set_modified(std::time::SystemTime::UNIX_EPOCH)
                    .unwrap();
                let run_dir = crate::tasks::scheduled_task_dir(&owner, "s1").unwrap();
                let schedules = ScheduleStore::restore(None, run_dir.parent().map(Path::to_owned));
                schedules.set_clock(Arc::new(|| 0));
                let draft = TaskDraft {
                    name: "Record review".into(),
                    rule: Rule::Every {
                        n: 5,
                        unit: Unit::Minutes,
                    },
                    prompt: "Review".into(),
                    mode: TaskMode::AutoEdit,
                    model: None,
                    run_limit_secs: None,
                    failure_limit: None,
                };
                let task = schedules
                    .commit(schedules.normalize(None, draft, &Utc).unwrap())
                    .unwrap();
                let run = schedules.run_now(&task.id, &Utc).unwrap();
                schedules
                    .settle(
                        &run.run_id,
                        RunEnd {
                            text: None,
                            outcome: Outcome::Nothing,
                            reason: None,
                            ended_at_ms: 1000,
                            tokens: 0,
                            cost: 0.0,
                            run_session: Some(session.clone()),
                        },
                        &Utc,
                    )
                    .unwrap();
                let journal = run_dir.join("runs.jsonl");
                let before = fs::read(&journal).unwrap();

                let policy = SessionRetentionPolicy {
                    older_than_days,
                    max_bytes,
                    ..Default::default()
                };
                let kept = retain_sessions(&policy, true).unwrap();
                assert_eq!(
                    kept.kept_scheduled_runs,
                    [active_path.clone(), archived.clone()]
                );
                assert!(archived.exists());

                let policy = SessionRetentionPolicy {
                    include_scheduled_runs: true,
                    ..policy
                };
                let preview = retain_sessions(&policy, false).unwrap();
                assert_eq!(preview.candidates.len(), 2);
                assert_eq!(preview.candidates[0].path, active_path);
                assert_eq!(preview.candidates[1].path, archived);
                assert!(preview.deleted.is_empty() && preview.kept_scheduled_runs.is_empty());
                assert!(archived.exists());

                let applied = retain_sessions(&policy, true).unwrap();
                assert_eq!(applied.deleted, [active_path, archived]);
                assert!(store.load_session(&session).is_err());
                assert!(store.load_session(&active).is_err());
                assert_eq!(fs::read(journal).unwrap(), before);
                assert_eq!(
                    schedules.runs_page(&task.id, None, 20).unwrap()[0].run_id,
                    run.run_id
                );
                assert_eq!(schedules.records_size(&task.id).unwrap().conversations, 0);
            });
        }
    }

    #[test]
    fn include_scheduled_runs_applies_age_and_quota_to_active_conversations() {
        use crate::schedules::{Outcome, Rule, RunEnd, ScheduleStore, TaskDraft, TaskMode, Unit};
        use std::sync::Arc;

        for use_age in [true, false] {
            crate::history::with_redirected_orca_home("active-scheduled-retention", |home| {
                let owner = SessionWriter::start(home, "mock", None, "owner").unwrap();
                let owner_id = owner.session_id().unwrap();
                let owner_bytes = session_bytes(owner.path()).unwrap();
                let run_dir = crate::tasks::scheduled_task_dir(&owner_id, "s1").unwrap();
                let schedules = ScheduleStore::restore(None, run_dir.parent().map(Path::to_owned));
                schedules.set_clock(Arc::new(|| 0));
                let draft = TaskDraft {
                    name: "Record review".into(),
                    rule: Rule::Every {
                        n: 5,
                        unit: Unit::Minutes,
                    },
                    prompt: "Review".into(),
                    mode: TaskMode::AutoEdit,
                    model: None,
                    run_limit_secs: None,
                    failure_limit: None,
                };
                let task = schedules
                    .commit(schedules.normalize(None, draft, &Utc).unwrap())
                    .unwrap();
                let run = schedules.run_now(&task.id, &Utc).unwrap();
                let conversation = SessionWriter::start(home, "mock", None, "run").unwrap();
                let path = conversation.path();
                let session_id = conversation.session_id().unwrap();
                writer::write_record(
                    path,
                    &SessionRecord::ScheduledRunMarker {
                        ignorable: true,
                        version: 1,
                        owner_session: owner_id,
                        task_id: task.id.clone(),
                        run_id: run.run_id.clone(),
                        due_at_ms: run.due_at_ms,
                    },
                )
                .unwrap();
                schedules
                    .settle(
                        &run.run_id,
                        RunEnd {
                            text: None,
                            outcome: Outcome::Nothing,
                            reason: None,
                            ended_at_ms: 1000,
                            tokens: 0,
                            cost: 0.0,
                            run_session: Some(session_id.clone()),
                        },
                        &Utc,
                    )
                    .unwrap();
                let journal = run_dir.join("runs.jsonl");
                let before = fs::read(&journal).unwrap();
                assert_eq!(schedules.records_size(&task.id).unwrap().conversations, 1);

                let policy = SessionRetentionPolicy {
                    older_than_days: use_age.then_some(0),
                    max_bytes: (!use_age).then_some(owner_bytes),
                    ..Default::default()
                };
                let kept = retain_sessions(&policy, true).unwrap();
                assert_eq!(kept.kept_scheduled_runs, [path]);
                assert!(kept.deleted.is_empty());
                assert!(path.exists());
                assert!(owner.path().exists());

                let policy = SessionRetentionPolicy {
                    include_scheduled_runs: true,
                    ..policy
                };
                let preview = retain_sessions(&policy, false).unwrap();
                assert_eq!(preview.candidates.len(), 1);
                assert_eq!(preview.candidates[0].path, path);
                assert!(preview.deleted.is_empty());
                assert_eq!(preview.bytes_after, owner_bytes);
                assert!(preview.quota_satisfied);
                assert!(path.exists());

                let lease = acquire_idle_owner(path).unwrap();
                let locked = retain_sessions(&policy, true).unwrap();
                assert_eq!(locked.skipped, [path]);
                assert!(locked.deleted.is_empty());
                assert!(path.exists());
                drop(lease);

                let applied = retain_sessions(&policy, true).unwrap();
                assert_eq!(applied.deleted, [path]);
                assert_eq!(applied.bytes_after, preview.bytes_after);
                assert!(applied.quota_satisfied);
                assert!(!path.exists());
                assert!(owner.path().exists());
                assert_eq!(fs::read(journal).unwrap(), before);
                let runs = schedules.runs_page(&task.id, None, 20).unwrap();
                assert_eq!(runs.len(), 1);
                assert_eq!(runs[0].run_id, run.run_id);
                assert_eq!(runs[0].run_session.as_deref(), Some(session_id.as_str()));
                assert_eq!(schedules.records_size(&task.id).unwrap().conversations, 0);
            });
        }
    }

    #[test]
    fn retention_keeps_marked_conversations_and_the_owners_schedule_directory() {
        crate::history::with_redirected_orca_home("scheduled-retention", |home| {
            let store = JsonlThreadStore::new();
            let archived = store.archive_session(&saved_session(home, true)).unwrap();
            let compressed_id = saved_session(home, true);
            store.archive_session(&compressed_id).unwrap();
            let compressed = store.compress_session(&compressed_id).unwrap();
            let pending_id = saved_session(home, true);
            store.archive_session(&pending_id).unwrap();
            let pending = store.compress_session(&pending_id).unwrap();
            fs::rename(&pending, pending_path(&pending)).unwrap();

            let owner = saved_session(home, false);
            let owner_path = store.archive_session(&owner).unwrap();
            let schedule = crate::tasks::scheduled_task_dir(&owner, "s1").unwrap();
            fs::create_dir_all(&schedule).unwrap();
            let journal = schedule.join("runs.jsonl");
            fs::write(&journal, b"schedule history").unwrap();

            let no_policy = retain_sessions(&SessionRetentionPolicy::default(), false).unwrap();
            assert!(no_policy.candidates.is_empty());
            assert_eq!(no_policy.kept_scheduled_runs, [pending.clone()]);
            let age = SessionRetentionPolicy {
                older_than_days: Some(0),
                ..Default::default()
            };
            let dry_run = retain_sessions(&age, false).unwrap();
            assert_eq!(dry_run.candidates.len(), 1);
            assert_eq!(dry_run.candidates[0].path, owner_path);
            assert!(dry_run.deleted.is_empty());
            assert_eq!(dry_run.kept_scheduled_runs.len(), 3);
            for path in [&archived, &compressed, &pending] {
                assert!(dry_run.kept_scheduled_runs.contains(path));
            }
            let quota = SessionRetentionPolicy {
                max_bytes: Some(0),
                ..Default::default()
            };
            let projected = retain_sessions(&quota, false).unwrap();
            assert_eq!(projected.candidates.len(), 1);
            assert_eq!(projected.candidates[0].path, owner_path);
            assert!(!projected.quota_satisfied);
            assert_eq!(projected.kept_scheduled_runs, dry_run.kept_scheduled_runs);
            let applied = retain_sessions(&age, true).unwrap();
            assert_eq!(applied.deleted, [owner_path.clone()]);
            assert_eq!(applied.bytes_after, dry_run.bytes_after);
            assert_eq!(applied.kept_scheduled_runs, dry_run.kept_scheduled_runs);
            assert!(!owner_path.exists());
            assert!(archived.exists());
            assert!(compressed.exists());
            assert!(pending_path(&pending).exists());
            assert_eq!(fs::read(&journal).unwrap(), b"schedule history");
        });
    }
}
