use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use orca_core::config::AdditionalWorkingDirectory;
use orca_runtime::history::create_meta;
use orca_runtime::home_migration::{
    DISMISSED_FILE, HOME_MARKER_FILE, JOURNAL_FILE, MARKER_FILE, MigrationDirection,
    MigrationError, MigrationEvent, MigrationPaths, MigrationStatus, MigrationStep, PendingShape,
    dismiss, list_system_processes, migrate, migration_status_in, plan, repair, rollback,
};
use orca_runtime::thread_store::SessionWriter;
use rusqlite::Connection;
use serde_json::{Value, json};

const SESSION_FILE: &str = "sessions/2026/12/01/s1.jsonl";
const TASKS_FILE: &str = "task-sessions/s1/tasks.json";
const CONTINUATION_FILE: &str = "task-sessions/s1/continuations/c1.json";

fn no_processes() -> io::Result<Vec<(u32, String)>> {
    Ok(vec![])
}

fn an_orca_is_running() -> io::Result<Vec<(u32, String)>> {
    Ok(vec![(4182, "orca".into())])
}

fn no_env(_: &str) -> Option<OsString> {
    None
}

fn account_home() -> tempfile::TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target");
    tempfile::tempdir_in(target).unwrap()
}

#[cfg(unix)]
struct DirectoryModeGuard {
    directory: fs::File,
    original: fs::Permissions,
}

#[cfg(unix)]
impl DirectoryModeGuard {
    fn new(path: &Path) -> Self {
        let directory = fs::File::open(path).unwrap();
        let original = directory.metadata().unwrap().permissions();
        Self {
            directory,
            original,
        }
    }

    fn set_mode(&self, mode: u32) {
        use std::os::unix::fs::PermissionsExt;

        self.directory
            .set_permissions(fs::Permissions::from_mode(mode))
            .unwrap();
    }
}

#[cfg(unix)]
impl Drop for DirectoryModeGuard {
    fn drop(&mut self) {
        let _ = self.directory.set_permissions(self.original.clone());
    }
}

fn paths_in(account: &Path) -> MigrationPaths {
    MigrationPaths {
        from: account.join(".orca"),
        to: account.join(".risso"),
    }
}

fn write_file(home: &Path, relative: &str, contents: &[u8]) {
    let file = home.join(relative);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, contents).unwrap();
}

fn add_session(home: &Path, relative: &str, id: &str) {
    let cwd = home.join("workspace");
    let mut meta = create_meta(&cwd, "deepseek", None, "Example session");
    meta.session_id = id.into();
    meta.additional_working_directories = vec![AdditionalWorkingDirectory {
        path: home.join("additional"),
        source: "explicit".into(),
    }];
    let mut record = serde_json::to_value(meta).unwrap();
    record["type"] = json!("session.meta");
    write_file(home, relative, format!("{record}\n").as_bytes());
    // Opening the session for append invokes the production index initializer and upsert.
    SessionWriter::append_to_existing(home.join(relative)).unwrap();
}

fn task(home: &Path) -> Value {
    let path = home.join("operations/turn_1.children.json");
    json!({
        "budget_reservation": { "path": path },
        "subagent_launch_intent": {
            "cwd": home.join("workspace"),
            "request": { "budget_reservation": { "path": path } }
        },
        "error": format!("{} is locked by another process", home.join("task-sessions/s1").display())
    })
}

fn fixture(account: &Path) -> MigrationPaths {
    let paths = paths_in(account);
    write_file(&paths.from, "config.toml", b"# fixture\n");
    write_file(&paths.from, "history.jsonl", b"\"prompt\"\n");
    add_session(&paths.from, SESSION_FILE, "s1");
    write_file(
        &paths.from,
        TASKS_FILE,
        json!({"task-1": task(&paths.from)}).to_string().as_bytes(),
    );
    write_file(
        &paths.from,
        CONTINUATION_FILE,
        json!({"message": format!("Look at {}", paths.from.join("config.toml").display())})
            .to_string()
            .as_bytes(),
    );
    paths
}

fn session(home: &Path, id: &str) -> (PathBuf, Value) {
    let db = Connection::open(home.join("sessions-index.sqlite3")).unwrap();
    db.query_row(
        "SELECT path, summary_json FROM sessions WHERE session_id = ?1",
        [id],
        |row| {
            let path: String = row.get(0)?;
            let summary: String = row.get(1)?;
            Ok((PathBuf::from(path), serde_json::from_str(&summary).unwrap()))
        },
    )
    .unwrap()
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn assert_paths_match(actual: &MigrationPaths, expected: &MigrationPaths) {
    assert_eq!(actual.from, expected.from);
    assert_eq!(actual.to, expected.to);
}

fn assert_working_directories(summary: &Value, task: &Value, legacy: &Path) {
    let cwd = json!(legacy.join("workspace"));
    assert_eq!(summary["cwd"], cwd);
    assert_eq!(summary["runtime_workspace_roots"], json!([cwd]));
    assert_eq!(
        summary["additional_working_directories"][0]["path"],
        json!(legacy.join("additional"))
    );
    assert_eq!(task["subagent_launch_intent"]["cwd"], cwd);
}

fn write_journal(account: &Path, home: &Path, direction: MigrationDirection) {
    let paths = paths_in(account);
    let (from, to) = match direction {
        MigrationDirection::Forward => (paths.from, paths.to),
        MigrationDirection::Rollback => (paths.to, paths.from),
    };
    write_file(
        home,
        JOURNAL_FILE,
        json!({ "from": from, "to": to, "direction": direction, "startedAtMs": 1 })
            .to_string()
            .as_bytes(),
    );
}

#[test]
fn pending_until_migrated_then_not_needed() {
    let account = account_home();
    let paths = fixture(account.path());
    let MigrationStatus::Pending(pending, PendingShape::Absent) =
        migration_status_in(account.path(), &no_env)
    else {
        panic!("expected pending migration");
    };
    assert_paths_match(&pending, &paths);
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::NotNeeded
    ));
}

