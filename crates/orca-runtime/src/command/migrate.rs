//! The CLI for moving, repairing, or rolling back the default home.

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, Utc};
use orca_core::home::{default_home_in, home_override_with};
use serde::Deserialize;

use crate::home_migration::{
    self, MARKER_FILE, MergeClash, MigrationDirection, MigrationError, MigrationEvent,
    MigrationPaths, MigrationPlan, MigrationReport, MigrationStatus, MigrationStep, ProcessLister,
    step_label,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct MigrateRequest {
    pub yes: bool,
    pub dry_run: bool,
    pub rollback: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MigrateTerminals {
    pub stdin_is_terminal: bool,
    pub stdout_is_terminal: bool,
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
        MigrateTerminals {
            stdin_is_terminal: stdin.is_terminal(),
            stdout_is_terminal: io::stdout().is_terminal(),
        },
        &mut stdin.lock(),
        &mut io::stdout().lock(),
    )
}

pub fn run_in(
    account_home: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
    request: MigrateRequest,
    list: ProcessLister,
    terminals: MigrateTerminals,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> i32 {
    match run_with_io(account_home, env, request, list, terminals, input, out) {
        Ok(code) => code,
        Err(error) => {
            let direction = if request.rollback {
                MigrationDirection::Rollback
            } else {
                MigrationDirection::Forward
            };
            let _ = write_failure(out, account_home, env, direction, &error);
            1
        }
    }
}

fn run_with_io(
    account_home: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
    request: MigrateRequest,
    list: ProcessLister,
    terminals: MigrateTerminals,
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
            paths,
            direction: Forward,
        } if request.rollback => {
            writeln!(
                out,
                "{}",
                incomplete_rollback_message(orca_core::brand::launched_command_name(), &paths)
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
        Pending(paths, _) | Dismissed(paths, _) if !request.rollback => {
            (paths, Operation::Move(Forward))
        }
        Pending(_paths, home_migration::PendingShape::RissoHome)
        | Dismissed(_paths, home_migration::PendingShape::RissoHome)
            if request.rollback =>
        {
            let command = orca_core::brand::launched_command_name();
            writeln!(
                out,
                "An older Orca left data in ~/.orca. Run `{command} migrate` to merge it into ~/.risso first, then `{command} migrate --rollback` to move everything back.",
            )?;
            return Ok(1);
        }
        Pending(..) | Dismissed(..) | NotNeeded => {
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

    let direction = operation.direction();
    let plan = match operation {
        Operation::Move(Rollback) => home_migration::plan_rollback(&paths),
        Operation::Move(Forward) | Operation::Repair => home_migration::plan(&paths),
    };
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => {
            let migration_error = home_migration::plan_error(direction, error);
            write_failure(out, account_home, env, direction, &migration_error)?;
            return Ok(1);
        }
    };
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
        if !terminals.stdin_is_terminal {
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
        steps: operation.steps(&plan),
        next_step: 0,
        step_number: None,
        counts: (0, 0),
        step_warned: false,
        plan_warnings_remaining: plan.warnings.len(),
        stdout_is_terminal: terminals.stdout_is_terminal,
        out,
        result: Ok(()),
    };
    let mut on_event = |event| progress.on_event(event);
    let result = match operation {
        Operation::Move(Rollback) if request.rollback => {
            home_migration::rollback(account_home, list, &mut on_event)
        }
        Operation::Move(_) => home_migration::migrate_with_backup(
            &paths,
            list,
            plan.merge
                .as_ref()
                .and_then(|merge| merge.backup.as_deref()),
            &mut on_event,
        ),
        Operation::Repair => home_migration::repair(&paths, list, &mut on_event),
    };
    progress.result?;
    match result {
        Ok(report) => {
            operation.write_report(account_home, &report, linked, out)?;
            for line in clash_lines(account_home, &report.merge_clashes, usize::MAX) {
                writeln!(out, "{line}")?;
            }
            Ok(0)
        }
        Err(MigrationError::Running(processes)) => {
            writeln!(out, "Can't migrate while these are running:")?;
            for process in processes {
                writeln!(
                    out,
                    "  {}  {}",
                    process.pid,
                    display_path(account_home, Path::new(&process.display_name()))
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
            write_failure(out, account_home, env, direction, &error)?;
            Ok(1)
        }
    }
}

fn write_failure(
    out: &mut dyn Write,
    account_home: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
    direction: MigrationDirection,
    error: &(dyn std::error::Error + 'static),
) -> io::Result<()> {
    let status = home_migration::migration_status_in(account_home, env);
    let migration_error = error.downcast_ref::<MigrationError>();
    let guidance = failure_guidance(
        orca_core::brand::launched_command_name(),
        account_home,
        &status,
        direction,
        migration_error,
    );
    let failure = migration_error.map_or_else(
        || display_error(account_home, error),
        |error| display_migration_error(account_home, error),
    );
    writeln!(out, "Migration failed: {failure}\n{guidance}")
}

#[derive(Clone, Copy)]
enum Operation {
    Move(MigrationDirection),
    Repair,
}

impl Operation {
    fn direction(self) -> MigrationDirection {
        match self {
            Self::Move(direction) => direction,
            Self::Repair => MigrationDirection::Forward,
        }
    }

    fn steps(self, plan: &MigrationPlan) -> &[MigrationStep] {
        use MigrationStep::*;
        match self {
            Self::Move(_) => &plan.steps,
            Self::Repair => &[
                CheckProcesses,
                LinkLegacy,
                RewriteSessionIndex,
                RewriteTaskSessions,
            ],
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
                if let Some(merge) = &plan.merge {
                    let (winner, loser) = merge.winner.homes(&plan.paths);
                    writeln!(
                        out,
                        "Merge {} into {}. {} {} in, {} {}.",
                        display_path(account_home, loser),
                        display_path(account_home, winner),
                        merge.entries,
                        if merge.entries == 1 {
                            "entry moves"
                        } else {
                            "entries move"
                        },
                        merge.clashes,
                        if merge.clashes == 1 {
                            "clash"
                        } else {
                            "clashes"
                        }
                    )?;
                    if let Some(backup) = &merge.backup {
                        writeln!(
                            out,
                            "Back up remaining entries in {}.",
                            display_path(account_home, backup)
                        )?;
                    }
                }
                if !plan.steps.contains(&MigrationStep::MoveHome) {
                    write!(
                        out,
                        "Keep {to} and rewrite {sessions} session index row{rows_suffix} and {tasks} task file{files_suffix}"
                    )?;
                } else {
                    write!(
                        out,
                        "Move {from} to {to} (rename, no copy); rewrite {sessions} session index row{rows_suffix} and {tasks} task file{files_suffix}"
                    )?;
                }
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
        account_home: &Path,
        report: &MigrationReport,
        was_linked: bool,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        match self {
            Self::Move(MigrationDirection::Forward) => {
                writeln!(out, "Migration complete.")?;
                for backup in &report.merge_backups {
                    writeln!(
                        out,
                        "Merge backup at {}.",
                        display_path(account_home, backup)
                    )?;
                }
            }
            Self::Move(MigrationDirection::Rollback) => {
                writeln!(out, "Rollback complete.")?;
                for backup in &report.merge_backups {
                    writeln!(
                        out,
                        "Merge backup left untouched at {}.",
                        display_path(account_home, backup)
                    )?;
                }
                return Ok(());
            }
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
            writeln!(
                out,
                "{}",
                link_missing_message(orca_core::brand::launched_command_name())
            )?;
        }
        Ok(())
    }
}

pub(crate) fn plural_suffix(count: u64) -> &'static str {
    if count == 1 { "" } else { "s" }
}

struct Progress<'a> {
    account_home: &'a Path,
    steps: &'a [MigrationStep],
    next_step: usize,
    step_number: Option<usize>,
    counts: (u64, u64),
    step_warned: bool,
    plan_warnings_remaining: usize,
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

        let prefix = self.step_number.map_or_else(String::new, |number| {
            format!("[{number}/{}] ", self.steps.len())
        });
        match event {
            MigrationEvent::StepStarted(step) => {
                self.step_number = if self.steps.get(self.next_step) == Some(&step) {
                    self.next_step += 1;
                    Some(self.next_step)
                } else {
                    // A new stray home can appear after the plan was shown.
                    None
                };
                self.counts = (0, 0);
                self.step_warned = false;
                Ok(())
            }
            MigrationEvent::Progress { step, done, total } => {
                self.counts = (done, total);
                if self.stdout_is_terminal && done < total {
                    let label = step_label(step);
                    writeln!(self.out, "{prefix}{label}… {done}/{total}")?;
                }
                Ok(())
            }
            MigrationEvent::StepFinished(step) => {
                let label = step_label(step);
                // The link warning means the link wasn't made. A skipped task file is nonfatal.
                let outcome = if self.step_warned {
                    "not done (see the warning above)"
                } else {
                    "ok"
                };
                write!(self.out, "{prefix}{label}… {outcome}")?;
                if matches!(step, RewriteSessionIndex | RewriteTaskSessions) {
                    let (done, total) = self.counts;
                    write!(self.out, " ({done}/{total})")?;
                }
                writeln!(self.out)
            }
            MigrationEvent::Warning { step, message } => {
                if step == RewriteTaskSessions && self.plan_warnings_remaining > 0 {
                    self.plan_warnings_remaining -= 1;
                    return Ok(());
                }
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

fn incomplete_rollback_message(command: &str, paths: &MigrationPaths) -> String {
    format!(
        "A migration stopped part-way. {}",
        incomplete_guidance(command, paths, MigrationDirection::Forward)
    )
}

fn link_missing_message(command: &str) -> String {
    format!(
        "~/.orca is not linked to ~/.risso, so Orca 0.5.x won't find your data. Resolve the warning above, then run `{} migrate` again.",
        command
    )
}

pub(crate) fn default_paths(account_home: &Path) -> MigrationPaths {
    MigrationPaths::in_account(account_home)
}

pub fn conflict_message(command: &str, paths: &MigrationPaths) -> String {
    let account = paths.to.parent().unwrap_or_else(|| Path::new("."));
    let cause = match paths.to.symlink_metadata() {
        Ok(metadata) if metadata.file_type().is_symlink() => "an unsupported link",
        Ok(metadata) if metadata.is_file() => "a file",
        Ok(_) => "an inaccessible directory",
        Err(_) => "an inaccessible entry",
    };
    format!(
        "{} is blocked by {cause}. With Risso closed, {} and run `{command} migrate`. Your Orca data is in {}.",
        display_path(account, &paths.to),
        if cause == "an inaccessible directory" {
            "fix its permissions"
        } else {
            "move the blocking entry to a safe location"
        },
        display_path(account, &paths.from)
    )
}

pub fn failure_guidance(
    command: &str,
    account_home: &Path,
    status: &MigrationStatus,
    direction: MigrationDirection,
    error: Option<&MigrationError>,
) -> String {
    let direction = match error {
        Some(MigrationError::PlanIo { direction, .. }) => *direction,
        _ => direction,
    };
    let retry_command = match direction {
        MigrationDirection::Forward => format!("{command} migrate"),
        MigrationDirection::Rollback => format!("{command} migrate --rollback"),
    };
    let in_progress = matches!(status, MigrationStatus::Incomplete { .. });
    if let Some(MigrationError::PlanIo { path, error, .. }) = error {
        let path = display_path(account_home, path);
        if home_migration::journal_mismatch(error).is_some() {
            return format!(
                "If no migration for this account is in progress, move {path} aside, then run `{retry_command}`."
            );
        }
        return io_guidance(error, &path, &retry_command, in_progress);
    }
    if let Some(MigrationError::PathIo { path, error, .. }) = error {
        let path = display_path(account_home, path);
        return io_guidance(error, &path, &retry_command, in_progress);
    }
    if let Some(MigrationError::Conflict(path)) = error {
        let paths = status_paths(status);
        if path == &paths.from
            && matches!(
                status,
                MigrationStatus::Pending(_, home_migration::PendingShape::RissoHome)
                    | MigrationStatus::Dismissed(_, home_migration::PendingShape::RissoHome)
                    | MigrationStatus::Incomplete {
                        direction: MigrationDirection::Forward,
                        ..
                    }
            )
            && can_merge_older_home(&paths)
        {
            return format!(
                "Run `{command} migrate` to merge the older Orca data into ~/.risso before retrying."
            );
        }
        if path == &paths.to
            && paths
                .to
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_dir())
        {
            return "Fix the permissions on the Risso home before retrying.".into();
        }
        return format!(
            "With Risso closed, move the entry at {} to a safe location, then retry.",
            display_path(account_home, path)
        );
    }
    if matches!(error, Some(MigrationError::Io { error, .. }) if error.kind() == io::ErrorKind::InvalidData)
    {
        return "Correct the invalid migration data named above before retrying.".into();
    }
    if matches!(error, Some(MigrationError::Io { .. }))
        && (in_progress || direction == MigrationDirection::Rollback)
    {
        let continuation = if in_progress { " to continue" } else { "" };
        return format!("Resolve the error above, then run `{retry_command}`{continuation}.");
    }
    match status {
        MigrationStatus::Pending(_, _) | MigrationStatus::Dismissed(_, _) => format!(
            "Close programs that use either home, resolve the error above, then run `{command} migrate`."
        ),
        MigrationStatus::Incomplete { paths, direction } => {
            incomplete_guidance(command, paths, *direction)
        }
        MigrationStatus::Conflict(paths) => conflict_message(command, paths),
        MigrationStatus::NotNeeded => "Resolve the error above before retrying.".into(),
    }
}

fn io_guidance(error: &io::Error, path: &str, command: &str, in_progress: bool) -> String {
    let continuation = if in_progress { " to continue" } else { "" };
    #[cfg(windows)]
    {
        let code = error.raw_os_error().or_else(|| {
            match error
                .get_ref()?
                .downcast_ref::<orca_platform::PlatformError>()?
            {
                orca_platform::PlatformError::Io { raw_os_error, .. } => *raw_os_error,
                _ => None,
            }
        });
        let close_programs = windows_close_programs_guidance();
        match code {
            Some(32 | 33) => {
                return format!("{close_programs}, then run `{command}`{continuation}.");
            }
            Some(5) => {
                return format!(
                    "{close_programs}, or fix the permissions of {path}, then run `{command}`{continuation}."
                );
            }
            _ => {}
        }
    }
    match error.kind() {
        io::ErrorKind::PermissionDenied => {
            format!("Fix the permissions of {path}, then run `{command}`.")
        }
        _ => format!("Resolve the error above at {path}, then run `{command}`{continuation}."),
    }
}

#[cfg(any(windows, test))]
fn windows_close_programs_guidance() -> &'static str {
    "Close every Risso or Orca window, including any running as administrator, and any other program that uses files in the Orca or Risso home"
}

pub fn display_migration_error(account_home: &Path, error: &MigrationError) -> String {
    error.format_with_paths(|path| display_path(account_home, path))
}

fn status_paths(status: &MigrationStatus) -> MigrationPaths {
    match status {
        MigrationStatus::Pending(paths, _)
        | MigrationStatus::Dismissed(paths, _)
        | MigrationStatus::Incomplete { paths, .. }
        | MigrationStatus::Conflict(paths) => paths.clone(),
        MigrationStatus::NotNeeded => MigrationPaths {
            from: PathBuf::new(),
            to: PathBuf::new(),
        },
    }
}

pub fn clash_lines(account_home: &Path, clashes: &[MergeClash], limit: usize) -> Vec<String> {
    let mut lines = clashes
        .iter()
        .take(limit)
        .map(|clash| {
            format!(
                "Clash: {} saved at {}",
                display_relative_path(&clash.relative_path),
                display_path(account_home, &clash.backup_path)
            )
        })
        .collect::<Vec<_>>();
    if let Some(clash) = clashes.get(limit) {
        let backup = clash
            .backup_path
            .ancestors()
            .nth(clash.relative_path.components().count())
            .unwrap_or(&clash.backup_path);
        lines.push(format!(
            "and {} more, starting in {}",
            clashes.len() - limit,
            display_path(account_home, backup)
        ));
    }
    lines
}

pub(crate) fn incomplete_guidance(
    command: &str,
    paths: &MigrationPaths,
    direction: MigrationDirection,
) -> String {
    if direction == MigrationDirection::Forward && can_merge_older_home(paths) {
        return format!(
            "Run `{command} migrate` to merge the older Orca data into ~/.risso before retrying."
        );
    }
    if let Some(path) = home_migration::forward_obstruction(paths) {
        let account = paths.to.parent().unwrap_or_else(|| Path::new("."));
        return format!(
            "With Risso closed, move the entry at {} to a safe location, then retry.",
            display_path(account, &path)
        );
    }
    match direction {
        MigrationDirection::Forward => format!("Run `{command} migrate` to finish."),
        MigrationDirection::Rollback => {
            format!("Run `{command} migrate --rollback` to finish the rollback.")
        }
    }
}

fn can_merge_older_home(paths: &MigrationPaths) -> bool {
    orca_core::home::is_risso_home(&paths.to)
        && paths
            .from
            .symlink_metadata()
            .is_ok_and(|entry| entry.is_dir())
        && home_migration::forward_obstruction(paths).is_none()
}

/// Shorten a path under the account home to its `~` spelling.
pub fn display_path(account_home: &Path, path: &Path) -> String {
    #[cfg(windows)]
    {
        let path = display_absolute_path(path);
        let account = display_absolute_path(account_home);
        display_path_in_home(Path::new(&account), Path::new(&path))
    }
    #[cfg(not(windows))]
    display_path_in_home(account_home, path)
}

fn display_path_in_home(account_home: &Path, path: &Path) -> String {
    match path.strip_prefix(account_home) {
        Ok(relative) if relative.as_os_str().is_empty() => "~".into(),
        Ok(relative) => format!("~/{}", display_relative_path(relative)),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

fn display_relative_path(path: &Path) -> String {
    let text = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        text.replace('\\', "/")
    }
    #[cfg(not(windows))]
    {
        text
    }
}

#[cfg(windows)]
fn display_absolute_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(&text).into()
    }
}

/// Shorten occurrences of either default home in a migration message.
pub fn display_error(account_home: &Path, error: impl std::fmt::Display) -> String {
    let paths = default_paths(account_home);
    let text = error
        .to_string()
        .replace(paths.from.to_string_lossy().as_ref(), "~/.orca")
        .replace(paths.to.to_string_lossy().as_ref(), "~/.risso");
    #[cfg(windows)]
    {
        let text = text.replace("\\\\?\\UNC\\", "\\\\").replace("\\\\?\\", "");
        normalize_home_relative_separators(&text)
    }
    #[cfg(not(windows))]
    {
        text
    }
}

#[cfg(windows)]
fn normalize_home_relative_separators(text: &str) -> String {
    let mut normalized = text.to_owned();
    for prefix in ["~/.orca", "~/.risso"] {
        let mut offset = 0;
        while let Some(relative_start) = normalized[offset..].find(prefix) {
            let start = offset + relative_start;
            let path_start = start + prefix.len();
            let end = normalized[path_start..].find(": ").map_or_else(
                || {
                    normalized[path_start..]
                        .find(char::is_whitespace)
                        .map_or(normalized.len(), |relative_end| path_start + relative_end)
                },
                |relative_end| path_start + relative_end,
            );
            let path = normalized[start..end].replace('\\', "/");
            normalized.replace_range(start..end, &path);
            offset = start + path.len();
            if offset >= normalized.len() {
                break;
            }
        }
    }
    normalized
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
        if !rollback {
            fs::write(to.join(home_migration::HOME_MARKER_FILE), b"").unwrap();
        }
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
            MigrateTerminals {
                stdin_is_terminal,
                stdout_is_terminal: false,
            },
            &mut input,
            &mut out,
        );
        (code, String::from_utf8(out).unwrap())
    }

    #[test]
    fn plan_error_guidance_uses_the_error_kind_and_failed_path() {
        let account = Path::new("/account");
        let paths = default_paths(account);
        let forward = MigrationDirection::Forward;
        let status = MigrationStatus::Incomplete {
            paths,
            direction: forward,
        };
        let permission = MigrationError::PlanIo {
            step: MigrationStep::MergeHomes,
            path: account.join(".orca").join("private"),
            error: io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
            direction: forward,
        };
        assert_eq!(
            failure_guidance("risso", account, &status, forward, Some(&permission)),
            "Fix the permissions of ~/.orca/private, then run `risso migrate`."
        );

        let other = MigrationError::PlanIo {
            step: MigrationStep::MergeHomes,
            path: account.join(".orca").join("entry"),
            error: io::Error::other("device error"),
            direction: forward,
        };
        assert_eq!(
            failure_guidance("risso", account, &status, forward, Some(&other)),
            "Resolve the error above at ~/.orca/entry, then run `risso migrate` to continue."
        );
        let pending =
            MigrationStatus::Pending(default_paths(account), home_migration::PendingShape::Absent);
        assert_eq!(
            failure_guidance("risso", account, &pending, forward, Some(&other)),
            "Resolve the error above at ~/.orca/entry, then run `risso migrate`."
        );

        let rollback = MigrationError::PlanIo {
            step: MigrationStep::RewriteTaskSessions,
            path: account.join(".risso").join("task-sessions"),
            error: io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
            direction: MigrationDirection::Rollback,
        };
        assert_eq!(
            failure_guidance(
                "risso",
                account,
                &MigrationStatus::NotNeeded,
                forward,
                Some(&rollback)
            ),
            "Fix the permissions of ~/.risso/task-sessions, then run `risso migrate --rollback`."
        );
    }

    #[test]
    fn runtime_io_guidance_uses_the_error_kind() {
        let account = Path::new("/account");
        let forward = MigrationDirection::Forward;
        let status = MigrationStatus::Incomplete {
            paths: default_paths(account),
            direction: forward,
        };
        let permission = MigrationError::PathIo {
            step: MigrationStep::RewriteTaskSessions,
            path: account.join(".orca").join("task-sessions"),
            error: io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
        };
        assert_eq!(
            failure_guidance("risso", account, &status, forward, Some(&permission)),
            "Fix the permissions of ~/.orca/task-sessions, then run `risso migrate`."
        );
        let other = MigrationError::PathIo {
            step: MigrationStep::RewriteTaskSessions,
            path: account.join(".orca").join("task-sessions"),
            error: io::Error::other("input/output error"),
        };
        assert_eq!(
            failure_guidance("risso", account, &status, forward, Some(&other)),
            "Resolve the error above at ~/.orca/task-sessions, then run `risso migrate` to continue."
        );
        let pending =
            MigrationStatus::Pending(default_paths(account), home_migration::PendingShape::Absent);
        assert_eq!(
            failure_guidance("risso", account, &pending, forward, Some(&other)),
            "Resolve the error above at ~/.orca/task-sessions, then run `risso migrate`."
        );
    }

    #[test]
    fn windows_sharing_violation_guidance_names_elevated_risso_and_orca_windows() {
        assert_eq!(
            windows_close_programs_guidance(),
            "Close every Risso or Orca window, including any running as administrator, and any other program that uses files in the Orca or Risso home"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_access_denied_guidance_combines_both_causes() {
        let account = Path::new(r"C:\account");
        let path = default_paths(account).to;
        let error = io::Error::from_raw_os_error(5);
        let kind = error.kind();
        let error = MigrationError::PathIo {
            step: MigrationStep::MoveHome,
            path,
            error: io::Error::new(
                kind,
                orca_platform::PlatformError::io("write journal", error),
            ),
        };
        assert_eq!(
            failure_guidance(
                "risso",
                account,
                &MigrationStatus::NotNeeded,
                MigrationDirection::Rollback,
                Some(&error)
            ),
            "Close every Risso or Orca window, including any running as administrator, and any other program that uses files in the Orca or Risso home, or fix the permissions of ~/.risso, then run `risso migrate --rollback`."
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_sharing_and_lock_violation_guidance_only_asks_to_close_programs() {
        let account = Path::new(r"C:\account");
        let paths = default_paths(account);
        let direction = MigrationDirection::Rollback;
        let status = MigrationStatus::Incomplete {
            paths: paths.clone(),
            direction,
        };
        for code in [32, 33] {
            let error = MigrationError::PathIo {
                step: MigrationStep::MoveHome,
                path: paths.to.clone(),
                error: io::Error::from_raw_os_error(code),
            };
            assert_eq!(
                failure_guidance("risso", account, &status, direction, Some(&error)),
                "Close every Risso or Orca window, including any running as administrator, and any other program that uses files in the Orca or Risso home, then run `risso migrate --rollback` to continue."
            );
            assert_eq!(
                failure_guidance(
                    "risso",
                    account,
                    &MigrationStatus::NotNeeded,
                    MigrationDirection::Forward,
                    Some(&error)
                ),
                "Close every Risso or Orca window, including any running as administrator, and any other program that uses files in the Orca or Risso home, then run `risso migrate`."
            );
        }
    }

    #[test]
    fn display_paths_preserve_platform_specific_absolute_paths() {
        #[cfg(unix)]
        {
            let account = Path::new("/account");
            assert_eq!(display_path(account, Path::new("/account/a\\b")), "~/a\\b");
            assert_eq!(
                display_path(account, Path::new("/outside/a\\b")),
                "/outside/a\\b"
            );
            assert_eq!(display_error(account, "/outside/a\\b"), "/outside/a\\b");
        }

        #[cfg(windows)]
        {
            let account = Path::new(r"C:\account");
            assert_eq!(
                display_path(account, &account.join("nested").join("file")),
                "~/nested/file"
            );
            let extended = Path::new(r"\\?\C:\account").join("nested").join("file");
            assert_eq!(display_path(account, &extended), "~/nested/file");
            assert_eq!(
                display_path(account, &Path::new(r"\\?\D:\outside").join("custom")),
                r"D:\outside\custom"
            );
            assert_eq!(
                display_path(account, &Path::new(r"\\?\UNC\server\share").join("custom")),
                r"\\server\share\custom"
            );
            assert_eq!(
                display_error(account, r"\\?\D:\outside\custom"),
                r"D:\outside\custom"
            );
        }
    }

    #[test]
    fn cli_resume_uses_the_backup_name_shown_in_its_plan() {
        let account = account();
        let paths = default_paths(account.path());
        fs::create_dir(&paths.from).unwrap();
        fs::create_dir(&paths.to).unwrap();
        fs::write(paths.from.join("config.toml"), b"risso winner").unwrap();
        fs::write(paths.from.join("older-only"), b"move me").unwrap();
        fs::write(paths.to.join("config.toml"), b"older clash").unwrap();
        fs::write(paths.to.join(home_migration::HOME_MARKER_FILE), b"").unwrap();
        fs::write(
            paths.to.join(home_migration::JOURNAL_FILE),
            json!({
                "from": &paths.from,
                "to": &paths.to,
                "direction": "Forward",
                "startedAtMs": 1,
                "merges": [{
                    "winner": "Risso",
                    "keepIndex": false,
                    "backup": null,
                    "clashes": [],
                    "walked": false,
                    "complete": false
                }]
            })
            .to_string(),
        )
        .unwrap();

        home_migration::set_test_backup_stamps(&paths.to, &["20261208-120000", "20261208-120001"]);

        let (code, text) = invoke(
            account.path(),
            MigrateRequest {
                yes: true,
                ..Default::default()
            },
            no_processes,
            false,
            b"",
        );
        assert_eq!(code, 0, "{text}");
        let planned = text
            .lines()
            .find_map(|line| line.strip_prefix("Back up remaining entries in "))
            .unwrap()
            .trim_end_matches('.');
        let used = text
            .lines()
            .find_map(|line| line.strip_prefix("Merge backup at "))
            .unwrap()
            .trim_end_matches('.');
        home_migration::set_test_backup_stamps(&paths.to, &[]);
        assert_eq!(planned, "~/.risso/merge-backups/20261208-120000", "{text}");
        assert_eq!(used, planned, "{text}");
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
                merge: None,
                steps: vec![
                    MigrationStep::CheckProcesses,
                    MigrationStep::MoveHome,
                    MigrationStep::LinkLegacy,
                    MigrationStep::RewriteSessionIndex,
                    MigrationStep::RewriteTaskSessions,
                    MigrationStep::Finish,
                ],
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
                merge_clashes: Vec::new(),
                merge_backups: Vec::new(),
            };
            let mut out = Vec::new();
            Operation::Repair
                .write_report(account.path(), &report, true, &mut out)
                .unwrap();
            assert!(String::from_utf8(out).unwrap().contains(expected));
        }
    }

    #[test]
    fn incomplete_rollback_message_uses_the_supplied_command() {
        let paths = MigrationPaths {
            from: Path::new("/account").join(".orca"),
            to: Path::new("/account").join(".risso"),
        };
        assert_eq!(
            incomplete_rollback_message("orca", &paths),
            "A migration stopped part-way. Run `orca migrate` to finish."
        );
    }

    #[test]
    fn missing_link_message_uses_the_supplied_command() {
        assert_eq!(
            link_missing_message("orca"),
            "~/.orca is not linked to ~/.risso, so Orca 0.5.x won't find your data. Resolve the warning above, then run `orca migrate` again."
        );
    }

    #[test]
    fn migration_progress_uses_the_injected_stdout_terminal_state() {
        let home = account();
        let paths = fixture(home.path());
        let index = rusqlite::Connection::open(
            paths
                .from
                .join(crate::thread_store::session_index::DATABASE_FILENAME),
        )
        .unwrap();
        for row in 0..100 {
            let path = paths.from.join(format!("sessions/extra-{row}.jsonl"));
            index
                .execute(
                    "INSERT INTO sessions(
                         path, session_id, archived, title, created_at_ms, updated_at_ms, summary_json
                     ) VALUES(?1, ?2, 0, '', 0, 0, '{}')",
                    rusqlite::params![path.to_string_lossy(), format!("session-{row}")],
                )
                .unwrap();
        }
        drop(index);
        let mut output = Vec::new();
        let code = run_in(
            home.path(),
            &|_| None,
            MigrateRequest {
                yes: true,
                ..Default::default()
            },
            no_processes,
            MigrateTerminals {
                stdin_is_terminal: false,
                stdout_is_terminal: true,
            },
            &mut &b""[..],
            &mut output,
        );
        let text = String::from_utf8(output).unwrap();
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("Update session index… 100/101"), "{text}");
    }

    fn rewrite_progress(terminal: bool) -> String {
        let account = Path::new("/fixture");
        let mut out = Vec::new();
        let mut progress = Progress {
            account_home: account,
            steps: &[
                MigrationStep::CheckProcesses,
                MigrationStep::MoveHome,
                MigrationStep::LinkLegacy,
                MigrationStep::RewriteSessionIndex,
                MigrationStep::RewriteTaskSessions,
                MigrationStep::Finish,
            ],
            next_step: 3,
            step_number: None,
            counts: (0, 0),
            step_warned: false,
            plan_warnings_remaining: 0,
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
                "[4/6] Update session index… ok (3/3)\n",
                "[5/6] Update task sessions… ok (3/3)\n",
            )
        );
    }

    #[test]
    fn terminal_rewrite_progress_keeps_per_item_updates() {
        assert_eq!(
            rewrite_progress(true),
            concat!(
                "[4/6] Update session index… 1/3\n",
                "[4/6] Update session index… 2/3\n",
                "[4/6] Update session index… ok (3/3)\n",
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
                "[1/6] Check processes… ok\n",
                "[2/6] Move home… ok\n",
                "[3/6] Link legacy home… ok\n",
                "[4/6] Update session index… ok (1/1)\n",
                "[5/6] Update task sessions… ok (1/1)\n",
                "[6/6] Finish migration… ok\n",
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
        assert!(text.contains("[2/5] Move home… ok"));
        assert!(text.contains("[5/5] Finish migration… ok"));
        assert!(!text.contains("Link legacy home"));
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
            "Run `{} migrate` to finish.",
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
                assert!(text.contains("[4/4] Finish migration… ok"));
                assert!(home.path().join(".orca").join(DISMISSED_FILE).is_file());
            } else {
                assert!(text.contains("[5/5] Finish migration… ok"));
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
        assert!(text.contains("[2/4] Link legacy home… ok"));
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
        assert!(text.contains("[2/4] Link legacy home… not done (see the warning above)\n"));
        assert!(text.contains("[3/4] Update session index… ok"));
        assert!(text.ends_with(&format!(
            "{}\n",
            link_missing_message(orca_core::brand::launched_command_name())
        )));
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
                text.contains("Close programs that use either home"),
                "{text}"
            );
            assert!(
                text.contains(&format!("then run `{command} migrate`")),
                "{text}"
            );
            assert_eq!(invoke(home.path(), request, no_processes, false, b"").0, 0);
        }

        let home = account();
        write_journal(home.path(), false);
        let (code, text) = invoke(home.path(), request, cannot_check_processes, false, b"");
        assert_eq!(code, 1);
        assert!(
            text.contains(&format!(
                "Resolve the error above, then run `{command} migrate` to continue."
            )),
            "{text}"
        );
        assert_eq!(invoke(home.path(), request, no_processes, false, b"").0, 0);
        assert_eq!(invoke(home.path(), rollback, no_processes, false, b"").0, 0);

        let home = account();
        write_journal(home.path(), true);
        let (code, text) = invoke(home.path(), request, cannot_check_processes, false, b"");
        assert_eq!(code, 1);
        assert!(
            text.contains(&format!(
                "Resolve the error above, then run `{command} migrate --rollback` to continue."
            )),
            "{text}"
        );
        assert_eq!(invoke(home.path(), rollback, no_processes, false, b"").0, 0);
    }

    #[test]
    fn plan_permission_error_names_the_path_without_finish_loop() {
        let home = account();
        let paths = default_paths(home.path());
        let status = MigrationStatus::Incomplete {
            paths: paths.clone(),
            direction: MigrationDirection::Forward,
        };
        let error = MigrationError::PathIo {
            step: MigrationStep::MergeHomes,
            path: paths.to.clone(),
            error: io::Error::new(io::ErrorKind::PermissionDenied, "permission denied"),
        };
        let text = failure_guidance(
            "risso",
            home.path(),
            &status,
            MigrationDirection::Forward,
            Some(&error),
        );
        assert!(text.contains("Fix the permissions of ~/.risso"), "{text}");
        assert!(!text.contains("to finish"), "{text}");
    }

    #[test]
    fn journal_mismatch_guidance_names_the_journal_and_recorded_paths() {
        let home = account();
        let paths = default_paths(home.path());
        fs::create_dir(&paths.from).unwrap();
        fs::write(
            paths.from.join(JOURNAL_FILE),
            serde_json::json!({
                "from": home.path().join("other").join(".orca"),
                "to": home.path().join("other").join(".risso"),
                "direction": "Forward",
                "startedAtMs": 1
            })
            .to_string(),
        )
        .unwrap();
        let (code, text) = invoke(
            home.path(),
            MigrateRequest {
                yes: true,
                ..Default::default()
            },
            unexpected_process_list,
            false,
            b"",
        );
        assert_eq!(code, 1, "{text}");
        assert!(
            text.starts_with("Migration failed: Plan migration at ~/.orca/.risso-migration.json: records a migration from ~/other/.orca to ~/other/.risso for a different account\n"),
            "{text}"
        );
        assert!(
            text.contains(&format!("If no migration for this account is in progress, move ~/.orca/.risso-migration.json aside, then run `{} migrate`.", orca_core::brand::launched_command_name())),
            "{text}"
        );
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
                MigrateTerminals {
                    stdin_is_terminal: false,
                    stdout_is_terminal: false,
                },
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
    fn conflict_leaves_legacy_home_and_obstructing_file_in_place() {
        let home = account();
        let paths = fixture(home.path());
        fs::write(&paths.to, b"obstruction").unwrap();
        let (code, text) = invoke(
            home.path(),
            MigrateRequest::default(),
            unexpected_process_list,
            false,
            b"",
        );
        assert_eq!(code, 1);
        assert!(text.contains("~/.risso is blocked by a file"), "{text}");
        assert!(text.contains("Your Orca data is in ~/.orca"), "{text}");
        assert!(paths.from.symlink_metadata().unwrap().is_dir());
        let saved = home.path().join("saved-obstruction");
        fs::rename(&paths.to, &saved).unwrap();
        let request = MigrateRequest {
            yes: true,
            ..Default::default()
        };
        assert_eq!(invoke(home.path(), request, no_processes, false, b"").0, 0);
        assert_eq!(fs::read(saved).unwrap(), b"obstruction");
    }

    #[test]
    fn rollback_refuses_case_b_until_the_older_orca_is_merged() {
        let home = account();
        let paths = fixture(home.path());
        fs::create_dir_all(&paths.to).unwrap();
        fs::write(paths.to.join(home_migration::HOME_MARKER_FILE), b"").unwrap();
        fs::write(paths.from.join("initial-clash"), b"older").unwrap();
        fs::write(paths.to.join("initial-clash"), b"risso").unwrap();
        crate::home_migration::migrate(&paths, no_processes, &mut |_| {}).unwrap();
        #[cfg(unix)]
        fs::remove_file(&paths.from).unwrap();
        #[cfg(windows)]
        fs::remove_dir(&paths.from).unwrap();
        fs::create_dir(&paths.from).unwrap();
        fs::write(paths.from.join("older-session.jsonl"), b"older").unwrap();
        let request = MigrateRequest {
            rollback: true,
            yes: true,
            ..Default::default()
        };
        let (code, text) = invoke(home.path(), request, unexpected_process_list, false, b"");
        assert_eq!(code, 1);
        assert!(
            text.contains("An older Orca left data in ~/.orca"),
            "{text}"
        );
        let command = orca_core::brand::launched_command_name();
        assert!(text.contains(&format!("`{command} migrate`")), "{text}");
        assert!(
            text.contains(&format!("`{command} migrate --rollback`")),
            "{text}"
        );
        assert!(paths.from.join("older-session.jsonl").is_file());
        assert!(paths.to.join(MARKER_FILE).is_file());

        let request = MigrateRequest {
            yes: true,
            ..Default::default()
        };
        let (code, text) = invoke(home.path(), request, no_processes, false, b"");
        assert_eq!(
            code, 0,
            "forward migration should replace the old marker: {text}"
        );
        let marker: serde_json::Value =
            serde_json::from_slice(&fs::read(paths.to.join(MARKER_FILE)).unwrap()).unwrap();
        assert_eq!(marker["state"], "done", "{marker}");
        assert_eq!(
            marker["historicalMerges"].as_array().unwrap().len(),
            1,
            "the replacement marker must retain the earlier merge history: {marker}"
        );
        assert_eq!(marker["merges"].as_array().unwrap().len(), 1, "{marker}");
        assert!(legacy_link_in_place(&paths));
        assert_eq!(
            fs::read(paths.to.join("older-session.jsonl")).unwrap(),
            b"older"
        );
    }

    #[test]
    fn case_b_resume_counts_each_planned_step_once() {
        let account = account();
        write_journal(account.path(), false);
        let paths = default_paths(account.path());
        fs::create_dir(&paths.from).unwrap();
        fs::write(paths.from.join("older-data"), b"older").unwrap();
        let request = MigrateRequest {
            yes: true,
            ..Default::default()
        };
        let (code, text) = invoke(account.path(), request, no_processes, false, b"");
        assert_eq!(code, 0, "{text}");
        let labels: Vec<_> = text
            .lines()
            .filter_map(|line| line.strip_prefix('['))
            .map(|line| line.split_once(']').unwrap().0)
            .collect();
        assert_eq!(
            labels,
            ["1/7", "2/7", "3/7", "4/7", "5/7", "6/7", "7/7"],
            "{text}"
        );
        assert!(!text.contains("Move home"), "{text}");
        assert!(paths.to.join("older-data").is_file());
    }

    #[test]
    fn a_blocked_forward_journal_explains_the_obstruction() {
        let home = account();
        write_journal(home.path(), false);
        let paths = default_paths(home.path());
        let location = if paths.from.is_dir() {
            &paths.from
        } else {
            &paths.to
        };
        let obstruction = if location == &paths.from {
            &paths.to
        } else {
            &paths.from
        };
        fs::write(obstruction, b"blocked").unwrap();
        let request = MigrateRequest {
            yes: true,
            ..Default::default()
        };
        let (code, text) = invoke(home.path(), request, no_processes, false, b"");
        assert_eq!(code, 1);
        assert!(
            text.contains("move the entry at ~/.orca to a safe location"),
            "{text}"
        );
        assert!(!text.contains("to finish"), "{text}");
        fs::remove_file(obstruction).unwrap();
        assert_eq!(invoke(home.path(), request, no_processes, false, b"").0, 0);
    }

    #[test]
    fn cli_previews_and_lists_all_clashes_and_names_backups_after_rollback() {
        let home = account();
        let paths = fixture(home.path());
        fs::create_dir(&paths.to).unwrap();
        for index in 0..22 {
            for dir in [&paths.from, &paths.to] {
                fs::write(dir.join(format!("clash-{index}")), b"data").unwrap();
            }
        }
        fs::write(paths.to.join("stray-only"), b"data").unwrap();
        let request = MigrateRequest {
            yes: true,
            ..Default::default()
        };
        let (code, output) = invoke(home.path(), request, no_processes, false, b"");
        assert_eq!(code, 0, "{output}");
        assert!(output.contains("1 entry moves in, 22 clashes"), "{output}");
        let planned = output
            .lines()
            .find_map(|line| line.strip_prefix("Back up remaining entries in "))
            .unwrap()
            .trim_end_matches('.');
        assert_eq!(output.matches("Clash:").count(), 22, "{output}");
        for index in 0..22 {
            assert!(
                output.contains(&format!(
                    "Clash: clash-{index} saved at ~/.risso/merge-backups/{}/clash-{index}",
                    planned.rsplit('/').next().unwrap()
                )),
                "{output}"
            );
        }
        let (code, output) = invoke(
            home.path(),
            MigrateRequest {
                rollback: true,
                ..request
            },
            no_processes,
            false,
            b"",
        );
        assert_eq!(code, 0, "{output}");
        assert!(output.contains("Merge backup left untouched"), "{output}");
    }
}
