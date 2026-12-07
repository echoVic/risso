use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    DISMISSED_FILE, HOME_MARKER_FILE, JOURNAL_FILE, Journal, MARKER_FILE, MergeClash,
    MigrationDirection, MigrationError, MigrationEvent, MigrationPaths, MigrationReport,
    MigrationStep, optional, real_directory, run_step, step_error, write_journal,
};
use crate::thread_store::session_index::DATABASE_FILENAME;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum MergeWinner {
    Orca,
    Risso,
}

impl MergeWinner {
    pub fn homes(self, paths: &MigrationPaths) -> (&Path, &Path) {
        match self {
            Self::Orca => (&paths.from, &paths.to),
            Self::Risso => (&paths.to, &paths.from),
        }
    }
}

#[derive(Debug)]
pub struct MergePlan {
    pub winner: MergeWinner,
    pub entries: u64,
    pub clashes: u64,
    pub backup: Option<PathBuf>,
    pub(super) loser: Option<PathBuf>,
    pub(super) keep_index: bool,
    pub(crate) remaining_steps: u8,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct JournalMerge {
    pub(super) winner: MergeWinner,
    pub(super) keep_index: bool,
    /// A selected path is persisted before any rename of the loser directory.
    pub(super) backup: Option<PathBuf>,
    pub(super) clashes: Vec<PathBuf>,
    pub(super) walked: bool,
    pub(super) complete: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

impl JournalMerge {
    fn active(journal: &Journal) -> Option<&Self> {
        journal.merges.last().filter(|merge| !merge.complete)
    }
}

fn new_winner(paths: &MigrationPaths, location: Option<&Path>) -> io::Result<Option<MergeWinner>> {
    if !real_directory(&paths.from) || !paths.to.is_dir() {
        return Ok(None);
    }
    let winner = if location == Some(paths.to.as_path())
        || orca_core::home::is_risso_home(&paths.to)
    {
        MergeWinner::Risso
    } else if real_directory(&paths.to) && fs::read_dir(&paths.to)?.next().transpose()?.is_some() {
        MergeWinner::Orca
    } else {
        return Ok(None);
    };
    Ok(Some(winner))
}

pub(super) fn plan(
    paths: &MigrationPaths,
    located: Option<&(PathBuf, Journal)>,
) -> io::Result<Option<MergePlan>> {
    let (location, active) = match located {
        Some((_, journal)) if journal.direction == MigrationDirection::Rollback => return Ok(None),
        Some((location, journal)) => (Some(location.as_path()), JournalMerge::active(journal)),
        None => (None, None),
    };
    let winner = match active {
        Some(merge) => merge.winner,
        None => match new_winner(paths, location)? {
            Some(winner) => winner,
            None => return Ok(None),
        },
    };
    let (winner_home, loser) = winner.homes(paths);
    let mut inventory = Inventory::default();
    let has_loser = real_directory(loser);
    let keep_index = active.map_or_else(|| both_indexes(winner_home, loser), |m| m.keep_index);
    if has_loser {
        walk(
            loser,
            winner_home,
            Path::new(""),
            keep_index,
            false,
            &mut inventory,
        )?;
    }
    let backup = match active {
        Some(merge) if merge.walked => merge.backup.clone(),
        Some(merge) if merge.backup.is_some() => merge.backup.clone(),
        _ if inventory.remainder => Some(choose_backup(winner_home)?),
        _ => None,
    };
    Ok(Some(MergePlan {
        winner,
        entries: inventory.entries,
        clashes: active
            .filter(|merge| merge.walked)
            .map_or(inventory.clashes.len(), |m| m.clashes.len()) as u64,
        backup,
        loser: has_loser.then(|| loser.to_path_buf()),
        keep_index,
        remaining_steps: if active.is_some_and(|merge| merge.walked) {
            1
        } else {
            2
        },
    }))
}

pub(super) fn run(
    paths: &MigrationPaths,
    journal: &mut Journal,
    location: &mut PathBuf,
    proposed_backup: Option<&Path>,
    on_event: &mut dyn FnMut(MigrationEvent),
) -> Result<(), MigrationError> {
    let prepare = MigrationStep::MergeHomes;
    let mut proposed_backup = proposed_backup;
    loop {
        if JournalMerge::active(journal).is_none() {
            let winner = new_winner(paths, Some(location)).map_err(|e| step_error(prepare, e))?;
            let Some(winner) = winner else {
                return Ok(());
            };
            let (home, loser) = winner.homes(paths);
            // A top-level link may name the other home or one of its ancestors.
            let canonical = home.canonicalize().map_err(|e| step_error(prepare, e))?;
            let other = loser.canonicalize().map_err(|e| step_error(prepare, e))?;
            if canonical.starts_with(&other) || other.starts_with(&canonical) {
                return Err(MigrationError::Conflict(paths.to.clone()));
            }
            if !same_device(home, loser).map_err(|error| step_error(prepare, error))? {
                return Err(MigrationError::Io {
                    step: prepare,
                    error: io::Error::new(
                        io::ErrorKind::CrossesDevices,
                        "the two homes are on different devices; move them to the same device before migrating",
                    ),
                });
            }
            let keep_index = both_indexes(home, loser);
            let previous = if winner == MergeWinner::Risso && location != home {
                read_completed(home).map_err(|e| step_error(prepare, e))?
            } else {
                Vec::new()
            };
            if !previous.is_empty() {
                journal.report_merge_start = journal.merges.len() + previous.len();
            } else if journal.merges.is_empty() {
                journal.report_merge_start = 0;
            }
            journal.merges.extend(previous);
            journal.merges.push(JournalMerge {
                winner,
                keep_index,
                backup: proposed_backup.take().map(Path::to_path_buf),
                clashes: Vec::new(),
                walked: false,
                complete: false,
                warnings: Vec::new(),
            });
            *location = home.to_path_buf();
            write_journal(location, journal).map_err(|e| step_error(prepare, e))?;
        }
        let merge = journal.merges.last().expect("active merge");
        let (home, loser) = merge.winner.homes(paths);
        if !merge.walked {
            run_step(prepare, on_event, |_| {
                let merge = journal.merges.last_mut().expect("active merge");
                let mut inventory = Inventory::default();
                walk(
                    loser,
                    home,
                    Path::new(""),
                    merge.keep_index,
                    true,
                    &mut inventory,
                )?;
                merge.clashes = inventory.clashes;
                merge.clashes.sort_unstable();
                merge.backup = if inventory.remainder {
                    match merge.backup.take() {
                        Some(path) if optional(path.symlink_metadata())?.is_none() => Some(path),
                        _ => Some(choose_backup(home)?),
                    }
                } else {
                    None
                };
                merge.walked = true;
                write_journal(location, journal)
            })?;
        }
        let warning = run_step(MigrationStep::BackupMerge, on_event, |_| {
            let taken = match journal
                .merges
                .last()
                .and_then(|merge| merge.backup.as_ref())
            {
                Some(backup) => optional(backup.symlink_metadata())?.is_some(),
                None => false,
            } && real_directory(loser);
            let remainder_appeared = journal
                .merges
                .last()
                .is_some_and(|merge| merge.backup.is_none())
                && real_directory(loser)
                && fs::read_dir(loser)?.next().transpose()?.is_some();
            if taken || remainder_appeared {
                let replacement = choose_backup(home)?;
                journal.merges.last_mut().unwrap().backup = Some(replacement);
                write_journal(location, journal)?;
            }
            let backup = journal.merges.last().unwrap().backup.clone();
            let warning = finish_loser(loser, backup.as_deref())?;
            if let Some(warning) = &warning {
                journal
                    .merges
                    .last_mut()
                    .unwrap()
                    .warnings
                    .push(warning.clone());
            }
            journal.merges.last_mut().unwrap().complete = true;
            write_journal(location, journal)?;
            Ok(warning)
        })?;
        if let Some(message) = warning {
            on_event(MigrationEvent::Warning {
                step: MigrationStep::BackupMerge,
                message,
            });
        }
    }
}

fn same_device(first: &Path, second: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(fs::metadata(first)?.dev() == fs::metadata(second)?.dev())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let first = fs::metadata(first)?.volume_serial_number();
        let second = fs::metadata(second)?.volume_serial_number();
        return Ok(first.is_some() && first == second);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (first, second);
        Ok(true)
    }
}

fn finish_loser(loser: &Path, backup: Option<&Path>) -> io::Result<Option<String>> {
    let source = optional(loser.symlink_metadata())?;
    let Some(source) = source else {
        if let Some(backup) = backup
            && !real_directory(backup)
        {
            return Ok(Some(format!(
                "merge source and recorded backup are both missing: {}",
                backup.display()
            )));
        }
        return Ok(None);
    };
    if !source.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "the merge source is no longer a real directory",
        ));
    }
    if let Some(backup) = backup {
        if let Some(parent) = backup.parent() {
            fs::create_dir_all(parent)?;
        }
        if optional(backup.symlink_metadata())?.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("merge backup path was taken: {}", backup.display()),
            ));
        }
        orca_platform::fs::rename_noreplace(loser, backup)?;
    } else {
        fs::remove_dir(loser)?;
    }
    #[cfg(unix)]
    if optional(loser.symlink_metadata())?.is_none() {
        super::sync_directory(loser.parent().unwrap_or_else(|| Path::new(".")))?;
    }
    Ok(None)
}

