use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use orca_core::project_dirs::{PROJECT_DIR_NAMES, project_state_dir, project_state_dirs_for_read};

use crate::git_command::{
    GitWrite, location_git_error, location_git_failure, location_git_stdout,
    location_write_succeeded, read_location_git, write_location_git,
};
use crate::workspace_status::{GitIdentity, discover_git_identity};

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

#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectHead {
    pub(crate) git: GitIdentity,
    pub(crate) commit: String,
}

#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrcaWorktree {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) branch: Option<String>,
    pub(crate) changed: usize,
    pub(crate) commits: usize,
    pub(crate) missing: bool,
}

#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectWorktrees {
    pub(crate) root: PathBuf,
    pub(crate) prefix: PathBuf,
    pub(crate) head: ProjectHead,
    pub(crate) local_changes: bool,
    pub(crate) worktrees: Vec<OrcaWorktree>,
    pub(crate) taken: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum WorktreeError {
    NotARepository,
    NoCommit,
    Git(String),
}

#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Removal {
    Removed { kept_branch_commits: Option<usize> },
    NeedsConfirmation { changed: usize, commits: usize },
}

impl std::fmt::Display for WorktreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotARepository => "Worktrees need a git repository.",
            Self::NoCommit => "Worktrees need a first commit.",
            Self::Git(message) => message,
        })
    }
}

impl std::error::Error for WorktreeError {}

pub(crate) fn repository_root(folder: &Path) -> Result<PathBuf, WorktreeError> {
    let output =
        read_location_git(folder, &["rev-parse", "--show-toplevel"]).map_err(WorktreeError::Git)?;
    if !output.success {
        return Err(WorktreeError::NotARepository);
    }
    let root = String::from_utf8(output.stdout).map_err(|error| git_error("rev-parse", error))?;
    Ok(PathBuf::from(trim_git_newline(&root)))
}

pub(crate) fn verify_head(folder: &Path) -> Result<String, WorktreeError> {
    let output = read_location_git(folder, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .map_err(WorktreeError::Git)?;
    if output.exit_code == Some(1) {
        return Err(WorktreeError::NoCommit);
    }
    if !output.success {
        return Err(WorktreeError::Git(location_git_failure(
            "rev-parse",
            &output,
        )));
    }
    let commit = String::from_utf8(output.stdout).map_err(|error| git_error("rev-parse", error))?;
    Ok(trim_git_newline(&commit).to_owned())
}

pub(crate) fn read_project_head(folder: &Path) -> Result<ProjectHead, WorktreeError> {
    let commit = verify_head(folder)?;
    let git = discover_git_identity(folder, |cwd, args| {
        read_location_git(cwd, args).map_err(io::Error::other)
    })
    .ok_or_else(|| {
        git_error(
            "rev-parse",
            "could not read the current branch or detached HEAD",
        )
    })?;
    Ok(ProjectHead { git, commit })
}

/// The folders the repository at `root` keeps for its linked worktrees, each
/// with the worktree folder it names: from the repository's own records,
/// `<common>/worktrees/<id>`, whose `gitdir` names the worktree's `.git`.
/// Git reads a managed worktree through these, never through the `.git`
/// file in the worktree's folder, which is in a folder the session's
/// commands may be able to change.
pub(crate) fn worktree_admin_dirs(root: &Path) -> Result<Vec<(PathBuf, PathBuf)>, WorktreeError> {
    let common = location_git_stdout(root, &["rev-parse", "--git-common-dir"])
        .map_err(WorktreeError::Git)?;
    let common = Path::new(trim_git_newline(&common));
    let common = if common.is_absolute() {
        common.to_path_buf()
    } else {
        root.join(common)
    };
    Ok(admin_dirs_in(&common))
}

/// [`worktree_admin_dirs`] of the repository whose common git folder is
/// `common`.
fn admin_dirs_in(common: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Ok(entries) = fs::read_dir(common.join("worktrees")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let admin = entry.path();
            let named = fs::read_to_string(admin.join("gitdir")).ok()?;
            let named = Path::new(named.lines().next()?.trim());
            let dot_git = if named.is_absolute() {
                named.to_path_buf()
            } else {
                admin.join(named)
            };
            Some((canonical_path(dot_git.parent()?), canonical_path(&admin)))
        })
        .collect()
}

fn admin_dir_of(admins: &[(PathBuf, PathBuf)], worktree: &Path) -> Option<PathBuf> {
    let folder = canonical_path(worktree);
    admins
        .iter()
        .find(|(named, _)| *named == folder)
        .map(|(_, admin)| admin.clone())
}

