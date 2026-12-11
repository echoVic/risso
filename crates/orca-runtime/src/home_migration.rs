//! In-place migration of the default Orca home to Risso.

mod merge;
mod processes;
mod rewrite;

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use orca_core::brand::{HOME_DIR_NAME, LEGACY_HOME_DIR_NAME};
use orca_core::home::{home_override_with, is_risso_home};
use orca_platform::fs::{AtomicWritePolicy, atomic_write_private, move_file_for_cleanup};
use serde::{Deserialize, Serialize};

use self::processes::product_processes;
use self::rewrite::{
    count_session_rows, count_task_files, index_paths_are_regular, rewrite_session_index,
    rewrite_task_sessions,
};

#[cfg(any(test, feature = "test-utils"))]
pub use merge::set_test_backup_stamps;
pub use merge::{MergePlan, MergeWinner, completed_clashes};
pub use processes::list_system_processes;

pub const JOURNAL_FILE: &str = ".risso-migration.json";
pub use orca_core::home::{HOME_MARKER_FILE, MARKER_FILE};
pub const DISMISSED_FILE: &str = ".risso-migration-dismissed";

#[derive(Clone, Debug)]
pub struct MigrationPaths {
    pub from: PathBuf,
    pub to: PathBuf,
}

impl MigrationPaths {
    pub(crate) fn in_account(account_home: &Path) -> Self {
        Self {
            from: account_home.join(LEGACY_HOME_DIR_NAME),
            to: account_home.join(HOME_DIR_NAME),
        }
    }
}

#[derive(Debug)]
pub enum MigrationStatus {
    NotNeeded,
    Pending(MigrationPaths, PendingShape),
    Dismissed(MigrationPaths, PendingShape),
    /// A migration or rollback stopped part-way; running it again finishes it.
    Incomplete {
        paths: MigrationPaths,
        direction: MigrationDirection,
    },
    /// Both the legacy home and a conflicting entry at the Risso home exist.
    Conflict(MigrationPaths),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingShape {
    Absent,
    Empty,
    Stray,
    RissoHome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MigrationDirection {
    Forward,
    Rollback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationStep {
    PlanMigration,
    CheckProcesses,
    MergeHomes,
    BackupMerge,
    MoveHome,
    LinkLegacy,
    RewriteSessionIndex,
    RewriteTaskSessions,
    Finish,
}

#[derive(Debug)]
pub enum MigrationEvent {
    StepStarted(MigrationStep),
    Progress {
        step: MigrationStep,
        done: u64,
        total: u64,
    },
    StepFinished(MigrationStep),
    Warning {
        step: MigrationStep,
        message: String,
    },
}

#[derive(Debug)]
pub struct RunningProcess {
    pub pid: u32,
    pub name: String,
}

impl RunningProcess {
    pub fn display_name(&self) -> String {
        let basename = self.name.rsplit(['/', '\\']).next().unwrap_or(&self.name);
        let stem = basename
            .rsplit_once('.')
            .filter(|(_, extension)| extension.eq_ignore_ascii_case("exe"))
            .map_or(basename, |(stem, _)| stem);
        if stem
            .to_ascii_lowercase()
            .starts_with(crate::tasks::SUBAGENT_WORKER_PROCESS_PREFIX)
        {
            format!(
                "Risso background subagent worker {}",
                &stem[crate::tasks::SUBAGENT_WORKER_PROCESS_PREFIX.len()..]
            )
        } else {
            self.name.clone()
        }
    }
}

#[derive(Debug, Default)]
pub struct MigrationReport {
    pub sessions_rewritten: u64,
    pub task_files_rewritten: u64,
    /// Whether the legacy link is in place when this operation completes.
    pub linked_legacy: bool,
    pub warnings: Vec<String>,
    pub merge_clashes: Vec<MergeClash>,
    pub merge_backups: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct MergeClash {
    pub relative_path: PathBuf,
    pub backup_path: PathBuf,
}

#[derive(Debug)]
pub struct MigrationPlan {
    pub paths: MigrationPaths,
    pub sessions_to_rewrite: u64,
    pub task_files_to_rewrite: u64,
    pub warnings: Vec<String>,
    pub merge: Option<MergePlan>,
    pub steps: Vec<MigrationStep>,
}

#[derive(Debug)]
pub enum MigrationError {
    Running(Vec<RunningProcess>),
    Conflict(PathBuf),
    NotMigrated,
    Io {
        step: MigrationStep,
        error: io::Error,
    },
    PathIo {
        step: MigrationStep,
        path: PathBuf,
        error: io::Error,
    },
    PlanIo {
        step: MigrationStep,
        path: PathBuf,
        error: io::Error,
        direction: MigrationDirection,
    },
}

#[derive(Debug)]
struct PlanPathError {
    step: MigrationStep,
    path: PathBuf,
    source: io::Error,
}

impl fmt::Display for PlanPathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at {}: {}",
            step_label(self.step),
            self.path.display(),
            self.source
        )
    }
}

impl std::error::Error for PlanPathError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

#[derive(Debug)]
pub(crate) struct JournalMismatch {
    from: PathBuf,
    to: PathBuf,
}

impl JournalMismatch {
    fn format_with_paths(&self, display_path: impl Fn(&Path) -> String) -> String {
        format!(
            "records a migration from {} to {} for a different account",
            display_path(&self.from),
            display_path(&self.to)
        )
    }
}

impl fmt::Display for JournalMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_with_paths(|path| path.display().to_string()))
    }
}

impl std::error::Error for JournalMismatch {}

pub(crate) fn journal_mismatch(error: &io::Error) -> Option<&JournalMismatch> {
    error.get_ref()?.downcast_ref()
}

impl fmt::Display for MigrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_with_paths(|path| path.display().to_string()))
    }
}

impl MigrationError {
    pub(crate) fn format_with_paths(&self, display_path: impl Fn(&Path) -> String) -> String {
        match self {
            Self::Running(processes) => {
                let count = processes.len() as u64;
                let suffix = crate::command::migrate::plural_suffix(count);
                let verb = if count == 1 { "is" } else { "are" };
                let noun = if suffix.is_empty() {
                    "process"
                } else {
                    "processes"
                };
                format!("{count} Orca or Risso {noun} {verb} running")
            }
            Self::Conflict(path) => format!(
                "migration conflicts with an existing entry at {}",
                display_path(path)
            ),
            Self::NotMigrated => "the Orca home has not been migrated".into(),
            Self::Io { step, error } => {
                format!("{}: {error}", step_label(*step))
            }
            Self::PathIo { step, path, error }
            | Self::PlanIo {
                step, path, error, ..
            } => {
                let detail = journal_mismatch(error).map_or_else(
                    || error.to_string(),
                    |mismatch| mismatch.format_with_paths(&display_path),
                );
                format!("{} at {}: {detail}", step_label(*step), display_path(path))
            }
        }
    }
}

impl std::error::Error for MigrationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } | Self::PathIo { error, .. } | Self::PlanIo { error, .. } => {
                Some(error)
            }
            _ => None,
        }
    }
}

pub type ProcessLister = fn() -> io::Result<Vec<(u32, String)>>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    from: PathBuf,
    to: PathBuf,
    direction: MigrationDirection,
    started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    merges: Vec<merge::JournalMerge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    historical_merges: Vec<merge::JournalMerge>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Marker<'a> {
    #[serde(flatten)]
    journal: &'a Journal,
    state: &'static str,
    migrated_at_ms: u64,
}

#[cfg(not(test))]
pub fn migration_status() -> MigrationStatus {
    dirs::home_dir().map_or(MigrationStatus::NotNeeded, |account| {
        migration_status_in(&account, &|name| std::env::var_os(name))
    })
}

