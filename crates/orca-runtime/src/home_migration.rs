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
}

impl fmt::Display for MigrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
                write!(f, "{count} Orca or Risso {noun} {verb} running")
            }
            Self::Conflict(path) => write!(
                f,
                "migration conflicts with an existing entry at {}",
                path.display()
            ),
            Self::NotMigrated => f.write_str("the Orca home has not been migrated"),
            Self::Io { step, error } => write!(f, "{}: {error}", step_label(*step)),
        }
    }
}

impl std::error::Error for MigrationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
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
        if orca_core::home::is_external_legacy_home(&paths.from, &paths.to) {
            return MigrationStatus::NotNeeded;
        }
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
    let merge = merge::plan(paths, located.as_ref())?;
    let home = located.as_ref().map(|(home, _)| home).unwrap_or_else(|| {
        if is_risso_home(&paths.to) || !real_directory(&paths.from) {
            &paths.to
        } else {
            &paths.from
        }
    });
    plan_for(paths, home, merge)
}

pub(crate) fn plan_rollback(paths: &MigrationPaths) -> io::Result<MigrationPlan> {
    let reverse = MigrationPaths {
        from: paths.to.clone(),
        to: paths.from.clone(),
    };
    let home = if real_directory(&paths.to) {
        &paths.to
    } else {
        &paths.from
    };
    plan_for(&reverse, home, None)
}

fn plan_for(
    paths: &MigrationPaths,
    home: &Path,
    merge: Option<MergePlan>,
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
    write_private(&dismissal, b"")
}