/// Whether the `.git` of the worktree at `worktree`, of the project whose
/// main checkout is `root`, is a file that leads to the folder the
/// project's repository keeps for that worktree, and back: only then is the
/// worktree's repository the one its folder claims. Read from the files
/// alone, without git.
pub(crate) fn worktree_git_file_is_recorded(root: &Path, worktree: &Path) -> bool {
    let is_dir = |path: &Path| fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir());
    let is_file = |path: &Path| fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file());
    let common = root.join(".git");
    if !is_dir(&common) || !is_file(&worktree.join(".git")) {
        return false;
    }
    let Some(named) = orca_tools::git_guard::own_git_dir(worktree) else {
        return false;
    };
    admin_dir_of(&admin_dirs_in(&common), worktree)
        .is_some_and(|admin| admin == canonical_path(&named))
}

/// The changes in the worktree at `path`, read through `admin`, the folder
/// its repository keeps for it.
fn worktree_changed_files(admin: &Path, path: &Path) -> Result<usize, WorktreeError> {
    let git_dir = format!("--git-dir={}", git_argument(admin)?);
    let work_tree = format!("--work-tree={}", git_argument(path)?);
    let status = location_git_stdout(
        path,
        &[
            &git_dir,
            &work_tree,
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ],
    )
    .map_err(WorktreeError::Git)?;
    Ok(status.lines().count())
}

/// `path` as git takes it in an option: on Windows without the `\\?\`
/// prefix a resolved path has.
fn git_argument(path: &Path) -> Result<String, WorktreeError> {
    let text = path
        .to_str()
        .ok_or_else(|| git_error("status", "the worktree path is not valid UTF-8"))?;
    #[cfg(windows)]
    return orca_platform::fs::ordinary_windows_path(text)
        .map(|path| path.into_owned())
        .map_err(|error| git_error("status", error));
    #[cfg(not(windows))]
    Ok(text.to_owned())
}

pub(crate) fn changed_files(folder: &Path) -> Result<usize, WorktreeError> {
    let status = location_git_stdout(
        folder,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ],
    )
    .map_err(WorktreeError::Git)?;
    Ok(status.lines().count())
}

pub(crate) struct GitWorktree {
    pub(crate) path: PathBuf,
    pub(crate) branch: Option<String>,
    commit: String,
    prunable: bool,
}

pub(crate) fn registered_worktrees(root: &Path) -> Result<Vec<GitWorktree>, WorktreeError> {
    let output = location_git_stdout(root, &["worktree", "list", "--porcelain", "-z"])
        .map_err(WorktreeError::Git)?;
    output
        .split_terminator("\0\0")
        .map(|record| {
            let mut fields = record.split('\0');
            let path = fields
                .next()
                .and_then(|field| field.strip_prefix("worktree "))
                .ok_or_else(|| git_error("worktree list", "invalid worktree record"))?;
            let mut worktree = GitWorktree {
                path: PathBuf::from(path),
                branch: None,
                commit: String::new(),
                prunable: false,
            };
            for field in fields {
                if let Some(branch) = field.strip_prefix("branch refs/heads/") {
                    worktree.branch = Some(branch.to_owned());
                } else if let Some(commit) = field.strip_prefix("HEAD ") {
                    worktree.commit = commit.to_owned();
                } else if field == "prunable" || field.starts_with("prunable ") {
                    worktree.prunable = true;
                }
            }
            Ok(worktree)
        })
        .collect()
}

pub(crate) fn canonical_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn trim_git_newline(value: &str) -> &str {
    value.strip_suffix('\n').unwrap_or(value)
}

fn git_error(op: &str, error: impl std::fmt::Display) -> WorktreeError {
    WorktreeError::Git(location_git_error(op, &error.to_string()))
}

fn worktree_project_root(project: &Path) -> Result<PathBuf, WorktreeError> {
    let root = repository_root(project)?;
    Ok(orca_worktree_of(&root).map_or(root, |place| place.root))
}

fn worktree_dirs(root: &Path) -> Vec<PathBuf> {
    project_state_dirs_for_read(root)
        .into_iter()
        .map(|dir| dir.join("worktrees"))
        .collect()
}

fn managed_name(branch: &str) -> Option<&str> {
    branch
        .strip_prefix("risso/")
        .or_else(|| branch.strip_prefix("orca/"))
}

fn local_branches(root: &Path) -> Result<BTreeSet<String>, WorktreeError> {
    let refs = location_git_stdout(root, &["for-each-ref", "--format=%(refname)", "refs/heads"])
        .map_err(WorktreeError::Git)?;
    Ok(refs
        .lines()
        .filter_map(|line| line.strip_prefix("refs/heads/"))
        .map(str::to_owned)
        .collect())
}