#[cfg(test)]
pub fn migration_status() -> MigrationStatus {
    MigrationStatus::NotNeeded
}

pub fn migration_status_in(
    account_home: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> MigrationStatus {
    if home_override_with(env).is_some() {
        return MigrationStatus::NotNeeded;
    }
    let paths = MigrationPaths::in_account(account_home);
    if let Ok(Some((_, journal))) = locate_journal(&paths) {
        return MigrationStatus::Incomplete {
            paths,
            direction: journal.direction,
        };
    }
    if !real_directory(&paths.from) {
        return MigrationStatus::NotNeeded;
    }
    let shape = match pending_shape(&paths) {
        Ok(Some(shape)) => shape,
        _ => return MigrationStatus::Conflict(paths),
    };
    if paths.from.join(DISMISSED_FILE).is_file() {
        MigrationStatus::Dismissed(paths, shape)
    } else {
        MigrationStatus::Pending(paths, shape)
    }
}

fn pending_shape(paths: &MigrationPaths) -> io::Result<Option<PendingShape>> {
    let shape = match optional(paths.to.symlink_metadata())? {
        None => PendingShape::Absent,
        Some(entry) if is_risso_home(&paths.to) => {
            if entry.is_symlink() {
                let current = paths.to.canonicalize()?;
                let legacy = paths.from.canonicalize()?;
                if current.starts_with(&legacy) || legacy.starts_with(&current) {
                    return Ok(None);
                }
            }
            PendingShape::RissoHome
        }
        Some(entry) if entry.is_dir() => {
            if fs::read_dir(&paths.to)?.next().transpose()?.is_none() {
                PendingShape::Empty
            } else {
                PendingShape::Stray
            }
        }
        Some(_) => return Ok(None),
    };
    Ok(Some(shape))
}

fn real_directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|entry| entry.is_dir())
}

pub fn plan(paths: &MigrationPaths) -> io::Result<MigrationPlan> {
    let located = locate_journal(paths)?;
    let (home, merge, steps) = forward_plan(paths, located.as_ref())?;
    plan_for(paths, home, merge, steps)
}

fn forward_plan<'a>(
    paths: &'a MigrationPaths,
    located: Option<&'a (PathBuf, Journal)>,
) -> io::Result<(&'a Path, Option<MergePlan>, Vec<MigrationStep>)> {
    let merge = merge::plan(paths, located)?;
    let home = match located {
        Some((home, _)) => home,
        None if is_risso_home(&paths.to) || !real_directory(&paths.from) => &paths.to,
        None => &paths.from,
    };
    let start = merge
        .as_ref()
        .map_or(home.as_path(), |merge| merge.winner.homes(paths).0);
    let steps = planned_steps(
        MigrationDirection::Forward,
        start != paths.to,
        merge.as_ref(),
    );
    Ok((home, merge, steps))
}

pub(crate) fn plan_rollback(paths: &MigrationPaths) -> io::Result<MigrationPlan> {
    let reverse = MigrationPaths {
        from: paths.to.clone(),
        to: paths.from.clone(),
    };
    let located = locate_journal(paths)?;
    let home = located.as_ref().map_or(&paths.to, |(home, _)| home);
    let steps = planned_steps(MigrationDirection::Rollback, home != &reverse.to, None);
    plan_for(&reverse, home, None, steps)
}

/// Steps for the direction the migration engine will run on the next attempt.
pub fn migration_steps(paths: &MigrationPaths) -> io::Result<Vec<MigrationStep>> {
    Ok(migration_preparation(paths)?.steps)
}

#[derive(Debug)]
pub struct MigrationPreparation {
    pub steps: Vec<MigrationStep>,
    pub backup: Option<PathBuf>,
}

pub fn migration_preparation(paths: &MigrationPaths) -> io::Result<MigrationPreparation> {
    let located = locate_journal(paths)?;
    match &located {
        Some((home, journal)) if journal.direction == MigrationDirection::Rollback => {
            Ok(MigrationPreparation {
                steps: planned_steps(journal.direction, home != &journal.to, None),
                backup: None,
            })
        }
        _ => {
            let (_, merge, steps) = forward_plan(paths, located.as_ref())?;
            Ok(MigrationPreparation {
                steps,
                backup: merge.and_then(|merge| merge.backup),
            })
        }
    }
}

pub fn plan_error(direction: MigrationDirection, error: io::Error) -> MigrationError {
    match error.downcast::<PlanPathError>() {
        Ok(PlanPathError { step, path, source }) => MigrationError::PlanIo {
            step,
            path,
            error: source,
            direction,
        },
        Err(error) => MigrationError::Io {
            step: MigrationStep::PlanMigration,
            error,
        },
    }
}

fn planned_steps(
    direction: MigrationDirection,
    move_home: bool,
    merge: Option<&MergePlan>,
) -> Vec<MigrationStep> {
    use MigrationStep::*;
    let mut steps = vec![CheckProcesses];
    if let Some(merge) = merge {
        steps.extend_from_slice(&merge.steps);
    }
    if move_home {
        steps.push(MoveHome);
    }
    if direction == MigrationDirection::Forward {
        steps.push(LinkLegacy);
    }
    steps.extend([RewriteSessionIndex, RewriteTaskSessions, Finish]);
    steps
}

fn plan_for(
    paths: &MigrationPaths,
    home: &Path,
    merge: Option<MergePlan>,
    steps: Vec<MigrationStep>,
) -> io::Result<MigrationPlan> {
    let (mut tasks, mut warnings) = count_task_files(home, &paths.from, &paths.to)?;
    let mut sessions = count_session_rows(home, &paths.from)?;
    if let Some(merge) = &merge
        && let Some(loser) = &merge.loser
    {
        let (extra_tasks, extra_warnings) = count_task_files(loser, &paths.from, &paths.to)?;
        tasks += extra_tasks;
        warnings.extend(extra_warnings);
        if !merge.keep_index {
            sessions += count_session_rows(loser, &paths.from)?;
        }
    }
    Ok(MigrationPlan {
        paths: paths.clone(),
        sessions_to_rewrite: sessions,
        task_files_to_rewrite: tasks,
        warnings,
        merge,
        steps,
    })
}

pub fn dismiss(paths: &MigrationPaths) -> io::Result<()> {
    if !paths.from.symlink_metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "the legacy home is not a real directory",
        ));
    }
    let dismissal = paths.from.join(DISMISSED_FILE);
    if dismissal.is_file() {
        return Ok(());
    }
    write_private(MigrationStep::PlanMigration, &dismissal, b"")
}

/// Return the recorded path and underlying cause of a migration I/O error.
pub fn path_error_details(error: &io::Error) -> Option<(&Path, &io::Error)> {
    let error = error.get_ref()?.downcast_ref::<PlanPathError>()?;
    Some((&error.path, &error.source))
}