/// Move the default home forward, or finish the direction recorded in a journal.
pub fn migrate(
    paths: &MigrationPaths,
    list: ProcessLister,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<MigrationReport, MigrationError> {
    migrate_with_backup(paths, list, None, on_event)
}

pub(crate) fn migrate_with_backup(
    paths: &MigrationPaths,
    list: ProcessLister,
    backup: Option<&Path>,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<MigrationReport, MigrationError> {
    check_processes(list, on_event)?;
    move_home_after_check(paths, MigrationDirection::Forward, backup, on_event)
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
    move_home_after_check(paths, requested, None, on_event)
}

fn move_home_after_check(
    paths: &MigrationPaths,
    requested: MigrationDirection,
    proposed_backup: Option<&Path>,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<MigrationReport, MigrationError> {
    let step = MigrationStep::MoveHome;
    let journal = locate_journal(paths).map_err(|error| step_error(step, error))?;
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
        move_directory(&journal)?;
        on_event(MigrationEvent::StepFinished(step));
    } else if journal.direction == MigrationDirection::Forward
        && let Some(entry) =
            optional(paths.from.symlink_metadata()).map_err(|error| step_error(step, error))?
        && !is_link_to(&paths.from, &paths.to, &entry).map_err(|error| step_error(step, error))?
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
    let map_io = |error| step_error(MigrationStep::MoveHome, error);
    if location == paths.to {
        let Some(entry) = optional(paths.from.symlink_metadata()).map_err(map_io)? else {
            return Ok(None);
        };
        if !entry.is_dir() && !is_link_to(&paths.from, &paths.to, &entry).map_err(map_io)? {
            return Ok(Some(paths.from.clone()));
        }
    } else if real_directory(&paths.from) && pending_shape(paths).map_err(map_io)?.is_none() {
        return Ok(Some(paths.to.clone()));
    }
    Ok(None)
}

fn move_directory(journal: &Journal) -> Result<(), MigrationError> {
    let step = MigrationStep::MoveHome;
    let map_io = |error| step_error(step, error);
    let from = &journal.from;
    let to = &journal.to;
    if !optional(from.symlink_metadata())
        .map_err(map_io)?
        .is_some_and(|entry| entry.is_dir())
    {
        return Err(MigrationError::NotMigrated);
    }
    let destination = destination_metadata(to).map_err(map_io)?;
    if let Some(Destination::Entry(entry)) = &destination
        && (journal.direction != MigrationDirection::Rollback
            || !is_link_to(to, from, entry).map_err(map_io)?)
    {
        return Err(MigrationError::Conflict(to.clone()));
    }
    // Write the journal before removing the destination link or empty directory.
    let marker_existed = optional(from.join(HOME_MARKER_FILE).symlink_metadata())
        .map_err(map_io)?
        .is_some();
    if journal.direction == MigrationDirection::Forward {
        write_private(&from.join(HOME_MARKER_FILE), b"").map_err(map_io)?;
    }
    write_journal(from, journal).map_err(map_io)?;
    match destination {
        Some(Destination::EmptyDirectory) => fs::remove_dir(to).map_err(map_io)?,
        Some(Destination::Entry(entry)) => remove_legacy_link(to, &entry).map_err(map_io)?,
        None => {}
    }
    if let Err(error) = fs::rename(from, to) {
        if journal.direction == MigrationDirection::Forward {
            let _ = fs::remove_file(from.join(JOURNAL_FILE));
            if !marker_existed {
                let _ = fs::remove_file(from.join(HOME_MARKER_FILE));
            }
        }
        return Err(map_io(error));
    }
    #[cfg(unix)]
    sync_directory(to.parent().unwrap_or_else(|| Path::new("."))).map_err(map_io)?;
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
            let rewritten = rewrite_session_index(to, from, to, progress)?;
            if rebuild && index_paths_are_regular(to)? {
                crate::thread_store::session_index::backfill(to, false)?;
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
    match journal.direction {
        MigrationDirection::Forward => {
            optional(fs::remove_file(journal.to.join(DISMISSED_FILE)))?;
            write_private(&journal.to.join(HOME_MARKER_FILE), b"")?;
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
            write_private(&file, &serde_json::to_vec(&complete)?)?;
            move_file_for_cleanup(&file, &marker)
        }
        MigrationDirection::Rollback => {
            optional(fs::remove_file(marker))?;
            optional(fs::remove_file(journal.to.join(HOME_MARKER_FILE)))?;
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
            write_private(&journal.to.join(DISMISSED_FILE), &saved)?;
            // Keep the journal discoverable until the rollback has finished.
            fs::remove_file(file)?;
            #[cfg(unix)]
            sync_directory(&journal.to)?;
            Ok(())
        }
    }
}

fn write_journal(home: &Path, journal: &Journal) -> io::Result<()> {
    write_private(&home.join(JOURNAL_FILE), &serde_json::to_vec(journal)?)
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
        let Some(metadata) = optional(file.symlink_metadata())? else {
            continue;
        };
        let result = if metadata.is_file() {
            fs::read(&file).and_then(|contents| {
                serde_json::from_slice::<Journal>(&contents).map_err(io::Error::other)
            })
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "migration journal is not a regular file",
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
        invalid = Some(io::Error::new(
            io::ErrorKind::InvalidData,
            "migration journal paths do not match this account",
        ));
    }
    invalid.map_or(Ok(None), Err)
}

fn require_marker(home: &Path, step: MigrationStep) -> Result<(), MigrationError> {
    let map_io = |error| step_error(step, error);
    if optional(home.symlink_metadata())
        .map_err(map_io)?
        .is_some_and(|entry| entry.is_dir())
        && optional(home.join(MARKER_FILE).symlink_metadata())
            .map_err(map_io)?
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
    #[cfg(windows)]
    let error = if matches!(
        step,
        MigrationStep::MoveHome | MigrationStep::MergeHomes | MigrationStep::BackupMerge
    ) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
    {
        io::Error::new(
            error.kind(),
            format!("close programs that use files in the Orca or Risso home, then retry: {error}"),
        )
    } else {
        error
    };
    MigrationError::Io { step, error }
}

pub fn step_label(step: MigrationStep) -> &'static str {
    match step {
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

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_private(path, bytes, AtomicWritePolicy::ReplaceDestination)
        .map_err(io::Error::other)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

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
