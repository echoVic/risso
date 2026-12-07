//! The CLI for moving, repairing, or rolling back the default home.

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;

use chrono::{DateTime, Local, Utc};
use orca_core::brand::{HOME_DIR_NAME, LEGACY_HOME_DIR_NAME};
use orca_core::home::{default_home_in, home_override_with};
use serde::Deserialize;

use crate::home_migration::{
    self, MARKER_FILE, MigrationDirection, MigrationError, MigrationEvent, MigrationPaths,
    MigrationPlan, MigrationReport, MigrationStatus, MigrationStep, ProcessLister,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct MigrateRequest {
    pub yes: bool,
    pub dry_run: bool,
    pub rollback: bool,
}

pub fn run(request: MigrateRequest) -> i32 {
    let Some(account_home) = dirs::home_dir() else {
        eprintln!("Cannot resolve the account home.");
        return 1;
    };
    let stdin = io::stdin();
    run_in(
        &account_home,
        &|name| std::env::var_os(name),
        request,
        home_migration::list_system_processes,
        stdin.is_terminal(),
        &mut stdin.lock(),
        &mut io::stdout().lock(),
    )
}

pub fn run_in(
    account_home: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
    request: MigrateRequest,
    list: ProcessLister,
    stdin_is_terminal: bool,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> i32 {
    match run_with_io(
        account_home,
        env,
        request,
        list,
        stdin_is_terminal,
        input,
        out,
    ) {
        Ok(code) => code,
        Err(error) => {
            let _ = write_failure(out, account_home, env, &error);
            1
        }
    }
}

fn run_with_io(
    account_home: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
    request: MigrateRequest,
    list: ProcessLister,
    stdin_is_terminal: bool,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> io::Result<i32> {
    use MigrationDirection::{Forward, Rollback};
    use MigrationStatus::{Conflict, Dismissed, Incomplete, NotNeeded, Pending};

    if let Some((name, home)) = home_override_with(env) {
        if request.rollback {
            if home.join(MARKER_FILE).is_file() {
                writeln!(out, "Unset {name} before rolling back the default home.")?;
            } else {
                nothing_to_roll_back(out, account_home, &home)?;
            }
            return Ok(1);
        }
        nothing_to_migrate(out, account_home, &home)?;
        return Ok(0);
    }

    let (paths, operation) = match home_migration::migration_status_in(account_home, env) {
        Incomplete {
            direction: Forward, ..
        } if request.rollback => {
            writeln!(
                out,
                "A migration stopped part-way; run `{} migrate` first.",
                orca_core::brand::launched_command_name()
            )?;
            return Ok(1);
        }
        Incomplete { paths, direction } => (paths, Operation::Move(direction)),
        Conflict(paths) => {
            if request.rollback && !paths.to.join(MARKER_FILE).is_file() {
                nothing_to_roll_back(out, account_home, &default_home_in(account_home))?;
            } else {
                writeln!(
                    out,
                    "Cannot migrate: {}",
                    conflict_message(orca_core::brand::launched_command_name(), &paths)
                )?;
            }
            return Ok(1);
        }
        Pending(paths) | Dismissed(paths) if !request.rollback => (paths, Operation::Move(Forward)),
        Pending(_) | Dismissed(_) | NotNeeded => {
            let home = default_home_in(account_home);
            if !home.join(MARKER_FILE).is_file() {
                if request.rollback {
                    nothing_to_roll_back(out, account_home, &home)?;
                    return Ok(1);
                }
                nothing_to_migrate(out, account_home, &home)?;
                return Ok(0);
            }
            let operation = if request.rollback {
                Operation::Move(Rollback)
            } else {
                Operation::Repair
            };
            (default_paths(account_home), operation)
        }
    };

    // Plan counts always use the source spelling for the actual journal direction.
    let plan_paths = match operation {
        Operation::Move(Rollback) => MigrationPaths {
            from: paths.to.clone(),
            to: paths.from.clone(),
        },
        Operation::Move(Forward) | Operation::Repair => paths.clone(),
    };
    let plan = home_migration::plan(&plan_paths)?;
    let linked = matches!(operation, Operation::Repair) && legacy_link_in_place(&paths);
    if linked && plan.sessions_to_rewrite == 0 && plan.task_files_to_rewrite == 0 {
        let date = migration_date(&paths.to)?;
        nothing_to_migrate(out, account_home, &paths.to)?;
        writeln!(out, "Migrated from ~/.orca on {date}.")?;
        for warning in &plan.warnings {
            writeln!(out, "Warning: {}", display_error(account_home, warning))?;
        }
        return Ok(0);
    }

    operation.write_plan(account_home, &plan, linked, out)?;
    if request.dry_run {
        return Ok(0);
    }
    if !request.yes {
        if !stdin_is_terminal {
            writeln!(out, "Use --yes to proceed when stdin is not a terminal.")?;
            return Ok(2);
        }
        write!(out, "Proceed? [y/N] ")?;
        out.flush()?;
        let mut line = String::new();
        input.read_line(&mut line)?;
        writeln!(out)?;
        if !(line.trim().eq_ignore_ascii_case("y") || line.trim().eq_ignore_ascii_case("yes")) {
            writeln!(out, "Cancelled.")?;
            return Ok(0);
        }
    }
    out.flush()?;

    let mut progress = Progress {
        account_home,
        plan_paths: &plan.paths,
        total_steps: operation.total_steps(),
        step_number: 0,
        counts: (0, 0),
        step_warned: false,
        stdout_is_terminal: io::stdout().is_terminal(),
        out,
        result: Ok(()),
    };
    let mut on_event = |event| progress.on_event(event);
    let result = match operation {
        Operation::Move(Rollback) if request.rollback => {
            home_migration::rollback(account_home, list, &mut on_event)
        }
        Operation::Move(_) => home_migration::migrate(&paths, list, &mut on_event),
        Operation::Repair => home_migration::repair(&paths, list, &mut on_event),
    };
    progress.result?;
    match result {
        Ok(report) => {
            operation.write_report(&report, linked, out)?;
            Ok(0)
        }
        Err(MigrationError::Running(processes)) => {
            writeln!(out, "Can't migrate while these are running:")?;
            for process in processes {
                writeln!(
                    out,
                    "  {}  {}",
                    process.pid,
                    display_path(account_home, Path::new(&process.name))
                )?;
            }
            writeln!(out, "Quit them, then retry.")?;
            Ok(3)
        }
        Err(MigrationError::NotMigrated) if request.rollback => {
            nothing_to_roll_back(out, account_home, &paths.to)?;
            Ok(1)
        }
        Err(error) => {
            write_failure(out, account_home, env, &error)?;
            Ok(1)
        }
    }
}

fn write_failure(
    out: &mut dyn Write,
    account_home: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
    error: &impl std::fmt::Display,
) -> io::Result<()> {
    let status = home_migration::migration_status_in(account_home, env);
    let guidance = failure_guidance(
        orca_core::brand::launched_command_name(),
        account_home,
        &status,
    );
    writeln!(
        out,
        "Migration failed: {}\n{guidance}",
        display_error(account_home, error)
    )
}

#[derive(Clone, Copy)]
enum Operation {
    Move(MigrationDirection),
    Repair,
}

impl Operation {
    fn total_steps(self) -> u8 {
        match self {
            Self::Move(MigrationDirection::Forward) => 6,
            Self::Move(MigrationDirection::Rollback) => 5,
            Self::Repair => 4,
        }
    }

    fn write_plan(
        self,
        account_home: &Path,
        plan: &MigrationPlan,
        linked: bool,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        let from = display_path(account_home, &plan.paths.from);
        let to = display_path(account_home, &plan.paths.to);
        let sessions = plan.sessions_to_rewrite;
        let tasks = plan.task_files_to_rewrite;
        let rows_suffix = plural_suffix(sessions);
        let files_suffix = plural_suffix(tasks);
        match self {
            Self::Move(direction) => {
                write!(
                    out,
                    "Move {from} to {to} (rename, no copy); rewrite {sessions} session index row{rows_suffix} and {tasks} task file{files_suffix}"
                )?;
                if direction == MigrationDirection::Forward {
                    write!(out, "; link {from} to {to}")?;
                }
                writeln!(out)?;
            }
            Self::Repair => {
                write!(
                    out,
                    "Repair {to}: rewrite {sessions} session index row{rows_suffix} and {tasks} task file{files_suffix}"
                )?;
                if !linked {
                    write!(out, "; restore the link from {from} to {to}")?;
                }
                writeln!(out)?;
            }
        }
        for warning in &plan.warnings {
            writeln!(out, "Warning: {}", display_error(account_home, warning))?;
        }
        Ok(())
    }

    fn write_report(
        self,
        report: &MigrationReport,
        was_linked: bool,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        match self {
            Self::Move(MigrationDirection::Forward) => writeln!(out, "Migration complete.")?,
            Self::Move(MigrationDirection::Rollback) => return writeln!(out, "Rollback complete."),
            Self::Repair => {
                writeln!(
                    out,
                    "Repair complete: rewrote {} session index row{} and {} task file{}.",
                    report.sessions_rewritten,
                    plural_suffix(report.sessions_rewritten),
                    report.task_files_rewritten,
                    plural_suffix(report.task_files_rewritten)
                )?;
                if report.linked_legacy && !was_linked {
                    writeln!(out, "Legacy link is in place.")?;
                }
            }
        }
        if !report.linked_legacy {
            writeln!(out, "{}", link_missing_message())?;
        }
        Ok(())
    }
}

pub(crate) fn plural_suffix(count: u64) -> &'static str {
    if count == 1 { "" } else { "s" }
}

struct Progress<'a> {
    account_home: &'a Path,
    plan_paths: &'a MigrationPaths,
    total_steps: u8,
    step_number: u8,
    counts: (u64, u64),
    step_warned: bool,
    stdout_is_terminal: bool,
    out: &'a mut dyn Write,
    result: io::Result<()>,
}

impl Progress<'_> {
    fn on_event(&mut self, event: MigrationEvent) {
        if self.result.is_ok() {
            self.result = self.write_event(event).and_then(|()| self.out.flush());
        }
    }

    fn write_event(&mut self, event: MigrationEvent) -> io::Result<()> {
        use MigrationStep::*;

        let step_number = self.step_number;
        let total_steps = self.total_steps;
        let label = |step| {
            step_label(
                step,
                self.account_home,
                &self.plan_paths.from,
                &self.plan_paths.to,
            )
        };
        match event {
            MigrationEvent::StepStarted(_) => {
                self.step_number += 1;
                self.counts = (0, 0);
                self.step_warned = false;
                Ok(())
            }
            MigrationEvent::Progress { step, done, total } => {
                self.counts = (done, total);
                if self.stdout_is_terminal && done < total {
                    let label = label(step);
                    writeln!(
                        self.out,
                        "[{step_number}/{total_steps}] {label}… {done}/{total}"
                    )?;
                }
                Ok(())
            }
            MigrationEvent::StepFinished(step) => {
                let label = label(step);
                // The link warning means the link wasn't made. A skipped task file is nonfatal.
                let outcome = if self.step_warned {
                    "not done (see the warning above)"
                } else {
                    "ok"
                };
                write!(self.out, "[{step_number}/{total_steps}] {label}… {outcome}")?;
                if matches!(step, RewriteSessionIndex | RewriteTaskSessions) {
                    let (done, total) = self.counts;
                    write!(self.out, " ({done}/{total})")?;
                }
                writeln!(self.out)
            }
            MigrationEvent::Warning { step, message } => {
                self.step_warned = step == LinkLegacy;
                writeln!(
                    self.out,
                    "Warning: {}",
                    display_error(self.account_home, message)
                )
            }
        }
    }
}

