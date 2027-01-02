//! Where a project keeps its Risso files: `.risso/`, or `.orca/` from before 0.6.0.

use std::path::{Path, PathBuf};

use crate::brand::{LEGACY_PROJECT_DIR_NAME, PROJECT_DIR_NAME};

pub const PROJECT_DIR_NAMES: [&str; 2] = [PROJECT_DIR_NAME, LEGACY_PROJECT_DIR_NAME];

/// The directory new project files go to: `.risso/`, unless only `.orca/`
/// exists, so a project never ends up split across both.
pub fn project_state_dir(root: &Path) -> PathBuf {
    let current = root.join(PROJECT_DIR_NAME);
    let legacy = root.join(LEGACY_PROJECT_DIR_NAME);
    if !current.exists() && legacy.is_dir() {
        legacy
    } else {
        current
    }
}

/// The project directories that exist, highest precedence first.
pub fn project_state_dirs_for_read(root: &Path) -> Vec<PathBuf> {
    PROJECT_DIR_NAMES
        .into_iter()
        .map(|name| root.join(name))
        .filter(|dir| dir.is_dir())
        .collect()
}

/// Whether `dot_git` is a folder without a `HEAD`, not a repository's git
/// folder or `.git` file. git passes over such a `.git` folder when it looks
/// for the repository a folder is in, and Risso does the same: on Linux and
/// Windows the sandbox keeps an empty, read-only `.git` (and `.agents` and
/// `.codex`) in a workspace that has none, which a file manager may still
/// put a file of its own in, and a workspace inside a repository still
/// belongs to that repository.
pub fn is_empty_git_folder(dot_git: &Path) -> bool {
    std::fs::symlink_metadata(dot_git).is_ok_and(|metadata| metadata.is_dir())
        && std::fs::symlink_metadata(dot_git.join("HEAD")).is_err()
}

/// Whether `folder` holds a `.git` that marks a repository: one that
/// exists, other than an empty folder ([`is_empty_git_folder`]).
pub fn has_git_marker(folder: &Path) -> bool {
    let dot_git = folder.join(".git");
    dot_git.exists() && !is_empty_git_folder(&dot_git)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_writes_go_to_risso_unless_only_orca_exists() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(project_state_dir(root.path()), root.path().join(".risso"));
        std::fs::create_dir(root.path().join(".orca")).unwrap();
        assert_eq!(project_state_dir(root.path()), root.path().join(".orca"));
        std::fs::create_dir(root.path().join(".risso")).unwrap();
        assert_eq!(project_state_dir(root.path()), root.path().join(".risso"));
    }

    #[test]
    fn an_empty_git_folder_marks_no_repository() {
        let root = tempfile::tempdir().unwrap();
        let dot_git = root.path().join(".git");
        assert!(!has_git_marker(root.path()));
        assert!(!is_empty_git_folder(&dot_git));

        std::fs::create_dir(&dot_git).unwrap();
        assert!(is_empty_git_folder(&dot_git));
        assert!(!has_git_marker(root.path()));

        // A file a file manager leaves in it does not make it a repository.
        std::fs::write(dot_git.join(".DS_Store"), "").unwrap();
        assert!(is_empty_git_folder(&dot_git));
        assert!(!has_git_marker(root.path()));

        std::fs::write(dot_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert!(!is_empty_git_folder(&dot_git));
        assert!(has_git_marker(root.path()));
    }

    #[test]
    fn a_git_file_marks_a_repository() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".git"), "gitdir: elsewhere\n").unwrap();

        assert!(!is_empty_git_folder(&root.path().join(".git")));
        assert!(has_git_marker(root.path()));
    }

    #[test]
    fn project_reads_list_existing_dirs_risso_first() {
        let root = tempfile::tempdir().unwrap();
        assert!(project_state_dirs_for_read(root.path()).is_empty());
        std::fs::create_dir(root.path().join(".orca")).unwrap();
        assert_eq!(
            project_state_dirs_for_read(root.path()),
            vec![root.path().join(".orca")]
        );
        std::fs::create_dir(root.path().join(".risso")).unwrap();
        assert_eq!(
            project_state_dirs_for_read(root.path()),
            vec![root.path().join(".risso"), root.path().join(".orca")]
        );
    }
}
