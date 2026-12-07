use std::path::{Component, Path, PathBuf};

/// Where a canonical path sits when it is inside an Orca worktree
/// `<root>/.orca/worktrees/<name>/<rest>`.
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
        if component == Component::Normal(".orca".as_ref())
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

/// The project folder a canonical path belongs to: `<root>/<rest>` inside an Orca worktree, else the path.
pub(crate) fn project_folder_of(path: &Path) -> PathBuf {
    orca_worktree_of(path).map_or_else(
        || path.to_path_buf(),
        |OrcaWorktreePlace { mut root, rest, .. }| {
            root.extend(rest.components());
            root
        },
    )
}