/// Move the default home forward, or finish the direction recorded in a journal.
pub fn migrate(
    paths: &MigrationPaths,
    list: ProcessLister,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<MigrationReport, MigrationError> {
    migrate_with_backup(paths, list, None, on_event)
}

pub fn migrate_with_backup(
    paths: &MigrationPaths,
    list: ProcessLister,
    backup: Option<&Path>,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<MigrationReport, MigrationError> {
    check_processes(list, on_event)?;
    move_home_after_check(
        paths,
        MigrationDirection::Forward,
        backup,
        on_event,
        |from, to| fs::rename(from, to),
    )
}

pub fn rollback(
    account_home: &Path,
    list: ProcessLister,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<MigrationReport, MigrationError> {
    move_home(
        &MigrationPaths::in_account(account_home),
        MigrationDirection::Rollback,
        list,
        on_event,
    )
}

/// After a finished migration (`to/MARKER_FILE` exists), recreate a missing
/// legacy link and rewrite any session or task paths still recorded under `from`.
pub fn repair(
    paths: &MigrationPaths,
    list: ProcessLister,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<MigrationReport, MigrationError> {
    check_processes(list, on_event)?;
    require_marker(&paths.to, MigrationStep::LinkLegacy)?;
    let mut report = MigrationReport::default();
    link_legacy(paths, &mut report, on_event);
    rewrite_home(&paths.from, &paths.to, false, &mut report, on_event)?;
    Ok(report)
}

fn move_home(
    paths: &MigrationPaths,
    requested: MigrationDirection,
    list: ProcessLister,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<MigrationReport, MigrationError> {
    check_processes(list, on_event)?;
    move_home_after_check(paths, requested, None, on_event, |from, to| {
        fs::rename(from, to)
    })
}

fn move_home_after_check(
    paths: &MigrationPaths,
    requested: MigrationDirection,
    proposed_backup: Option<&Path>,
    on_event: &mut dyn FnMut(MigrationEvent),
    rename_home: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<MigrationReport, MigrationError> {
    let step = MigrationStep::MoveHome;
    let journal = locate_journal(paths).map_err(|error| plan_error(requested, error))?;
    let (mut journal, mut location) = match journal {
        Some((_, journal))
            if requested == MigrationDirection::Rollback
                && journal.direction == MigrationDirection::Forward =>
        {
            return Err(MigrationError::NotMigrated);
        }
        Some((location, journal)) => (journal, location),
        None => {
            let (from, to) = match requested {
                MigrationDirection::Forward => (&paths.from, &paths.to),
                MigrationDirection::Rollback => (&paths.to, &paths.from),
            };
            let mut merges = Vec::new();
            let mut historical_merges = Vec::new();
            if requested == MigrationDirection::Rollback {
                require_marker(from, step)?;
                merges = merge::read_completed(from).map_err(|error| step_error(step, error))?;
            } else if real_directory(from) {
                historical_merges =
                    merge::read_dismissal(from).map_err(|error| step_error(step, error))?;
            }
            (
                Journal {
                    from: from.clone(),
                    to: to.clone(),
                    direction: requested,
                    started_at_ms: now_ms(),
                    merges,
                    historical_merges,
                },
                from.clone(),
            )
        }
    };
    if journal.direction == MigrationDirection::Forward {
        if let Some(obstruction) = forward_obstruction_at(paths, &location)? {
            return Err(MigrationError::Conflict(obstruction));
        }
        merge::run(
            paths,
            &mut journal,
            &mut location,
            proposed_backup,
            on_event,
        )?;
    }
    if location != journal.to {
        on_event(MigrationEvent::StepStarted(step));
        move_directory(&journal, rename_home)?;
        on_event(MigrationEvent::StepFinished(step));
    } else if journal.direction == MigrationDirection::Forward
        && let Some(entry) = optional(paths.from.symlink_metadata())
            .map_err(|error| path_io(step, &paths.from, error))?
        && !is_link_to(&paths.from, &paths.to, &entry)
            .map_err(|error| path_io(step, &paths.from, error))?
    {
        return Err(MigrationError::Conflict(paths.from.clone()));
    }
    let mut report = MigrationReport::default();
    if journal.direction == MigrationDirection::Forward {
        link_legacy(paths, &mut report, on_event);
    }
    rewrite_home(
        &journal.from,
        &journal.to,
        journal.direction == MigrationDirection::Forward && !journal.merges.is_empty(),
        &mut report,
        on_event,
    )?;
    run_step(MigrationStep::Finish, on_event, |_| finish(&journal))?;
    report.merge_clashes = merge::run_clashes(&journal);
    report.merge_backups = merge::run_backups(&journal);
    report.warnings.extend(merge::run_warnings(&journal));
    Ok(report)
}

pub(crate) fn forward_obstruction(paths: &MigrationPaths) -> Option<PathBuf> {
    let (location, journal) = locate_journal(paths).ok().flatten()?;
    if journal.direction != MigrationDirection::Forward {
        return None;
    }
    forward_obstruction_at(paths, &location).ok().flatten()
}

fn forward_obstruction_at(
    paths: &MigrationPaths,
    location: &Path,
) -> Result<Option<PathBuf>, MigrationError> {
    let step = MigrationStep::MoveHome;
    if location == paths.to {
        let map_io = |error| path_io(step, &paths.from, error);
        let Some(entry) = optional(paths.from.symlink_metadata()).map_err(map_io)? else {
            return Ok(None);
        };
        if !entry.is_dir() && !is_link_to(&paths.from, &paths.to, &entry).map_err(map_io)? {
            return Ok(Some(paths.from.clone()));
        }
    } else if real_directory(&paths.from)
        && pending_shape(paths)
            .map_err(|error| path_io(step, &paths.to, error))?
            .is_none()
    {
        return Ok(Some(paths.to.clone()));
    }
    Ok(None)
}

fn move_directory(
    journal: &Journal,
    rename_home: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<(), MigrationError> {
    let step = MigrationStep::MoveHome;
    let from = &journal.from;
    let to = &journal.to;
    let target_error = |error| path_io(step, to, error);
    if !optional(from.symlink_metadata())
        .map_err(|error| path_io(step, from, error))?
        .is_some_and(|entry| entry.is_dir())
    {
        return Err(MigrationError::NotMigrated);
    }
    let destination = destination_metadata(to).map_err(target_error)?;
    if let Some(Destination::Entry(entry)) = &destination
        && (journal.direction != MigrationDirection::Rollback
            || !is_link_to(to, from, entry).map_err(target_error)?)
    {
        return Err(MigrationError::Conflict(to.clone()));
    }
    // Write the journal before removing the destination link or empty directory.
    let marker = from.join(HOME_MARKER_FILE);
    let marker_existed = optional(marker.symlink_metadata())
        .map_err(|error| path_io(step, &marker, error))?
        .is_some();
    if journal.direction == MigrationDirection::Forward {
        write_private(step, &marker, b"").map_err(|error| step_error(step, error))?;
    }
    write_journal(from, journal, step).map_err(|error| step_error(step, error))?;
    match destination {
        Some(Destination::EmptyDirectory) => fs::remove_dir(to).map_err(target_error)?,
        Some(Destination::Entry(entry)) => remove_legacy_link(to, &entry).map_err(target_error)?,
        None => {}
    }
    if let Err(error) = rename_home(from, to) {
        if journal.direction == MigrationDirection::Forward {
            if journal.merges.is_empty() {
                let _ = fs::remove_file(from.join(JOURNAL_FILE));
            }
            if !marker_existed {
                let _ = fs::remove_file(from.join(HOME_MARKER_FILE));
            }
        }
        return Err(step_error(step, merge::rename_error(step, from, to, error)));
    }
    #[cfg(unix)]
    {
        let parent = to.parent().unwrap_or_else(|| Path::new("."));
        sync_directory(parent).map_err(|error| path_io(step, parent, error))?;
    }
    Ok(())
}

fn check_processes(
    list: ProcessLister,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<(), MigrationError> {
    let step = MigrationStep::CheckProcesses;
    on_event(MigrationEvent::StepStarted(step));
    let processes = product_processes(
        list().map_err(|error| step_error(step, error))?,
        std::process::id(),
    );
    if !processes.is_empty() {
        return Err(MigrationError::Running(processes));
    }
    on_event(MigrationEvent::StepFinished(step));
    Ok(())
}

fn link_legacy(
    paths: &MigrationPaths,
    report: &mut MigrationReport,
    on_event: &mut dyn FnMut(MigrationEvent),
) {
    let step = MigrationStep::LinkLegacy;
    on_event(MigrationEvent::StepStarted(step));
    match ensure_legacy_link(paths) {
        Ok(()) => report.linked_legacy = true,
        Err(error) => {
            let warning = format!(
                "could not link {} to {}: {error}",
                paths.from.display(),
                paths.to.display()
            );
            on_event(MigrationEvent::Warning {
                step,
                message: warning.clone(),
            });
            report.warnings.push(warning);
        }
    }
    on_event(MigrationEvent::StepFinished(step));
}

fn rewrite_home(
    from: &Path,
    to: &Path,
    rebuild: bool,
    report: &mut MigrationReport,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<(), MigrationError> {
    report.sessions_rewritten =
        run_step(MigrationStep::RewriteSessionIndex, on_event, |progress| {
            let rewritten = rewrite_session_index(to, from, to, rebuild, progress)?;
            if rebuild && index_paths_are_regular(to)? {
                let index = to.join(crate::thread_store::session_index::DATABASE_FILENAME);
                crate::thread_store::session_index::backfill(to, false)
                    .map_err(at_path(MigrationStep::RewriteSessionIndex, &index))?;
            }
            Ok(rewritten)
        })?;
    let mut warnings = Vec::new();
    let result = run_step(MigrationStep::RewriteTaskSessions, on_event, |progress| {
        rewrite_task_sessions(to, from, to, progress, &mut |warning| {
            warnings.push(warning)
        })
    });
    for warning in warnings {
        on_event(MigrationEvent::Warning {
            step: MigrationStep::RewriteTaskSessions,
            message: warning.clone(),
        });
        report.warnings.push(warning);
    }
    report.task_files_rewritten = result?;
    Ok(())
}

fn run_step<T>(
    step: MigrationStep,
    on_event: &mut dyn FnMut(MigrationEvent),
    run: impl FnOnce(&mut dyn FnMut(u64, u64)) -> io::Result<T>,
) -> Result<T, MigrationError> {
    on_event(MigrationEvent::StepStarted(step));
    let result = run(&mut |done, total| on_event(MigrationEvent::Progress { step, done, total }))
        .map_err(|error| step_error(step, error))?;
    on_event(MigrationEvent::StepFinished(step));
    Ok(result)
}

fn finish(journal: &Journal) -> io::Result<()> {
    let file = journal.to.join(JOURNAL_FILE);
    let marker = journal.to.join(MARKER_FILE);
    let home_marker = journal.to.join(HOME_MARKER_FILE);
    let dismissal = journal.to.join(DISMISSED_FILE);
    let step = MigrationStep::Finish;
    match journal.direction {
        MigrationDirection::Forward => {
            optional(fs::remove_file(&dismissal)).map_err(at_path(step, &dismissal))?;
            write_private(step, &home_marker, b"")?;
            let mut completed_journal = journal.clone();
            for merge in &mut completed_journal.merges {
                if let Some(backup) = &merge.backup
                    && let Ok(relative) = backup.strip_prefix(&journal.from)
                {
                    merge.backup = Some(journal.to.join(relative));
                }
            }
            for merge in &mut completed_journal.historical_merges {
                if let Some(backup) = &merge.backup
                    && let Ok(relative) = backup.strip_prefix(&journal.from)
                {
                    merge.backup = Some(journal.to.join(relative));
                }
            }
            let complete = Marker {
                journal: &completed_journal,
                state: "done",
                migrated_at_ms: now_ms(),
            };
            write_private(step, &file, &serde_json::to_vec(&complete)?)?;
            move_file_for_cleanup(&file, &marker).map_err(|error| {
                at_path(step, read_only_parent(&marker, &error).unwrap_or(&marker))(error)
            })
        }
        MigrationDirection::Rollback => {
            optional(fs::remove_file(&marker)).map_err(at_path(step, &marker))?;
            optional(fs::remove_file(&home_marker)).map_err(at_path(step, &home_marker))?;
            let mut rollback_journal = journal.clone();
            for merge in &mut rollback_journal.merges {
                if let Some(backup) = &merge.backup
                    && let Ok(relative) = backup.strip_prefix(&journal.from)
                {
                    merge.backup = Some(journal.to.join(relative));
                }
            }
            for merge in &mut rollback_journal.historical_merges {
                if let Some(backup) = &merge.backup
                    && let Ok(relative) = backup.strip_prefix(&journal.from)
                {
                    merge.backup = Some(journal.to.join(relative));
                }
            }
            let saved = if journal.merges.is_empty() {
                Vec::new()
            } else {
                serde_json::to_vec(&rollback_journal)?
            };
            write_private(step, &dismissal, &saved)?;
            // Keep the journal discoverable until the rollback has finished.
            fs::remove_file(&file).map_err(at_path(step, &file))?;
            #[cfg(unix)]
            sync_directory(&journal.to).map_err(at_path(step, &journal.to))?;
            Ok(())
        }
    }
}

fn write_journal(home: &Path, journal: &Journal, step: MigrationStep) -> io::Result<()> {
    let file = home.join(JOURNAL_FILE);
    write_private(step, &file, &serde_json::to_vec(journal)?)
}

fn locate_journal(paths: &MigrationPaths) -> io::Result<Option<(PathBuf, Journal)>> {
    // Prefer the destination. A forward journal there can coexist with a
    // recreated legacy directory and with files from that older installation.
    let mut invalid = None;
    for home in [&paths.to, &paths.from] {
        if !(real_directory(home) || home == &paths.to && is_risso_home(home)) {
            continue;
        }
        let file = home.join(JOURNAL_FILE);
        let Some(metadata) = optional(file.symlink_metadata())
            .map_err(at_path(MigrationStep::PlanMigration, &file))?
        else {
            continue;
        };
        let result = if metadata.is_file() {
            fs::read(&file)
                .and_then(|contents| {
                    serde_json::from_slice::<Journal>(&contents).map_err(io::Error::other)
                })
                .map_err(at_path(MigrationStep::PlanMigration, &file))
        } else {
            Err(at_path(MigrationStep::PlanMigration, &file)(
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "migration journal is not a regular file",
                ),
            ))
        };
        let journal = match result {
            Ok(journal) => journal,
            Err(error) => {
                let other = if home == &paths.to {
                    &paths.from
                } else {
                    &paths.to
                };
                if !real_directory(other)
                    || orca_core::home::default_home_in(
                        paths.to.parent().unwrap_or_else(|| Path::new(".")),
                    ) == *home
                {
                    invalid = Some(error);
                }
                continue;
            }
        };
        let (from, to) = match journal.direction {
            MigrationDirection::Forward => (&paths.from, &paths.to),
            MigrationDirection::Rollback => (&paths.to, &paths.from),
        };
        if journal.from == *from && journal.to == *to {
            return Ok(Some((home.clone(), journal)));
        }
        invalid = Some(at_path(MigrationStep::PlanMigration, &file)(
            io::Error::new(
                io::ErrorKind::InvalidData,
                JournalMismatch {
                    from: journal.from,
                    to: journal.to,
                },
            ),
        ));
    }
    invalid.map_or(Ok(None), Err)
}

fn at_path(step: MigrationStep, path: &Path) -> impl FnOnce(io::Error) -> io::Error + '_ {
    move |source| {
        if source
            .get_ref()
            .is_some_and(|error| error.is::<PlanPathError>())
        {
            return source;
        }
        io::Error::new(
            source.kind(),
            PlanPathError {
                step,
                path: path.to_path_buf(),
                source,
            },
        )
    }
}

fn path_io(step: MigrationStep, path: &Path, error: io::Error) -> MigrationError {
    MigrationError::PathIo {
        step,
        path: path.to_path_buf(),
        error,
    }
}

fn require_marker(home: &Path, step: MigrationStep) -> Result<(), MigrationError> {
    let marker = home.join(MARKER_FILE);
    if optional(home.symlink_metadata())
        .map_err(|error| path_io(step, home, error))?
        .is_some_and(|entry| entry.is_dir())
        && optional(marker.symlink_metadata())
            .map_err(|error| path_io(step, &marker, error))?
            .is_some_and(|entry| entry.is_file())
    {
        Ok(())
    } else {
        Err(MigrationError::NotMigrated)
    }
}

enum Destination {
    EmptyDirectory,
    Entry(Metadata),
}

fn destination_metadata(path: &Path) -> io::Result<Option<Destination>> {
    let Some(entry) = optional(path.symlink_metadata())? else {
        return Ok(None);
    };
    if entry.is_dir() && fs::read_dir(path)?.next().transpose()?.is_none() {
        Ok(Some(Destination::EmptyDirectory))
    } else {
        Ok(Some(Destination::Entry(entry)))
    }
}

fn ensure_legacy_link(paths: &MigrationPaths) -> io::Result<()> {
    match optional(paths.from.symlink_metadata())? {
        None => create_legacy_link(paths),
        Some(entry) if is_link_to(&paths.from, &paths.to, &entry)? => Ok(()),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the legacy path already exists",
        )),
    }
}

fn is_link_to(link: &Path, target: &Path, entry: &Metadata) -> io::Result<bool> {
    if !entry.is_symlink() {
        return Ok(false);
    }
    let Some(resolved) = optional(link.canonicalize())? else {
        return Ok(false);
    };
    Ok(resolved == target.canonicalize()?)
}

#[cfg(unix)]
fn create_legacy_link(paths: &MigrationPaths) -> io::Result<()> {
    std::os::unix::fs::symlink(HOME_DIR_NAME, &paths.from)
}

#[cfg(windows)]
fn legacy_link_program() -> PathBuf {
    // cmd.exe can read /cmd.exe in its own program path as the /C switch.
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("cmd.exe")
}

#[cfg(windows)]
fn create_legacy_link(paths: &MigrationPaths) -> io::Result<()> {
    use orca_platform::shell::CommandSpec;

    // Delayed expansion substitutes the paths after cmd has parsed the fixed
    // command, so quotes, metacharacters and percent signs are not reinterpreted.
    let output = CommandSpec {
        program: legacy_link_program(),
        args: [
            "/D",
            "/V:ON",
            "/S",
            "/C",
            r#"mklink /J "!RISSO_LINK_FROM!" "!RISSO_LINK_TO!""#,
        ]
        .into_iter()
        .map(OsString::from)
        .collect(),
    }
    .to_command()
    .env("RISSO_LINK_FROM", &paths.from)
    .env("RISSO_LINK_TO", &paths.to)
    .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "mklink /J exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

#[cfg(unix)]
fn remove_legacy_link(path: &Path, _entry: &Metadata) -> io::Result<()> {
    fs::remove_file(path)
}

#[cfg(windows)]
fn remove_legacy_link(path: &Path, entry: &Metadata) -> io::Result<()> {
    use std::os::windows::fs::FileTypeExt;

    if entry.file_type().is_symlink_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(unix)]
fn sync_directory(directory: &Path) -> io::Result<()> {
    fs::File::open(directory)?.sync_all()
}

fn step_error(step: MigrationStep, error: io::Error) -> MigrationError {
    match error.downcast::<PlanPathError>() {
        Ok(PlanPathError { path, source, .. }) => MigrationError::PathIo {
            step,
            path,
            error: source,
        },
        Err(error) => MigrationError::Io { step, error },
    }
}

pub fn step_label(step: MigrationStep) -> &'static str {
    match step {
        MigrationStep::PlanMigration => "Plan migration",
        MigrationStep::CheckProcesses => "Check processes",
        MigrationStep::MergeHomes => "Merge homes",
        MigrationStep::BackupMerge => "Back up remaining entries",
        MigrationStep::MoveHome => "Move home",
        MigrationStep::LinkLegacy => "Link legacy home",
        MigrationStep::RewriteSessionIndex => "Update session index",
        MigrationStep::RewriteTaskSessions => "Update task sessions",
        MigrationStep::Finish => "Finish migration",
    }
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_only_parent<'a>(_path: &'a Path, _error: &io::Error) -> Option<&'a Path> {
    #[cfg(unix)]
    if _error.kind() == io::ErrorKind::PermissionDenied {
        return _path.parent().filter(|parent| {
            parent
                .metadata()
                .is_ok_and(|metadata| metadata.permissions().readonly())
        });
    }
    None
}

fn write_private(step: MigrationStep, path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_private(path, bytes, AtomicWritePolicy::ReplaceDestination).map_err(|error| {
        let kind = match &error {
            orca_platform::PlatformError::Io { kind, .. } => *kind,
            _ => io::ErrorKind::Other,
        };
        let error = io::Error::new(kind, error);
        at_path(step, read_only_parent(path, &error).unwrap_or(path))(error)
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(all(test, unix))]
struct DirectoryMode {
    directory: fs::File,
    original: fs::Permissions,
}

#[cfg(all(test, unix))]
impl DirectoryMode {
    fn set(path: &Path, mode: u32) -> Self {
        use std::os::unix::fs::PermissionsExt;

        // Keep the directory handle so restoration also works after a rename.
        let directory = fs::File::open(path).unwrap();
        let original = directory.metadata().unwrap().permissions();
        let guard = Self {
            directory,
            original,
        };
        guard
            .directory
            .set_permissions(fs::Permissions::from_mode(mode))
            .unwrap();
        guard
    }

    fn assert_restored(self) {
        let directory = self.directory.try_clone().unwrap();
        let original = self.original.clone();
        drop(self);
        assert_eq!(
            directory.metadata().unwrap().permissions(),
            original,
            "fixture directory permissions were not restored"
        );
    }
}

#[cfg(all(test, unix))]
impl Drop for DirectoryMode {
    fn drop(&mut self) {
        let _ = self.directory.set_permissions(self.original.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::command::migrate::tests::{account, add_session, no_processes, write_journal};
    use crate::command::migrate::{MigrateRequest, MigrateTerminals, run_in};
    use crate::diagnostics::check_home_migration_in;
    #[cfg(unix)]
    fn make_foreign_link(link: &Path, target: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).unwrap();
        true
    }

    #[cfg(windows)]
    fn make_foreign_link(link: &Path, target: &Path) -> bool {
        match std::os::windows::fs::symlink_dir(target, link) {
            Ok(()) => true,
            Err(error) if error.raw_os_error() == Some(1314) => false,
            Err(error) => panic!("creating fixture symlink: {error}"),
        }
    }

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    fn run_cli(account: &Path, rollback: bool) -> (i32, String) {
        let request = MigrateRequest {
            yes: true,
            rollback,
            ..Default::default()
        };
        let mut out = Vec::new();
        let code = run_in(
            account,
            &no_env,
            request,
            no_processes,
            MigrateTerminals {
                stdin_is_terminal: false,
                stdout_is_terminal: false,
            },
            &mut &b""[..],
            &mut out,
        );
        (code, String::from_utf8(out).unwrap())
    }

    #[cfg(unix)]
    #[test]
    fn rollback_in_a_read_only_home_advises_retrying_the_rollback() {
        use std::os::unix::fs::PermissionsExt;

        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        fs::create_dir(&paths.from).unwrap();
        fs::write(paths.from.join("data"), b"kept").unwrap();
        migrate(&paths, no_processes, &mut |_| {}).unwrap();

        let permissions = DirectoryMode::set(&paths.to, 0o555);
        assert_eq!(
            fs::metadata(&paths.to).unwrap().permissions().mode() & 0o777,
            0o555
        );
        let (code, text) = run_cli(account.path(), true);

        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("Migration failed: Move home at ~/.risso:"),
            "{text}"
        );
        let command = orca_core::brand::launched_command_name();
        assert_eq!(
            text.lines().last().unwrap(),
            format!("Fix the permissions of ~/.risso, then run `{command} migrate --rollback`."),
            "{text}"
        );
        assert!(!paths.to.join(JOURNAL_FILE).exists());
        permissions.assert_restored();
        let (code, text) = run_cli(account.path(), true);
        assert_eq!(code, 0, "{text}");
        assert_eq!(fs::read(paths.from.join("data")).unwrap(), b"kept");
    }

    #[cfg(unix)]
    #[test]
    fn forward_migration_in_a_read_only_home_advises_retrying_before_journaling() {
        use std::os::unix::fs::PermissionsExt;

        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        fs::create_dir(&paths.from).unwrap();
        fs::write(paths.from.join("data"), b"kept").unwrap();

        let permissions = DirectoryMode::set(&paths.from, 0o555);
        assert_eq!(
            fs::metadata(&paths.from).unwrap().permissions().mode() & 0o777,
            0o555
        );
        let (code, text) = run_cli(account.path(), false);

        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("Migration failed: Move home at ~/.orca:"),
            "{text}"
        );
        let command = orca_core::brand::launched_command_name();
        assert_eq!(
            text.lines().last().unwrap(),
            format!("Fix the permissions of ~/.orca, then run `{command} migrate`."),
            "{text}"
        );
        assert!(!paths.from.join(JOURNAL_FILE).exists());
        permissions.assert_restored();
        let (code, text) = run_cli(account.path(), false);
        assert_eq!(code, 0, "{text}");
        assert_eq!(fs::read(paths.to.join("data")).unwrap(), b"kept");
    }

    #[test]
    fn wrapping_a_path_error_again_keeps_its_original_context() {
        #[cfg(unix)]
        let code = libc::EACCES;
        #[cfg(windows)]
        let code = 5;

        let paths = MigrationPaths::in_account(Path::new("fixture"));
        let entry = paths.from.join("task-sessions");
        let error =
            at_path(MigrationStep::RewriteTaskSessions, &entry)(io::Error::from_raw_os_error(code));
        let error = at_path(MigrationStep::PlanMigration, &paths.from)(error);
        let error = plan_error(MigrationDirection::Forward, error);
        assert!(
            matches!(&error, MigrationError::PlanIo { step: MigrationStep::RewriteTaskSessions, path, error, .. }
            if path == &entry && error.raw_os_error() == Some(code)),
            "{error}"
        );
    }

    struct GuidanceShapeCoverage(Vec<&'static str>);

    impl Drop for GuidanceShapeCoverage {
        fn drop(&mut self) {
            if std::thread::panicking() {
                return;
            }
            for shape in ["file", "compatibility-link", "older-data"] {
                assert!(
                    self.0.contains(&shape),
                    "the shape loop ended before checking {shape}"
                );
            }
        }
    }

    #[cfg(unix)]
    fn incomplete_merge_with_private_subdirectory(
        account: &Path,
        winner: merge::MergeWinner,
    ) -> DirectoryMode {
        let paths = MigrationPaths::in_account(account);
        fs::create_dir(&paths.from).unwrap();
        fs::create_dir(&paths.to).unwrap();
        let (winner_home, loser_home, location) = match winner {
            merge::MergeWinner::Orca => (&paths.from, &paths.to, &paths.from),
            merge::MergeWinner::Risso => (&paths.to, &paths.from, &paths.to),
        };
        if winner == merge::MergeWinner::Risso {
            fs::write(winner_home.join(HOME_MARKER_FILE), b"").unwrap();
        }
        for home in [winner_home, loser_home] {
            fs::create_dir(home.join("private")).unwrap();
            fs::write(home.join("private/data"), b"fixture").unwrap();
        }
        let permissions = DirectoryMode::set(&loser_home.join("private"), 0o000);
        let journal = serde_json::json!({
            "from": paths.from,
            "to": paths.to,
            "direction": "Forward",
            "startedAtMs": 1,
            "merges": [{
                "winner": match winner {
                    merge::MergeWinner::Orca => "Orca",
                    merge::MergeWinner::Risso => "Risso",
                },
                "keepIndex": false,
                "backup": null,
                "clashes": [],
                "walked": false,
                "complete": false
            }]
        });
        fs::write(location.join(JOURNAL_FILE), journal.to_string()).unwrap();
        permissions
    }

    #[cfg(unix)]
    struct TempHomeCleanup(PathBuf);

    #[cfg(unix)]
    impl Drop for TempHomeCleanup {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;

            let private = self.0.join(".risso/private");
            if private.exists() {
                let _ = fs::set_permissions(&private, fs::Permissions::from_mode(0o700));
            }
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_merge_fixture_restores_permissions_before_temp_home_cleanup() {
        let account = account();
        let path = account.path().to_path_buf();
        let cleanup = TempHomeCleanup(path.clone());
        let unwind = std::panic::catch_unwind(|| {
            let _account = account;
            let _permissions =
                incomplete_merge_with_private_subdirectory(&path, merge::MergeWinner::Orca);
            std::panic::panic_any("permission fixture unwind");
        });
        assert_eq!(
            unwind.unwrap_err().downcast_ref::<&str>(),
            Some(&"permission fixture unwind")
        );
        let was_left_behind = path.exists();
        drop(cleanup);
        assert!(
            !was_left_behind,
            "temp home was left behind: {}",
            path.display()
        );
    }

    #[cfg(unix)]
    #[test]
    fn cli_case_a_plan_permission_error_names_the_loser_directory() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        for interrupted in [false, true] {
            let account = account();
            let permissions = incomplete_merge_with_private_subdirectory(
                account.path(),
                merge::MergeWinner::Orca,
            );
            let paths = MigrationPaths::in_account(account.path());
            if !interrupted {
                fs::remove_file(paths.from.join(JOURNAL_FILE)).unwrap();
            }
            let (code, text) = run_cli(account.path(), false);
            assert_eq!(code, 1, "{text}");
            let failure = text.lines().next().unwrap();
            assert!(
                failure.starts_with("Migration failed: Merge homes at ~/.risso/private:"),
                "{text}"
            );
            assert_eq!(failure.matches("~/.risso/private").count(), 1, "{text}");
            assert!(
                text.contains("Fix the permissions of ~/.risso/private"),
                "{text}"
            );
            assert!(!text.contains("to finish"), "{text}");
            permissions.assert_restored();
        }
    }

    #[cfg(unix)]
    #[test]
    fn cli_case_b_plan_permission_error_names_orca_not_risso() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = account();
        let permissions =
            incomplete_merge_with_private_subdirectory(account.path(), merge::MergeWinner::Risso);
        let (code, text) = run_cli(account.path(), false);
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("~/.orca/private"), "{text}");
        assert!(
            text.contains("Fix the permissions of ~/.orca/private"),
            "{text}"
        );
        assert!(!text.contains("Fix the permissions of ~/.risso"), "{text}");
        permissions.assert_restored();
    }

    #[cfg(unix)]
    #[test]
    fn runtime_merge_permission_error_names_the_failed_entry() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        let common = paths.to.join("common");
        fs::create_dir_all(paths.from.join("common")).unwrap();
        fs::create_dir_all(&common).unwrap();
        fs::write(paths.from.join("common").join("winner"), b"winner").unwrap();
        fs::write(common.join("new"), b"new").unwrap();
        let permissions = DirectoryMode::set(&common, 0o555);
        let (code, text) = run_cli(account.path(), false);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("Migration failed: Merge homes at ~/.risso/common:"),
            "{text}"
        );
        let command = orca_core::brand::launched_command_name();
        assert!(
            text.contains(&format!(
                "Fix the permissions of ~/.risso/common, then run `{command} migrate`."
            )),
            "{text}"
        );
        assert!(!text.contains("to continue"), "{text}");
        permissions.assert_restored();
        let (code, text) = run_cli(account.path(), false);
        assert_eq!(code, 0, "{text}");
        assert_eq!(
            fs::read(paths.to.join("common").join("new")).unwrap(),
            b"new"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_loser_only_directory_is_planned_and_reports_a_failed_rename() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        let private = paths.to.join("private");
        fs::create_dir(&paths.from).unwrap();
        fs::write(paths.from.join("winner"), b"winner").unwrap();
        fs::create_dir_all(&private).unwrap();
        fs::write(private.join("data"), b"data").unwrap();
        let permissions = DirectoryMode::set(&private, 0o000);
        let planned = plan(&paths);
        let result = migrate(&paths, no_processes, &mut |_| {});
        assert_eq!(planned.unwrap().merge.unwrap().entries, 1);
        permissions.assert_restored();
        // Some filesystems allow this directory rename even with mode 000.
        if let Err(error) = result {
            assert!(
                matches!(&error, MigrationError::PathIo { step: MigrationStep::MergeHomes, path, error } if path == &private && error.kind() == io::ErrorKind::PermissionDenied),
                "{error}"
            );
            let status = migration_status_in(account.path(), &no_env);
            assert_eq!(
                crate::command::migrate::failure_guidance(
                    "risso",
                    account.path(),
                    &status,
                    MigrationDirection::Forward,
                    Some(&error)
                ),
                "Fix the permissions of ~/.risso/private, then run `risso migrate`."
            );
            assert_eq!(run_cli(account.path(), false).0, 0);
        }
        assert_eq!(fs::read(private.join("data")).unwrap(), b"data");
    }

    #[cfg(unix)]
    #[test]
    fn rollback_plan_errors_use_the_rollback_step_label() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = account();
        let home = account.path().join(".risso");
        fs::create_dir_all(home.join("task-sessions")).unwrap();
        fs::write(home.join(MARKER_FILE), b"{}").unwrap();
        let permissions = DirectoryMode::set(&home.join("task-sessions"), 0o000);
        let (code, text) = run_cli(account.path(), true);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.starts_with("Migration failed: Update task sessions at ~/.risso/task-sessions:"),
            "{text}"
        );
        let command = orca_core::brand::launched_command_name();
        assert!(text.contains(&format!("Fix the permissions of ~/.risso/task-sessions, then run `{command} migrate --rollback`.")), "{text}");
        assert!(!text.contains("Merge homes"), "{text}");
        permissions.assert_restored();
    }

    #[cfg(unix)]
    #[test]
    fn forward_task_plan_errors_use_the_task_step_and_print_the_path_once() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        let tasks = paths.from.join("task-sessions");
        fs::create_dir_all(tasks.join("s1")).unwrap();
        fs::write(tasks.join("s1").join("tasks.json"), b"{}").unwrap();
        let permissions = DirectoryMode::set(&tasks, 0o000);
        let (code, text) = run_cli(account.path(), false);
        assert_eq!(code, 1, "{text}");
        let failure = text.lines().next().unwrap();
        assert!(
            failure.starts_with("Migration failed: Update task sessions at ~/.orca/task-sessions:"),
            "{text}"
        );
        permissions.assert_restored();
        assert_eq!(
            failure.matches("~/.orca/task-sessions").count(),
            1,
            "{text}"
        );
    }

    #[test]
    fn index_plan_errors_use_the_index_step() {
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        fs::create_dir(&paths.from).unwrap();
        let index = paths
            .from
            .join(crate::thread_store::session_index::DATABASE_FILENAME);
        fs::write(&index, b"broken SQLite index").unwrap();
        let error = plan_error(MigrationDirection::Forward, plan(&paths).unwrap_err());
        assert!(
            matches!(&error, MigrationError::PlanIo { step: MigrationStep::RewriteSessionIndex, path, .. } if path == &index),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn repair_plan_errors_use_the_repair_step_label() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = account();
        let home = account.path().join(".risso");
        fs::create_dir_all(home.join("task-sessions")).unwrap();
        fs::write(home.join(MARKER_FILE), b"{}").unwrap();
        fs::write(home.join(HOME_MARKER_FILE), b"").unwrap();
        let permissions = DirectoryMode::set(&home.join("task-sessions"), 0o000);
        let (code, text) = run_cli(account.path(), false);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.starts_with("Migration failed: Update task sessions at ~/.risso/task-sessions:"),
            "{text}"
        );
        assert!(!text.contains("Merge homes"), "{text}");
        permissions.assert_restored();
    }

    #[test]
    fn plan_error_keeps_the_journal_path_when_journal_data_is_invalid() {
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        fs::create_dir(&paths.from).unwrap();
        let journal = paths.from.join(JOURNAL_FILE);
        fs::write(&journal, serde_json::json!({"from": 1, "to": &paths.to, "direction": "Forward", "startedAtMs": 1}).to_string()).unwrap();

        let error = plan(&paths).unwrap_err();
        let migration_error = plan_error(MigrationDirection::Forward, error);
        let MigrationError::PlanIo {
            step, path, error, ..
        } = migration_error
        else {
            panic!("expected a path-bearing plan error: {migration_error:?}");
        };
        assert_eq!(step, MigrationStep::PlanMigration);
        assert_eq!(path.as_path(), journal.as_path());
        assert!(error.to_string().contains("invalid type"), "{error}");
    }

    #[test]
    fn planned_backup_name_is_used_by_the_run() {
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        fs::create_dir(&paths.from).unwrap();
        fs::create_dir(&paths.to).unwrap();
        fs::write(paths.from.join("winner"), b"winner").unwrap();
        fs::write(paths.to.join("winner"), b"loser").unwrap();
        fs::write(paths.to.join("moved"), b"moved").unwrap();
        let planned = plan(&paths).unwrap().merge.unwrap().backup.unwrap();
        let report =
            migrate_with_backup(&paths, no_processes, Some(&planned), &mut |_| {}).unwrap();
        assert_eq!(report.merge_backups.len(), 1);
        assert_eq!(report.merge_backups[0].file_name(), planned.file_name());
    }

    #[test]
    fn failed_case_a_rename_preserves_merge_report_and_rebuilds_the_index_on_retry() {
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        for (home, content) in [(&paths.from, b"old"), (&paths.to, b"new")] {
            fs::create_dir(home).unwrap();
            fs::write(home.join("config.toml"), content).unwrap();
        }
        add_session(&paths.to);
        let imported =
            fs::read_to_string(paths.to.join("sessions/2026/12/06/session.jsonl")).unwrap();
        let imported: serde_json::Value = serde_json::from_str(&imported).unwrap();
        let imported_id = imported["session_id"].as_str().unwrap();
        // The winner's index must exist so the winner needs a rebuild to pick up the stray session.
        crate::thread_store::session_index::backfill(&paths.from, false).unwrap();
        let error = move_home_after_check(
            &paths,
            MigrationDirection::Forward,
            None,
            &mut |_| {},
            |from, to| {
                assert_eq!((from, to), (paths.from.as_path(), paths.to.as_path()));
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected home rename failure",
                ))
            },
        )
        .unwrap_err();
        assert!(matches!(
            &error,
            MigrationError::PathIo {
                step: MigrationStep::MoveHome,
                path,
                ..
            } if path == &paths.from
        ));
        let (location, journal) = locate_journal(&paths).unwrap().unwrap();
        assert_eq!(location, paths.from);
        assert_eq!(journal.merges.len(), 1);
        assert!(journal.merges[0].complete);
        assert!(!paths.from.join(HOME_MARKER_FILE).exists());

        let (code, text) = run_cli(account.path(), false);
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains("Merge backup at ~/.risso/merge-backups/"),
            "{text}"
        );
        assert!(
            text.contains("Clash: config.toml saved at ~/.risso/merge-backups/"),
            "{text}"
        );
        let check = check_home_migration_in(account.path(), &no_env, "orca");
        assert!(
            check
                .detail
                .contains("Clash: config.toml saved at ~/.risso/merge-backups/"),
            "{}",
            check.detail
        );
        orca_core::home::install_test_orca_home(Some(paths.to));
        let sessions = crate::thread_store::list_sessions(20);
        orca_core::home::install_test_orca_home(None);
        assert!(
            sessions
                .unwrap()
                .iter()
                .any(|session| session.session_id == imported_id)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_reappeared_loser_is_walked_without_repointing_the_original_backup() {
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        fs::create_dir(&paths.from).unwrap();
        fs::create_dir(&paths.to).unwrap();
        fs::write(paths.from.join("config.toml"), b"winner").unwrap();
        fs::write(paths.to.join("config.toml"), b"first loser").unwrap();
        let stopped = std::panic::catch_unwind(|| {
            let _ = migrate(&paths, no_processes, &mut |event| {
                if matches!(
                    event,
                    MigrationEvent::StepStarted(MigrationStep::BackupMerge)
                ) {
                    let journal = serde_json::from_slice::<Journal>(
                        &fs::read(paths.from.join(JOURNAL_FILE)).unwrap(),
                    )
                    .unwrap();
                    let backup = journal.merges[0].backup.as_ref().unwrap();
                    fs::rename(&paths.to, backup).unwrap();
                    fs::create_dir(&paths.to).unwrap();
                    fs::create_dir_all(paths.to.join("nested")).unwrap();
                    fs::write(paths.to.join("nested/recreated"), b"new data").unwrap();
                    panic!("leave a new loser after the backup rename");
                }
            });
        });
        assert!(stopped.is_err());
        let first: serde_json::Value =
            serde_json::from_slice(&fs::read(paths.from.join(JOURNAL_FILE)).unwrap()).unwrap();
        let original_backup = PathBuf::from(first["merges"][0]["backup"].as_str().unwrap());
        let report = migrate(&paths, no_processes, &mut |_| {}).unwrap();
        assert!(original_backup.join("config.toml").is_file());
        assert!(paths.to.join("nested/recreated").is_file());
        assert!(!report.merge_clashes.is_empty());
        assert!(
            report
                .merge_clashes
                .iter()
                .any(|clash| clash.relative_path == Path::new("config.toml"))
        );
        assert!(
            report
                .merge_clashes
                .iter()
                .all(|clash| clash.backup_path.exists())
        );
        let traveled_backup = paths
            .to
            .join("merge-backups")
            .join(original_backup.file_name().unwrap());
        assert!(report.merge_backups.contains(&traveled_backup));
    }

    #[test]
    fn incomplete_guidance_distinguishes_old_data_obstructions_and_the_compatibility_link() {
        let command = orca_core::brand::launched_command_name();
        let mut covered_shapes = GuidanceShapeCoverage(Vec::new());
        for (shape, expected) in [
            (
                "file",
                "move the entry at ~/.orca to a safe location".into(),
            ),
            (
                "foreign-link",
                "move the entry at ~/.orca to a safe location".into(),
            ),
            (
                "compatibility-link",
                format!("Run `{command} migrate` to finish."),
            ),
            (
                "older-data",
                format!("Run `{command} migrate` to merge the older Orca data"),
            ),
        ] {
            let account = account();
            let paths = MigrationPaths::in_account(account.path());
            write_journal(account.path(), false);
            match shape {
                "file" => fs::write(&paths.from, b"").unwrap(),
                "foreign-link" => {
                    let external = account.path().join("external");
                    fs::create_dir(&external).unwrap();
                    if !make_foreign_link(&paths.from, &external) {
                        continue;
                    }
                }
                "compatibility-link" => create_legacy_link(&paths).unwrap(),
                "older-data" => fs::create_dir(&paths.from).unwrap(),
                _ => unreachable!(),
            }
            let doctor = check_home_migration_in(account.path(), &no_env, command);
            let (code, refusal) = run_cli(account.path(), true);
            assert_eq!(code, 1, "{shape}: {refusal}");
            for text in [&doctor.detail, &refusal] {
                assert!(
                    text.contains("A migration stopped part-way."),
                    "{shape}: {text}"
                );
                assert!(text.contains(&expected), "{shape}: {text}");
            }
            covered_shapes.0.push(shape);
        }

        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        write_journal(account.path(), true);
        fs::create_dir(&paths.to).unwrap();
        fs::write(paths.to.join(HOME_MARKER_FILE), b"").unwrap();
        let check = check_home_migration_in(account.path(), &no_env, command);
        assert_eq!(
            check.detail,
            format!(
                "A migration stopped part-way. Run `{command} migrate --rollback` to finish the rollback."
            )
        );
        let status = migration_status_in(account.path(), &no_env);
        let error = MigrationError::Conflict(paths.from);
        let guidance = crate::command::migrate::failure_guidance(
            command,
            account.path(),
            &status,
            MigrationDirection::Rollback,
            Some(&error),
        );
        assert!(
            guidance.contains("move the entry at ~/.orca to a safe location"),
            "{guidance}"
        );
    }

    #[test]
    fn doctor_reports_the_selected_home_when_orca_is_linked_elsewhere() {
        let account = account();
        let paths = MigrationPaths::in_account(account.path());
        let external = account.path().join("external");
        fs::create_dir(&external).unwrap();
        if !make_foreign_link(&paths.from, &external) {
            return;
        }
        let linked = check_home_migration_in(account.path(), &no_env, "risso");
        assert!(
            linked.detail.contains("Risso keeps using it"),
            "{}",
            linked.detail
        );
        fs::create_dir(&paths.to).unwrap();
        fs::write(paths.to.join(HOME_MARKER_FILE), b"").unwrap();
        let marked = check_home_migration_in(account.path(), &no_env, "risso");
        assert_eq!(marked.detail, "home ~/.risso");
        write_journal(account.path(), false);
        let incomplete = check_home_migration_in(account.path(), &no_env, "risso");
        assert!(
            incomplete
                .detail
                .starts_with("A migration stopped part-way."),
            "{}",
            incomplete.detail
        );
    }

    #[cfg(windows)]
    #[test]
    fn legacy_link_program_uses_backslashes() {
        let program = legacy_link_program();
        let program = program.to_string_lossy();
        assert!(!program.contains('/'), "{program}");
        assert!(program.ends_with(r"System32\cmd.exe"), "{program}");
    }

    #[test]
    fn production_status_is_disabled_in_unit_tests() {
        assert!(matches!(migration_status(), MigrationStatus::NotNeeded));
    }
}
