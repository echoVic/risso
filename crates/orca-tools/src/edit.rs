use std::borrow::Cow;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use orca_core::tool_types::{FileChangePreview, ToolRequest, ToolResult};

use crate::file_admission::{MAX_EDIT_FILE_BYTES, build_file_change_preview, read_text_with_limit};
use crate::workspace_write::{OpenFailure, replace_contents};
use crate::{
    ProtectedMetadata, WriteTarget, admitted_write_target, resolve_workspace_write_path,
    workspace_write_root,
};

pub fn execute(request: &ToolRequest, cwd: &Path) -> ToolResult {
    execute_or_cancel(request, cwd, None, &ProtectedMetadata::default(), || false)
}

/// [`execute`] in a session that accepted `workspace`, the resolved workspace
/// the edit is anchored at, keeping the folders `protected` names read-only,
/// until `should_cancel` says to stop.
pub fn execute_or_cancel(
    request: &ToolRequest,
    cwd: &Path,
    workspace: Option<&Path>,
    protected: &ProtectedMetadata,
    should_cancel: impl Fn() -> bool,
) -> ToolResult {
    let plan = match plan_edit(request, cwd, workspace, protected) {
        Ok(plan) => plan,
        Err(error) => return ToolResult::failed(request, error, None),
    };
    let edited = match write_planned_edit(&plan, &should_cancel) {
        Ok(edited) => edited,
        Err(error) => return ToolResult::failed(request, error, None),
    };
    let preview = build_file_change_preview(
        &plan.relative_path,
        Some(&edited.contents),
        Some(&edited.updated),
    );

    ToolResult::completed(request, format!("edited {}", plan.relative_path), false)
        .with_file_change_preview(preview)
        .with_touched_file(plan.path)
}

/// The diff this edit would make, without writing it, for an approval to
/// show. `None` when the edit could not apply.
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
    let plan = plan_edit(request, cwd, workspace, protected).ok()?;
    let file = plan.target.open_to_read().ok()?;
    let contents = read_text_with_limit(&file, MAX_EDIT_FILE_BYTES, || false).ok()?;
    let updated = edited_text(&contents, &plan.old, &plan.new).ok()?;
    Some(build_file_change_preview(
        &plan.relative_path,
        Some(&contents),
        Some(&updated),
    ))
}

/// Reads the file the edit was planned on and writes the edit to it, on one
/// handle opened from the workspace root: a link put in place of the file,
/// or of a folder above it, since the plan is not followed.
fn write_planned_edit(
    plan: &PlannedEdit,
    should_cancel: &dyn Fn() -> bool,
) -> Result<Edited, String> {
    let path = plan.path.display();
    let mut file = plan.target.open(false).map_err(|failure| match failure {
        OpenFailure::Link => format!("path escapes workspace via symlink: {}", plan.requested),
        // The file is opened to read and write it: a refusal to let it be
        // written, such as for a read-only file, is a failed write.
        OpenFailure::File(error)
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            format!("failed to write {path}: {error}")
        }
        OpenFailure::Folder(error) | OpenFailure::File(error) => {
            format!("failed to read {path}: {error}")
        }
    })?;
    let contents = read_text_with_limit(&file, MAX_EDIT_FILE_BYTES, should_cancel)
        .map_err(|error| format!("failed to read {path}: {error}"))?;
    let updated = edited_text(&contents, &plan.old, &plan.new)?;
    if should_cancel() {
        return Err("file edit cancelled".to_string());
    }
    replace_contents(&mut file, updated.as_bytes())
        .map_err(|error| format!("failed to write {path}: {error}"))?;
    Ok(Edited { contents, updated })
}

struct PlannedEdit {
    /// The file as named, resolved inside the workspace.
    path: PathBuf,
    /// The file the edit lands on: `path`, or the file a link at `path`
    /// leads to inside the workspace.
    target: WriteTarget,
    /// The path as the call wrote it.
    requested: String,
    relative_path: String,
    old: String,
    new: String,
}

/// The file before and after an edit.
struct Edited {
    contents: String,
    updated: String,
}

pub(crate) fn crlf_majority(bytes: &[u8]) -> bool {
    let mut crlf = 0;
    let mut lf = 0;
    let mut previous_was_cr = false;
    for &byte in bytes {
        if byte == b'\n' {
            if previous_was_cr {
                crlf += 1;
            } else {
                lf += 1;
            }
        }
        previous_was_cr = byte == b'\r';
    }
    crlf > lf
}