/// The shared CLI and startup checklist label for a step in the given direction.
pub fn step_label(step: MigrationStep, account_home: &Path, from: &Path, to: &Path) -> String {
    let from = || display_path(account_home, from);
    let to = || display_path(account_home, to);
    match step {
        MigrationStep::CheckProcesses => "Check that no Orca or Risso is running".into(),
        MigrationStep::MoveHome => format!("Move {} to {}", from(), to()),
        MigrationStep::LinkLegacy => format!("Link {} to {}", from(), to()),
        MigrationStep::RewriteSessionIndex => "Update the session index".into(),
        MigrationStep::RewriteTaskSessions => "Update task sessions".into(),
        MigrationStep::Finish => "Finish".into(),
    }
}

fn link_missing_message() -> String {
    format!(
        "~/.orca is not linked to ~/.risso, so Orca 0.5.x won't find your data. Resolve the warning above, then run `{} migrate` again.",
        orca_core::brand::launched_command_name()
    )
}

pub(crate) fn default_paths(account_home: &Path) -> MigrationPaths {
    MigrationPaths {
        from: account_home.join(LEGACY_HOME_DIR_NAME),
        to: account_home.join(HOME_DIR_NAME),
    }
}

pub(crate) fn conflict_message(command: &str, paths: &MigrationPaths) -> String {
    let from = paths.from.display();
    let to = paths.to.display();
    format!(
        "Risso uses `{to}` and leaves `{from}` untouched. With Risso closed, rename `{to}` (for example to `{to}.bak`), run `{command} migrate`, then copy back anything you need from the renamed folder."
    )
}