#[test]
fn migrate_moves_links_rewrites_and_marks() {
    let account = account_home();
    let paths = fixture(account.path());
    dismiss(&paths).unwrap();
    let config = fs::read(paths.from.join("config.toml")).unwrap();
    let history = fs::read(paths.from.join("history.jsonl")).unwrap();
    let transcript = fs::read(paths.from.join(SESSION_FILE)).unwrap();
    let old_task = read_json(&paths.from.join(TASKS_FILE));
    let continuation = fs::read(paths.from.join(CONTINUATION_FILE)).unwrap();
    let mut events = Vec::new();
    let report = migrate(&paths, no_processes, &mut |event| events.push(event)).unwrap();
    assert!(
        report.warnings.is_empty(),
        "migration warnings: {:?}",
        report.warnings
    );

    assert_eq!(fs::read(paths.to.join("config.toml")).unwrap(), config);
    assert_eq!(fs::read(paths.to.join("history.jsonl")).unwrap(), history);
    assert_eq!(fs::read(paths.to.join(SESSION_FILE)).unwrap(), transcript);
    assert!(paths.from.symlink_metadata().unwrap().is_symlink());
    #[cfg(unix)]
    assert_eq!(fs::read_link(&paths.from).unwrap(), Path::new(".risso"));
    assert_eq!(fs::read(paths.from.join("config.toml")).unwrap(), config);

    let (path, summary) = session(&paths.to, "s1");
    assert_eq!(path, paths.to.join(SESSION_FILE));
    assert_eq!(summary["path"], json!(path));
    let new_task = read_json(&paths.to.join(TASKS_FILE));
    let reservation = json!(paths.to.join("operations/turn_1.children.json"));
    assert_eq!(
        new_task["task-1"]["budget_reservation"]["path"],
        reservation
    );
    assert_eq!(
        new_task["task-1"]["subagent_launch_intent"]["request"]["budget_reservation"]["path"],
        reservation
    );
    assert_eq!(new_task["task-1"]["error"], old_task["task-1"]["error"]);
    assert_working_directories(&summary, &new_task["task-1"], &paths.from);
    assert_eq!(
        fs::read(paths.to.join(CONTINUATION_FILE)).unwrap(),
        continuation
    );
    let marker = read_json(&paths.to.join(MARKER_FILE));
    assert_eq!(marker["state"], "done");
    assert!(marker["migratedAtMs"].as_u64().unwrap() >= marker["startedAtMs"].as_u64().unwrap());
    assert!(!paths.to.join(JOURNAL_FILE).exists());
    assert!(paths.to.join(HOME_MARKER_FILE).is_file());
    assert!(!paths.to.join(DISMISSED_FILE).exists());
    assert_eq!(
        (report.sessions_rewritten, report.task_files_rewritten),
        (1, 1)
    );
    assert!(report.linked_legacy);
    assert!(report.warnings.is_empty());

    use MigrationStep::*;
    let mut completed_steps = Vec::new();
    let mut active_step = None;
    for event in events {
        match event {
            MigrationEvent::StepStarted(step) => assert!(active_step.replace(step).is_none()),
            MigrationEvent::StepFinished(step) => {
                assert_eq!(active_step.take(), Some(step));
                completed_steps.push(step);
            }
            MigrationEvent::Progress { step, done, total } => {
                assert_eq!(active_step, Some(step));
                assert_eq!((done, total), (1, 1));
            }
            MigrationEvent::Warning { .. } => panic!("unexpected warning"),
        }
    }
    assert_eq!(
        completed_steps,
        [
            CheckProcesses,
            MoveHome,
            LinkLegacy,
            RewriteSessionIndex,
            RewriteTaskSessions,
            Finish
        ]
    );
    let counts = plan(&paths).unwrap();
    assert_eq!(
        (counts.sessions_to_rewrite, counts.task_files_to_rewrite),
        (0, 0)
    );
}

#[test]
fn running_process_blocks_and_changes_nothing() {
    let account = account_home();
    let paths = fixture(account.path());
    let error = migrate(&paths, an_orca_is_running, &mut |_| {}).unwrap_err();
    let MigrationError::Running(processes) = error else {
        panic!("expected running process, got {error:?}");
    };
    assert_eq!(processes.len(), 1);
    assert_eq!(
        (processes[0].pid, processes[0].name.as_str()),
        (4182, "orca")
    );
    assert!(paths.from.symlink_metadata().unwrap().is_dir());
    assert!(!paths.from.join(JOURNAL_FILE).exists());
    assert!(!paths.to.exists());
}

#[test]
fn interrupted_migration_is_incomplete_and_finishes_on_rerun() {
    let account = account_home();
    let paths = fixture(account.path());
    fs::rename(&paths.from, &paths.to).unwrap();
    write_journal(account.path(), &paths.to, MigrationDirection::Forward);
    let MigrationStatus::Incomplete {
        paths: pending,
        direction: MigrationDirection::Forward,
    } = migration_status_in(account.path(), &no_env)
    else {
        panic!("expected an incomplete forward migration");
    };
    assert_paths_match(&pending, &paths);
    let counts = plan(&paths).unwrap();
    assert_eq!(
        (counts.sessions_to_rewrite, counts.task_files_to_rewrite),
        (1, 1)
    );
    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(
        (report.sessions_rewritten, report.task_files_rewritten),
        (1, 1)
    );
    assert_eq!(read_json(&paths.to.join(MARKER_FILE))["startedAtMs"], 1);
    assert!(!paths.to.join(JOURNAL_FILE).exists());
    assert_eq!(session(&paths.to, "s1").0, paths.to.join(SESSION_FILE));
}

