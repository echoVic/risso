use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::git_command::{
    GitWrite, location_git_error, location_git_failure, location_git_stdout,
    location_write_succeeded, read_location_git, write_location_git,
};
use crate::workspace_status::GitIdentity;
use crate::worktrees::{
    ProjectHead, WorktreeError, canonical_path, changed_files, read_project_head,
    registered_worktrees, repository_root, verify_head,
};

#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalBranch {
    pub(crate) name: String,
    pub(crate) commit: String,
    pub(crate) subject: String,
    pub(crate) upstream: Option<String>,
    pub(crate) current: bool,
    pub(crate) worktree_path: Option<PathBuf>,
}

#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FolderBranches {
    pub(crate) folder: PathBuf,
    pub(crate) head: ProjectHead,
    pub(crate) local_changes: bool,
    pub(crate) branches: Vec<LocalBranch>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum BranchError {
    NotARepository,
    NoCommit,
    InvalidName(String),
    Git(String),
}

impl std::fmt::Display for BranchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotARepository => f.write_str("Branches need a git repository."),
            Self::NoCommit => f.write_str("Branches need a first commit."),
            Self::InvalidName(reason) => write!(f, "Invalid branch name: {reason}"),
            Self::Git(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for BranchError {}

impl From<WorktreeError> for BranchError {
    fn from(error: WorktreeError) -> Self {
        match error {
            WorktreeError::NotARepository => Self::NotARepository,
            WorktreeError::NoCommit => Self::NoCommit,
            WorktreeError::Git(message) => Self::Git(message),
        }
    }
}

pub(crate) fn read_branches(folder: &Path) -> Result<FolderBranches, BranchError> {
    let root = repository_root(folder)?;
    let head = read_project_head(&root)?;
    let local_changes = changed_files(&root)? != 0;
    let canonical_root = canonical_path(&root);
    let mut occupied = registered_worktrees(&root)?
        .into_iter()
        .filter_map(|entry| {
            let branch = entry.branch?;
            (canonical_path(&entry.path) != canonical_root).then_some((branch, entry.path))
        })
        .collect::<HashMap<_, _>>();
    let refs = location_git_stdout(
        &root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:lstrip=2)%00%(objectname)%00%(subject)%00%(upstream:short)%00",
            "refs/heads",
        ],
    )
    .map_err(BranchError::Git)?;
    let branches = refs
        .split_terminator("\0\n")
        .map(|record| {
            let fields = record.split('\0').collect::<Vec<_>>();
            let [name, commit, subject, upstream] = fields.as_slice() else {
                return Err(BranchError::Git(location_git_error(
                    "for-each-ref",
                    "invalid branch record",
                )));
            };
            Ok(LocalBranch {
                name: (*name).to_owned(),
                commit: (*commit).to_owned(),
                subject: (*subject).to_owned(),
                upstream: (!upstream.is_empty()).then(|| (*upstream).to_owned()),
                current: matches!(&head.git, GitIdentity::Branch(current) if current == name),
                worktree_path: occupied.remove(*name),
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(FolderBranches {
        folder: folder.to_path_buf(),
        head,
        local_changes,
        branches,
    })
}

pub(crate) fn switch_branch(folder: &Path, branch: &str) -> Result<GitIdentity, BranchError> {
    validate_branch_name(folder, branch)?;
    repository_root(folder)?;
    verify_head(folder)?;
    // A local switch must never create a branch from a remote-tracking ref.
    let target = format!("refs/heads/{branch}");
    let output = read_location_git(folder, &["show-ref", "--verify", "--quiet", &target])
        .map_err(BranchError::Git)?;
    if output.exit_code == Some(1) {
        return Err(BranchError::Git(location_git_error(
            "switch",
            "local branch does not exist",
        )));
    }
    if !output.success {
        return Err(BranchError::Git(location_git_failure("show-ref", &output)));
    }
    switch(folder, branch, GitWrite::SwitchBranch { branch })
}

pub(crate) fn create_and_switch_branch(
    folder: &Path,
    branch: &str,
) -> Result<GitIdentity, BranchError> {
    let branch = branch.trim();
    if branch.chars().any(char::is_whitespace) {
        return Err(BranchError::InvalidName(
            "use a name without whitespace".into(),
        ));
    }
    validate_branch_name(folder, branch)?;
    repository_root(folder)?;
    verify_head(folder)?;
    switch(folder, branch, GitWrite::CreateAndSwitchBranch { branch })
}

fn validate_branch_name(folder: &Path, branch: &str) -> Result<(), BranchError> {
    let reason = if branch.is_empty() {
        "enter a name"
    } else if branch.starts_with('-') {
        "the name cannot start with '-'"
    } else if branch.chars().any(char::is_control) {
        "the name cannot contain control characters"
    } else {
        let output = read_location_git(folder, &["check-ref-format", "--branch", branch])
            .map_err(BranchError::Git)?;
        if output.success && output.stdout.strip_suffix(b"\n") == Some(branch.as_bytes()) {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(BranchError::InvalidName(
            stderr
                .lines()
                .next()
                .unwrap_or("use a literal Git branch name")
                .to_owned(),
        ));
    };
    Err(BranchError::InvalidName(reason.into()))
}

fn switch(
    folder: &Path,
    branch: &str,
    operation: GitWrite<'_>,
) -> Result<GitIdentity, BranchError> {
    let output = write_location_git(folder, "switch", operation).map_err(BranchError::Git)?;
    if !location_write_succeeded(&output) {
        return Err(BranchError::Git(location_git_failure("switch", &output)));
    }
    Ok(GitIdentity::Branch(branch.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_command::test_repo::{commit, init, repo_git, worktree_add};
    use std::fs;

    #[test]
    fn branch_listing_reports_order_current_upstream_subject_and_other_worktree() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        commit(root, "first", Some("2001-01-01T00:00:00Z"));
        repo_git(root, &["branch", "old"]);
        commit(
            root,
            "新分支  |  \"title\" %00\tend",
            Some("2001-01-02T00:00:00Z"),
        );
        repo_git(root, &["branch", "--set-upstream-to=old", "main"]);
        let other = root.join("another worktree 界");
        worktree_add(root, &["--", other.to_str().unwrap(), "old"]);
        let subfolder = root.join("子 folder");
        fs::create_dir(&subfolder).unwrap();
        fs::write(subfolder.join("untracked.txt"), "local").unwrap();

        let listing = read_branches(&subfolder).unwrap();
        assert_eq!(listing.folder, subfolder);
        assert_eq!(listing.head.git, GitIdentity::Branch("main".into()));
        assert!(listing.local_changes);
        assert_eq!(listing.branches.len(), 2);
        let first = &listing.branches[0];
        assert_eq!(first.name, "main");
        assert_eq!(first.commit, listing.head.commit);
        assert_eq!(first.subject, "新分支  |  \"title\" %00\tend");
        assert_eq!(first.upstream.as_deref(), Some("old"));
        assert!(first.current);
        assert_eq!(first.worktree_path, None);
        let second = &listing.branches[1];
        assert_eq!(second.name, "old");
        assert_eq!(second.subject, "first");
        assert!(!second.current);
        assert_eq!(second.upstream, None);
        assert_eq!(
            second
                .worktree_path
                .as_ref()
                .unwrap()
                .canonicalize()
                .unwrap(),
            other.canonicalize().unwrap()
        );

        let linked = read_branches(&other).unwrap();
        let current = linked
            .branches
            .iter()
            .find(|branch| branch.current)
            .unwrap();
        assert_eq!(current.name, "old");
        assert_eq!(current.worktree_path, None);
    }

    #[test]
    fn branch_switch_updates_head_in_a_folder_with_spaces_and_cjk() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        fs::create_dir(root.join("目录 with spaces")).unwrap();
        fs::write(root.join("目录 with spaces/file"), "tracked").unwrap();
        commit(root, "base", None);
        repo_git(root, &["branch", "topic/切换"]);
        assert_eq!(
            switch_branch(&root.join("目录 with spaces"), "topic/切换"),
            Ok(GitIdentity::Branch("topic/切换".into()))
        );
        assert_eq!(
            repo_git(root, &["symbolic-ref", "--short", "HEAD"]).trim_end(),
            "topic/切换"
        );
    }

    #[test]
    fn branch_switch_requires_an_existing_local_branch() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        commit(root, "base", None);
        repo_git(
            root,
            &[
                "config",
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/origin/*",
            ],
        );
        repo_git(
            root,
            &["update-ref", "refs/remotes/origin/remote-only", "HEAD"],
        );
        assert!(matches!(
            switch_branch(root, "remote-only"),
            Err(BranchError::Git(_))
        ));
        assert_eq!(
            repo_git(root, &["symbolic-ref", "--short", "HEAD"]).trim_end(),
            "main"
        );
        assert_eq!(
            repo_git(root, &["for-each-ref", "--format=%(refname)", "refs/heads"]).trim_end(),
            "refs/heads/main"
        );
    }

    #[test]
    fn branch_switch_refuses_conflicting_changes_and_leaves_them_in_place() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        let file = root.join("tracked");
        fs::write(&file, "base").unwrap();
        commit(root, "base", None);
        repo_git(root, &["switch", "-c", "target"]);
        fs::write(&file, "target").unwrap();
        commit(root, "target", None);
        repo_git(root, &["switch", "--", "main"]);
        fs::write(&file, "dirty").unwrap();

        let error = switch_branch(root, "target").unwrap_err();
        assert!(
            matches!(&error, BranchError::Git(message) if message.starts_with("git switch failed: ") && !message.contains('\n'))
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "dirty");
        assert_eq!(
            repo_git(root, &["symbolic-ref", "--short", "HEAD"]).trim_end(),
            "main"
        );
    }

    #[test]
    fn create_and_switch_branch_trims_the_name_and_keeps_changes() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        commit(root, "base", None);
        let file = root.join("untracked");
        fs::write(&file, "local").unwrap();
        assert_eq!(
            create_and_switch_branch(root, "  topic/新分支  "),
            Ok(GitIdentity::Branch("topic/新分支".into()))
        );
        assert_eq!(
            repo_git(root, &["symbolic-ref", "--short", "HEAD"]).trim_end(),
            "topic/新分支"
        );
        assert_eq!(fs::read_to_string(file).unwrap(), "local");
    }

    #[test]
    fn invalid_branch_names_are_rejected_before_switch() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        commit(root, "base", None);
        repo_git(root, &["switch", "-c", "previous"]);
        repo_git(root, &["switch", "--", "main"]);
        for name in [
            "", "-f", "bad name", "a..b", "\n", "a\u{a0}b", "a\u{85}b", "@{-1}",
        ] {
            assert!(
                matches!(
                    create_and_switch_branch(root, name),
                    Err(BranchError::InvalidName(_))
                ),
                "{name:?}"
            );
        }
        for name in ["", "-f", "\n", "@{-1}"] {
            assert!(
                matches!(switch_branch(root, name), Err(BranchError::InvalidName(_))),
                "{name:?}"
            );
        }
        assert_eq!(
            repo_git(root, &["for-each-ref", "--format=%(refname)", "refs/heads"])
                .lines()
                .collect::<Vec<_>>(),
            ["refs/heads/main", "refs/heads/previous"]
        );
        assert_eq!(
            repo_git(root, &["symbolic-ref", "--short", "HEAD"]).trim_end(),
            "main"
        );
    }

    #[test]
    fn branches_are_unavailable_outside_a_repository() {
        let Some(repo) = init() else { return };
        let outside = repo.path().parent().unwrap();
        assert_eq!(read_branches(outside), Err(BranchError::NotARepository));
        assert_eq!(
            switch_branch(outside, "target"),
            Err(BranchError::NotARepository)
        );
        assert_eq!(
            create_and_switch_branch(outside, "target"),
            Err(BranchError::NotARepository)
        );
    }

    #[test]
    fn branch_operations_need_a_first_commit() {
        let Some(repo) = init() else { return };
        let root = repo.path();
        assert_eq!(read_branches(root), Err(BranchError::NoCommit));
        assert_eq!(switch_branch(root, "target"), Err(BranchError::NoCommit));
        assert_eq!(
            create_and_switch_branch(root, "target"),
            Err(BranchError::NoCommit)
        );
    }
}