fn taken_names(
    dirs: &[PathBuf],
    branches: &BTreeSet<String>,
) -> Result<BTreeSet<String>, WorktreeError> {
    let mut taken = branches
        .iter()
        .filter_map(|branch| managed_name(branch))
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for dir in dirs {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(git_error("worktree list", error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| git_error("worktree list", error))?;
            if entry.path().is_dir() {
                taken.insert(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    Ok(taken)
}

fn managed_worktrees(
    root: &Path,
    dirs: &[PathBuf],
) -> Result<impl Iterator<Item = (String, GitWorktree)> + use<>, WorktreeError> {
    let dirs = dirs
        .iter()
        .map(|dir| canonical_path(dir))
        .collect::<Vec<_>>();
    Ok(registered_worktrees(root)?
        .into_iter()
        .filter_map(move |worktree| {
            let parent = canonical_path(worktree.path.parent()?);
            let name = worktree.path.file_name()?.to_str()?.to_owned();
            (dirs.contains(&parent) && !name.starts_with("subagent-")).then_some((name, worktree))
        }))
}

fn managed_branch(
    name: &str,
    checked_out: Option<&str>,
    branches: &BTreeSet<String>,
) -> Option<String> {
    if let Some(branch) = checked_out
        .filter(|branch| managed_name(branch) == Some(name) && branches.contains(*branch))
    {
        return Some(branch.to_owned());
    }
    [format!("risso/{name}"), format!("orca/{name}")]
        .into_iter()
        .find(|branch| branches.contains(branch))
}

fn commits_ahead(root: &Path, revision: &str) -> Result<usize, WorktreeError> {
    location_git_stdout(
        root,
        &["rev-list", "--count", &format!("HEAD..{revision}"), "--"],
    )
    .map_err(WorktreeError::Git)?
    .trim_end()
    .parse()
    .map_err(|error| git_error("rev-list", error))
}

fn describe_worktree(
    root: &Path,
    name: String,
    worktree: GitWorktree,
    branches: &BTreeSet<String>,
    admins: &[(PathBuf, PathBuf)],
) -> Result<OrcaWorktree, WorktreeError> {
    let missing = worktree.prunable || !worktree.path.is_dir();
    let mut branch = worktree.branch;
    if missing
        && branch
            .as_ref()
            .is_none_or(|branch| !branches.contains(branch))
    {
        branch = managed_branch(&name, branch.as_deref(), branches);
    }
    let changed = if missing {
        0
    } else {
        let admin = admin_dir_of(admins, &worktree.path).ok_or_else(|| {
            git_error(
                "status",
                "the repository keeps no record of this worktree's folder",
            )
        })?;
        worktree_changed_files(&admin, &worktree.path)?
    };
    let commits = match &branch {
        Some(branch) => commits_ahead(root, &format!("refs/heads/{branch}"))?,
        None if !worktree.commit.is_empty() => commits_ahead(root, &worktree.commit)?,
        None => 0,
    };
    Ok(OrcaWorktree {
        name,
        path: worktree.path,
        branch,
        changed,
        commits,
        missing,
    })
}

pub(crate) fn read_worktrees(project: &Path) -> Result<ProjectWorktrees, WorktreeError> {
    let top_level = repository_root(project)?;
    let prefix = location_git_stdout(project, &["rev-parse", "--show-prefix"])
        .map_err(WorktreeError::Git)?;
    let prefix = PathBuf::from(trim_git_newline(&prefix).trim_end_matches('/'));
    let (root, prefix) = match orca_worktree_of(&top_level) {
        Some(place) => (place.root, place.rest.join(prefix)),
        None => (top_level, prefix),
    };
    let head = read_project_head(&root)?;
    let local_changes = changed_files(&root)? != 0;
    let dirs = worktree_dirs(&root);
    let branches = local_branches(&root)?;
    let taken = taken_names(&dirs, &branches)?.into_iter().collect();
    let admins = worktree_admin_dirs(&root)?;
    let worktrees = managed_worktrees(&root, &dirs)?
        .map(|(name, worktree)| describe_worktree(&root, name, worktree, &branches, &admins))
        .collect::<Result<_, _>>()?;
    Ok(ProjectWorktrees {
        root,
        prefix,
        head,
        local_changes,
        worktrees,
        taken,
    })
}

#[allow(
    dead_code,
    reason = "The work location surface connects these operations in Task 5"
)]
pub(crate) fn new_worktree_name(now: chrono::DateTime<chrono::Local>, taken: &[String]) -> String {
    let date = now.format("%m%d").to_string();
    let taken = taken.iter().map(String::as_str).collect::<HashSet<_>>();
    let random = *uuid::Uuid::new_v4().as_bytes();
    let start = u16::from_be_bytes([random[0], random[1]]);
    (0..=u16::MAX)
        .map(|offset| format!("wt-{date}-{:04x}", start.wrapping_add(offset)))
        .find(|name| !taken.contains(name.as_str()))
        .expect("all worktree names for this date are taken")
}

fn valid_worktree_name(name: &str) -> bool {
    !name.starts_with("subagent-")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
        && matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
}

fn git_path<'a>(path: &'a Path, op: &str) -> Result<&'a str, WorktreeError> {
    path.to_str()
        .ok_or_else(|| git_error(op, "the worktree path is not valid UTF-8"))
}

