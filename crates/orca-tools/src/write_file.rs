use std::io::Read;
use std::path::Path;

use orca_core::tool_types::{FileChangePreview, ToolRequest, ToolResult};

use crate::edit::crlf_majority;
use crate::file_admission::{
    FileAdmissionError, MAX_DIFF_INPUT_BYTES, build_file_change_preview, read_text_with_limit,
};
use crate::workspace_write::{OpenFailure, replace_contents};
use crate::{
    ProtectedMetadata, WriteTarget, admitted_write_target, resolve_workspace_write_path,
    workspace_write_root,
};

const LINE_ENDING_SAMPLE_BYTES: usize = 64 * 1024;

pub fn execute(request: &ToolRequest, cwd: &Path) -> ToolResult {
    execute_in_workspace(request, cwd, None, &ProtectedMetadata::default())
}

/// [`execute`] in a session that accepted `workspace`, the resolved workspace
/// the write is anchored at, keeping the folders `protected` names read-only.
pub fn execute_in_workspace(
    request: &ToolRequest,
    cwd: &Path,
    workspace: Option<&Path>,
    protected: &ProtectedMetadata,
) -> ToolResult {
    let plan = match plan_write(request, cwd, workspace, protected, false) {
        Ok(plan) => plan,
        Err(error) => return ToolResult::failed(request, error, None),
    };

    match write_planned(&plan) {
        Ok(()) => ToolResult::completed(
            request,
            format!(
                "wrote {} bytes to {}",
                plan.content.len(),
                plan.display_path
            ),
            false,
        )
        .with_file_change_preview(plan.preview)
        .with_touched_file(plan.target.path),
        Err(error) => ToolResult::failed(request, error, None),
    }
}

/// Writes the planned file through handles opened from the workspace root,
/// creating it and its missing folders there, without following a link put
/// in place of it or of a folder above it since the plan.
fn write_planned(plan: &PlannedWrite) -> Result<(), String> {
    let mut file = plan.target.open(true).map_err(|failure| match failure {
        OpenFailure::Link => format!("path escapes workspace via symlink: {}", plan.display_path),
        OpenFailure::Folder(error) => format!("failed to create directories: {error}"),
        OpenFailure::File(error) => format!("failed to write file: {error}"),
    })?;
    replace_contents(&mut file, plan.content.as_bytes())
        .map_err(|error| format!("failed to write file: {error}"))
}

/// The diff this write would make, without writing it or creating its
/// directory, for an approval to show. `None` when the write could not apply.
pub fn preview(request: &ToolRequest, cwd: &Path) -> Option<FileChangePreview> {
    preview_in_workspace(request, cwd, None, &ProtectedMetadata::default())
}

/// [`preview`] in a session that accepted `workspace`, keeping the folders
/// `protected` names read-only.
pub fn preview_in_workspace(
    request: &ToolRequest,
    cwd: &Path,
    workspace: Option<&Path>,
    protected: &ProtectedMetadata,
) -> Option<FileChangePreview> {
    plan_write(request, cwd, workspace, protected, true)
        .ok()
        .map(|plan| plan.preview)
}

struct PlannedWrite {
    target: WriteTarget,
    display_path: String,
    content: String,
    preview: FileChangePreview,
}

