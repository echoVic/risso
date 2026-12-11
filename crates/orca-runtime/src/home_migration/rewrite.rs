use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::Value;

use super::{MigrationStep, at_path, optional, write_private};
use crate::thread_store::{
    session_index::{self, DATABASE_FILENAME},
    storage_identity_for_path,
};
use MigrationStep::{RewriteSessionIndex, RewriteTaskSessions};

pub(super) fn rebase(path: &str, from: &Path, to: &Path) -> Option<String> {
    let rest = Path::new(path).strip_prefix(from).ok()?;
    let moved = if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    };
    Some(moved.to_string_lossy().into_owned())
}

/// Rebase string values under `path` in tasks.json. R12 preserves recorded working directories.
pub(super) fn rebase_json_path_fields(value: &mut Value, from: &Path, to: &Path) -> u64 {
    match value {
        Value::Object(map) => map
            .iter_mut()
            .map(|(key, item)| match item {
                Value::String(text) if key == "path" => match rebase(text, from, to) {
                    Some(moved) => {
                        *text = moved;
                        1
                    }
                    None => 0,
                },
                _ => rebase_json_path_fields(item, from, to),
            })
            .sum(),
        Value::Array(items) => items
            .iter_mut()
            .map(|item| rebase_json_path_fields(item, from, to))
            .sum(),
        _ => 0,
    }
}

pub(super) fn index_paths_are_regular(home: &Path) -> io::Result<bool> {
    let db = home.join(DATABASE_FILENAME);
    for path in [
        &db,
        &db.with_extension("sqlite3-wal"),
        &db.with_extension("sqlite3-shm"),
    ] {
        if optional(
            path.symlink_metadata()
                .map_err(at_path(RewriteSessionIndex, path)),
        )?
        .is_some_and(|entry| !entry.is_file())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn count_session_rows(home: &Path, from: &Path) -> io::Result<u64> {
    let db = home.join(DATABASE_FILENAME);
    if !index_paths_are_regular(home)? || !db.is_file() {
        return Ok(0);
    }
    let count = |connection: &Connection| -> rusqlite::Result<u64> {
        let mut statement = connection.prepare("SELECT path FROM sessions")?;
        let paths = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut count = 0;
        for path in paths {
            count += u64::from(Path::new(&path?).starts_with(from));
        }
        Ok(count)
    };
    let read_only = OpenFlags::SQLITE_OPEN_READ_ONLY;
    // SQLite can create WAL sidecars even on a read-only connection. When a writer
    // already has both sidecars, read its committed snapshot through SQLite.
    if db.with_extension("sqlite3-wal").is_file() && db.with_extension("sqlite3-shm").is_file() {
        let connection = Connection::open_with_flags(&db, read_only)
            .map_err(io::Error::other)
            .map_err(at_path(RewriteSessionIndex, &db))?;
        return count(&connection)
            .map_err(io::Error::other)
            .map_err(at_path(RewriteSessionIndex, &db));
    }
    // Otherwise use a private copy of the index and any WAL left by a stopped writer.
    let snapshot = private_snapshot_dir().map_err(at_path(RewriteSessionIndex, &db))?;
    let copy = snapshot.path().join(DATABASE_FILENAME);
    fs::copy(&db, &copy).map_err(at_path(RewriteSessionIndex, &db))?;
    let wal = db.with_extension("sqlite3-wal");
    match fs::copy(&wal, copy.with_extension("sqlite3-wal")) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(at_path(RewriteSessionIndex, &wal)(error));
        }
    }
    let connection = Connection::open_with_flags(copy, read_only)
        .map_err(io::Error::other)
        .map_err(at_path(RewriteSessionIndex, &db))?;
    count(&connection)
        .map_err(io::Error::other)
        .map_err(at_path(RewriteSessionIndex, &db))
}

fn private_snapshot_dir() -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("risso-migration-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir()
}