#[derive(Default)]
struct Inventory {
    entries: u64,
    clashes: Vec<PathBuf>,
    remainder: bool,
}

fn walk(
    source: &Path,
    winner: &Path,
    relative: &Path,
    keep_index: bool,
    apply: bool,
    inventory: &mut Inventory,
) -> io::Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let path = entry.path();
        let rel = relative.join(&name);
        let target = winner.join(&rel);
        let root = relative.as_os_str().is_empty();
        if root
            && [JOURNAL_FILE, MARKER_FILE, HOME_MARKER_FILE, DISMISSED_FILE]
                .iter()
                .any(|file| name == *file)
        {
            inventory.remainder = true;
            continue;
        }
        let existing = optional(target.symlink_metadata())?;
        if let Some(base) = companion_base_name(&name)
            && source.join(&base).symlink_metadata().is_ok()
            && winner.join(relative.join(&base)).symlink_metadata().is_ok()
        {
            inventory.remainder = true;
            inventory.clashes.push(rel);
            continue;
        }
        if root && keep_index && index_file(&name) {
            inventory.remainder = true;
            if name == DATABASE_FILENAME || existing.is_some() {
                inventory.clashes.push(rel);
            }
        } else if existing.as_ref().is_some_and(fs::Metadata::is_dir) && entry.file_type()?.is_dir()
        {
            walk(&path, winner, &rel, keep_index, apply, inventory)?;
            if apply && fs::read_dir(&path)?.next().transpose()?.is_none() {
                fs::remove_dir(&path)?;
            }
        } else if existing.is_some() {
            inventory.remainder = true;
            inventory.clashes.push(rel);
        } else {
            if apply {
                if let Err(error) = orca_platform::fs::rename_noreplace(&path, &target) {
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        inventory.remainder = true;
                        inventory.clashes.push(rel);
                        continue;
                    }
                    return Err(error);
                }
                #[cfg(unix)]
                {
                    super::sync_directory(target.parent().expect("entry parent"))?;
                    super::sync_directory(source)?;
                }
            }
            inventory.entries += 1;
        }
    }
    Ok(())
}