fn plan_write(
    request: &ToolRequest,
    cwd: &Path,
    workspace: Option<&Path>,
    protected: &ProtectedMetadata,
    preview_only: bool,
) -> Result<PlannedWrite, String> {
    let raw = request
        .raw_arguments
        .as_deref()
        .ok_or_else(|| "missing arguments".to_string())?;
    let args: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid arguments: {e}"))?;
    let path_str = args["path"]
        .as_str()
        .ok_or_else(|| "missing required parameter: path".to_string())?;
    let content = args["content"]
        .as_str()
        .ok_or_else(|| "missing required parameter: content".to_string())?;
    // The lexical check, then the file the write really lands on: links are
    // followed only where they stay inside the workspace and out of the
    // protected folders.
    let root = workspace_write_root(cwd, workspace)?;
    let requested = resolve_workspace_write_path(cwd, path_str)?;
    let target = admitted_write_target(cwd, &root, &requested, path_str, protected)?;

    let before = (content.len() <= MAX_DIFF_INPUT_BYTES).then(|| {
        target
            .open_to_read()
            .map_err(FileAdmissionError::from)
            .and_then(|file| read_text_with_limit(&file, MAX_DIFF_INPUT_BYTES, || false))
    });
    let keep_crlf = content.contains('\n')
        && !content.contains("\r\n")
        && match before.as_ref() {
            Some(Ok(text)) => {
                crlf_majority(&text.as_bytes()[..text.len().min(LINE_ENDING_SAMPLE_BYTES)])
            }
            None | Some(Err(FileAdmissionError::TooLarge { .. })) if !preview_only => {
                file_starts_with_crlf_majority(&target)
            }
            _ => false,
        };
    let content = if keep_crlf {
        content.replace('\n', "\r\n")
    } else {
        content.to_string()
    };
    let preview = match before {
        Some(Ok(before)) => build_file_change_preview(path_str, Some(&before), Some(&content)),
        Some(Err(error)) if error.is_not_found() => {
            build_file_change_preview(path_str, None, Some(&content))
        }
        _ => FileChangePreview::Omitted {
            path: path_str.to_string(),
            max_input_bytes: MAX_DIFF_INPUT_BYTES,
        },
    };

    Ok(PlannedWrite {
        target,
        display_path: path_str.to_string(),
        content,
        preview,
    })
}

