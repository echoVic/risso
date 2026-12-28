//! The folders `write_file`, `edit` and `apply_patch` keep read-only: the
//! repository metadata and agent configuration folders the shell sandbox
//! keeps read-only for commands (`sandbox::PROTECTED_METADATA_DIRS`).

use std::path::{Path, PathBuf};

use crate::sandbox;

/// Whether a session's write tools may write in `.git`, `.agents` and
/// `.codex`, as the shell sandbox decides for the session's commands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProtectedMetadata {
    /// Read-only at any depth, as the sandbox keeps them, except inside the
    /// folders in `granted`: those a permission profile or a
    /// `request_permissions` approval opened for writing.
    ReadOnly { granted: Vec<PathBuf> },
    /// Writable: the session's commands run without the sandbox, as in
    /// `full-auto`.
    Writable,
}

impl Default for ProtectedMetadata {
    /// Read-only with nothing granted, as the sandbox keeps them in the
    /// default mode.
    fn default() -> Self {
        Self::ReadOnly {
            granted: Vec::new(),
        }
    }
}

impl ProtectedMetadata {
    /// Refuses a write the sandbox would refuse below `root`, the resolved
    /// workspace: one whose file, `reached` as it resolves, is inside a
    /// protected folder below `root`; one whose path below `cwd`, `path` as
    /// the call wrote it, names one, such as a link named `.agents`; and one
    /// inside the folder a protected link of `root` leads to, or the folder a
    /// `.git` file of `root` names. `requested` is the path the call gave.
    /// The folders above `root` are not asked about: the workspace is where
    /// the session was asked to write.
    pub(crate) fn check(
        &self,
        cwd: &Path,
        root: &Path,
        path: &Path,
        reached: &Path,
        requested: &str,
    ) -> Result<(), String> {
        let Self::ReadOnly { granted } = self else {
            return Ok(());
        };
        let below_root = reached.strip_prefix(root).unwrap_or(reached);
        let resolved_folder = protected_folder_below(root, below_root);
        let folder = resolved_folder
            .as_ref()
            .map(|(name, _)| *name)
            .or_else(|| sandbox::protected_metadata_in(path.strip_prefix(cwd).unwrap_or(path)))
            .or_else(|| sandbox::workspace_metadata_containing(root, reached));
        let Some(folder) = folder else {
            return Ok(());
        };
        if is_granted(granted, reached) {
            return Ok(());
        }
        let mut refusal = format!("path is inside protected folder {folder}: {requested}");
        // As the sandbox's denial says it: only a real folder can be granted.
        if let Some((_, path)) = resolved_folder
            && std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir())
        {
            let path = serde_json::Value::String(path.display().to_string());
            refusal.push_str(&format!(
                "; to allow it, call request_permissions with fileSystem.write [{path}]"
            ));
        }
        Err(refusal)
    }
}

/// The first protected folder among the parts of `below_root`, a path below
/// `root`, and where it is.
fn protected_folder_below(root: &Path, below_root: &Path) -> Option<(&'static str, PathBuf)> {
    let mut folder = root.to_path_buf();
    for component in below_root.components() {
        folder.push(component);
        if let std::path::Component::Normal(name) = component
            && let Some(protected) = sandbox::protected_metadata_name(name)
        {
            return Some((protected, folder));
        }
    }
    None
}