#[test]
fn a_forward_journal_before_the_move_is_resumable() {
    let account = account_home();
    let paths = fixture(account.path());
    write_journal(account.path(), &paths.from, MigrationDirection::Forward);
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::Incomplete {
            direction: MigrationDirection::Forward,
            ..
        }
    ));
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(read_json(&paths.to.join(MARKER_FILE))["startedAtMs"], 1);
}

#[cfg(unix)]
#[test]
fn a_failed_forward_rename_removes_the_source_journal() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    for dismissed in [false, true] {
        let account = account_home();
        let paths = paths_in(account.path());
        fs::create_dir(&paths.from).unwrap();
        if dismissed {
            dismiss(&paths).unwrap();
        }
        let permissions = DirectoryModeGuard::new(account.path());
        permissions.set_mode(0o500);
        let result = migrate(&paths, no_processes, &mut |_| {});
        drop(permissions);
        let error = result.unwrap_err();
        assert!(matches!(
            &error,
            MigrationError::PathIo {
                step: MigrationStep::MoveHome,
                path,
                ..
            } if path == account.path()
        ));
        assert!(error.to_string().starts_with("Move home at "));
        assert!(!paths.from.join(JOURNAL_FILE).exists());
        assert!(!paths.from.join(HOME_MARKER_FILE).exists());
        assert!(matches!(
            (dismissed, migration_status_in(account.path(), &no_env)),
            (false, MigrationStatus::Pending(..)) | (true, MigrationStatus::Dismissed(..))
        ));
    }
}

#[test]
fn an_unparseable_task_file_is_skipped_with_a_warning() {
    let account = account_home();
    let paths = fixture(account.path());
    let source = paths
        .from
        .join("task-sessions")
        .join("bad")
        .join("tasks.json");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, b"not json").unwrap();
    let destination = paths
        .to
        .join("task-sessions")
        .join("bad")
        .join("tasks.json");
    let planned = plan(&paths).unwrap();
    assert_eq!(planned.task_files_to_rewrite, 1);
    assert_eq!(planned.warnings.len(), 1);
    let expected_source = ordinary_path(&source);
    assert!(
        planned.warnings[0].contains(&expected_source),
        "warning: {:?}\nexpected: {expected_source}",
        planned.warnings
    );
    let mut events = Vec::new();
    let report = migrate(&paths, no_processes, &mut |event| events.push(event)).unwrap();
    assert_eq!(report.task_files_rewritten, 1);
    let expected_destination = ordinary_path(&destination);
    assert!(
        events.iter().any(|event| matches!(event, MigrationEvent::Warning { step: MigrationStep::RewriteTaskSessions, message } if message.contains(&expected_destination))),
        "events: {events:?}\nexpected: {expected_destination}"
    );
}

fn ordinary_path(path: &Path) -> String {
    let text = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        text.replace("\\\\?\\UNC\\", "\\\\").replace("\\\\?\\", "")
    }
    #[cfg(not(windows))]
    {
        text
    }
}

#[test]
fn interrupted_migration_preserves_a_recreated_legacy_home() {
    let account = account_home();
    let paths = fixture(account.path());
    fs::rename(&paths.from, &paths.to).unwrap();
    write_journal(account.path(), &paths.to, MigrationDirection::Forward);
    write_file(&paths.from, "config.toml", b"created by an older Orca");

    write_file(&paths.from, "older-only", b"older data");
    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(
        fs::read(paths.to.join("config.toml")).unwrap(),
        b"# fixture\n"
    );
    assert_eq!(
        fs::read(&report.merge_clashes[0].backup_path).unwrap(),
        b"created by an older Orca"
    );
    assert_eq!(
        report.merge_clashes[0].relative_path,
        Path::new("config.toml")
    );
    assert_eq!(
        fs::read(paths.to.join("older-only")).unwrap(),
        b"older data"
    );
    assert!(report.linked_legacy);
    assert!(paths.to.join(MARKER_FILE).exists());
    assert!(!paths.to.join(JOURNAL_FILE).exists());
}

#[cfg(unix)]
#[test]
fn rollback_preserves_a_legacy_link_to_another_home() {
    let account = account_home();
    let paths = fixture(account.path());
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    remove_legacy_link(&paths.from);
    let other = account.path().join("another-home");
    fs::create_dir(&other).unwrap();
    platform_link_legacy_to(&other, &paths.from);

    assert!(matches!(
        rollback(account.path(), no_processes, &mut |_| {}),
        Err(MigrationError::Conflict(path)) if path == paths.from
    ));
    assert_eq!(fs::read_link(&paths.from).unwrap(), other);
    assert!(paths.to.join(MARKER_FILE).exists());
    assert!(!paths.to.join(JOURNAL_FILE).exists());
}

