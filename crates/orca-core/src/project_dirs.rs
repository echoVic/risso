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