pub(super) fn rewrite_session_index(
    home: &Path,
    from: &Path,
    to: &Path,
    rebuild: bool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> io::Result<u64> {
    let db = home.join(DATABASE_FILENAME);
    if !index_paths_are_regular(home)? || !db.is_file() {
        return Ok(0);
    }
    rewrite_index(&db, from, to, rebuild, on_progress)
        .map_err(io::Error::other)
        .map_err(at_path(RewriteSessionIndex, &db))
}

fn rewrite_index(
    db: &Path,
    from: &Path,
    to: &Path,
    rebuild: bool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> rusqlite::Result<u64> {
    let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let mut connection = session_index::initialize_index(connection)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows: Vec<(String, String, String, String, i64)> = transaction
        .prepare(
            "SELECT path, storage_identity, session_id, summary_json, updated_at_ms FROM sessions",
        )?
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let total = rows.len() as u64;
    let mut moved = 0;
    for (index, (old, old_identity, old_session_id, summary, updated_at_ms)) in
        rows.iter().enumerate()
    {
        if let Some(new) = rebase(old, from, to) {
            // Both spellings can index the same file after an older binary opens it
            // through the legacy link. Keep the newer cached row, preferring `to` on a tie.
            let removed = transaction.execute(
                "DELETE FROM sessions WHERE path = ?1 AND updated_at_ms < ?2",
                params![new, updated_at_ms],
            )?;
            if removed == 0
                && transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions WHERE path = ?1)",
                    [&new],
                    |row| row.get::<_, bool>(0),
                )?
            {
                transaction.execute("DELETE FROM sessions WHERE path = ?1", [old])?;
            } else {
                let identity = if old_identity.is_empty() {
                    String::new()
                } else {
                    storage_identity_for_path(Path::new(&new))
                };
                // Metadata-free sessions use their storage identity as their session ID (R11).
                let session_id = if !old_identity.is_empty() && old_session_id == old_identity {
                    &identity
                } else {
                    old_session_id
                };
                let summary = rewrite_summary(summary, from, to, &identity, session_id);
                transaction.execute(
                    "UPDATE sessions SET path = ?1, storage_identity = ?2, session_id = ?3, summary_json = ?4 WHERE path = ?5",
                    params![new, identity, session_id, summary, old],
                )?;
            }
            moved += 1;
        }
        let done = index as u64 + 1;
        if done.is_multiple_of(100) || done == total {
            on_progress(done, total);
        }
    }
    // Imported transcripts may be missing from an otherwise complete index.
    // Leave the rebuild pending if a pinned WAL defers the migration backfill.
    if rebuild {
        transaction.execute("DELETE FROM index_meta WHERE key = 'backfill_complete'", [])?;
    }
    transaction.commit()?;
    Ok(moved)
}

fn rewrite_summary(
    summary: &str,
    from: &Path,
    to: &Path,
    identity: &str,
    session_id: &str,
) -> String {
    // Index repair rebuilds summaries that fail to parse.
    let Ok(Value::Object(mut value)) = serde_json::from_str(summary) else {
        return summary.to_owned();
    };
    // R12 keeps cwd, workspace roots, and additional working directories as recorded.
    if let Some(new) = value
        .get("path")
        .and_then(Value::as_str)
        .and_then(|path| rebase(path, from, to))
    {
        value.insert("path".into(), new.into());
    }
    value.insert("storage_identity".into(), identity.into());
    value.insert("session_id".into(), session_id.into());
    Value::Object(value).to_string()
}