#[cfg(unix)]
fn platform_link_legacy_to(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn rollback_restores_the_orca_home() {
    let account = account_home();
    let paths = fixture(account.path());
    let original = session(&paths.from, "s1");
    let task = read_json(&paths.from.join(TASKS_FILE));
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    let report = rollback(account.path(), no_processes, &mut |_| {}).unwrap();
    assert_eq!(
        (report.sessions_rewritten, report.task_files_rewritten),
        (1, 1)
    );
    assert!(!report.linked_legacy);
    assert!(paths.from.symlink_metadata().unwrap().is_dir());
    assert_eq!(session(&paths.from, "s1"), original);
    assert_eq!(read_json(&paths.from.join(TASKS_FILE)), task);
    assert!(!paths.to.exists());
    assert!(!paths.from.join(JOURNAL_FILE).exists());
    assert!(!paths.from.join(MARKER_FILE).exists());
    assert!(paths.from.join(DISMISSED_FILE).exists());
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::Dismissed(..)
    ));
}

#[test]
fn interrupted_rollback_is_incomplete_and_finishes_on_rerun() {
    let account = account_home();
    let paths = fixture(account.path());
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    remove_legacy_link(&paths.from);
    fs::rename(&paths.to, &paths.from).unwrap();
    write_journal(account.path(), &paths.from, MigrationDirection::Rollback);
    let MigrationStatus::Incomplete {
        paths: pending,
        direction: MigrationDirection::Rollback,
    } = migration_status_in(account.path(), &no_env)
    else {
        panic!("expected an incomplete rollback");
    };
    assert_paths_match(&pending, &paths);
    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(
        (report.sessions_rewritten, report.task_files_rewritten),
        (1, 1)
    );
    assert_eq!(session(&paths.from, "s1").0, paths.from.join(SESSION_FILE));
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::Dismissed(..)
    ));
}

#[test]
fn blank_risso_home_still_allows_default_home_migration() {
    let account = account_home();
    fs::create_dir(account.path().join(".orca")).unwrap();
    for blank in ["", "  "] {
        let env = |name: &str| match name {
            "RISSO_HOME" => Some(blank.into()),
            "ORCA_HOME" => Some("/x".into()),
            _ => None,
        };
        assert!(matches!(
            migration_status_in(account.path(), &env),
            MigrationStatus::Pending(..)
        ));
    }
}

#[test]
fn env_homes_never_need_migration() {
    let account = account_home();
    let paths = paths_in(account.path());
    fs::create_dir(&paths.from).unwrap();
    for key in ["ORCA_HOME", "RISSO_HOME"] {
        let env =
            |name: &str| (name == key).then(|| account.path().join("override").into_os_string());
        assert!(matches!(
            migration_status_in(account.path(), &env),
            MigrationStatus::NotNeeded
        ));
    }
    assert!(matches!(
        migration_status_in(account.path(), &|_| Some(OsString::new())),
        MigrationStatus::Pending(..)
    ));
}

#[test]
fn pending_and_dismissed_keep_each_destination_shape() {
    for shape in [
        PendingShape::Absent,
        PendingShape::Empty,
        PendingShape::Stray,
        PendingShape::RissoHome,
    ] {
        let account = account_home();
        let paths = paths_in(account.path());
        fs::create_dir(&paths.from).unwrap();
        match shape {
            PendingShape::Absent => {}
            PendingShape::Empty => fs::create_dir(&paths.to).unwrap(),
            PendingShape::Stray => write_file(&paths.to, "config.toml", b"stray"),
            PendingShape::RissoHome => write_file(&paths.to, HOME_MARKER_FILE, b""),
        }
        assert!(
            matches!(migration_status_in(account.path(), &no_env), MigrationStatus::Pending(_, actual) if actual == shape)
        );
        dismiss(&paths).unwrap();
        assert!(
            matches!(migration_status_in(account.path(), &no_env), MigrationStatus::Dismissed(_, actual) if actual == shape)
        );
    }
}

#[test]
fn a_file_at_risso_is_a_conflict_and_migrate_refuses() {
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "config.toml", b"old");
    fs::write(&paths.to, b"obstruction").unwrap();
    let MigrationStatus::Conflict(conflict) = migration_status_in(account.path(), &no_env) else {
        panic!("expected a conflict");
    };
    assert_paths_match(&conflict, &paths);
    assert!(
        matches!(migrate(&paths, no_processes, &mut |_| {}), Err(MigrationError::Conflict(path)) if path == paths.to)
    );
    assert!(!paths.from.join(JOURNAL_FILE).exists());
    assert_eq!(fs::read(paths.from.join("config.toml")).unwrap(), b"old");
    assert_eq!(fs::read(&paths.to).unwrap(), b"obstruction");
}

#[cfg(unix)]
#[test]
fn broken_links_and_links_to_files_are_conflicts() {
    let account = account_home();
    let paths = paths_in(account.path());
    fs::create_dir(&paths.from).unwrap();
    let target = account.path().join("target-file");
    platform_link_legacy_to(&target, &paths.to);
    for broken in [true, false] {
        if !broken {
            fs::write(&target, b"file").unwrap();
        }
        assert!(matches!(
            migration_status_in(account.path(), &no_env),
            MigrationStatus::Conflict(_)
        ));
        assert!(
            matches!(migrate(&paths, no_processes, &mut |_| {}), Err(MigrationError::Conflict(path)) if path == paths.to)
        );
    }
}

#[cfg(unix)]
#[test]
fn a_legacy_symlink_to_external_data_is_not_a_migration_candidate() {
    let account = account_home();
    let paths = paths_in(account.path());
    let external = account.path().join("dotfiles/orca-home");
    fs::create_dir_all(&external).unwrap();
    platform_link_legacy_to(&external, &paths.from);
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::NotNeeded
    ));
    let report =
        orca_runtime::diagnostics::check_home_migration_in(account.path(), &no_env, "orca");
    assert!(
        report
            .detail
            .contains("~/.orca links to ~/dotfiles/orca-home")
    );
    assert!(
        report
            .detail
            .contains("Set RISSO_HOME or move the folder to switch")
    );
}