fn write_worktree(root: &Path, op: &str, operation: GitWrite<'_>) -> Result<(), WorktreeError> {
    let output = write_location_git(root, op, operation).map_err(WorktreeError::Git)?;
    if location_write_succeeded(&output) {
        Ok(())
    } else {
        Err(WorktreeError::Git(location_git_failure(op, &output)))
    }
}

fn ensure_worktrees_ignored(base: &Path) -> io::Result<()> {
    fs::create_dir_all(base)?;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(base.join(".gitignore"))
    {
        Ok(mut file) => {
            let result = file.write_all(b"*\n");
            drop(file);
            if result.is_err() {
                let _ = fs::remove_file(base.join(".gitignore"));
            }
            result
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

#[allow(
    dead_code,
    reason = "The work location surface connects these operations in Task 5"
)]
pub(crate) fn create_worktree(project: &Path, name: &str) -> Result<OrcaWorktree, WorktreeError> {
    const OP: &str = "worktree add";
    if !valid_worktree_name(name) {
        return Err(git_error(OP, "invalid worktree name"));
    }
    let root = worktree_project_root(project)?;
    let head = verify_head(&root)?;
    let dirs = worktree_dirs(&root);
    let branches = local_branches(&root)?;
    if taken_names(&dirs, &branches)?.contains(name)
        || managed_worktrees(&root, &dirs)?.any(|(existing, _)| existing == name)
    {
        return Err(git_error(OP, "worktree name is already in use"));
    }
    let base = project_state_dir(&root).join("worktrees");
    let path = base.join(name);
    let path_arg = git_path(&path, OP)?;
    let branch = format!("risso/{name}");
    ensure_worktrees_ignored(&base).map_err(|error| git_error(OP, error))?;
    // Reserve the empty checkout path so a concurrent add cannot claim it.
    fs::create_dir(&path).map_err(|error| git_error(OP, error))?;
    let addition = write_location_git(
        &root,
        OP,
        GitWrite::AddWorktree {
            path: path_arg,
            branch: &branch,
        },
    );
    let (result, may_have_created_branch) = match addition {
        Ok(output) if location_write_succeeded(&output) => (
            worktree_admin_dirs(&root).and_then(|admins| {
                let admin = admin_dir_of(&admins, &path).ok_or_else(|| {
                    git_error(OP, "the repository keeps no record of the new worktree")
                })?;
                worktree_changed_files(&admin, &path)
            }),
            true,
        ),
        Ok(output) => {
            let exists = format!("fatal: a branch named '{branch}' already exists");
            let stderr = String::from_utf8_lossy(&output.stderr);
            let may_have_created_branch = !stderr.lines().any(|line| line == exists);
            (
                Err(WorktreeError::Git(location_git_failure(OP, &output))),
                may_have_created_branch,
            )
        }
        Err(message) => (Err(WorktreeError::Git(message)), false),
    };
    let changed = match result {
        Ok(changed) => changed,
        Err(error) => {
            let orphan_tip = may_have_created_branch.then_some(head.as_str());
            if let Err(cleanup) = undo_failed_creation(&root, &path, &branch, orphan_tip) {
                return Err(WorktreeError::Git(format!("{error} (cleanup: {cleanup})")));
            }
            return Err(error);
        }
    };
    Ok(OrcaWorktree {
        name: name.to_owned(),
        path,
        branch: Some(branch),
        changed,
        commits: 0,
        missing: false,
    })
}

fn undo_failed_creation(
    root: &Path,
    path: &Path,
    branch: &str,
    orphan_tip: Option<&str>,
) -> Result<(), WorktreeError> {
    let canonical = canonical_path(path);
    let registered = registered_worktrees(root)?.into_iter().any(|entry| {
        entry.branch.as_deref() == Some(branch) && canonical_path(&entry.path) == canonical
    });
    if registered {
        let path = git_path(path, "worktree remove")?;
        write_worktree(
            root,
            "worktree remove",
            GitWrite::RemoveWorktree { path, force: false },
        )?;
    } else if let Err(error) = fs::remove_dir(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(git_error("worktree remove", error));
    }

    // Git can roll back the checkout itself while leaving the new branch behind.
    let Some(tip) = orphan_tip else { return Ok(()) };
    let reference = format!("refs/heads/{branch}");
    let output = read_location_git(root, &["rev-parse", "--verify", "--quiet", &reference])
        .map_err(WorktreeError::Git)?;
    if output.success && output.stdout.strip_suffix(b"\n") == Some(tip.as_bytes()) {
        write_worktree(root, "branch -d", GitWrite::DeleteMergedBranch { branch })?;
    } else if !output.success && output.exit_code != Some(1) {
        return Err(WorktreeError::Git(location_git_failure(
            "rev-parse",
            &output,
        )));
    }
    Ok(())
}

#[allow(
    dead_code,
    reason = "The work location surface connects these operations in Task 5"
)]
pub(crate) fn remove_worktree(
    project: &Path,
    name: &str,
    force: bool,
) -> Result<Removal, WorktreeError> {
    const OP: &str = "worktree remove";
    if !valid_worktree_name(name) {
        return Err(git_error(OP, "invalid worktree name"));
    }
    let root = worktree_project_root(project)?;
    verify_head(&root)?;
    let mut matches =
        managed_worktrees(&root, &worktree_dirs(&root))?.filter(|(candidate, _)| candidate == name);
    let (name, worktree) = matches
        .next()
        .ok_or_else(|| git_error(OP, "worktree does not exist"))?;
    if matches.next().is_some() {
        return Err(git_error(OP, "more than one worktree has this name"));
    }
    let branches = local_branches(&root)?;
    let branch = managed_branch(&name, worktree.branch.as_deref(), &branches);
    let admins = worktree_admin_dirs(&root)?;
    let worktree = describe_worktree(&root, name, worktree, &branches, &admins)?;
    if worktree.changed != 0 && !force {
        return Ok(Removal::NeedsConfirmation {
            changed: worktree.changed,
            commits: worktree.commits,
        });
    }
    if worktree.missing {
        write_worktree(&root, "worktree prune", GitWrite::PruneWorktrees)?;
    } else {
        let path = git_path(&worktree.path, OP)?;
        // Its changes were counted above through the repository's record of
        // it, and the person confirmed any: git's own check would read the
        // worktree through the `.git` file in its folder.
        write_worktree(&root, OP, GitWrite::RemoveWorktree { path, force: true })?;
    }
    let kept_branch_commits = branch
        .as_deref()
        .map(|branch| delete_managed_branch(&root, branch))
        .transpose()?
        .flatten();
    Ok(Removal::Removed {
        kept_branch_commits,
    })
}