pub fn failure_guidance(command: &str, account_home: &Path, status: &MigrationStatus) -> String {
    match status {
        MigrationStatus::Pending(paths) | MigrationStatus::Dismissed(paths) => format!(
            "Nothing was moved. The old home {} is unchanged. Close programs that use it and try again with `{command} migrate`.",
            display_path(account_home, &paths.from)
        ),
        MigrationStatus::Incomplete { direction, .. } => incomplete_guidance(command, *direction),
        MigrationStatus::Conflict(paths) => conflict_message(command, paths),
        MigrationStatus::NotNeeded => {
            format!("Run `{command} migrate` to inspect the migration state.")
        }
    }
}

pub(crate) fn incomplete_guidance(command: &str, direction: MigrationDirection) -> String {
    match direction {
        MigrationDirection::Forward => format!(
            "Run `{command} migrate` to finish; once it has finished, `{command} migrate --rollback` undoes it."
        ),
        MigrationDirection::Rollback => {
            format!("Run `{command} migrate --rollback` to finish the rollback.")
        }
    }
}

/// Shorten a path under the account home to its `~` spelling.
pub fn display_path(account_home: &Path, path: &Path) -> String {
    match path.strip_prefix(account_home) {
        Ok(relative) if relative.as_os_str().is_empty() => "~".into(),
        Ok(relative) => format!("~/{}", relative.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Shorten occurrences of either default home in a migration message.
pub fn display_error(account_home: &Path, error: impl std::fmt::Display) -> String {
    let paths = default_paths(account_home);
    error
        .to_string()
        .replace(paths.from.to_string_lossy().as_ref(), "~/.orca")
        .replace(paths.to.to_string_lossy().as_ref(), "~/.risso")
}

pub(crate) fn legacy_link_in_place(paths: &MigrationPaths) -> bool {
    paths
        .from
        .symlink_metadata()
        .is_ok_and(|entry| entry.is_symlink())
        && paths
            .from
            .canonicalize()
            .is_ok_and(|target| paths.to.canonicalize().is_ok_and(|home| target == home))
}

pub(crate) fn migration_date(home: &Path) -> io::Result<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Marker {
        migrated_at_ms: i64,
    }
    let marker: Marker = serde_json::from_slice(&fs::read(home.join(MARKER_FILE))?)?;
    let date = DateTime::<Utc>::from_timestamp_millis(marker.migrated_at_ms)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid migration timestamp"))?;
    Ok(date.with_timezone(&Local).format("%Y-%m-%d").to_string())
}

fn nothing_to_migrate(out: &mut dyn Write, account_home: &Path, home: &Path) -> io::Result<()> {
    let home = display_path(account_home, home);
    writeln!(out, "Nothing to migrate: Risso uses {home}.")
}

fn nothing_to_roll_back(out: &mut dyn Write, account_home: &Path, home: &Path) -> io::Result<()> {
    let home = display_path(account_home, home);
    writeln!(
        out,
        "Nothing to roll back: {home} was not migrated from ~/.orca."
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::io;
    use std::path::Path;

    use serde_json::json;

    use super::*;
    use crate::home_migration::{DISMISSED_FILE, JOURNAL_FILE, MARKER_FILE, MigrationPaths};

    pub(crate) fn account() -> tempfile::TempDir {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        tempfile::tempdir_in(target).unwrap()
    }

    pub(crate) fn add_session(home: &Path) {
        let session = home.join("sessions/2026/12/06/session.jsonl");
        fs::create_dir_all(session.parent().unwrap()).unwrap();
        let meta = crate::history::create_meta(home, "deepseek", None, "Migration fixture");
        let mut entry = serde_json::to_value(&meta).unwrap();
        entry["type"] = json!("session.meta");
        fs::write(&session, format!("{entry}\n")).unwrap();
        crate::thread_store::session_index::upsert_meta(&session, &meta, false).unwrap();
    }

    pub(crate) fn write_journal(account: &Path, rollback: bool) {
        let (from, to, direction) = if rollback {
            (account.join(".risso"), account.join(".orca"), "Rollback")
        } else {
            (account.join(".orca"), account.join(".risso"), "Forward")
        };
        fs::create_dir_all(&to).unwrap();
        fs::write(
            to.join(JOURNAL_FILE),
            json!({ "from": from, "to": to, "direction": direction, "startedAtMs": 1 }).to_string(),
        )
        .unwrap();
    }

    pub(crate) fn no_processes() -> io::Result<Vec<(u32, String)>> {
        Ok(Vec::new())
    }

    fn running_processes() -> io::Result<Vec<(u32, String)>> {
        Ok(vec![(4182, "orca".into()), (5120, "risso".into())])
    }

    fn unexpected_process_list() -> io::Result<Vec<(u32, String)>> {
        panic!("should not check the process table")
    }

    fn invoke(
        account: &Path,
        request: MigrateRequest,
        list: crate::home_migration::ProcessLister,
        stdin_is_terminal: bool,
        mut input: &[u8],
    ) -> (i32, String) {
        let mut out = Vec::new();
        let no_env = |_: &str| -> Option<OsString> { None };
        let code = run_in(
            account,
            &no_env,
            request,
            list,
            stdin_is_terminal,
            &mut input,
            &mut out,
        );
        (code, String::from_utf8(out).unwrap())
    }

    fn fixture(account: &Path) -> MigrationPaths {
        let from = account.join(".orca");
        add_session(&from);
        let tasks = from.join("task-sessions/s1");
        fs::create_dir_all(&tasks).unwrap();
        fs::write(
            tasks.join("tasks.json"),
            json!({ "task": { "path": from.join("operations/file") } }).to_string(),
        )
        .unwrap();
        MigrationPaths {
            from,
            to: account.join(".risso"),
        }
    }

    #[test]
    fn migration_count_grammar_covers_zero_one_and_many() {
        let account = account();
        let paths = default_paths(account.path());
        for (sessions, tasks, expected) in [
            (0, 0, "0 session index rows and 0 task files"),
            (1, 0, "1 session index row and 0 task files"),
            (0, 1, "0 session index rows and 1 task file"),
            (1, 1, "1 session index row and 1 task file"),
            (2, 2, "2 session index rows and 2 task files"),
        ] {
            let plan = MigrationPlan {
                paths: paths.clone(),
                sessions_to_rewrite: sessions,
                task_files_to_rewrite: tasks,
                warnings: Vec::new(),
            };
            for operation in [
                Operation::Move(MigrationDirection::Forward),
                Operation::Move(MigrationDirection::Rollback),
                Operation::Repair,
            ] {
                let mut out = Vec::new();
                operation
                    .write_plan(account.path(), &plan, true, &mut out)
                    .unwrap();
                assert!(String::from_utf8(out).unwrap().contains(expected));
            }
            let report = MigrationReport {
                sessions_rewritten: sessions,
                task_files_rewritten: tasks,
                linked_legacy: true,
                warnings: Vec::new(),
            };
            let mut out = Vec::new();
            Operation::Repair
                .write_report(&report, true, &mut out)
                .unwrap();
            assert!(String::from_utf8(out).unwrap().contains(expected));
        }
    }

    fn rewrite_progress(terminal: bool) -> String {
        let account = Path::new("/fixture");
        let paths = default_paths(account);
        let mut out = Vec::new();
        let mut progress = Progress {
            account_home: account,
            plan_paths: &paths,
            total_steps: 6,
            step_number: 3,
            counts: (0, 0),
            step_warned: false,
            stdout_is_terminal: terminal,
            out: &mut out,
            result: Ok(()),
        };
        for step in [
            MigrationStep::RewriteSessionIndex,
            MigrationStep::RewriteTaskSessions,
        ] {
            progress.on_event(MigrationEvent::StepStarted(step));
            for done in 1..=3 {
                progress.on_event(MigrationEvent::Progress {
                    step,
                    done,
                    total: 3,
                });
            }
            progress.on_event(MigrationEvent::StepFinished(step));
        }
        progress.result.unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn nonterminal_rewrite_progress_prints_only_completed_steps() {
        assert_eq!(
            rewrite_progress(false),
            concat!(
                "[4/6] Update the session index… ok (3/3)\n",
                "[5/6] Update task sessions… ok (3/3)\n",
            )
        );
    }

    #[test]
    fn terminal_rewrite_progress_keeps_per_item_updates() {
        assert_eq!(
            rewrite_progress(true),
            concat!(
                "[4/6] Update the session index… 1/3\n",
                "[4/6] Update the session index… 2/3\n",
                "[4/6] Update the session index… ok (3/3)\n",
                "[5/6] Update task sessions… 1/3\n",
                "[5/6] Update task sessions… 2/3\n",
                "[5/6] Update task sessions… ok (3/3)\n",
            )
        );
    }

    #[test]
    fn dry_run_prints_counts_without_moving_the_home() {
        let home = account();
        let paths = fixture(home.path());
        let (code, text) = invoke(
            home.path(),
            MigrateRequest {
                dry_run: true,
                ..Default::default()
            },
            unexpected_process_list,
            false,
            b"",
        );
        assert_eq!(code, 0);
        assert_eq!(
            text,
            "Move ~/.orca to ~/.risso (rename, no copy); rewrite 1 session index row and 1 task file; link ~/.orca to ~/.risso\n"
        );
        assert!(paths.from.is_dir());
        assert!(!paths.to.exists());
        println!("Dry run (exit {code})\n{text}");
    }

    #[test]
    fn confirmation_requires_yes_or_a_terminal() {
        let home = account();
        let paths = fixture(home.path());
        let (code, text) = invoke(
            home.path(),
            MigrateRequest::default(),
            unexpected_process_list,
            false,
            b"yes\n",
        );
        assert_eq!(code, 2);
        assert!(text.contains("--yes"));
        for answer in [b"\n".as_slice(), b"n\n", b""] {
            let (code, text) = invoke(
                home.path(),
                MigrateRequest::default(),
                unexpected_process_list,
                true,
                answer,
            );
            assert_eq!(code, 0);
            assert!(text.contains("Proceed? [y/N]"));
            assert!(text.contains("Cancelled."));
        }
        assert!(paths.from.is_dir());
        assert!(!paths.to.exists());
    }

    #[test]
    fn lists_running_processes_and_exits_three() {
        let home = account();
        let paths = fixture(home.path());
        let (code, text) = invoke(
            home.path(),
            MigrateRequest {
                yes: true,
                ..Default::default()
            },
            running_processes,
            false,
            b"",
        );
        assert_eq!(code, 3);
        assert!(
            text.contains("Can't migrate while these are running:\n  4182  orca\n  5120  risso\n")
        );
        assert!(!text.contains("[1/6]"));
        assert!(paths.from.is_dir());
        assert!(!paths.to.exists());
        println!("Running processes (exit {code})\n{text}");
    }

    #[test]
    fn migrates_after_terminal_confirmation_and_then_has_nothing_to_do() {
        let home = account();
        let paths = fixture(home.path());
        fs::write(paths.from.join(DISMISSED_FILE), b"").unwrap();
        let (code, text) = invoke(
            home.path(),
            MigrateRequest::default(),
            no_processes,
            true,
            b"Yes\n",
        );
        assert_eq!(code, 0);
        assert!(text.contains("Proceed? [y/N]"));
        assert!(
            text.contains(concat!(
                "[1/6] Check that no Orca or Risso is running… ok\n",
                "[2/6] Move ~/.orca to ~/.risso… ok\n",
                "[3/6] Link ~/.orca to ~/.risso… ok\n",
                "[4/6] Update the session index… ok (1/1)\n",
                "[5/6] Update task sessions… ok (1/1)\n",
                "[6/6] Finish… ok\n",
            )),
            "{text}"
        );
        assert!(paths.to.join(MARKER_FILE).is_file());
        println!("Success (exit {code})\n{text}");

        let (code, text) = invoke(
            home.path(),
            MigrateRequest::default(),
            unexpected_process_list,
            false,
            b"",
        );
        assert_eq!(code, 0);
        let (nothing, date) = text.trim_end().split_once('\n').unwrap();
        assert_eq!(nothing, "Nothing to migrate: Risso uses ~/.risso.");
        let date = date
            .strip_prefix("Migrated from ~/.orca on ")
            .unwrap()
            .strip_suffix('.')
            .unwrap();
        chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap();
        println!("Nothing to do (exit {code})\n{text}");
    }

    #[test]
    fn rollback_previews_reverse_counts_and_restores_the_home() {
        let home = account();
        let paths = fixture(home.path());
        crate::home_migration::migrate(&paths, no_processes, &mut |_| {}).unwrap();
        let request = MigrateRequest {
            rollback: true,
            ..Default::default()
        };
        let (code, text) = invoke(
            home.path(),
            MigrateRequest {
                dry_run: true,
                ..request
            },
            unexpected_process_list,
            false,
            b"",
        );
        assert_eq!(code, 0);
        assert!(text.contains("Move ~/.risso to ~/.orca (rename, no copy); rewrite 1 session index row and 1 task file"));
        assert_eq!(
            invoke(home.path(), request, unexpected_process_list, false, b"").0,
            2
        );
        let (code, text) = invoke(
            home.path(),
            MigrateRequest {
                yes: true,
                ..request
            },
            no_processes,
            false,
            b"",
        );
        assert_eq!(code, 0);
        assert!(text.contains("[2/5] Move ~/.risso to ~/.orca… ok"));
        assert!(text.contains("[5/5] Finish… ok"));
        assert!(!text.contains("Link ~/.orca"));
        assert!(!paths.to.exists());
        assert!(paths.from.join(DISMISSED_FILE).is_file());
        println!("Rollback (exit {code})\n{text}");
    }

    #[test]
    fn rollback_requires_a_marker_or_an_interrupted_rollback() {
        let home = account();
        let request = MigrateRequest {
            rollback: true,
            ..Default::default()
        };
        let (code, text) = invoke(home.path(), request, unexpected_process_list, false, b"");
        assert_eq!(code, 1);
        assert_eq!(
            text,
            "Nothing to roll back: ~/.risso was not migrated from ~/.orca.\n"
        );
        write_journal(home.path(), false);
        let (code, text) = invoke(home.path(), request, unexpected_process_list, false, b"");
        assert_eq!(code, 1);
        assert!(text.contains(&format!(
            "run `{} migrate` first",
            orca_core::brand::launched_command_name()
        )));
    }

    #[test]
    fn plain_migrate_finishes_the_journals_direction() {
        for rollback in [false, true] {
            let home = account();
            write_journal(home.path(), rollback);
            let (code, text) = invoke(
                home.path(),
                MigrateRequest {
                    yes: true,
                    ..Default::default()
                },
                no_processes,
                false,
                b"",
            );
            assert_eq!(code, 0, "{text}");
            if rollback {
                assert!(text.contains("[5/5] Finish… ok"));
                assert!(home.path().join(".orca").join(DISMISSED_FILE).is_file());
            } else {
                assert!(text.contains("[6/6] Finish… ok"));
                assert!(home.path().join(".risso").join(MARKER_FILE).is_file());
            }
        }
    }

    #[test]
    fn repairs_a_migrated_home_after_confirmation() {
        let home = account();
        let paths = fixture(home.path());
        crate::home_migration::migrate(&paths, no_processes, &mut |_| {}).unwrap();
        #[cfg(unix)]
        fs::remove_file(&paths.from).unwrap();
        #[cfg(windows)]
        fs::remove_dir(&paths.from).unwrap();
        assert_eq!(
            invoke(
                home.path(),
                MigrateRequest::default(),
                unexpected_process_list,
                false,
                b""
            )
            .0,
            2
        );
        assert!(!paths.from.exists());
        let (code, text) = invoke(
            home.path(),
            MigrateRequest {
                yes: true,
                ..Default::default()
            },
            no_processes,
            false,
            b"",
        );
        assert_eq!(code, 0);
        assert!(text.contains("[2/4] Link ~/.orca to ~/.risso… ok"));
        assert!(text.contains("[4/4] Update task sessions… ok"));
        assert!(text.contains("Legacy link is in place."));
        assert!(paths.from.symlink_metadata().unwrap().is_symlink());
    }

    #[test]
    fn repair_warning_is_printed_separately_and_is_non_fatal() {
        let home = account();
        let paths = fixture(home.path());
        crate::home_migration::migrate(&paths, no_processes, &mut |_| {}).unwrap();
        #[cfg(unix)]
        fs::remove_file(&paths.from).unwrap();
        #[cfg(windows)]
        fs::remove_dir(&paths.from).unwrap();
        fs::write(&paths.from, "an existing file").unwrap();
        let (code, text) = invoke(
            home.path(),
            MigrateRequest {
                yes: true,
                ..Default::default()
            },
            no_processes,
            false,
            b"",
        );
        assert_eq!(code, 0);
        assert!(text.contains("\nWarning: could not link ~/.orca to ~/.risso:"));
        assert!(
            text.contains("[2/4] Link ~/.orca to ~/.risso… not done (see the warning above)\n")
        );
        assert!(text.contains("[3/4] Update the session index… ok"));
        assert!(text.ends_with(&format!("{}\n", link_missing_message())));
    }

    #[test]
    fn failure_guides_pending_dismissed_and_interrupted_migrations() {
        let cannot_check_processes = || Err(io::Error::other("process list unavailable"));
        let command = orca_core::brand::launched_command_name();
        let request = MigrateRequest {
            yes: true,
            ..Default::default()
        };
        let rollback = MigrateRequest {
            rollback: true,
            ..request
        };

        for dismissed in [false, true] {
            let home = account();
            let paths = fixture(home.path());
            if dismissed {
                home_migration::dismiss(&paths).unwrap();
            }
            let (code, text) = invoke(home.path(), request, cannot_check_processes, false, b"");
            assert_eq!(code, 1);
            assert!(
                text.contains("Nothing was moved. The old home ~/.orca is unchanged."),
                "{text}"
            );
            assert!(
                text.contains(&format!("try again with `{command} migrate`")),
                "{text}"
            );
            assert_eq!(invoke(home.path(), request, no_processes, false, b"").0, 0);
        }

        let home = account();
        write_journal(home.path(), false);
        let (code, text) = invoke(home.path(), request, cannot_check_processes, false, b"");
        assert_eq!(code, 1);
        assert!(text.contains(&format!("Run `{command} migrate` to finish; once it has finished, `{command} migrate --rollback` undoes it.")), "{text}");
        assert_eq!(invoke(home.path(), request, no_processes, false, b"").0, 0);
        assert_eq!(invoke(home.path(), rollback, no_processes, false, b"").0, 0);

        let home = account();
        write_journal(home.path(), true);
        let (code, text) = invoke(home.path(), request, cannot_check_processes, false, b"");
        assert_eq!(code, 1);
        assert!(
            text.contains(&format!(
                "Run `{command} migrate --rollback` to finish the rollback."
            )),
            "{text}"
        );
        assert_eq!(invoke(home.path(), rollback, no_processes, false, b"").0, 0);
    }

    #[test]
    fn blank_risso_home_ignores_the_legacy_override() {
        for blank in ["", "  "] {
            let home = account();
            let paths = fixture(home.path());
            let env = |name: &str| match name {
                "RISSO_HOME" => Some(blank.into()),
                "ORCA_HOME" => Some("/x".into()),
                _ => None,
            };
            let mut out = Vec::new();
            let code = run_in(
                home.path(),
                &env,
                MigrateRequest {
                    dry_run: true,
                    ..Default::default()
                },
                unexpected_process_list,
                false,
                &mut &b""[..],
                &mut out,
            );
            let text = String::from_utf8(out).unwrap();
            assert_eq!(code, 0);
            assert!(text.contains("Move ~/.orca to ~/.risso"), "{text}");
            assert!(paths.from.is_dir());
        }
    }

    #[test]
    fn conflict_leaves_both_homes_in_place() {
        let home = account();
        let paths = fixture(home.path());
        fs::create_dir(&paths.to).unwrap();
        fs::write(paths.to.join("config.toml"), b"# Risso").unwrap();
        let (code, text) = invoke(
            home.path(),
            MigrateRequest::default(),
            unexpected_process_list,
            false,
            b"",
        );
        assert_eq!(code, 1);
        assert!(
            text.contains(&format!("leaves `{}` untouched", paths.from.display())),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "rename `{}` (for example to `{}.bak`)",
                paths.to.display(),
                paths.to.display()
            )),
            "{text}"
        );
        let backup = paths.to.with_file_name(".risso.bak");
        fs::rename(&paths.to, &backup).unwrap();
        assert_eq!(
            invoke(
                home.path(),
                MigrateRequest {
                    yes: true,
                    ..Default::default()
                },
                no_processes,
                false,
                b""
            )
            .0,
            0
        );
        assert!(backup.join("config.toml").is_file());
        assert!(paths.from.is_dir());
        assert!(paths.to.is_dir());
    }
}