#[cfg(unix)]
#[test]
fn the_compatibility_link_is_not_an_external_legacy_home() {
    let account = account_home();
    let paths = fixture(account.path());
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::NotNeeded
    ));
}

#[test]
fn empty_risso_dir_does_not_block() {
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "config.toml", b"old");
    fs::create_dir(&paths.to).unwrap();
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::Pending(..)
    ));
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(fs::read(paths.to.join("config.toml")).unwrap(), b"old");
}

#[test]
fn dismiss_marks_and_status_reports_dismissed() {
    let account = account_home();
    let paths = paths_in(account.path());
    fs::create_dir(&paths.from).unwrap();
    dismiss(&paths).unwrap();
    let MigrationStatus::Dismissed(dismissed, PendingShape::Absent) =
        migration_status_in(account.path(), &no_env)
    else {
        panic!("expected a dismissed migration");
    };
    assert_paths_match(&dismissed, &paths);
    assert!(paths.from.join(DISMISSED_FILE).is_file());
    assert!(!paths.to.exists());
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::NotNeeded
    ));
}

#[test]
fn plan_counts_without_touching_anything() {
    let account = account_home();
    let paths = fixture(account.path());
    let index = paths.from.join("sessions-index.sqlite3");
    let index_wal = index.with_extension("sqlite3-wal");
    let index_shm = index.with_extension("sqlite3-shm");
    let connection = Connection::open(&index).unwrap();
    let busy: i64 = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .unwrap();
    assert_eq!(busy, 0);
    drop(connection);
    assert!(!index_wal.exists());
    assert!(!index_shm.exists());

    let before = home_file_snapshot(&paths.from);
    let plan = plan(&paths).unwrap();
    assert_paths_match(&plan.paths, &paths);
    assert_eq!(
        (plan.sessions_to_rewrite, plan.task_files_to_rewrite),
        (1, 1)
    );
    assert_eq!(home_file_snapshot(&paths.from), before);
    assert!(!index_wal.exists());
    assert!(!index_shm.exists());
    assert!(!paths.to.exists());
}

fn home_file_snapshot(home: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = walkdir::WalkDir::new(home)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| (entry.path().to_path_buf(), fs::read(entry.path()).unwrap()))
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    files
}

#[test]
fn plan_counts_without_changing_migration_data() {
    let account = account_home();
    let paths = fixture(account.path());
    let index_wal = paths.from.join("sessions-index.sqlite3-wal");
    let index_shm = paths.from.join("sessions-index.sqlite3-shm");
    assert!(index_wal.is_file());
    assert!(index_shm.is_file());
    let snapshot = || {
        let mut files = home_file_snapshot(&paths.from);
        // SQLite can update the transient WAL index while reading a snapshot.
        files.retain(|(path, _)| path != &index_shm);
        files
    };
    let before = snapshot();
    let plan = plan(&paths).unwrap();
    assert_paths_match(&plan.paths, &paths);
    assert_eq!(
        (plan.sessions_to_rewrite, plan.task_files_to_rewrite),
        (1, 1)
    );
    assert_eq!(snapshot(), before);
    assert!(index_shm.is_file());
    assert!(!paths.to.exists());
}

fn remove_legacy_link(path: &Path) {
    #[cfg(unix)]
    fs::remove_file(path).unwrap();
    #[cfg(windows)]
    fs::remove_dir(path).unwrap();
}