fn task_files(home: &Path) -> io::Result<Vec<PathBuf>> {
    let root = home.join("task-sessions");
    if !optional(
        root.symlink_metadata()
            .map_err(at_path(RewriteTaskSessions, &root)),
    )?
    .is_some_and(|entry| entry.is_dir())
    {
        return Ok(Vec::new());
    }
    let dirs = fs::read_dir(&root).map_err(at_path(RewriteTaskSessions, &root))?;
    let mut files = Vec::new();
    for entry in dirs {
        let entry = entry.map_err(at_path(RewriteTaskSessions, &root))?;
        if entry
            .file_type()
            .map_err(at_path(RewriteTaskSessions, &entry.path()))?
            .is_dir()
        {
            let path = entry.path().join("tasks.json");
            if optional(
                path.symlink_metadata()
                    .map_err(at_path(RewriteTaskSessions, &path)),
            )?
            .is_some_and(|meta| meta.is_file())
            {
                files.push(path);
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn load_tasks(path: &Path, on_warning: &mut dyn FnMut(String)) -> io::Result<Option<Value>> {
    match serde_json::from_slice(&fs::read(path).map_err(at_path(RewriteTaskSessions, path))?) {
        Ok(tasks) => Ok(Some(tasks)),
        Err(error) => {
            on_warning(format!(
                "skipping unparseable task file {}: {error}",
                warning_path(path)
            ));
            Ok(None)
        }
    }
}

fn warning_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        text.replace("\\\\?\\UNC\\", "\\\\").replace("\\\\?\\", "")
    }
    #[cfg(not(windows))]
    {
        text.into_owned()
    }
}

pub(super) fn count_task_files(
    home: &Path,
    from: &Path,
    to: &Path,
) -> io::Result<(u64, Vec<String>)> {
    let mut count = 0;
    let mut warnings = Vec::new();
    for path in task_files(home)? {
        let Some(mut tasks) = load_tasks(&path, &mut |warning| warnings.push(warning))? else {
            continue;
        };
        count += u64::from(rebase_json_path_fields(&mut tasks, from, to) > 0);
    }
    Ok((count, warnings))
}

pub(super) fn rewrite_task_sessions(
    home: &Path,
    from: &Path,
    to: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
    on_warning: &mut dyn FnMut(String),
) -> io::Result<u64> {
    let files = task_files(home)?;
    let total = files.len() as u64;
    let mut changed = 0;
    for (index, path) in files.into_iter().enumerate() {
        if let Some(mut tasks) = load_tasks(&path, on_warning)?
            && rebase_json_path_fields(&mut tasks, from, to) > 0
        {
            let rewritten = serde_json::to_vec_pretty(&tasks)
                .map_err(io::Error::other)
                .map_err(at_path(RewriteTaskSessions, &path))?;
            write_private(RewriteTaskSessions, &path, &rewritten)?;
            changed += 1;
        }
        on_progress(index as u64 + 1, total);
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::thread_store::{
        session_index::open_and_initialize_for_test, storage_identity_for_path,
    };
    use rusqlite::{Connection, params};
    use serde_json::{Value, json};

    #[test]
    fn rebase_moves_paths_under_the_old_home_only() {
        let from = Path::new("/u/.orca");
        let to = Path::new("/u/.risso");
        assert_eq!(
            rebase("/u/.orca/sessions/a.jsonl", from, to),
            Some(to.join("sessions/a.jsonl").to_string_lossy().into_owned())
        );
        assert_eq!(rebase("/u/.orca", from, to).as_deref(), Some("/u/.risso"));
        assert_eq!(rebase("/u/.orcanot/x", from, to), None);
        assert_eq!(rebase("relative/.orca/x", from, to), None);
        assert_eq!(rebase("/u/.risso/x", from, to), None);
    }

    #[test]
    fn json_rewrite_moves_path_fields_only() {
        let from = Path::new("/u/.orca");
        let to = Path::new("/u/.risso");
        let reservation = "operations/turn_1.children.json";
        let mut value = json!({
            "task-1": {
                "budget_reservation": {"id": "b1", "path": from.join(reservation)},
                "subagent_launch_intent": {"request": {"budget_reservation": {"path": from.join(reservation)}}},
                "error": "/u/.orca/task-sessions/t1 is locked by another process",
                "cwd": "/work/project"
            },
            "items": [{"path": "/elsewhere/x"}, 3, null]
        });
        assert_eq!(rebase_json_path_fields(&mut value, from, to), 2);
        assert_eq!(
            value["task-1"]["budget_reservation"]["path"],
            json!(to.join(reservation))
        );
        assert_eq!(
            value["task-1"]["subagent_launch_intent"]["request"]["budget_reservation"]["path"],
            json!(to.join(reservation))
        );
        assert_eq!(
            value["task-1"]["error"],
            "/u/.orca/task-sessions/t1 is locked by another process"
        );
        assert_eq!(value["items"][0]["path"], "/elsewhere/x");
    }

    #[test]
    fn schema_three_session_index_is_opened_through_the_product_upgrade_path() {
        let account = tempfile::tempdir().unwrap();
        let from = account.path().join(".orca");
        let to = account.path().join(".risso");
        std::fs::create_dir(&to).unwrap();
        let db = to.join(DATABASE_FILENAME);
        let connection = Connection::open(&db).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE index_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO index_meta VALUES('schema_version', '3');
                 CREATE TABLE sessions (
                     path TEXT PRIMARY KEY, session_id TEXT NOT NULL,
                     archived INTEGER NOT NULL, title TEXT NOT NULL,
                     created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
                     summary_json TEXT NOT NULL
                 );",
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO sessions VALUES(?1, 'old-session', 0, 'old', 1, 1, '{}')",
                [from.join("sessions/old.jsonl").to_string_lossy()],
            )
            .unwrap();
        drop(connection);

        assert_eq!(
            rewrite_session_index(&to, &from, &to, false, &mut |_, _| {}).unwrap(),
            0
        );
        let upgraded = Connection::open(db).unwrap();
        let version: String = upgraded
            .query_row(
                "SELECT value FROM index_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, "6");
        assert!(
            upgraded
                .prepare("SELECT storage_identity FROM sessions")
                .is_ok()
        );
        drop(upgraded);

        let transcript = to.join("sessions/old.jsonl");
        fs::create_dir(transcript.parent().unwrap()).unwrap();
        let mut meta = crate::history::create_meta(&to, "deepseek", None, "Schema 3 session");
        meta.session_id = "old-session".into();
        let mut record = serde_json::to_value(meta).unwrap();
        record["type"] = json!("session.meta");
        fs::write(&transcript, format!("{record}\n")).unwrap();
        session_index::backfill(&to, true).unwrap();
        let rebuilt = Connection::open(to.join(DATABASE_FILENAME)).unwrap();
        let path = rebuilt
            .query_row(
                "SELECT path FROM sessions WHERE session_id = 'old-session'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(Path::new(&path), transcript);
    }

    #[test]
    fn task_session_rewrite_keeps_the_pretty_json_format() {
        let account = tempfile::tempdir().unwrap();
        let from = account.path().join(".orca");
        let to = account.path().join(".risso");
        let tasks = from.join("task-sessions/session/tasks.json");
        std::fs::create_dir_all(tasks.parent().unwrap()).unwrap();
        let source_path = from.join("operations/task.json");
        let source = serde_json::to_vec(&json!({
            "task": {"path": source_path.to_string_lossy()}
        }))
        .unwrap();
        std::fs::write(&tasks, source).unwrap();

        assert_eq!(
            rewrite_task_sessions(&from, &from, &to, &mut |_, _| {}, &mut |_| {}).unwrap(),
            1
        );

        let rewritten = std::fs::read_to_string(tasks).unwrap();
        assert!(rewritten.contains("\n  \"task\""), "{rewritten}");
        let expected = json!({"task": {"path": to.join("operations/task.json")}});
        assert_eq!(rewritten, serde_json::to_string_pretty(&expected).unwrap());
    }

    #[test]
    fn session_index_rewrite_updates_path_and_identity() {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let account = tempfile::tempdir_in(target).unwrap();
        let from = account.path().join(".orca");
        let to = account.path().join(".risso");
        std::fs::create_dir(&to).unwrap();
        let db = to.join("sessions-index.sqlite3");
        let connection = open_and_initialize_for_test(&db).unwrap();
        let uuid = "e16ab2c1-95c2-472a-a70e-d2d5ce283361";
        let quarantined = from.join("quarantined.jsonl");
        let quarantine_identity = storage_identity_for_path(&quarantined);
        let outside = account.path().join("elsewhere/outside.jsonl");
        for (path, session_id, identity, health) in [
            (
                from.join("a.jsonl"),
                uuid,
                storage_identity_for_path(&from.join("a.jsonl")),
                "healthy",
            ),
            (from.join("b.jsonl"), "older", String::new(), "healthy"),
            (
                outside.clone(),
                "outside",
                storage_identity_for_path(&outside),
                "healthy",
            ),
            (
                quarantined,
                quarantine_identity.as_str(),
                quarantine_identity.clone(),
                "quarantined",
            ),
        ] {
            let summary = json!({"path": path, "title": "t", "session_id": session_id, "storage_identity": identity});
            connection.execute(
                "INSERT INTO sessions (path, session_id, archived, title, created_at_ms, updated_at_ms, summary_json, storage_identity, health)
                 VALUES (?1, ?2, 0, 't', 1, 1, ?3, ?4, ?5)",
                params![path.to_string_lossy(), session_id, summary.to_string(), identity, health],
            ).unwrap();
        }
        let row_at = |connection: &Connection, path: &Path| {
            connection.query_row(
                "SELECT storage_identity, session_id, summary_json FROM sessions WHERE path = ?1",
                [path.to_string_lossy()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
            ).unwrap()
        };
        connection
            .execute(
                "INSERT INTO index_meta VALUES('backfill_complete', '1')",
                [],
            )
            .unwrap();
        let backfill_complete = || {
            connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM index_meta WHERE key = 'backfill_complete')",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap()
        };
        let outside_before = row_at(&connection, &outside);
        let mut progress = Vec::new();
        assert_eq!(
            rewrite_session_index(&to, &from, &to, false, &mut |done, total| progress
                .push((done, total)))
            .unwrap(),
            3
        );
        assert_eq!(progress.last(), Some(&(4, 4)));
        assert!(backfill_complete());
        assert_eq!(row_at(&connection, &outside), outside_before);
        let new_quarantine_identity = storage_identity_for_path(&to.join("quarantined.jsonl"));
        for (name, expected_session, expected_identity) in [
            (
                "a.jsonl",
                uuid,
                storage_identity_for_path(&to.join("a.jsonl")),
            ),
            ("b.jsonl", "older", String::new()),
            (
                "quarantined.jsonl",
                new_quarantine_identity.as_str(),
                new_quarantine_identity.clone(),
            ),
        ] {
            let path = to.join(name);
            let (identity, session_id, summary) = row_at(&connection, &path);
            let summary: Value = serde_json::from_str(&summary).unwrap();
            assert_eq!(identity, expected_identity);
            assert_eq!(session_id, expected_session);
            assert_eq!(summary["path"], json!(path));
            assert_eq!(summary["title"], "t");
            assert_eq!(summary["storage_identity"], expected_identity);
            assert_eq!(summary["session_id"], expected_session);
        }
        assert_eq!(
            rewrite_session_index(&to, &from, &to, true, &mut |_, _| {}).unwrap(),
            0
        );
        assert!(!backfill_complete());
    }
}