fn file_starts_with_crlf_majority(target: &WriteTarget) -> bool {
    let Ok(file) = target.open_to_read() else {
        return false;
    };
    let mut sample = Vec::new();
    file.take(LINE_ENDING_SAMPLE_BYTES as u64)
        .read_to_end(&mut sample)
        .is_ok()
        && crlf_majority(&sample)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orca_core::approval_types::ActionKind;
    use orca_core::tool_types::{FileChangePreview, ToolName, ToolStatus};
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;

    #[test]
    fn preview_shows_a_new_file_without_creating_it_or_its_directory() {
        let dir = TempDir::new().unwrap();
        let req = make_request("docs/notes.md", "# Notes\n");

        let preview = preview(&req, dir.path()).expect("a valid write has a preview");

        let FileChangePreview::UnifiedDiff { text, .. } = preview else {
            panic!("a small write renders a unified diff");
        };
        assert!(text.contains("+# Notes"));
        assert!(
            !dir.path().join("docs").exists(),
            "a preview must not create directories"
        );
    }

    #[test]
    fn preview_of_a_path_outside_the_workspace_is_none() {
        let dir = TempDir::new().unwrap();
        assert!(preview(&make_request("../escape.txt", "x"), dir.path()).is_none());
    }

    fn make_request(path: &str, content: &str) -> ToolRequest {
        ToolRequest {
            id: "test-1".to_string(),
            name: ToolName::WriteFile,
            action: ActionKind::Write,
            target: Some(path.to_string()),
            raw_arguments: Some(
                serde_json::json!({ "path": path, "content": content }).to_string(),
            ),
        }
    }

    #[test]
    fn writing_lf_text_over_a_crlf_file_keeps_crlf() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        let before = "one\r\ntwo\r\n";
        fs::write(&path, before).unwrap();
        let request = make_request("test.txt", "one\nthree\n");

        let result = execute(&request, dir.path());
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(text, "one\r\nthree\r\n");
        assert_eq!(
            result.file_change_preview.as_deref(),
            Some(&build_file_change_preview(
                "test.txt",
                Some(before),
                Some(&text),
            ))
        );
    }

    #[test]
    fn write_file_samples_the_start_of_a_large_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        let before = "a!\r\n".repeat(1024 * 1024 / 4) + &"b\n".repeat(10 * 1024 * 1024 / 2);
        fs::write(&path, before).unwrap();
        let request = make_request("test.txt", "one\nthree\n");

        let result = execute(&request, dir.path());

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\r\nthree\r\n");
        assert!(matches!(
            result.file_change_preview.as_deref(),
            Some(FileChangePreview::Omitted { .. })
        ));
    }

    #[test]
    fn overwriting_a_crlf_file_too_large_to_preview_keeps_crlf() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        // Count the last complete pair in the sample and ignore a trailing CR.
        let mut before = "a".repeat(LINE_ENDING_SAMPLE_BYTES - 3);
        before.push_str("\r\n\r\n");
        before.push_str(&"b".repeat(MAX_DIFF_INPUT_BYTES));
        fs::write(&path, before).unwrap();
        let request = make_request("test.txt", "one\nthree\n");

        let result = execute(&request, dir.path());

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\r\nthree\r\n");
        assert!(matches!(
            result.file_change_preview.as_deref(),
            Some(FileChangePreview::Omitted { .. })
        ));
    }

    #[test]
    fn content_with_crlf_is_written_as_given() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        fs::write(&path, "one\r\ntwo\r\n").unwrap();
        let text = "one\r\nthree\n";

        assert_eq!(
            execute(&make_request("test.txt", text), dir.path()).status,
            ToolStatus::Completed
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn a_new_file_is_written_as_given() {
        let dir = TempDir::new().unwrap();
        let text = "one\r\nthree\n";

        assert_eq!(
            execute(&make_request("test.txt", text), dir.path()).status,
            ToolStatus::Completed
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("test.txt")).unwrap(),
            text
        );
    }

    #[test]
    fn write_creates_file() {
        let dir = TempDir::new().unwrap();
        let req = make_request("hello.txt", "world");
        let result = execute(&req, dir.path());
        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(
            fs::read_to_string(dir.path().join("hello.txt")).unwrap(),
            "world"
        );
    }

    #[test]
    fn write_creates_parent_dirs() {
        let dir = TempDir::new().unwrap();
        let req = make_request("a/b/c.txt", "nested");
        let result = execute(&req, dir.path());
        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(
            fs::read_to_string(dir.path().join("a/b/c.txt")).unwrap(),
            "nested"
        );
    }

    #[test]
    fn write_rejects_path_escape() {
        let dir = TempDir::new().unwrap();
        let req = make_request("../escape.txt", "bad");
        let result = execute(&req, dir.path());
        assert_eq!(result.status, ToolStatus::Failed);
        assert!(
            result
                .error
                .as_deref()
                .unwrap()
                .contains("escapes workspace")
        );
    }

    #[test]
    fn overwrite_emits_committed_file_change_preview() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("hello.txt"), "before\n").unwrap();
        let req = make_request("hello.txt", "after\n");

        let result = execute(&req, dir.path());

        let preview = result.file_change_preview.expect("write preview");
        let FileChangePreview::UnifiedDiff { text, truncated } = preview.as_ref() else {
            panic!("small overwrite should render a unified diff");
        };
        assert!(!*truncated);
        assert!(text.contains("-before"));
        assert!(text.contains("+after"));
    }

    /// Links inside the workspace that lead out of it: the write must not
    /// follow them, for an existing target, a missing one, or a parent.
    #[cfg(unix)]
    mod links {
        use super::*;
        use std::os::unix::fs::symlink;

        fn refused(result: &ToolResult) -> bool {
            result.status == ToolStatus::Failed
                && result
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("escapes workspace"))
        }

        fn refused_as_a_link(error: Option<&str>, path: &str) -> bool {
            error == Some(format!("path escapes workspace via symlink: {path}").as_str())
        }

        /// A workspace `ws` and a folder `outside` next to it, for links such
        /// as `../outside/victim.txt`.
        fn workspace_and_outside() -> (TempDir, PathBuf, PathBuf) {
            let fixture = TempDir::new().unwrap();
            let workspace = fixture.path().join("ws");
            let outside = fixture.path().join("outside");
            fs::create_dir(&workspace).unwrap();
            fs::create_dir(&outside).unwrap();
            (fixture, workspace, outside)
        }

        fn names(folder: &Path) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        fn is_link(path: &Path) -> bool {
            fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        }

        #[test]
        fn a_relative_link_to_a_file_outside_is_refused_and_the_file_is_kept() {
            let (_fixture, workspace, outside) = workspace_and_outside();
            fs::write(outside.join("victim.txt"), "keep").unwrap();
            symlink("../outside/victim.txt", workspace.join("link.txt")).unwrap();

            let result = execute(&make_request("link.txt", "overwritten"), &workspace);

            assert!(
                refused_as_a_link(result.error.as_deref(), "link.txt"),
                "{result:?}"
            );
            assert_eq!(
                fs::read_to_string(outside.join("victim.txt")).unwrap(),
                "keep"
            );
        }

        #[test]
        fn a_dangling_folder_link_outside_is_refused_and_nothing_is_created() {
            let (_fixture, workspace, outside) = workspace_and_outside();
            symlink("../outside/missing", workspace.join("dl")).unwrap();

            for path in ["dl/x.txt", "dl/a/b.txt"] {
                let result = execute(&make_request(path, "planted"), &workspace);

                assert!(
                    refused_as_a_link(result.error.as_deref(), path),
                    "{result:?}"
                );
            }
            assert!(names(&outside).is_empty(), "{:?}", names(&outside));
        }

        #[test]
        fn a_parent_component_after_a_link_is_taken_out_before_the_link_is_followed() {
            let (fixture, workspace, outside) = workspace_and_outside();
            symlink("../outside", workspace.join("linked")).unwrap();

            let result = execute(&make_request("linked/../x.txt", "inside"), &workspace);

            assert_eq!(result.status, ToolStatus::Completed, "{result:?}");
            assert_eq!(
                fs::read_to_string(workspace.join("x.txt")).unwrap(),
                "inside"
            );
            assert_eq!(names(fixture.path()), ["outside", "ws"]);
            assert!(names(&outside).is_empty());
        }

        #[test]
        fn a_parent_folder_swapped_for_a_link_after_planning_is_not_followed() {
            let (_fixture, workspace, outside) = workspace_and_outside();
            fs::create_dir(workspace.join("dir")).unwrap();
            fs::write(workspace.join("dir/file.txt"), "before").unwrap();
            fs::write(outside.join("file.txt"), "keep").unwrap();
            let plans = ["dir/file.txt", "dir/new.txt", "dir/a/b.txt"].map(|path| {
                plan_write(
                    &make_request(path, "planted"),
                    &workspace,
                    None,
                    &ProtectedMetadata::default(),
                    false,
                )
                .expect("an ordinary path plans")
            });
            fs::rename(workspace.join("dir"), workspace.join("moved")).unwrap();
            symlink("../outside", workspace.join("dir")).unwrap();

            for plan in &plans {
                let written = write_planned(plan);

                assert!(
                    refused_as_a_link(
                        written.as_ref().err().map(String::as_str),
                        &plan.display_path
                    ),
                    "{}: {written:?}",
                    plan.display_path
                );
            }
            assert_eq!(
                names(&outside),
                ["file.txt"],
                "a write created something outside"
            );
            assert_eq!(
                fs::read_to_string(outside.join("file.txt")).unwrap(),
                "keep"
            );
            assert_eq!(
                fs::read_to_string(workspace.join("moved/file.txt")).unwrap(),
                "before"
            );
            assert!(is_link(&workspace.join("dir")));
        }

        #[test]
        fn absolute_paths_in_either_spelling_of_a_linked_workspace_write_inside() {
            let fixture = TempDir::new().unwrap();
            let real = fixture.path().join("real");
            fs::create_dir(&real).unwrap();
            let linked = fixture.path().join("linked");
            symlink("real", &linked).unwrap();
            let resolved = real.canonicalize().unwrap();

            for (path, content) in [
                (linked.join("given.txt"), "given"),
                (resolved.join("resolved.txt"), "resolved"),
            ] {
                let result = execute(&make_request(path.to_str().unwrap(), content), &linked);

                assert_eq!(result.status, ToolStatus::Completed, "{result:?}");
            }
            assert_eq!(fs::read_to_string(real.join("given.txt")).unwrap(), "given");
            assert_eq!(
                fs::read_to_string(real.join("resolved.txt")).unwrap(),
                "resolved"
            );
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn absolute_paths_in_either_spelling_of_a_macos_temporary_workspace_write_inside() {
            // /var is a link to /private/var on macOS.
            let workspace = tempfile::tempdir_in("/var/tmp").unwrap();
            let given = workspace.path();
            let resolved = given.canonicalize().unwrap();
            assert!(given.starts_with("/var/") && resolved.starts_with("/private/var/"));

            for (path, content) in [
                (given.join("var.txt"), "var"),
                (resolved.join("private.txt"), "private"),
            ] {
                let result = execute(&make_request(path.to_str().unwrap(), content), given);

                assert_eq!(result.status, ToolStatus::Completed, "{result:?}");
            }
            assert_eq!(fs::read_to_string(resolved.join("var.txt")).unwrap(), "var");
            assert_eq!(
                fs::read_to_string(resolved.join("private.txt")).unwrap(),
                "private"
            );
        }

        #[test]
        fn a_link_to_a_missing_file_inside_creates_that_file() {
            let workspace = TempDir::new().unwrap();
            symlink("AGENTS.md", workspace.path().join("CLAUDE.md")).unwrap();
            symlink("notes", workspace.path().join("notes-link")).unwrap();

            let file = execute(&make_request("CLAUDE.md", "# Agents\n"), workspace.path());
            let folder = execute(&make_request("notes-link/a.md", "a\n"), workspace.path());

            assert_eq!(file.status, ToolStatus::Completed, "{file:?}");
            assert_eq!(folder.status, ToolStatus::Completed, "{folder:?}");
            assert_eq!(
                fs::read_to_string(workspace.path().join("AGENTS.md")).unwrap(),
                "# Agents\n"
            );
            assert_eq!(
                fs::read_to_string(workspace.path().join("notes/a.md")).unwrap(),
                "a\n"
            );
            assert!(is_link(&workspace.path().join("CLAUDE.md")));
            assert!(is_link(&workspace.path().join("notes-link")));
        }

        #[test]
        fn a_fifo_at_the_target_is_refused_without_waiting_for_a_reader() {
            let workspace = TempDir::new().unwrap();
            let fifo = workspace.path().join("pipe");
            let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            let (sender, receiver) = std::sync::mpsc::channel();
            let cwd = workspace.path().to_path_buf();
            std::thread::spawn(move || {
                let _ = sender.send(execute(&make_request("pipe", "x"), &cwd));
            });

            let Ok(result) = receiver.recv_timeout(std::time::Duration::from_secs(10)) else {
                // Open the reading end so the stuck write returns.
                let _reader = fs::File::open(&fifo);
                panic!("write_file waited for a reader of a FIFO");
            };

            assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
            assert!(
                result
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("not a regular file")),
                "{result:?}"
            );
        }

        #[test]
        fn a_link_to_a_file_outside_is_refused_and_the_file_is_kept() {
            let workspace = TempDir::new().unwrap();
            let outside = TempDir::new().unwrap();
            let victim = outside.path().join("victim.txt");
            fs::write(&victim, "keep").unwrap();
            symlink(&victim, workspace.path().join("link.txt")).unwrap();

            let result = execute(&make_request("link.txt", "overwritten"), workspace.path());

            assert!(refused(&result), "{result:?}");
            assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        }

        #[test]
        fn a_link_to_a_missing_file_outside_is_refused_and_nothing_is_created() {
            let workspace = TempDir::new().unwrap();
            let outside = TempDir::new().unwrap();
            let victim = outside.path().join("created.txt");
            symlink(&victim, workspace.path().join("dangling.txt")).unwrap();

            let result = execute(&make_request("dangling.txt", "planted"), workspace.path());

            assert!(refused(&result), "{result:?}");
            assert!(!victim.exists(), "the write followed a dangling link out");
        }

        #[test]
        fn a_linked_parent_outside_is_refused_and_no_directory_is_created() {
            let workspace = TempDir::new().unwrap();
            let outside = TempDir::new().unwrap();
            symlink(outside.path(), workspace.path().join("linked")).unwrap();

            let file = execute(&make_request("linked/new.txt", "x"), workspace.path());
            let nested = execute(&make_request("linked/a/b/c.txt", "x"), workspace.path());

            assert!(refused(&file), "{file:?}");
            assert!(refused(&nested), "{nested:?}");
            assert!(!outside.path().join("new.txt").exists());
            assert!(
                !outside.path().join("a").exists(),
                "a directory was created outside"
            );
        }

        #[test]
        fn a_link_that_stays_inside_the_workspace_still_works() {
            let workspace = TempDir::new().unwrap();
            let real = workspace.path().join("real.txt");
            fs::write(&real, "before").unwrap();
            symlink(&real, workspace.path().join("alias.txt")).unwrap();
            fs::create_dir(workspace.path().join("dir")).unwrap();
            symlink(
                workspace.path().join("dir"),
                workspace.path().join("dir-alias"),
            )
            .unwrap();

            let through_file = execute(&make_request("alias.txt", "after"), workspace.path());
            let through_dir = execute(&make_request("dir-alias/new.txt", "made"), workspace.path());

            assert_eq!(
                through_file.status,
                ToolStatus::Completed,
                "{through_file:?}"
            );
            assert_eq!(fs::read_to_string(&real).unwrap(), "after");
            assert_eq!(through_dir.status, ToolStatus::Completed, "{through_dir:?}");
            assert_eq!(
                fs::read_to_string(workspace.path().join("dir/new.txt")).unwrap(),
                "made"
            );
        }

        #[test]
        fn the_preview_of_a_link_outside_is_none_and_reads_nothing_outside() {
            let workspace = TempDir::new().unwrap();
            let outside = TempDir::new().unwrap();
            let secret = outside.path().join("secret.txt");
            fs::write(&secret, "outside contents").unwrap();
            symlink(&secret, workspace.path().join("link.txt")).unwrap();

            assert!(preview(&make_request("link.txt", "x"), workspace.path()).is_none());
        }

        #[test]
        fn a_link_swapped_in_after_planning_is_not_followed() {
            let workspace = TempDir::new().unwrap();
            let outside = TempDir::new().unwrap();
            let victim = outside.path().join("victim.txt");
            fs::write(&victim, "keep").unwrap();
            let target = workspace.path().join("file.txt");
            fs::write(&target, "before").unwrap();
            let plan = plan_write(
                &make_request("file.txt", "after"),
                workspace.path(),
                None,
                &ProtectedMetadata::default(),
                false,
            )
            .expect("an ordinary file plans");
            fs::remove_file(&target).unwrap();
            symlink(&victim, &target).unwrap();

            let written = write_planned(&plan);

            assert!(
                written.is_err(),
                "the write followed a link swapped in after planning"
            );
            assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
            assert!(is_link(&target), "the link was replaced");
        }
    }

    /// Junctions, the folder links any Windows user can make: a write does
    /// not follow one out of the workspace, nor one put in place of a folder
    /// after the check.
    #[cfg(windows)]
    mod junctions {
        use super::*;

        /// A workspace `ws` and a folder `outside` next to it.
        fn workspace_and_outside() -> (TempDir, PathBuf, PathBuf) {
            let fixture = TempDir::new().unwrap();
            let workspace = fixture.path().join("ws");
            let outside = fixture.path().join("outside");
            fs::create_dir(&workspace).unwrap();
            fs::create_dir(&outside).unwrap();
            (fixture, workspace, outside)
        }

        #[test]
        fn a_junction_to_a_folder_outside_is_refused_and_nothing_is_created() {
            let (_fixture, workspace, outside) = workspace_and_outside();
            crate::junction(&workspace.join("linked"), &outside);

            for path in ["linked/new.txt", "linked/a/b.txt"] {
                let result = execute(&make_request(path, "planted"), &workspace);

                assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
            }
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        }

        #[test]
        fn a_parent_folder_swapped_for_a_junction_after_planning_is_not_followed() {
            let (_fixture, workspace, outside) = workspace_and_outside();
            fs::create_dir(workspace.join("dir")).unwrap();
            fs::write(workspace.join("dir/file.txt"), "before").unwrap();
            fs::write(outside.join("file.txt"), "keep").unwrap();
            let plans = ["dir/file.txt", "dir/new.txt", "dir/a/b.txt"].map(|path| {
                plan_write(
                    &make_request(path, "planted"),
                    &workspace,
                    None,
                    &ProtectedMetadata::default(),
                    false,
                )
                .expect("an ordinary path plans")
            });
            fs::rename(workspace.join("dir"), workspace.join("moved")).unwrap();
            crate::junction(&workspace.join("dir"), &outside);

            for plan in &plans {
                let written = write_planned(plan);

                assert!(written.is_err(), "{}: {written:?}", plan.display_path);
            }
            assert_eq!(
                fs::read_to_string(outside.join("file.txt")).unwrap(),
                "keep"
            );
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
        }
    }
}