fn normalize_for_edit(text: &str, crlf: bool) -> Cow<'_, str> {
    if crlf {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn restored_len(text: &str, crlf: bool) -> usize {
    text.len() + if crlf { text.matches('\n').count() } else { 0 }
}

/// Checks the edit's target, without reading it: the path the call wrote,
/// inside the workspace, and the file a write to it lands on, outside the
/// folders `protected` names.
fn plan_edit(
    request: &ToolRequest,
    cwd: &Path,
    workspace: Option<&Path>,
    protected: &ProtectedMetadata,
) -> Result<PlannedEdit, String> {
    let (path_str, old, new) = parse_edit_args(request)?;
    let root = workspace_write_root(cwd, workspace)?;
    let path = resolve_workspace_write_path(cwd, &path_str)?;
    if !is_inside_workspace(cwd, &path) {
        return Err("edit target is outside the workspace".to_string());
    }
    let target = admitted_write_target(cwd, &root, &path, &path_str, protected)?;
    if old.is_empty() {
        return Err("edit old text cannot be empty".to_string());
    }
    let relative_path = path
        .strip_prefix(cwd)
        .unwrap_or(&path)
        .display()
        .to_string();
    Ok(PlannedEdit {
        path,
        target,
        requested: path_str,
        relative_path,
        old,
        new,
    })
}

/// `contents` with the one place that matches `old` replaced by `new`. A
/// file with mostly CRLF line endings is matched as LF text and keeps CRLF.
fn edited_text(contents: &str, old: &str, new: &str) -> Result<String, String> {
    let crlf = crlf_majority(contents.as_bytes());
    let matching_contents = normalize_for_edit(contents, crlf);
    let old = normalize_for_edit(old, crlf);
    let new = normalize_for_edit(new, crlf);
    let matches = matching_contents.matches(old.as_ref()).take(2).count();
    if matches == 0 {
        return Err("edit old text was not found".to_string());
    }
    if matches > 1 {
        return Err("edit old text matched multiple locations".to_string());
    }
    let updated_bytes = restored_len(&matching_contents, crlf)
        .saturating_sub(restored_len(&old, crlf))
        .saturating_add(restored_len(&new, crlf));
    if updated_bytes > MAX_EDIT_FILE_BYTES {
        return Err(format!(
            "edited file would be too large ({updated_bytes} bytes; maximum {MAX_EDIT_FILE_BYTES} bytes)"
        ));
    }
    let mut updated = matching_contents.replacen(old.as_ref(), &new, 1);
    if crlf {
        updated = updated.replace('\n', "\r\n");
    }
    Ok(updated)
}

fn parse_edit_args(request: &ToolRequest) -> Result<(String, String, String), String> {
    if let Some(raw) = request.raw_arguments.as_deref() {
        let args: serde_json::Value =
            serde_json::from_str(raw).map_err(|e| format!("invalid edit arguments: {e}"))?;
        let path = args["path"]
            .as_str()
            .ok_or("edit requires 'path' argument")?
            .to_string();
        let old_text = args["old_text"]
            .as_str()
            .ok_or("edit requires 'old_text' argument")?
            .to_string();
        let new_text = args["new_text"]
            .as_str()
            .ok_or("edit requires 'new_text' argument")?
            .to_string();
        return Ok((path, old_text, new_text));
    }

    let spec = request.target.as_deref().ok_or("edit spec is required")?;
    let (path_part, replacement_part) = spec
        .split_once("::")
        .ok_or("edit spec must be: <path> :: <old> => <new>")?;
    let (old, new) = replacement_part
        .split_once("=>")
        .ok_or("edit replacement must be: <old> => <new>")?;

    Ok((
        path_part.trim().to_string(),
        old.trim().to_string(),
        new.trim().to_string(),
    ))
}

fn is_inside_workspace(cwd: &Path, path: &Path) -> bool {
    let Ok(workspace) = fs::canonicalize(cwd) else {
        return false;
    };
    let parent = path.parent().unwrap_or(path);
    let Ok(parent) = fs::canonicalize(parent) else {
        return false;
    };

    parent.starts_with(workspace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orca_core::approval_types::ActionKind;
    use orca_core::tool_types::{FileChangePreview, ToolName, ToolRequest, ToolStatus};
    use std::fs;

    fn make_request(target: Option<&str>, raw_arguments: Option<&str>) -> ToolRequest {
        ToolRequest {
            id: "test-edit".to_string(),
            name: ToolName::Edit,
            action: ActionKind::Write,
            target: target.map(|s| s.to_string()),
            raw_arguments: raw_arguments.map(|s| s.to_string()),
        }
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "orca-edit-test-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn edit_text(contents: &str, old: &str, new: &str) -> (ToolResult, String) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.txt");
        fs::write(&file, contents).unwrap();
        let raw = serde_json::json!({"path": "test.txt", "old_text": old, "new_text": new});
        let result = execute(&make_request(None, Some(&raw.to_string())), dir.path());
        (result, fs::read_to_string(&file).unwrap())
    }

    #[test]
    fn a_multi_line_edit_matches_a_crlf_file() {
        let (result, text) = edit_text("a\r\nb\r\nc\r\n", "a\nb", "x\ny");

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(text, "x\r\ny\r\nc\r\n");
        assert_eq!(
            result.file_change_preview.as_deref(),
            Some(&build_file_change_preview(
                "test.txt",
                Some("a\r\nb\r\nc\r\n"),
                Some(&text),
            ))
        );
    }

    #[test]
    fn old_text_with_crlf_still_matches_a_crlf_file() {
        let (result, text) = edit_text("a\r\nb\r\nc\r\n", "a\r\nb", "x\r\ny");

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(text, "x\r\ny\r\nc\r\n");
    }

    #[test]
    fn uniqueness_is_counted_on_normalized_text() {
        let original = "a\r\nb\r\na\r\nb\r\n";
        let (result, text) = edit_text(original, "a\nb", "x\ny");

        assert_eq!(result.status, ToolStatus::Failed);
        assert_eq!(
            result.error.as_deref(),
            Some("edit old text matched multiple locations")
        );
        assert_eq!(text, original);
    }

    #[test]
    fn an_lf_file_is_edited_as_before() {
        let (result, text) = edit_text("a\nb\nc\n", "a\nb", "x\ny");

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(text, "x\ny\nc\n");
    }

    #[test]
    fn a_file_without_crlf_majority_is_edited_byte_exactly() {
        for (original, old, new, expected) in [
            ("a\rb\rc", "a\rb", "x\ry", "x\ry\rc"),
            ("one line", "one", "another", "another line"),
            ("a\r\nb\nc", "b\nc", "y\nz", "a\r\ny\nz"),
        ] {
            let (result, text) = edit_text(original, old, new);

            assert_eq!(result.status, ToolStatus::Completed);
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn successful_edit_via_raw_arguments() {
        let dir = temp_dir("raw-args");
        let file = dir.join("test.txt");
        fs::write(&file, "hello world\n").unwrap();

        let raw = r#"{"path":"test.txt","old_text":"hello","new_text":"hi"}"#;
        let req = make_request(None, Some(raw));
        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(fs::read_to_string(&file).unwrap(), "hi world\n");
    }

    #[test]
    fn successful_edit_via_dsl_target() {
        let dir = temp_dir("dsl");
        let file = dir.join("note.txt");
        fs::write(&file, "foo bar baz\n").unwrap();

        let req = make_request(Some("note.txt :: foo => qux"), None);
        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(fs::read_to_string(&file).unwrap(), "qux bar baz\n");
    }

    #[test]
    fn fails_when_old_text_not_found() {
        let dir = temp_dir("not-found");
        let file = dir.join("test.txt");
        fs::write(&file, "hello world\n").unwrap();

        let raw = r#"{"path":"test.txt","old_text":"missing","new_text":"x"}"#;
        let req = make_request(None, Some(raw));
        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Failed);
        assert!(result.error.as_deref().unwrap().contains("not found"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello world\n");
    }

    #[test]
    fn fails_when_old_text_matches_multiple() {
        let dir = temp_dir("multi-match");
        let file = dir.join("test.txt");
        fs::write(&file, "aaa\naaa\n").unwrap();

        let raw = r#"{"path":"test.txt","old_text":"aaa","new_text":"bbb"}"#;
        let req = make_request(None, Some(raw));
        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Failed);
        assert!(result.error.as_deref().unwrap().contains("multiple"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "aaa\naaa\n");
    }

    #[test]
    fn fails_when_old_text_is_empty() {
        let dir = temp_dir("empty-old");
        let file = dir.join("test.txt");
        fs::write(&file, "content\n").unwrap();

        let raw = r#"{"path":"test.txt","old_text":"","new_text":"x"}"#;
        let req = make_request(None, Some(raw));
        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Failed);
        assert!(result.error.as_deref().unwrap().contains("empty"));
    }

    #[test]
    fn fails_when_file_does_not_exist() {
        let dir = temp_dir("no-file");

        let raw = r#"{"path":"nonexistent.txt","old_text":"x","new_text":"y"}"#;
        let req = make_request(None, Some(raw));
        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Failed);
        assert!(result.error.as_deref().unwrap().contains("failed to read"));
    }

    #[test]
    fn fails_with_invalid_json_arguments() {
        let dir = temp_dir("bad-json");

        let req = make_request(None, Some("not json"));
        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Failed);
        assert!(
            result
                .error
                .as_deref()
                .unwrap()
                .contains("invalid edit arguments")
        );
    }

    #[test]
    fn raw_arguments_takes_precedence_over_target() {
        let dir = temp_dir("precedence");
        let file = dir.join("a.txt");
        fs::write(&file, "old content\n").unwrap();

        let raw = r#"{"path":"a.txt","old_text":"old","new_text":"new"}"#;
        let req = ToolRequest {
            id: "test".to_string(),
            name: ToolName::Edit,
            action: ActionKind::Write,
            target: Some("a.txt :: something => else".to_string()),
            raw_arguments: Some(raw.to_string()),
        };
        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Completed);
        assert_eq!(fs::read_to_string(&file).unwrap(), "new content\n");
    }

    #[test]
    fn oversized_file_is_rejected_before_exact_match_scan() {
        const EXPECTED_EDIT_LIMIT_BYTES: u64 = 16 * 1024 * 1024;

        let dir = temp_dir("oversized");
        let file = dir.join("large.txt");
        let handle = fs::File::create(&file).expect("create sparse fixture");
        handle
            .set_len(EXPECTED_EDIT_LIMIT_BYTES + 1)
            .expect("size sparse fixture");
        let raw = r#"{"path":"large.txt","old_text":"missing","new_text":"replacement"}"#;
        let req = make_request(None, Some(raw));

        let result = execute(&req, &dir);

        assert_eq!(result.status, ToolStatus::Failed);
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("too large")),
            "unexpected error: {:?}",
            result.error
        );
        assert_eq!(
            fs::metadata(file)
                .expect("oversized fixture metadata")
                .len(),
            EXPECTED_EDIT_LIMIT_BYTES + 1
        );
    }

    #[test]
    fn preview_shows_the_diff_an_edit_would_make_without_writing() {
        let dir = temp_dir("dry-run");
        let file = dir.join("pages.py");
        fs::write(&file, "return total // per_page\n").expect("write fixture");
        let raw = r#"{"path":"pages.py","old_text":"total // per_page","new_text":"-(-total // per_page)"}"#;
        let req = make_request(None, Some(raw));

        let preview = preview(&req, &dir).expect("a valid edit has a preview");

        let FileChangePreview::UnifiedDiff { text, .. } = preview else {
            panic!("a small edit renders a unified diff");
        };
        assert!(text.contains("-return total // per_page"));
        assert!(text.contains("+return -(-total // per_page)"));
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "return total // per_page\n",
            "a preview must not change the file"
        );
    }

    #[test]
    fn preview_of_an_edit_that_cannot_apply_is_none() {
        let dir = temp_dir("dry-run-miss");
        fs::write(dir.join("pages.py"), "a\n").expect("write fixture");
        let raw = r#"{"path":"pages.py","old_text":"missing","new_text":"b"}"#;

        assert!(preview(&make_request(None, Some(raw)), &dir).is_none());
    }

    #[test]
    fn successful_edit_emits_committed_file_change_preview() {
        let dir = temp_dir("preview");
        let file = dir.join("preview.txt");
        fs::write(&file, "old\nsame\n").expect("write preview fixture");
        let raw = r#"{"path":"preview.txt","old_text":"old","new_text":"new"}"#;
        let req = make_request(None, Some(raw));

        let result = execute(&req, &dir);

        let preview = result.file_change_preview.expect("successful edit preview");
        let FileChangePreview::UnifiedDiff { text, truncated } = preview.as_ref() else {
            panic!("small edit should render a unified diff");
        };
        assert!(!*truncated);
        assert!(text.contains("-old"));
        assert!(text.contains("+new"));
    }

    /// Links inside the workspace: an edit never follows one out of it, nor
    /// one put in place of the file or a folder above it after the check.
    #[cfg(unix)]
    mod links {
        use super::*;
        use std::os::unix::fs::symlink;

        fn edit_request(path: &str, old: &str, new: &str) -> ToolRequest {
            let raw = serde_json::json!({ "path": path, "old_text": old, "new_text": new });
            make_request(None, Some(&raw.to_string()))
        }

        fn refused_as_a_link(result: &ToolResult, path: &str) -> bool {
            result.status == ToolStatus::Failed
                && result.error.as_deref()
                    == Some(format!("path escapes workspace via symlink: {path}").as_str())
        }

        /// A workspace `ws` and a folder `outside` next to it, for links such
        /// as `../outside/victim.txt`.
        fn workspace_and_outside() -> (tempfile::TempDir, PathBuf, PathBuf) {
            let fixture = tempfile::tempdir().unwrap();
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
        fn an_edit_through_a_relative_link_outside_is_refused() {
            let (_fixture, workspace, outside) = workspace_and_outside();
            fs::write(outside.join("victim.txt"), "foo outside\n").unwrap();
            symlink("../outside/victim.txt", workspace.join("link.txt")).unwrap();

            let result = execute(&edit_request("link.txt", "foo", "qux"), &workspace);

            assert!(refused_as_a_link(&result, "link.txt"), "{result:?}");
            assert_eq!(
                fs::read_to_string(outside.join("victim.txt")).unwrap(),
                "foo outside\n"
            );
        }

        #[test]
        fn an_edit_through_a_link_outside_or_a_dangling_link_is_refused() {
            let (_fixture, workspace, outside) = workspace_and_outside();
            fs::write(outside.join("victim.txt"), "foo outside\n").unwrap();
            symlink(outside.join("victim.txt"), workspace.join("link.txt")).unwrap();
            symlink(outside.join("missing.txt"), workspace.join("dangling.txt")).unwrap();

            for path in ["link.txt", "dangling.txt"] {
                let result = execute(&edit_request(path, "foo", "qux"), &workspace);

                assert!(refused_as_a_link(&result, path), "{result:?}");
            }
            assert_eq!(names(&outside), ["victim.txt"]);
            assert_eq!(
                fs::read_to_string(outside.join("victim.txt")).unwrap(),
                "foo outside\n"
            );
        }

        #[test]
        fn a_parent_folder_swapped_for_a_link_after_planning_is_not_followed() {
            let (_fixture, workspace, outside) = workspace_and_outside();
            fs::create_dir(workspace.join("dir")).unwrap();
            fs::write(workspace.join("dir/note.txt"), "foo inside\n").unwrap();
            fs::write(outside.join("note.txt"), "foo outside\n").unwrap();
            let plan = plan_edit(
                &edit_request("dir/note.txt", "foo", "qux"),
                &workspace,
                None,
                &ProtectedMetadata::default(),
            )
            .expect("an ordinary edit plans");
            fs::rename(workspace.join("dir"), workspace.join("moved")).unwrap();
            symlink("../outside", workspace.join("dir")).unwrap();

            let written = write_planned_edit(&plan, &|| false);

            assert_eq!(
                written.err().as_deref(),
                Some("path escapes workspace via symlink: dir/note.txt"),
                "the edit followed a folder link swapped in after planning"
            );
            assert_eq!(
                fs::read_to_string(outside.join("note.txt")).unwrap(),
                "foo outside\n"
            );
            assert_eq!(names(&outside), ["note.txt"]);
            assert_eq!(
                fs::read_to_string(workspace.join("moved/note.txt")).unwrap(),
                "foo inside\n"
            );
            assert!(is_link(&workspace.join("dir")));
        }

        #[test]
        fn an_edit_does_not_follow_a_link_swapped_in_after_planning() {
            let dir = temp_dir("swap");
            let outside = temp_dir("swap-outside");
            let victim = outside.join("victim.txt");
            fs::write(&victim, "foo outside\n").unwrap();
            let target = dir.join("note.txt");
            fs::write(&target, "foo bar\n").unwrap();
            let plan = plan_edit(
                &make_request(Some("note.txt :: foo => qux"), None),
                &dir,
                None,
                &ProtectedMetadata::default(),
            )
            .expect("an ordinary edit plans");
            fs::remove_file(&target).unwrap();
            symlink(&victim, &target).unwrap();

            let written = write_planned_edit(&plan, &|| false);

            assert_eq!(
                written.err().as_deref(),
                Some("path escapes workspace via symlink: note.txt"),
                "the edit followed a link swapped in after planning"
            );
            assert_eq!(fs::read_to_string(&victim).unwrap(), "foo outside\n");
            assert!(is_link(&target), "the link was replaced");
        }

        #[test]
        fn an_edit_through_a_link_inside_the_workspace_still_works() {
            let dir = temp_dir("inside-link");
            let real = dir.join("real.txt");
            fs::write(&real, "foo bar\n").unwrap();
            symlink(&real, dir.join("alias.txt")).unwrap();

            let result = execute(&make_request(Some("alias.txt :: foo => qux"), None), &dir);

            assert_eq!(result.status, ToolStatus::Completed, "{result:?}");
            assert_eq!(fs::read_to_string(&real).unwrap(), "qux bar\n");
            assert!(
                is_link(&dir.join("alias.txt")),
                "the link itself was replaced"
            );
        }

        #[test]
        fn a_fifo_at_the_target_is_refused_without_waiting_for_a_writer() {
            let dir = tempfile::tempdir().unwrap();
            let fifo = dir.path().join("pipe");
            let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            let (sender, receiver) = std::sync::mpsc::channel();
            let cwd = dir.path().to_path_buf();
            std::thread::spawn(move || {
                let _ = sender.send(execute(&edit_request("pipe", "foo", "qux"), &cwd));
            });

            let Ok(result) = receiver.recv_timeout(std::time::Duration::from_secs(10)) else {
                // Open the writing end so the stuck read returns.
                let _writer = fs::OpenOptions::new().write(true).open(&fifo);
                panic!("edit waited for a writer of a FIFO");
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
        fn absolute_paths_in_either_spelling_of_a_linked_workspace_are_edited() {
            let fixture = tempfile::tempdir().unwrap();
            let real = fixture.path().join("real");
            fs::create_dir(&real).unwrap();
            fs::write(real.join("given.txt"), "foo\n").unwrap();
            fs::write(real.join("resolved.txt"), "foo\n").unwrap();
            let linked = fixture.path().join("linked");
            symlink("real", &linked).unwrap();
            let resolved = real.canonicalize().unwrap();

            for path in [linked.join("given.txt"), resolved.join("resolved.txt")] {
                let result = execute(&edit_request(path.to_str().unwrap(), "foo", "qux"), &linked);

                assert_eq!(result.status, ToolStatus::Completed, "{result:?}");
            }
            assert_eq!(fs::read_to_string(real.join("given.txt")).unwrap(), "qux\n");
            assert_eq!(
                fs::read_to_string(real.join("resolved.txt")).unwrap(),
                "qux\n"
            );
        }
    }

    /// A junction, the folder link any Windows user can make, put in place
    /// of a folder after the check: the edit does not follow it.
    #[cfg(windows)]
    #[test]
    fn a_parent_folder_swapped_for_a_junction_after_planning_is_not_followed() {
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("ws");
        let outside = fixture.path().join("outside");
        fs::create_dir_all(workspace.join("dir")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(workspace.join("dir/note.txt"), "foo inside\n").unwrap();
        fs::write(outside.join("note.txt"), "foo outside\n").unwrap();
        let raw = serde_json::json!({"path": "dir/note.txt", "old_text": "foo", "new_text": "qux"});
        let plan = plan_edit(
            &make_request(None, Some(&raw.to_string())),
            &workspace,
            None,
            &ProtectedMetadata::default(),
        )
        .expect("an ordinary edit plans");
        fs::rename(workspace.join("dir"), workspace.join("moved")).unwrap();
        crate::junction(&workspace.join("dir"), &outside);

        let written = write_planned_edit(&plan, &|| false);

        assert!(
            written.is_err(),
            "the edit followed a junction swapped in after planning"
        );
        assert_eq!(
            fs::read_to_string(outside.join("note.txt")).unwrap(),
            "foo outside\n"
        );
    }
}