fn index_file(name: &OsStr) -> bool {
    name == DATABASE_FILENAME
        || name == "sessions-index.sqlite3-wal"
        || name == "sessions-index.sqlite3-shm"
}

fn companion_base_name(name: &OsStr) -> Option<std::ffi::OsString> {
    let text = name.to_str()?;
    ["-wal", "-shm", "-journal"]
        .iter()
        .find_map(|suffix| text.strip_suffix(suffix).map(std::ffi::OsString::from))
}

fn both_indexes(winner: &Path, loser: &Path) -> bool {
    winner.join(DATABASE_FILENAME).symlink_metadata().is_ok()
        && loser.join(DATABASE_FILENAME).symlink_metadata().is_ok()
}

fn choose_backup(home: &Path) -> io::Result<PathBuf> {
    backup_at(
        &home.join("merge-backups"),
        &chrono::Local::now().format("%Y%m%d-%H%M%S").to_string(),
    )
}

fn backup_at(directory: &Path, stamp: &str) -> io::Result<PathBuf> {
    let name = stamp.to_owned();
    for suffix in 0.. {
        let path = directory.join(if suffix == 0 {
            name.clone()
        } else {
            format!("{name}-{suffix}")
        });
        if optional(path.symlink_metadata())?.is_none() {
            return Ok(path);
        }
    }
    unreachable!()
}