/// Whether `reached` is inside a folder granted for writing. As for the
/// sandbox, only a protected folder that is not a link can be granted.
fn is_granted(granted: &[PathBuf], reached: &Path) -> bool {
    granted
        .iter()
        .filter(|folder| sandbox::is_safe_metadata_writable_root(folder))
        .any(|folder| {
            // A granted folder may not exist yet: the write creates it.
            let resolved =
                crate::canonical_through_missing(folder).unwrap_or_else(|_| folder.clone());
            reached.starts_with(resolved)
        })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use orca_core::approval_types::ActionKind;
    use orca_core::tool_types::{ToolName, ToolRequest, ToolResult, ToolStatus};

    use super::ProtectedMetadata;
    use crate::registry::{self, ToolContext};

    /// Files the sandbox keeps read-only, each holding `original`, and the
    /// protected folder each is in.
    const PROTECTED: [(&str, &str); 5] = [
        (".git/config", ".git"),
        (".git/hooks/pre-commit", ".git"),
        (".agents/x", ".agents"),
        (".codex/x", ".codex"),
        ("sub/.git/config", ".git"),
    ];

    /// A resolved workspace with the files of [`PROTECTED`] and `notes.txt`,
    /// each holding `original`.
    fn workspace() -> (tempfile::TempDir, PathBuf) {
        let fixture = crate::workspace_tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        for (file, _) in PROTECTED.iter().chain(&[("notes.txt", "")]) {
            let path = workspace.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "original\n").unwrap();
        }
        (fixture, workspace)
    }

    fn call(name: &str, arguments: serde_json::Value, context: &ToolContext<'_>) -> ToolResult {
        let request = ToolRequest {
            id: name.into(),
            name: ToolName::plain(name),
            action: ActionKind::Write,
            target: None,
            raw_arguments: Some(arguments.to_string()),
        };
        registry::tool_registry_for_session(None, &[], true, Default::default())
            .execute(&request, context)
    }

    fn write_file(path: &str) -> (&'static str, serde_json::Value) {
        (
            "write_file",
            serde_json::json!({"path": path, "content": "planted\n"}),
        )
    }

    fn edit(path: &str) -> (&'static str, serde_json::Value) {
        (
            "edit",
            serde_json::json!({"path": path, "old_text": "original", "new_text": "planted"}),
        )
    }

    fn patch(body: &str) -> (&'static str, serde_json::Value) {
        (
            "apply_patch",
            serde_json::json!({ "input": format!("*** Begin Patch\n{body}\n*** End Patch") }),
        )
    }

    fn update(path: &str) -> String {
        format!("*** Update File: {path}\n@@\n-original\n+planted")
    }

    /// Each way of writing `path`: `write_file`, `edit` and `apply_patch`'s
    /// update and delete.
    fn writes_of(path: &str) -> Vec<(&'static str, serde_json::Value)> {
        vec![
            write_file(path),
            edit(path),
            patch(&update(path)),
            patch(&format!("*** Delete File: {path}")),
        ]
    }

    fn assert_refused(result: &ToolResult, folder: &str) {
        let expected = format!("path is inside protected folder {folder}");
        assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains(&expected)),
            "expected {expected:?}: {result:?}"
        );
    }

    fn assert_unchanged(workspace: &Path) {
        for (file, _) in PROTECTED {
            assert_eq!(
                fs::read_to_string(workspace.join(file)).unwrap(),
                "original\n",
                "{file} changed"
            );
        }
    }

    #[test]
    fn writes_into_protected_folders_are_refused() {
        let (_fixture, workspace) = workspace();
        let context = ToolContext::new(&workspace);

        for (file, folder) in PROTECTED {
            let directory = Path::new(file).parent().unwrap().to_str().unwrap();
            let mut writes = writes_of(file);
            writes.push(write_file(&format!("{directory}/new")));
            writes.push(patch(&format!("*** Add File: {directory}/new\n+planted")));
            for (name, arguments) in writes {
                let result = call(name, arguments.clone(), &context);

                assert_refused(&result, folder);
                assert!(
                    !workspace.join(directory).join("new").exists(),
                    "{name} {arguments} created a file"
                );
            }
        }
        // Moving a file into a protected folder writes it there.
        let moved = call(
            "apply_patch",
            patch("*** Update File: notes.txt\n*** Move to: .git/moved\n@@\n-original\n+planted").1,
            &context,
        );
        assert_refused(&moved, ".git");
        assert!(!workspace.join(".git/moved").exists());
        assert_unchanged(&workspace);
        assert_eq!(
            fs::read_to_string(workspace.join("notes.txt")).unwrap(),
            "original\n"
        );
    }

    #[test]
    fn a_protected_folder_that_does_not_exist_yet_is_not_created() {
        let (_fixture, workspace) = workspace();
        let context = ToolContext::new(&workspace);

        for (name, arguments) in [
            write_file("fresh/.git/config"),
            patch("*** Add File: fresh/.git/hooks/post-checkout\n+planted"),
            write_file("fresh/.agents/skills/x/SKILL.md"),
        ] {
            let result = call(name, arguments, &context);

            assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
            assert!(
                result
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("path is inside protected folder")),
                "{result:?}"
            );
        }
        assert!(!workspace.join("fresh").exists());
    }

    /// Case-insensitive file systems, the default on macOS and Windows, find
    /// `.git` under any case.
    #[test]
    fn a_protected_folder_named_in_another_case_is_refused() {
        let (_fixture, workspace) = workspace();
        let context = ToolContext::new(&workspace);

        for (name, arguments) in [
            write_file(".GIT/config"),
            write_file(".Agents/x"),
            patch("*** Add File: sub/.Git/hooks/pre-commit\n+planted"),
            // A long s folds to s; HFS+ leaves a zero-width joiner out.
            write_file(".agent\u{17F}/x"),
            write_file(".gi\u{200C}t/config"),
            write_file(".CODEX\u{FEFF}/x"),
        ] {
            let result = call(name, arguments, &context);

            assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
        }
        assert_unchanged(&workspace);
        assert!(!workspace.join("sub/.Git/hooks/pre-commit").exists());
    }

    #[test]
    fn files_that_only_look_like_protected_folders_are_written() {
        let (_fixture, workspace) = workspace();
        let context = ToolContext::new(&workspace);
        fs::create_dir_all(workspace.join(".github/workflows")).unwrap();
        fs::write(workspace.join(".github/workflows/ci.yml"), "original\n").unwrap();

        for (name, arguments) in [
            write_file(".gitignore"),
            write_file("docs/.gitkeep"),
            write_file(".github/workflows/release.yml"),
            edit(".github/workflows/ci.yml"),
            patch("*** Add File: .gitattributes\n+* text=auto"),
            // After the edit above.
            patch("*** Update File: .github/workflows/ci.yml\n@@\n-planted\n+patched"),
            write_file(".codex-notes/x"),
            write_file("a.git/config"),
        ] {
            let result = call(name, arguments.clone(), &context);

            assert_eq!(
                result.status,
                ToolStatus::Completed,
                "{name} {arguments}: {result:?}"
            );
        }
        assert_eq!(
            fs::read_to_string(workspace.join(".github/workflows/ci.yml")).unwrap(),
            "patched\n"
        );
        assert!(workspace.join("docs/.gitkeep").exists());
        assert!(workspace.join(".gitattributes").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_into_a_protected_folder_is_refused() {
        use std::os::unix::fs::symlink;

        let (_fixture, workspace) = workspace();
        symlink(".git/config", workspace.join("link.txt")).unwrap();
        symlink(".git", workspace.join("gitdir")).unwrap();
        let context = ToolContext::new(&workspace);

        let mut writes = writes_of("link.txt");
        writes.retain(|(_, arguments)| !arguments.to_string().contains("Delete File"));
        writes.push(write_file("gitdir/config"));
        writes.push(write_file("gitdir/hooks/post-merge"));
        writes.push(patch("*** Add File: gitdir/hooks/post-merge\n+planted"));
        for (name, arguments) in writes {
            let result = call(name, arguments.clone(), &context);

            assert_refused(&result, ".git");
        }
        assert_unchanged(&workspace);
        assert!(!workspace.join(".git/hooks/post-merge").exists());
    }

    #[cfg(windows)]
    #[test]
    fn windows_a_junction_into_a_protected_folder_is_refused() {
        let (_fixture, workspace) = workspace();
        crate::junction(&workspace.join("gitdir"), &workspace.join(".git"));
        let context = ToolContext::new(&workspace);

        for (name, arguments) in [
            write_file("gitdir/config"),
            edit("gitdir/config"),
            patch(&update("gitdir/config")),
            write_file("gitdir/hooks/post-merge"),
        ] {
            let result = call(name, arguments, &context);

            assert_refused(&result, ".git");
        }
        assert_unchanged(&workspace);
        assert!(!workspace.join(".git/hooks/post-merge").exists());
    }

    /// The refusal says how to ask for the folder, as the sandbox's does.
    #[test]
    fn a_refusal_names_the_folder_to_ask_for() {
        let (_fixture, workspace) = workspace();
        let context = ToolContext::new(&workspace);

        let result = call("write_file", write_file("sub/.git/config").1, &context);

        let folder = serde_json::Value::String(workspace.join("sub/.git").display().to_string());
        assert_eq!(
            result.error.as_deref(),
            Some(
                format!(
                    "path is inside protected folder .git: sub/.git/config; to allow it, call request_permissions with fileSystem.write [{folder}]"
                )
                .as_str()
            )
        );
    }

    /// Only the folders below the workspace are asked about: a workspace
    /// inside a folder named `.agents` is written like any other.
    #[test]
    fn a_workspace_inside_a_protected_folder_is_written() {
        let fixture = crate::workspace_tempdir().unwrap();
        let workspace = fixture.path().join(".agents/skills/project");
        std::fs::create_dir_all(&workspace).unwrap();
        let context = ToolContext::new(&workspace);

        let written = call("write_file", write_file("SKILL.md").1, &context);
        let refused = call("write_file", write_file(".git/config").1, &context);

        assert_eq!(written.status, ToolStatus::Completed, "{written:?}");
        assert_refused(&refused, ".git");
    }

    /// A `.git` file names the folder git keeps the repository in; that
    /// folder is protected wherever it is in the workspace.
    #[test]
    fn the_folder_a_git_file_names_is_protected() {
        let (_fixture, workspace) = workspace();
        fs::remove_dir_all(workspace.join(".git")).unwrap();
        fs::create_dir(workspace.join("repository-data")).unwrap();
        fs::write(workspace.join("repository-data/config"), "original\n").unwrap();
        fs::write(workspace.join(".git"), "gitdir: repository-data\n").unwrap();
        let context = ToolContext::new(&workspace);

        for (name, arguments) in [
            write_file("repository-data/config"),
            edit("repository-data/config"),
            write_file(".git"),
        ] {
            let result = call(name, arguments, &context);

            assert_refused(&result, ".git");
        }
        assert_eq!(
            fs::read_to_string(workspace.join("repository-data/config")).unwrap(),
            "original\n"
        );
    }

    /// The same holds when `.git` is a link to such a file: git follows the
    /// link and reads the folder on its `gitdir:` line.
    #[cfg(unix)]
    #[test]
    fn the_folder_a_linked_git_file_names_is_protected() {
        let (_fixture, workspace) = workspace();
        fs::remove_dir_all(workspace.join(".git")).unwrap();
        fs::create_dir(workspace.join("metadata")).unwrap();
        fs::write(workspace.join("metadata/config"), "original\n").unwrap();
        fs::write(
            workspace.join("gitfile"),
            format!("gitdir: {}\n", workspace.join("metadata").display()),
        )
        .unwrap();
        crate::tests::symlink("gitfile", workspace.join(".git")).unwrap();
        let context = ToolContext::new(&workspace);

        for (name, arguments) in [write_file("metadata/config"), edit("metadata/config")] {
            let result = call(name, arguments, &context);

            assert_refused(&result, ".git");
        }
        assert_eq!(
            fs::read_to_string(workspace.join("metadata/config")).unwrap(),
            "original\n"
        );
        // The file `.git` links to says which folder that is, so it is kept
        // too, under its own name: no write, edit, deletion or move.
        let pointer = fs::read_to_string(workspace.join("gitfile")).unwrap();
        fs::write(workspace.join("notes.txt"), "original\n").unwrap();
        for (name, arguments) in [
            write_file("gitfile"),
            patch("*** Delete File: gitfile"),
            patch("*** Update File: gitfile\n*** Move to: moved\n@@\n-gitdir\n+gitdir"),
            patch("*** Update File: notes.txt\n*** Move to: gitfile\n@@\n-original\n+planted"),
        ] {
            let result = call(name, arguments.clone(), &context);

            assert_refused(&result, ".git");
        }
        assert_eq!(
            fs::read_to_string(workspace.join("gitfile")).unwrap(),
            pointer
        );
        assert!(!workspace.join("moved").exists());
    }

    /// Where commands run without the sandbox, as in `full-auto`, the write
    /// tools may write the protected folders too.
    #[test]
    fn writes_into_protected_folders_go_through_where_commands_may_write_them() {
        let (_fixture, workspace) = workspace();
        let context =
            ToolContext::new(&workspace).with_protected_metadata(ProtectedMetadata::Writable);

        for (name, arguments) in [
            write_file(".git/config"),
            edit(".agents/x"),
            patch(&update("sub/.git/config")),
            patch("*** Add File: .codex/new\n+planted"),
        ] {
            let result = call(name, arguments.clone(), &context);

            assert_eq!(
                result.status,
                ToolStatus::Completed,
                "{name} {arguments}: {result:?}"
            );
        }
        for file in [".git/config", ".agents/x", "sub/.git/config", ".codex/new"] {
            assert_eq!(
                fs::read_to_string(workspace.join(file)).unwrap(),
                "planted\n",
                "{file}"
            );
        }
    }

    /// A folder granted for writing, as a permission profile or a
    /// `request_permissions` approval grants it, opens for the write tools
    /// as it opens for commands; the other protected folders stay closed.
    #[test]
    fn a_granted_protected_folder_is_written() {
        let (_fixture, workspace) = workspace();
        let context =
            ToolContext::new(&workspace).with_protected_metadata(ProtectedMetadata::ReadOnly {
                granted: vec![workspace.join(".agents"), workspace.join("sub/.git")],
            });

        for (name, arguments) in [
            write_file(".agents/x"),
            write_file(".agents/skills/new/SKILL.md"),
            patch(&update("sub/.git/config")),
        ] {
            let result = call(name, arguments.clone(), &context);

            assert_eq!(
                result.status,
                ToolStatus::Completed,
                "{name} {arguments}: {result:?}"
            );
        }
        assert_refused(
            &call("write_file", write_file(".git/config").1, &context),
            ".git",
        );
        assert_refused(&call("edit", edit(".codex/x").1, &context), ".codex");
        assert_eq!(
            fs::read_to_string(workspace.join(".git/config")).unwrap(),
            "original\n"
        );
    }

    /// As for the sandbox, a granted folder that is a link grants nothing.
    #[cfg(unix)]
    #[test]
    fn a_granted_protected_folder_that_is_a_link_grants_nothing() {
        let (_fixture, workspace) = workspace();
        fs::remove_dir_all(workspace.join(".agents")).unwrap();
        std::os::unix::fs::symlink(".git", workspace.join(".agents")).unwrap();
        let context =
            ToolContext::new(&workspace).with_protected_metadata(ProtectedMetadata::ReadOnly {
                granted: vec![workspace.join(".agents")],
            });

        let result = call("write_file", write_file(".agents/config").1, &context);

        assert_refused(&result, ".git");
        assert_eq!(
            fs::read_to_string(workspace.join(".git/config")).unwrap(),
            "original\n"
        );
    }

    /// The sandbox keeps the folder a workspace's `.agents` link leads to
    /// read-only, so writes reach it through neither path.
    #[cfg(unix)]
    #[test]
    fn the_folder_a_protected_link_leads_to_is_protected_too() {
        let (_fixture, workspace) = workspace();
        fs::remove_dir_all(workspace.join(".agents")).unwrap();
        fs::create_dir(workspace.join("shared")).unwrap();
        fs::write(workspace.join("shared/x"), "original\n").unwrap();
        std::os::unix::fs::symlink("shared", workspace.join(".agents")).unwrap();
        let context = ToolContext::new(&workspace);

        for (name, arguments) in [
            write_file(".agents/x"),
            edit(".agents/x"),
            write_file("shared/x"),
            patch(&update("shared/x")),
        ] {
            let result = call(name, arguments, &context);

            assert_refused(&result, ".agents");
        }
        assert_eq!(
            fs::read_to_string(workspace.join("shared/x")).unwrap(),
            "original\n"
        );
    }
}