fn delete_managed_branch(root: &Path, branch: &str) -> Result<Option<usize>, WorktreeError> {
    let op = "branch -d";
    let output = write_location_git(root, op, GitWrite::DeleteMergedBranch { branch })
        .map_err(WorktreeError::Git)?;
    if location_write_succeeded(&output) {
        return Ok(None);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let unmerged = format!("error: the branch '{branch}' is not fully merged");
    if !output.timed_out
        && !output.cancelled
        && stderr
            .lines()
            .any(|line| line.trim_end_matches('.').eq_ignore_ascii_case(&unmerged))
    {
        return commits_ahead(root, &format!("refs/heads/{branch}")).map(Some);
    }
    Err(WorktreeError::Git(location_git_failure(op, &output)))
}

pub(crate) fn conversation_folder(worktree: &Path, prefix: &Path) -> PathBuf {
    if prefix.as_os_str().is_empty() {
        return worktree.to_path_buf();
    }
    let folder = worktree.join(prefix);
    if folder.is_dir() {
        folder
    } else {
        worktree.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_command::test_repo::{commit, init, repo_git, worktree_add};
    use std::fs;

    const REMOVED: Removal = Removal::Removed {
        kept_branch_commits: None,
    };

    fn committed_repo() -> Option<tempfile::TempDir> {
        let repo = init()?;
        commit(repo.path(), "first", None);
        Some(repo)
    }

    fn local_branches(root: &Path) -> Vec<String> {
        repo_git(root, &["for-each-ref", "--format=%(refname)", "refs/heads"])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn creating_a_worktree_makes_a_branch_at_head_and_hides_the_folder() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let worktree = create_worktree(root, "wt-first").unwrap();
        assert_eq!(
            worktree.path.canonicalize().unwrap(),
            root.join(".risso/worktrees/wt-first")
                .canonicalize()
                .unwrap()
        );
        assert_eq!(worktree.branch.as_deref(), Some("risso/wt-first"));
        assert_eq!(
            repo_git(&worktree.path, &["rev-parse", "HEAD"]),
            repo_git(root, &["rev-parse", "HEAD"])
        );
        assert_eq!(
            repo_git(&worktree.path, &["symbolic-ref", "--short", "HEAD"]).trim_end(),
            "risso/wt-first"
        );
        assert_eq!(
            fs::read_to_string(root.join(".risso/worktrees/.gitignore"))
                .unwrap()
                .trim_end(),
            "*"
        );
        assert_eq!(repo_git(root, &["status", "--porcelain"]), "");
    }

    /// A managed worktree is read through the folder its repository keeps
    /// for it: a `.git` file in the worktree's folder that names another
    /// repository changes neither what is counted nor whether Risso starts a
    /// conversation there.
    #[test]
    fn a_managed_worktree_is_read_through_the_repository_s_record_of_it() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        fs::write(root.join("notes.txt"), "notes\n").unwrap();
        commit(root, "first", None);
        let worktree = create_worktree(root, "wt-record").unwrap();
        assert!(worktree_git_file_is_recorded(root, &worktree.path));
        let elsewhere = tempfile::tempdir().unwrap();
        let planted = elsewhere.path().join("planted-git");
        repo_git(
            &worktree.path,
            &["init", "-q", "--bare", planted.to_str().unwrap()],
        );
        repo_git(
            &worktree.path,
            &[
                &format!("--git-dir={}", planted.display()),
                "config",
                "core.bare",
                "false",
            ],
        );
        fs::write(
            worktree.path.join(".git"),
            format!("gitdir: {}\n", planted.display()),
        )
        .unwrap();

        let listed = read_worktrees(root).unwrap();

        let described = listed
            .worktrees
            .iter()
            .find(|described| described.name == "wt-record")
            .unwrap();
        assert_eq!(described.changed, 0, "{described:?}");
        assert!(!worktree_git_file_is_recorded(root, &worktree.path));
    }

    #[test]
    fn a_failed_creation_reports_git_and_leaves_nothing_behind() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let hook = root.join(".git/hooks/post-checkout");
        fs::write(&hook, "#!/bin/sh\necho checkout refused >&2\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let error = create_worktree(root, "wt-failed").unwrap_err();
        assert!(
            matches!(&error, WorktreeError::Git(message) if message.starts_with("git worktree add failed: ") && !message.contains('\n'))
        );
        assert!(!root.join(".risso/worktrees/wt-failed").exists());
        assert_eq!(local_branches(root), ["refs/heads/main"]);
        assert!(!repo_git(root, &["worktree", "list", "--porcelain"]).contains("wt-failed"));
        assert_eq!(repo_git(root, &["status", "--porcelain"]), "");
        fs::remove_file(hook).unwrap();
        assert!(create_worktree(root, "wt-failed").is_ok());
    }

    #[test]
    fn failed_worktree_checkout_drops_the_branch_even_if_git_removes_its_registration() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        fs::write(root.join(".gitattributes"), "tracked filter=fixture\n").unwrap();
        fs::write(root.join("tracked"), "contents\n").unwrap();
        commit(root, "base", None);
        repo_git(root, &["config", "filter.fixture.smudge", "false"]);
        repo_git(root, &["config", "filter.fixture.required", "true"]);

        assert!(matches!(
            create_worktree(root, "wt-no-checkout"),
            Err(WorktreeError::Git(_))
        ));
        assert_eq!(local_branches(root), ["refs/heads/main"]);
        assert!(!root.join(".risso/worktrees/wt-no-checkout").exists());
        assert!(!repo_git(root, &["worktree", "list", "--porcelain"]).contains("wt-no-checkout"));
    }

    #[test]
    fn listing_shows_only_orca_worktrees_with_their_state() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let worktree = create_worktree(root, "wt-visible").unwrap();
        commit(&worktree.path, "ahead", None);
        fs::write(worktree.path.join("dirty"), "a").unwrap();
        fs::write(root.join("local-change"), "b").unwrap();
        let outside = tempfile::tempdir().unwrap();
        let handmade = outside.path().join("handmade");
        let subagent = root.join(".risso/worktrees/subagent-123");
        worktree_add(
            root,
            &["--detach", "--", handmade.to_str().unwrap(), "HEAD"],
        );
        worktree_add(
            root,
            &["--detach", "--", subagent.to_str().unwrap(), "HEAD"],
        );
        let listing = read_worktrees(root).unwrap();
        assert_eq!(
            listing.root.canonicalize().unwrap(),
            root.canonicalize().unwrap()
        );
        assert_eq!(
            listing.head.git,
            crate::workspace_status::GitIdentity::Branch("main".into())
        );
        assert_eq!(
            listing.head.commit,
            repo_git(root, &["rev-parse", "HEAD"]).trim_end()
        );
        assert!(listing.local_changes);
        assert_eq!(
            listing.worktrees,
            [OrcaWorktree {
                changed: 1,
                commits: 1,
                ..worktree
            }]
        );
    }

    #[test]
    fn a_worktree_deleted_outside_orca_is_listed_missing_and_can_be_removed() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let worktree = create_worktree(root, "wt-missing").unwrap();
        fs::remove_dir_all(&worktree.path).unwrap();
        assert_eq!(
            read_worktrees(root).unwrap().worktrees,
            [OrcaWorktree {
                missing: true,
                ..worktree
            }]
        );
        assert_eq!(remove_worktree(root, "wt-missing", false), Ok(REMOVED));
        assert!(!repo_git(root, &["worktree", "list", "--porcelain"]).contains("wt-missing"));
        assert_eq!(local_branches(root), ["refs/heads/main"]);
    }

    #[test]
    fn removing_a_clean_worktree_deletes_its_branch() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let worktree = create_worktree(root, "wt-clean").unwrap();
        assert_eq!(remove_worktree(root, "wt-clean", false), Ok(REMOVED));
        assert!(!worktree.path.exists());
        assert_eq!(local_branches(root), ["refs/heads/main"]);
    }

    #[test]
    fn removing_keeps_a_branch_with_commits() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let worktree = create_worktree(root, "wt-ahead").unwrap();
        commit(&worktree.path, "keep me", None);
        let head = repo_git(&worktree.path, &["rev-parse", "HEAD"]);
        assert_eq!(
            remove_worktree(root, "wt-ahead", false),
            Ok(Removal::Removed {
                kept_branch_commits: Some(1)
            })
        );
        assert!(!worktree.path.exists());
        assert_eq!(
            repo_git(root, &["rev-parse", "refs/heads/risso/wt-ahead"]),
            head
        );
    }

    #[test]
    fn a_worktree_with_changes_needs_confirmation_then_force_removes() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let worktree = create_worktree(root, "wt-dirty").unwrap();
        commit(&worktree.path, "ahead", None);
        let file = worktree.path.join("dirty");
        fs::write(&file, "keep until confirmed").unwrap();
        assert_eq!(
            remove_worktree(root, "wt-dirty", false),
            Ok(Removal::NeedsConfirmation {
                changed: 1,
                commits: 1
            })
        );
        assert_eq!(fs::read_to_string(file).unwrap(), "keep until confirmed");
        assert_eq!(
            remove_worktree(root, "wt-dirty", true),
            Ok(Removal::Removed {
                kept_branch_commits: Some(1)
            })
        );
        assert!(!worktree.path.exists());
    }

    #[test]
    fn a_project_in_a_hand_made_worktree_keeps_its_orca_worktrees_inside_it() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let outside = tempfile::tempdir().unwrap();
        let handmade = outside.path().join("handmade");
        worktree_add(
            root,
            &["-b", "handmade", "--", handmade.to_str().unwrap(), "HEAD"],
        );
        commit(&handmade, "handmade head", None);
        let worktree = create_worktree(&handmade, "wt-handmade").unwrap();
        assert_eq!(
            worktree.path.canonicalize().unwrap(),
            handmade
                .join(".risso/worktrees/wt-handmade")
                .canonicalize()
                .unwrap()
        );
        assert_eq!(
            repo_git(&worktree.path, &["rev-parse", "HEAD"]),
            repo_git(&handmade, &["rev-parse", "HEAD"])
        );
        assert!(read_worktrees(root).unwrap().worktrees.is_empty());
        assert_eq!(read_worktrees(&handmade).unwrap().worktrees, [worktree]);
    }

    #[test]
    fn a_subfolder_project_works_in_the_same_subfolder_of_its_worktree() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        let prefix = Path::new("packages").join("project");
        let project = root.join(&prefix);
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("tracked"), "initial").unwrap();
        commit(root, "base", None);
        fs::write(project.join("local"), "only local").unwrap();
        let worktree = create_worktree(&project, "wt-subfolder").unwrap();
        let listing = read_worktrees(&project).unwrap();
        assert_eq!(listing.prefix, prefix);
        assert!(listing.local_changes);
        assert_eq!(
            conversation_folder(&worktree.path, &listing.prefix),
            worktree.path.join(&prefix)
        );
        assert_eq!(
            conversation_folder(&worktree.path, Path::new("absent")),
            worktree.path
        );
        assert_eq!(
            conversation_folder(&worktree.path, Path::new("")).as_os_str(),
            worktree.path.as_os_str()
        );
        assert_eq!(
            conversation_folder(&worktree.path, &prefix.join("tracked")),
            worktree.path
        );
        assert!(!worktree.path.join(prefix).join("local").exists());
    }

    #[test]
    fn worktrees_of_a_project_inside_an_orca_worktree_do_not_nest() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let first = create_worktree(root, "wt-one").unwrap();
        commit(&first.path, "different head", None);
        let subfolder = first.path.join("only here");
        fs::create_dir(&subfolder).unwrap();
        let listing = read_worktrees(&subfolder).unwrap();
        assert_eq!(
            listing.root.canonicalize().unwrap(),
            root.canonicalize().unwrap()
        );
        assert_eq!(listing.prefix, Path::new("only here"));
        let second = create_worktree(&subfolder, "wt-two").unwrap();
        assert_eq!(first.path.parent(), second.path.parent());
        assert_eq!(
            repo_git(&second.path, &["rev-parse", "HEAD"]),
            repo_git(root, &["rev-parse", "HEAD"])
        );
    }

    #[test]
    fn worktree_paths_with_spaces_and_cjk_round_trip() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path().canonicalize().unwrap();
        let worktree = create_worktree(&root, "wt-界").unwrap();
        assert_eq!(
            read_worktrees(&root).unwrap().worktrees,
            std::slice::from_ref(&worktree)
        );
        assert!(worktree.path.is_dir());
        assert_eq!(remove_worktree(&root, "wt-界", false), Ok(REMOVED));
        assert!(!worktree.path.exists());
    }

    #[test]
    fn outside_a_repository_worktrees_are_unavailable() {
        let Some(repo) = init() else { return };
        let path = repo.path().parent().unwrap();
        assert_eq!(read_worktrees(path), Err(WorktreeError::NotARepository));
        assert_eq!(
            create_worktree(path, "wt-no-repo"),
            Err(WorktreeError::NotARepository)
        );
    }

    #[test]
    fn a_repository_without_commits_cannot_make_worktrees() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        assert_eq!(read_worktrees(root), Err(WorktreeError::NoCommit));
        assert_eq!(
            create_worktree(root, "wt-unborn"),
            Err(WorktreeError::NoCommit)
        );
        assert!(!root.join(".risso").exists());
    }

    #[test]
    fn new_worktree_names_avoid_taken_folders_and_branches() {
        use chrono::{Local, TimeZone};
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        fs::create_dir_all(root.join(".risso/worktrees/folder-risso")).unwrap();
        fs::create_dir_all(root.join(".orca/worktrees/folder-orca")).unwrap();
        repo_git(root, &["branch", "risso/branch-risso"]);
        repo_git(root, &["branch", "orca/branch-orca"]);
        let mut taken = read_worktrees(root).unwrap().taken;
        taken.sort();
        assert_eq!(
            taken,
            ["branch-orca", "branch-risso", "folder-orca", "folder-risso"]
        );
        let now = Local
            .with_ymd_and_hms(2026, 12, 13, 12, 0, 0)
            .single()
            .unwrap();
        taken.extend((0..u16::MAX).map(|hex| format!("wt-1213-{hex:04x}")));
        assert_eq!(new_worktree_name(now, &taken), "wt-1213-ffff");
    }

    #[test]
    fn legacy_worktrees_list_and_remove_and_legacy_projects_keep_their_layout() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let base = root.join(".orca/worktrees");
        fs::create_dir_all(&base).unwrap();
        let legacy = base.join("wt-legacy");
        worktree_add(
            root,
            &[
                "-b",
                "orca/wt-legacy",
                "--",
                legacy.to_str().unwrap(),
                "HEAD",
            ],
        );
        let new = create_worktree(root, "wt-legacy-project").unwrap();
        assert_eq!(
            new.path.canonicalize().unwrap(),
            base.join("wt-legacy-project").canonicalize().unwrap()
        );
        assert_eq!(new.branch.as_deref(), Some("risso/wt-legacy-project"));
        assert!(!root.join(".risso").exists());
        let listing = read_worktrees(root).unwrap();
        assert!(
            listing
                .worktrees
                .iter()
                .any(|worktree| worktree.name == "wt-legacy"
                    && worktree.branch.as_deref() == Some("orca/wt-legacy"))
        );
        assert_eq!(remove_worktree(root, "wt-legacy", false), Ok(REMOVED));
        assert!(!legacy.exists());
        assert_eq!(
            local_branches(root),
            ["refs/heads/main", "refs/heads/risso/wt-legacy-project"]
        );
    }

    #[test]
    fn worktree_removal_preserves_unmanaged_branches() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let worktree = create_worktree(root, "wt-other-branch").unwrap();
        repo_git(&worktree.path, &["switch", "-c", "keep-this"]);
        assert_eq!(
            read_worktrees(root).unwrap().worktrees[0].branch.as_deref(),
            Some("keep-this")
        );
        assert_eq!(remove_worktree(root, "wt-other-branch", false), Ok(REMOVED));
        assert_eq!(
            local_branches(root),
            ["refs/heads/keep-this", "refs/heads/main"]
        );
    }

    #[test]
    fn worktree_creation_preserves_an_existing_folder_or_legacy_branch() {
        let Some(repo) = committed_repo() else { return };
        let root = repo.path();
        let existing = root.join(".orca/worktrees/wt-existing");
        fs::create_dir_all(&existing).unwrap();
        fs::write(existing.join("keep"), "existing").unwrap();
        repo_git(root, &["branch", "orca/wt-branch"]);
        for name in ["wt-existing", "wt-branch", "../outside"] {
            assert!(matches!(
                create_worktree(root, name),
                Err(WorktreeError::Git(_))
            ));
        }
        assert_eq!(
            fs::read_to_string(existing.join("keep")).unwrap(),
            "existing"
        );
        assert_eq!(
            local_branches(root),
            ["refs/heads/main", "refs/heads/orca/wt-branch"]
        );
    }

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