pub(super) fn read_completed(home: &Path) -> io::Result<Vec<JournalMerge>> {
    read_history(home, MARKER_FILE)
}

pub(super) fn read_dismissal(home: &Path) -> io::Result<Vec<JournalMerge>> {
    read_history(home, DISMISSED_FILE)
}

fn read_history(home: &Path, name: &str) -> io::Result<Vec<JournalMerge>> {
    #[derive(Deserialize)]
    struct Saved {
        #[serde(default)]
        merges: Vec<JournalMerge>,
    }
    let path = home.join(name);
    if !optional(path.symlink_metadata())?.is_some_and(|entry| entry.is_file()) {
        return Ok(Vec::new());
    }
    Ok(optional(fs::read(path))?
        .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
        .map_or_else(Vec::new, |saved| saved.merges))
}

fn clashes(merges: &[JournalMerge]) -> Vec<MergeClash> {
    merges
        .iter()
        .filter_map(|merge| merge.backup.as_ref().map(|backup| (merge, backup)))
        .filter(|(_, backup)| real_directory(backup))
        .flat_map(|(merge, backup)| {
            merge.clashes.iter().map(move |path| MergeClash {
                relative_path: path.clone(),
                backup_path: backup.join(path),
            })
        })
        .collect()
}

pub fn completed_clashes(home: &Path) -> io::Result<Vec<MergeClash>> {
    let mut merges = read_completed(home)?;
    merges.extend(read_dismissal(home)?);
    Ok(clashes(&merges))
}

pub(super) fn report(journal: &Journal, report: &mut MigrationReport) {
    report.merge_clashes = journal
        .merges
        .iter()
        .skip(journal.report_merge_start)
        .filter_map(|merge| merge.backup.as_ref().map(|backup| (merge, backup)))
        .map(|(merge, backup)| {
            let backup = effective_backup(journal, backup);
            (merge, backup)
        })
        .filter(|(_, backup)| real_directory(backup))
        .flat_map(|(merge, backup)| {
            merge.clashes.iter().map(move |path| MergeClash {
                relative_path: path.clone(),
                backup_path: backup.join(path),
            })
        })
        .collect();
    report.merge_backups = journal
        .merges
        .iter()
        .filter_map(|merge| {
            merge
                .backup
                .as_ref()
                .map(|backup| effective_backup(journal, backup))
        })
        .filter(|backup| real_directory(backup))
        .collect();
}

pub(super) fn run_clashes(journal: &Journal) -> Vec<MergeClash> {
    let mut result = MigrationReport::default();
    report(journal, &mut result);
    result.merge_clashes
}

pub(super) fn run_backups(journal: &Journal) -> Vec<PathBuf> {
    journal
        .merges
        .iter()
        .skip(journal.report_merge_start)
        .filter_map(|merge| {
            merge
                .backup
                .as_ref()
                .map(|backup| effective_backup(journal, backup))
        })
        .filter(|backup| real_directory(backup))
        .collect()
}

pub(super) fn run_warnings(journal: &Journal) -> Vec<String> {
    journal
        .merges
        .iter()
        .skip(journal.report_merge_start)
        .flat_map(|merge| merge.warnings.iter().cloned())
        .collect()
}

fn effective_backup(journal: &Journal, backup: &Path) -> PathBuf {
    backup.strip_prefix(&journal.from).map_or_else(
        |_| backup.to_path_buf(),
        |relative| journal.to.join(relative),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taken_backup_name_gets_a_suffix() {
        let account = tempfile::tempdir().unwrap();
        let directory = account.path().join("merge-backups");
        fs::create_dir(&directory).unwrap();
        let base = backup_at(&directory, "20261207-120000").unwrap();
        fs::create_dir(base).unwrap();
        assert!(
            backup_at(&directory, "20261207-120000")
                .unwrap()
                .ends_with("merge-backups/20261207-120000-1")
        );
    }

    #[test]
    fn homes_in_one_account_share_a_device() {
        let account = tempfile::tempdir().unwrap();
        let first = account.path().join("first");
        let second = account.path().join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        assert!(same_device(&first, &second).unwrap());
    }
}
