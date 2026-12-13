use std::path::{Component, Path, PathBuf};

use orca_core::project_dirs::PROJECT_DIR_NAMES;

/// Where a path sits inside a Risso or legacy Orca worktree.
pub(crate) struct OrcaWorktreePlace {
    pub(crate) root: PathBuf,
    pub(crate) name: String,
    pub(crate) rest: PathBuf,
}

pub(crate) fn format_worktree_label(name: &str) -> String {
    format!("worktree {}", crate::command_surface::single_line(name))
}

pub(crate) fn orca_worktree_of(path: &Path) -> Option<OrcaWorktreePlace> {
    let mut root = PathBuf::new();
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        if PROJECT_DIR_NAMES
            .iter()
            .any(|name| component == Component::Normal(name.as_ref()))
            && components.peek() == Some(&Component::Normal("worktrees".as_ref()))
        {
            components.next();
            let Component::Normal(name) = components.next()? else {
                return None;
            };
            return Some(OrcaWorktreePlace {
                root,
                name: name.to_string_lossy().into_owned(),
                rest: components.collect(),
            });
        }
        root.push(component);
    }
    None
}

/// The project folder is `<root>/<rest>` inside a managed worktree, or the path itself.
pub(crate) fn project_folder_of(path: &Path) -> PathBuf {
    orca_worktree_of(path).map_or_else(
        || path.to_path_buf(),
        |OrcaWorktreePlace { mut root, rest, .. }| {
            root.extend(rest.components());
            root
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risso_and_legacy_worktrees_belong_to_their_project() {
        let project = Path::new("projects").join("main");
        for directory in [".risso", ".orca"] {
            let worktree = project.join(directory).join("worktrees").join("wt-test");
            let place = orca_worktree_of(&worktree).unwrap_or_else(|| {
                panic!("{} should be recognized as a worktree", worktree.display())
            });
            assert_eq!(place.root, project);
            assert_eq!(place.name, "wt-test");
            assert_eq!(place.rest, Path::new(""));
            assert_eq!(project_folder_of(&worktree), project);

            let subfolder = Path::new("packages").join("界");
            let nested = worktree.join(&subfolder);
            let place = orca_worktree_of(&nested).unwrap();
            assert_eq!(place.root, project);
            assert_eq!(place.name, "wt-test");
            assert_eq!(place.rest, subfolder);
            assert_eq!(project_folder_of(&nested), project.join(subfolder));
        }
    }
}
