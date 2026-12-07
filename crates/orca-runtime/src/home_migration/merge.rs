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

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct JournalMerge {
    winner: MergeWinner,
    keep_index: bool,
    /// A selected path is persisted before any rename of the loser directory.
    backup: Option<PathBuf>,
    clashes: Vec<PathBuf>,
    walked: bool,
    complete: bool,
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
        _ if inventory.remainder => Some(choose_backup(account(paths))?),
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
            let keep_index = both_indexes(home, loser);
            let previous = if winner == MergeWinner::Risso && location != home {
                read_completed(home).map_err(|e| step_error(prepare, e))?
            } else {
                Vec::new()
            };
            journal.merges.extend(previous);
            journal.merges.push(JournalMerge {
                winner,
                keep_index,
                backup: proposed_backup.take().map(Path::to_path_buf),
                clashes: Vec::new(),
                walked: false,
                complete: false,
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
                        _ => Some(choose_backup(account(paths))?),
                    }
                } else {
                    None
                };
                merge.walked = true;
                write_journal(location, journal)
            })?;
        }
        run_step(MigrationStep::BackupMerge, on_event, |_| {
            let merge = journal.merges.last_mut().expect("active merge");
            finish_loser(loser, merge.backup.as_deref())?;
            merge.complete = true;
            write_journal(location, journal)
        })?;
    }
}

fn finish_loser(loser: &Path, backup: Option<&Path>) -> io::Result<()> {
    let source = optional(loser.symlink_metadata())?;
    match (source, backup) {
        (None, Some(backup)) if !real_directory(backup) => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the merge source and its recorded backup are both missing",
        )),
        (None, _) => Ok(()),
        (Some(entry), _) if !entry.is_dir() => Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "the merge source is no longer a real directory",
        )),
        (Some(_), Some(backup)) => {
            if optional(backup.symlink_metadata())?.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("merge backup already exists at {}", backup.display()),
                ));
            }
            fs::rename(loser, backup)
        }
        (Some(_), None) => fs::remove_dir(loser),
    }?;
    #[cfg(unix)]
    super::sync_directory(loser.parent().unwrap_or_else(|| Path::new(".")))?;
    Ok(())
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
                fs::rename(&path, &target)?;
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

fn both_indexes(winner: &Path, loser: &Path) -> bool {
    winner.join(DATABASE_FILENAME).symlink_metadata().is_ok()
        && loser.join(DATABASE_FILENAME).symlink_metadata().is_ok()
}

fn account(paths: &MigrationPaths) -> &Path {
    paths.to.parent().unwrap_or_else(|| Path::new("."))
}

fn choose_backup(account: &Path) -> io::Result<PathBuf> {
    backup_at(
        account,
        &chrono::Local::now().format("%Y%m%d-%H%M%S").to_string(),
    )
}

fn backup_at(account: &Path, stamp: &str) -> io::Result<PathBuf> {
    let name = format!(".risso-merge-backup-{stamp}");
    for suffix in 0.. {
        let path = account.join(if suffix == 0 {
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
    report.merge_clashes = clashes(&journal.merges);
    report.merge_backups = journal
        .merges
        .iter()
        .filter_map(|merge| merge.backup.clone())
        .collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taken_backup_name_gets_a_suffix() {
        let account = tempfile::tempdir().unwrap();
        let base = backup_at(account.path(), "20261207-120000").unwrap();
        fs::create_dir(base).unwrap();
        assert!(
            backup_at(account.path(), "20261207-120000")
                .unwrap()
                .ends_with(".risso-merge-backup-20261207-120000-1")
        );
    }
}