#[test]
fn repair_rebases_records_written_through_the_legacy_link() {
    let account = account_home();
    let paths = fixture(account.path());
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    let legacy_session = "sessions/2026/12/01/s2.jsonl";
    add_session(&paths.from, legacy_session, "s2");
    let mut tasks = read_json(&paths.from.join(TASKS_FILE));
    tasks["task-2"] = task(&paths.from);
    write_file(&paths.from, TASKS_FILE, tasks.to_string().as_bytes());

    let pending = plan(&paths).unwrap();
    assert_eq!(
        (pending.sessions_to_rewrite, pending.task_files_to_rewrite),
        (1, 1)
    );
    remove_legacy_link(&paths.from);
    let report = repair(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(
        (report.sessions_rewritten, report.task_files_rewritten),
        (1, 1)
    );
    assert!(report.linked_legacy);
    assert!(paths.from.symlink_metadata().unwrap().is_symlink());
    assert_eq!(
        fs::read(paths.from.join("config.toml")).unwrap(),
        b"# fixture\n"
    );
    let tasks = read_json(&paths.to.join(TASKS_FILE));
    for (session_id, relative, task_id) in [
        ("s1", SESSION_FILE, "task-1"),
        ("s2", legacy_session, "task-2"),
    ] {
        let (path, summary) = session(&paths.to, session_id);
        assert_eq!(path, paths.to.join(relative));
        assert_eq!(summary["path"], json!(path));
        assert_eq!(
            tasks[task_id]["budget_reservation"]["path"],
            json!(paths.to.join("operations/turn_1.children.json"))
        );
        assert_working_directories(&summary, &tasks[task_id], &paths.from);
    }
    let pending = plan(&paths).unwrap();
    assert_eq!(
        (pending.sessions_to_rewrite, pending.task_files_to_rewrite),
        (0, 0)
    );
    let report = repair(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(
        (report.sessions_rewritten, report.task_files_rewritten),
        (0, 0)
    );
}

#[test]
fn repair_checks_processes_before_requiring_the_marker() {
    let account = account_home();
    let paths = paths_in(account.path());
    assert!(matches!(
        repair(&paths, an_orca_is_running, &mut |_| {}),
        Err(MigrationError::Running(_))
    ));
    assert!(matches!(
        repair(&paths, no_processes, &mut |_| {}),
        Err(MigrationError::NotMigrated)
    ));
}

#[test]
fn repair_merges_duplicate_index_paths_for_the_same_session() {
    let account = account_home();
    let paths = fixture(account.path());
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    add_session(&paths.from, SESSION_FILE, "s1");
    let db_path = paths.to.join("sessions-index.sqlite3");
    let db = Connection::open(&db_path).unwrap();
    db.execute(
        "UPDATE sessions SET updated_at_ms = 9223372036854775807, title = 'New title' WHERE path = ?1",
        [paths.from.join(SESSION_FILE).to_string_lossy()],
    ).unwrap();
    drop(db);
    assert_eq!(plan(&paths).unwrap().sessions_to_rewrite, 1);
    assert_eq!(
        repair(&paths, no_processes, &mut |_| {})
            .unwrap()
            .sessions_rewritten,
        1
    );
    let db = Connection::open(db_path).unwrap();
    let (count, path, title) = db
        .query_row("SELECT COUNT(*), path, title FROM sessions", [], |row| {
            Ok((
                row.get::<_, u64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .unwrap();
    assert_eq!(
        (count, PathBuf::from(path), title.as_str()),
        (1, paths.to.join(SESSION_FILE), "New title")
    );
}

#[test]
#[cfg_attr(
    not(windows),
    ignore = "requires access to the system process table outside the sandbox"
)]
fn real_process_lister_includes_current_process() {
    let processes = list_system_processes().unwrap();
    assert!(
        processes
            .iter()
            .any(|(pid, name)| *pid == std::process::id() && !name.is_empty())
    );
}

#[test]
fn merge_lists_both_session_indexes_and_preserves_clashes_in_either_direction() {
    use orca_core::home::{default_home_in, install_test_orca_home};
    use orca_runtime::thread_store::list_sessions;

    for case_b in [false, true] {
        let account = account_home();
        let paths = fixture(account.path());
        let (winner, loser) = if case_b {
            (&paths.to, &paths.from)
        } else {
            (&paths.from, &paths.to)
        };
        let other_session = "sessions/2026/12/02/s2.jsonl";
        add_session(&paths.to, other_session, "s2");
        if case_b {
            write_file(&paths.to, HOME_MARKER_FILE, b"");
        }
        write_file(winner, "nested/common/shared", b"winner");
        write_file(loser, "nested/common/shared", b"loser");
        write_file(loser, "nested/common/moved", b"moved");
        write_file(winner, "file-dir", b"winner-file");
        write_file(loser, "file-dir/child", b"loser-child");
        write_file(loser, DISMISSED_FILE, b"");
        write_file(loser, JOURNAL_FILE, b"old unused journal");
        // Keep both original sidecars. The winner's index remains the active index.
        write_file(loser, "sessions-index.sqlite3-wal", b"backup WAL");
        write_file(loser, "sessions-index.sqlite3-shm", b"backup SHM");
        #[cfg(unix)]
        {
            platform_link_legacy_to(Path::new("does-not-exist"), &loser.join("nested/dangling"));
            platform_link_legacy_to(Path::new("nested"), &winner.join("dir-link"));
            write_file(loser, "dir-link/child", b"not followed");
        }
        assert_eq!(&default_home_in(account.path()), winner);
        let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
        let backup = &report.merge_backups[0];
        assert_eq!(report.merge_clashes.len(), if cfg!(unix) { 6 } else { 5 });
        for clash in &report.merge_clashes {
            assert_eq!(clash.backup_path, backup.join(&clash.relative_path));
            assert!(clash.backup_path.exists());
        }
        assert_eq!(
            fs::read(paths.to.join("nested/common/shared")).unwrap(),
            b"winner"
        );
        assert_eq!(
            fs::read(paths.to.join("nested/common/moved")).unwrap(),
            b"moved"
        );
        assert_eq!(
            fs::read(backup.join("file-dir/child")).unwrap(),
            b"loser-child"
        );
        for reserved in [
            JOURNAL_FILE,
            DISMISSED_FILE,
            "sessions-index.sqlite3-wal",
            "sessions-index.sqlite3-shm",
        ] {
            assert!(backup.join(reserved).is_file(), "{reserved}");
        }
        #[cfg(unix)]
        assert_eq!(
            fs::read_link(paths.to.join("nested/dangling")).unwrap(),
            Path::new("does-not-exist")
        );
        assert_eq!(session(&paths.to, "s1").0, paths.to.join(SESSION_FILE));
        assert_eq!(session(&paths.to, "s2").0, paths.to.join(other_session));
        install_test_orca_home(Some(paths.to.clone()));
        let listed = list_sessions(20);
        install_test_orca_home(None);
        let listed = listed.unwrap();
        for id in ["s1", "s2"] {
            assert!(
                listed.iter().any(|summary| summary.session_id == id),
                "{id} is missing"
            );
        }
        let check =
            orca_runtime::diagnostics::check_home_migration_in(account.path(), &no_env, "orca");
        assert!(
            check
                .detail
                .contains("Clash: nested/common/shared saved at ~/.risso/merge-backups/"),
            "{}",
            check.detail
        );
        let undone = rollback(account.path(), no_processes, &mut |_| {}).unwrap();
        let restored_backup = paths.from.join("merge-backups");
        assert_eq!(undone.merge_backups.len(), report.merge_backups.len());
        assert!(
            restored_backup
                .join(backup.file_name().unwrap())
                .join("nested/common/shared")
                .is_file()
        );
        assert!(paths.from.join("nested/common/moved").is_file());
        assert!(!paths.from.join(HOME_MARKER_FILE).exists());
        assert!(!paths.to.exists());
        let check =
            orca_runtime::diagnostics::check_home_migration_in(account.path(), &no_env, "orca");
        assert!(
            check
                .detail
                .contains("Clash: nested/common/shared saved at ~/.orca/merge-backups/")
        );
        let remigrated = migrate(&paths, no_processes, &mut |_| {}).unwrap();
        assert!(remigrated.merge_backups.is_empty());
        let check =
            orca_runtime::diagnostics::check_home_migration_in(account.path(), &no_env, "orca");
        assert!(
            check
                .detail
                .contains("Clash: nested/common/shared saved at ~/.risso/merge-backups/"),
            "{}",
            check.detail
        );
    }
}

#[test]
fn merge_resumes_after_each_new_step_in_both_directions() {
    for winner_is_risso in [false, true] {
        for crash_after in [MigrationStep::MergeHomes, MigrationStep::BackupMerge] {
            let account = account_home();
            let paths = paths_in(account.path());
            if winner_is_risso {
                write_file(&paths.to, HOME_MARKER_FILE, b"");
            }
            let (winner, loser) = if winner_is_risso {
                (&paths.to, &paths.from)
            } else {
                (&paths.from, &paths.to)
            };
            write_file(winner, "clash", b"winner");
            write_file(loser, "clash", b"loser");
            write_file(loser, "moved", b"moved");
            let planned = plan(&paths).unwrap().merge.unwrap();
            assert_eq!((planned.entries, planned.clashes), (1, 1));
            assert!(planned.backup.is_some());
            let stopped = std::panic::catch_unwind(|| {
                let _ = migrate(&paths, no_processes, &mut |event| {
                    if matches!(event, MigrationEvent::StepFinished(step) if step == crash_after) {
                        panic!("stop after {crash_after:?}");
                    }
                });
            });
            assert!(stopped.is_err());
            assert!(matches!(
                migration_status_in(account.path(), &no_env),
                MigrationStatus::Incomplete {
                    direction: MigrationDirection::Forward,
                    ..
                }
            ));
            let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
            assert_eq!(report.merge_clashes.len(), 1);
            assert_eq!(
                fs::read(&report.merge_clashes[0].backup_path).unwrap(),
                b"loser"
            );
            assert_eq!(fs::read(paths.to.join("moved")).unwrap(), b"moved");
            assert_eq!(fs::read(paths.to.join("clash")).unwrap(), b"winner");
        }
    }
}

#[test]
fn merge_removes_an_empty_loser_and_creates_no_backup() {
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "nested/old", b"old");
    write_file(&paths.to, "nested/new", b"new");
    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert!(report.merge_backups.is_empty());
    assert!(paths.to.join("nested/new").is_file());
    assert!(paths.to.join("nested/old").is_file());
    assert!(paths.from.symlink_metadata().unwrap().is_symlink());
}

#[test]
fn merge_recovers_a_backup_rename_that_preceded_the_journal_update() {
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "config.toml", b"orca");
    write_file(&paths.to, "config.toml", b"stray");
    let stopped = std::panic::catch_unwind(|| {
        let _ = migrate(&paths, no_processes, &mut |event| {
            if matches!(
                event,
                MigrationEvent::StepStarted(MigrationStep::BackupMerge)
            ) {
                let journal = read_json(&paths.from.join(JOURNAL_FILE));
                let backup = Path::new(journal["merges"][0]["backup"].as_str().unwrap());
                fs::rename(&paths.to, backup).unwrap();
                panic!("stop before marking the backup rename complete");
            }
        });
    });
    assert!(stopped.is_err());
    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(report.merge_backups.len(), 1);
    assert_eq!(
        fs::read(&report.merge_clashes[0].backup_path).unwrap(),
        b"stray"
    );
    assert_eq!(fs::read(paths.to.join("config.toml")).unwrap(), b"orca");
}

#[cfg(unix)]
#[test]
fn an_unmarked_risso_directory_link_is_a_conflict() {
    let account = account_home();
    let paths = paths_in(account.path());
    fs::create_dir(&paths.from).unwrap();
    let target = account.path().join("stray-target");
    fs::create_dir(&target).unwrap();
    platform_link_legacy_to(&target, &paths.to);
    assert!(matches!(
        migration_status_in(account.path(), &no_env),
        MigrationStatus::Conflict(_)
    ));
}

#[cfg(unix)]
#[test]
fn merge_resumes_after_a_mid_walk_crash() {
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "old-a", b"a");
    write_file(&paths.from, "old-b", b"b");
    write_file(&paths.to, "new", b"new");
    let stopped = std::panic::catch_unwind(|| {
        let _ = migrate(&paths, no_processes, &mut |event| {
            if matches!(
                event,
                MigrationEvent::StepStarted(MigrationStep::MergeHomes)
            ) {
                fs::rename(paths.to.join("new"), paths.from.join("new")).unwrap();
                panic!("stop after the first walk entry");
            }
        });
    });
    assert!(stopped.is_err());
    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(fs::read(paths.to.join("new")).unwrap(), b"new");
    assert_eq!(fs::read(paths.to.join("old-a")).unwrap(), b"a");
    assert_eq!(fs::read(paths.to.join("old-b")).unwrap(), b"b");
    assert!(report.merge_backups.is_empty());
}

#[test]
fn sqlite_companions_stay_with_a_clashing_database_at_nested_depth() {
    let account = account_home();
    let paths = paths_in(account.path());
    write_sqlite(&paths.from.join("goals.sqlite3"), "winner");
    write_sqlite(&paths.to.join("goals.sqlite3"), "loser");
    write_file(&paths.to, "goals.sqlite3-wal", b"loser wal");
    write_file(&paths.to, "goals.sqlite3-shm", b"loser shm");
    write_sqlite(
        &paths.from.join("nested/memory/index.sqlite3"),
        "winner nested",
    );
    write_sqlite(
        &paths.to.join("nested/memory/index.sqlite3"),
        "loser nested",
    );
    write_file(&paths.to, "nested/memory/index.sqlite3-wal", b"nested wal");
    write_file(&paths.to, "nested/memory/index.sqlite3-shm", b"nested shm");
    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
    let backup = &report.merge_backups[0];
    assert_eq!(read_sqlite_value(&paths.to.join("goals.sqlite3")), "winner");
    assert_eq!(
        read_sqlite_value(&paths.to.join("nested/memory/index.sqlite3")),
        "winner nested"
    );
    for path in [
        "goals.sqlite3",
        "goals.sqlite3-wal",
        "goals.sqlite3-shm",
        "nested/memory/index.sqlite3",
        "nested/memory/index.sqlite3-wal",
        "nested/memory/index.sqlite3-shm",
    ] {
        assert!(backup.join(path).is_file(), "{path}");
    }
}

fn write_sqlite(path: &Path, value: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = Connection::open(path).unwrap();
    db.execute("CREATE TABLE values_table(value TEXT)", [])
        .unwrap();
    db.execute("INSERT INTO values_table(value) VALUES (?1)", [value])
        .unwrap();
}

fn read_sqlite_value(path: &Path) -> String {
    let db = Connection::open(path).unwrap();
    db.query_row("SELECT value FROM values_table", [], |row| row.get(0))
        .unwrap()
}

#[cfg(unix)]
#[test]
fn loser_only_private_directory_keeps_mode_after_case_a_merge() {
    use std::os::unix::fs::PermissionsExt;
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "existing", b"winner");
    fs::create_dir_all(paths.to.join("acp")).unwrap();
    fs::set_permissions(paths.to.join("acp"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(paths.to.join("acp/socket"), b"fixture").unwrap();
    migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(
        fs::metadata(paths.to.join("acp"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}

#[cfg(unix)]
#[test]
fn orphan_companion_forces_walk_and_preserves_created_directory_modes() {
    use std::os::unix::fs::PermissionsExt;
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "winner", b"winner");
    let nested = paths.to.join("private/deep");
    fs::create_dir_all(&nested).unwrap();
    fs::set_permissions(paths.to.join("private"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(nested.join("moved.txt"), b"moved").unwrap();
    fs::write(nested.join("goals.sqlite3-wal"), b"orphan").unwrap();
    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
    assert_eq!(
        fs::read(paths.to.join("private/deep/moved.txt")).unwrap(),
        b"moved"
    );
    assert_eq!(
        fs::metadata(paths.to.join("private"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(paths.to.join("private/deep"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let backup = &report.merge_backups[0];
    assert!(backup.join("private/deep/goals.sqlite3-wal").is_file());
}

#[cfg(unix)]
#[test]
fn existing_winner_directories_keep_their_modes_during_an_orphan_companion_walk() {
    use std::os::unix::fs::PermissionsExt;
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "winner", b"winner");
    fs::create_dir_all(paths.from.join("private/deep")).unwrap();
    fs::set_permissions(
        paths.from.join("private"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::set_permissions(
        paths.from.join("private/deep"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let nested = paths.to.join("private/deep");
    fs::create_dir_all(&nested).unwrap();
    fs::set_permissions(paths.to.join("private"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(nested.join("moved.txt"), b"moved").unwrap();
    fs::write(nested.join("goals.sqlite3-wal"), b"orphan").unwrap();

    let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();

    for directory in ["private", "private/deep"] {
        assert_eq!(
            fs::metadata(paths.from.join(directory))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
    }
    assert!(
        report.merge_backups[0]
            .join("private/deep/goals.sqlite3-wal")
            .is_file()
    );
}

#[test]
fn directory_named_daily_journal_is_ordinary_data() {
    for both in [false, true] {
        let account = account_home();
        let paths = paths_in(account.path());
        write_file(&paths.from, "winner", b"winner");
        write_file(&paths.to, "skills/daily-journal/entry", b"loser");
        if both {
            write_file(&paths.from, "skills/daily-journal/other", b"winner");
        }
        let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
        assert!(paths.to.join("skills/daily-journal/entry").is_file());
        if both {
            assert!(report.merge_clashes.is_empty());
        }
    }
}

#[test]
fn nested_probe_named_user_data_moves_into_the_home() {
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "common/winner", b"winner");
    write_file(
        &paths.to,
        "common/.risso-migration-probe-nested",
        b"user data",
    );

    migrate(&paths, no_processes, &mut |_| {}).unwrap();

    assert_eq!(
        fs::read(paths.to.join("common/.risso-migration-probe-nested")).unwrap(),
        b"user data"
    );
}

#[test]
fn plan_counts_loser_only_directories_as_top_level_entries() {
    let account = account_home();
    let paths = paths_in(account.path());
    write_file(&paths.from, "winner", b"winner");
    for directory in 0..5 {
        for file in 0..200 {
            write_file(&paths.to, &format!("dir-{directory}/file-{file}"), b"data");
        }
    }
    let merge = plan(&paths).unwrap().merge.unwrap();
    assert_eq!(merge.entries, 5);
}
