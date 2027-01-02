use std::path::{Path, PathBuf};

use super::SurfaceCommand;
use crate::command_surface::{
    CommandSurface, ConfirmAction, ConfirmRequest, SurfaceData, SurfaceItem, SurfaceKind,
    SurfaceOutcome, SurfaceView, open_surface,
};
use crate::console::review::EditorCommand;
use crate::types::{AppState, EditorOrigin};
use chrono::{Datelike, Local};
use orca_runtime::surface::{MemoryImportFailure, MemoryPage, RuntimeSurfaceHostHandle};
use ratatui::text::Line;

pub(crate) struct MemorySurface {
    cwd: PathBuf,
    enabled: bool,
    pub(crate) directory: Option<PathBuf>,
    rows: Vec<SurfaceItem>,
    failures: Vec<MemoryImportFailure>,
    text: String,
}

/// Row ids of notes skipped as secrets. Entry names never contain '/'.
const SKIPPED_ROW: &str = "skipped/";

fn row(name: &str, title: String, group: Option<&str>) -> SurfaceItem {
    SurfaceItem {
        id: name.into(),
        title,
        group: group.map(str::to_owned),
        marker: None,
        meta: Vec::new(),
    }
}

/// How the page names an old notes file: a project's file by the project's
/// directory, or by the start of its id when the directory is not known; any
/// other file by its path. The home directory shows as `~`.
fn notes_file(failure: &MemoryImportFailure) -> String {
    match (&failure.project_dir, &failure.project_id) {
        (Some(dir), _) => format!("memory.md of {}", crate::workspace_status::display_cwd(dir)),
        (None, Some(id)) => {
            let id: String = id
                .chars()
                .take(8)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            format!("memory.md of project {id}")
        }
        (None, None) => crate::workspace_status::display_cwd(&failure.source),
    }
}

fn rows(page: &MemoryPage) -> Vec<SurfaceItem> {
    let mut rows = Vec::new();
    if !page.enabled {
        rows.push(row(
            "",
            "Agent memory is off (agent_memory = false); conversations do not see these entries."
                .into(),
            None,
        ));
    }
    for (index, failure) in page.failures.iter().enumerate() {
        let file = notes_file(failure);
        let reason = &failure.reason;
        let title = if failure.item {
            format!("Skipped a note in {file}: {reason}")
        } else {
            format!("Not imported: {file} ({reason})")
        };
        let id = if failure.item && failure.removable.is_some() {
            format!("{SKIPPED_ROW}{index}")
        } else {
            String::new()
        };
        rows.push(row(&id, title, None));
    }
    let first_entry = rows.len();
    let year = Local::now().year();
    for (group, entries) in [
        ("This project", &page.this_project),
        ("General", &page.general),
        ("Other projects", &page.other_projects),
    ] {
        for entry in entries {
            let updated = entry.updated.with_timezone(&Local);
            let date = updated.format(if updated.year() == year {
                "%b %-d"
            } else {
                "%b %-d, %Y"
            });
            rows.push(row(
                &entry.name,
                format!(
                    "{} · {} · {} · {date} · {}",
                    entry.name, entry.kind, entry.author, entry.description
                ),
                Some(group),
            ));
        }
    }
    for (name, reason) in &page.broken {
        rows.push(row(name, format!("{name} · malformed: {reason}"), None));
    }
    if first_entry == rows.len() {
        rows.push(row(
            "",
            "No memories yet. The agent writes them as it works, or use /remember.".into(),
            None,
        ));
    }
    rows
}

impl MemorySurface {
    fn refresh(&mut self) -> Result<MemoryPage, String> {
        let page = RuntimeSurfaceHostHandle::list_memory(&self.cwd, self.enabled)?;
        self.rows = rows(&page);
        self.failures = page.failures.clone();
        self.directory = Some(page.entries_dir.clone());
        Ok(page)
    }
    /// The name of the entry on the selected row.
    fn selected(&self, index: usize) -> Option<&str> {
        self.rows
            .get(index)
            .map(|row| row.id.as_str())
            .filter(|name| !name.is_empty() && !name.starts_with(SKIPPED_ROW))
    }
    /// The note skipped as a secret on the selected row.
    fn selected_skipped(&self, index: usize) -> Option<&MemoryImportFailure> {
        let id = self.rows.get(index)?.id.strip_prefix(SKIPPED_ROW)?;
        self.failures.get(id.parse::<usize>().ok()?)
    }
}

pub(crate) fn open(state: &mut AppState, cwd: &Path, enabled: bool) {
    let mut data = MemorySurface {
        cwd: cwd.into(),
        enabled,
        directory: None,
        rows: Vec::new(),
        failures: Vec::new(),
        text: String::new(),
    };
    let notice = data.refresh().err();
    let selected = data
        .rows
        .iter()
        .position(|row| !row.id.is_empty())
        .unwrap_or(0);
    open_surface(state, SurfaceKind::Memory, 0, "", SurfaceData::Memory(data));
    let surface = state.command_surface.as_mut().unwrap();
    surface.selected = selected;
    surface.notice = notice;
}

pub(super) fn view(surface: &CommandSurface, data: &MemorySurface) -> SurfaceView {
    let mut hints = Vec::new();
    if data.selected(surface.selected).is_some() {
        if !surface.detail_open {
            hints.push("Enter to open".into());
        }
        hints.extend(["o to open in editor".into(), "Ctrl+D to delete".into()]);
    } else if data.selected_skipped(surface.selected).is_some() {
        hints.push("Ctrl+D to remove it from the old file".into());
    }
    hints.push("Esc to close".into());
    let detail = if surface.detail_open {
        data.text
            .lines()
            .map(|line| Line::from(line.to_owned()))
            .collect()
    } else {
        Vec::new()
    };
    SurfaceView {
        title: SurfaceKind::Memory.title().into(),
        title_note: None,
        form_error: None,
        tabs: Vec::new(),
        search_placeholder: String::new(),
        items: data.rows.clone(),
        empty_text: String::new(),
        detail,
        hints,
    }
}

pub(super) fn on_command(
    state: &mut AppState,
    surface: &mut CommandSurface,
    command: SurfaceCommand,
) -> SurfaceOutcome {
    let SurfaceData::Memory(data) = &mut surface.data else {
        return SurfaceOutcome::Stay;
    };
    if let Some(failure) = data.selected_skipped(surface.selected) {
        // Enter and o leave a skipped note alone; only Ctrl+D acts on it.
        return match (command, &failure.removable) {
            (SurfaceCommand::Shortcut('d'), Some(note)) => {
                SurfaceOutcome::Confirm(ConfirmRequest {
                    title: "Remove this note from its old file?".into(),
                    body: vec![
                        crate::workspace_status::display_cwd_escaped(&failure.source),
                        "The rest of the file stays as it is.".into(),
                    ],
                    confirm_label: "Remove".into(),
                    action: ConfirmAction::RemoveSkippedMemoryNote {
                        source: failure.source.clone(),
                        note: note.clone(),
                        file: notes_file(failure),
                    },
                })
            }
            _ => SurfaceOutcome::Stay,
        };
    }
    let Some(name) = data.selected(surface.selected).map(str::to_owned) else {
        return SurfaceOutcome::Stay;
    };
    match command {
        SurfaceCommand::Primary => match RuntimeSurfaceHostHandle::read_memory(&name) {
            Ok(text) => {
                data.text = text;
                surface.detail_open = true;
                surface.detail_scroll = 0;
                surface.notice = None;
                SurfaceOutcome::Stay
            }
            Err(error) => SurfaceOutcome::Notice(error),
        },
        SurfaceCommand::Shortcut('d') => SurfaceOutcome::Confirm(ConfirmRequest {
            title: format!("Delete memory {name}?"),
            body: Vec::new(),
            confirm_label: "Delete".into(),
            action: ConfirmAction::DeleteMemory(name),
        }),
        SurfaceCommand::Edit => {
            let path = data
                .directory
                .as_ref()
                .expect("listed entry has a directory")
                .join(format!("{name}.md"));
            if path.symlink_metadata().is_ok_and(|meta| !meta.is_file()) {
                return SurfaceOutcome::Notice(format!(
                    "{name} is malformed (not a regular file); the person can fix or delete it in /memory."
                ));
            }
            match EditorCommand::for_file(&data.cwd, path, None, "Set $EDITOR to edit memory.") {
                Ok(command) => {
                    state.review_editor = Some((command, EditorOrigin::Memory(name)));
                    SurfaceOutcome::Stay
                }
                Err(error) => SurfaceOutcome::Notice(error),
            }
        }
        _ => SurfaceOutcome::Stay,
    }
}

pub(crate) fn delete_confirmed(state: &mut AppState, name: &str) {
    let Some(surface) = &mut state.command_surface else {
        return;
    };
    let SurfaceData::Memory(data) = &mut surface.data else {
        return;
    };
    let deleted = RuntimeSurfaceHostHandle::delete_memory(name);
    surface.notice = deleted.and(data.refresh()).err();
    surface.detail_open = false;
    surface.detail_scroll = 0;
    surface.selected = surface.selected.min(data.rows.len().saturating_sub(1));
    state.surface_geometry = None;
}

/// Removes a skipped note from its old file, which the page names `file`.
pub(crate) fn remove_confirmed(state: &mut AppState, source: &Path, note: &str, file: &str) {
    let Some(surface) = &mut state.command_surface else {
        return;
    };
    let SurfaceData::Memory(data) = &mut surface.data else {
        return;
    };
    surface.notice = match RuntimeSurfaceHostHandle::remove_skipped_memory_note(source, note, file)
    {
        Ok(notice) => data.refresh().err().or(notice),
        Err(error) => Some(error),
    };
    surface.detail_open = false;
    surface.detail_scroll = 0;
    surface.selected = surface.selected.min(data.rows.len().saturating_sub(1));
    state.surface_geometry = None;
}

pub(crate) fn editor_finished(state: &mut AppState, name: &str, result: Result<(), String>) {
    let Some(surface) = &mut state.command_surface else {
        return;
    };
    let SurfaceData::Memory(data) = &mut surface.data else {
        return;
    };
    let page = data.refresh();
    let selected = data.rows.iter().position(|row| row.id == name);
    surface.selected = selected.unwrap_or_default();
    let text = selected.map(|_| RuntimeSurfaceHostHandle::read_memory(name));
    surface.notice = match (result, page, text) {
        (Ok(()), Ok(page), Some(Ok(text))) => {
            data.text = text;
            page.broken
                .into_iter()
                .find(|(id, _)| id == name)
                .map(|(_, reason)| {
                    format!("{name} is malformed ({reason}); the file is kept as you left it.")
                })
        }
        (Err(error), _, _) | (_, Err(error), _) | (_, _, Some(Err(error))) => {
            surface.detail_open = false;
            data.text.clear();
            Some(error)
        }
        (Ok(()), Ok(_), None) => {
            surface.detail_open = false;
            data.text.clear();
            None
        }
    };
    surface.detail_scroll = 0;
    state.surface_geometry = None;
}

#[cfg(test)]
mod tests {
    use crate::test_support::{frame_string, isolate_orca_home, test_run_config, test_state};
    use crate::types::AppState;
    use crate::workspace_status::display_cwd;
    use chrono::{Datelike, Local};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use orca_runtime::surface::MemoryImportFailure;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    fn memory_page(home: &Path, enabled: bool) -> AppState {
        let mut state = test_state();
        let mut config = test_run_config();
        config.cwd = Some(home.to_owned());
        config.agent_memory = enabled;
        let shared = Arc::new(Mutex::new(config.clone()));
        let (tx, _) = crossbeam_channel::unbounded();
        crate::slash_command_actions::handle_slash_command(
            "/memory",
            &mut config,
            &shared,
            &mut state,
            &tx,
        );
        assert!(state.command_surface.is_some(), "/memory opens its surface");
        state
    }

    fn key(state: &mut AppState, code: KeyCode, modifiers: KeyModifiers) {
        let (tx, _) = crossbeam_channel::unbounded();
        let key = KeyEvent::new(code, modifiers);
        if state.confirm.is_some() {
            crate::command_surface_actions::handle_confirm_key(state, key, &tx);
        } else {
            crate::command_surface_actions::handle_command_surface_key(state, key, &tx);
        }
    }

    fn entry(dir: &Path, name: &str, project: Option<String>, year: i32) {
        let project = project.map_or(String::new(), |p| format!("project: {p}\n"));
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(format!("{name}.md")), format!("---\nname: {name}\ndescription: Description for {name}\ntype: feedback\n{project}author: person\ncreated: {year}-12-16T12:00:00+00:00\nupdated: {year}-12-16T12:00:00+00:00\n---\nFull {name} body\n")).unwrap();
    }

    #[test]
    fn memory_page_renders_groups_dates_failures_and_files_in_order() {
        let home = isolate_orca_home();
        fs::create_dir(home.path().join(".git")).unwrap();
        fs::write(home.path().join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let root = home.path().join("memory");
        let dir = root.join("agents").join("default").join("entries");
        let year = Local::now().year();
        entry(
            &dir,
            "here",
            Some(format!(
                "git-root:{}",
                home.path().canonicalize().unwrap().display()
            )),
            year,
        );
        entry(&dir, "all", None, year - 1);
        entry(&dir, "there", Some("path:elsewhere".into()), year);
        fs::write(dir.join("Bad.md"), "raw note").unwrap();
        let old = root.join("projects").join("invalid");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("project.json"), "invalid").unwrap();
        fs::write(old.join("memory.md"), "- note").unwrap();
        fs::write(
            root.join("user.md"),
            format!("- {}\n", ["sk", "fixture"].join("-")),
        )
        .unwrap();
        let mut state = memory_page(home.path(), false);
        let frame = frame_string(&mut state, 200, 60);
        let mut rest = frame.as_str();
        for label in [
            "Agent memory is off (agent_memory = false); conversations do not see these entries."
                .into(),
            // project.json cannot be read, so the project is named by its id.
            "Not imported: memory.md of project invalid (invalid project memory metadata)".into(),
            format!(
                "Skipped a note in {}: This looks like it contains a secret; memory does not keep secrets.",
                display_cwd(&root.join("user.md"))
            ),
            "This project".into(),
            "here · feedback · person · Dec 16 · Description for here".into(),
            "General".into(),
            format!(
                "all · feedback · person · Dec 16, {} · Description for all",
                year - 1
            ),
            "Other projects".into(),
            "there · feedback · person · Dec 16 · Description for there".into(),
            "Bad · malformed: the file name is not a valid memory name".into(),
            format!("Files: {}", display_cwd(&dir)),
        ] {
            rest = rest
                .split_once(&label)
                .unwrap_or_else(|| panic!("missing {label} in {frame}"))
                .1;
        }
    }

    #[test]
    fn memory_page_opens_full_file_returns_and_confirms_delete() {
        let home = isolate_orca_home();
        let dir = home.path().join("memory/agents/default/entries");
        entry(&dir, "sample", None, 2025);
        let mut state = memory_page(home.path(), true);
        let frame = frame_string(&mut state, 150, 45);
        for hint in [
            "Enter to open",
            "o to open in editor",
            "Ctrl+D to delete",
            "Esc to close",
        ] {
            assert!(frame.contains(hint), "{frame}");
        }
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        let frame = frame_string(&mut state, 150, 45);
        for line in fs::read_to_string(dir.join("sample.md")).unwrap().lines() {
            assert!(frame.contains(line), "{line} in {frame}");
        }
        key(&mut state, KeyCode::Esc, KeyModifiers::NONE);
        assert!(frame_string(&mut state, 150, 45).contains("General"));
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(frame_string(&mut state, 150, 45).contains("Delete memory sample?"));
        assert_eq!(state.confirm.as_ref().unwrap().confirm_label, "Delete");
        key(&mut state, KeyCode::Esc, KeyModifiers::NONE);
        assert!(dir.join("sample.md").exists());
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        frame_string(&mut state, 150, 45);
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        let frame = frame_string(&mut state, 150, 45);
        assert!(!dir.join("sample.md").exists());
        assert!(
            frame.contains("No memories yet. The agent writes them as it works, or use /remember."),
            "{frame}"
        );
        assert!(!frame.contains("General"));
    }

    #[test]
    fn memory_page_scrolls_the_full_entry_without_changing_selection() {
        use std::io::Write;
        let home = isolate_orca_home();
        let dir = home.path().join("memory/agents/default/entries");
        entry(&dir, "long", None, 2025);
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(dir.join("long.md"))
            .unwrap();
        for i in 0..100 {
            writeln!(file, "line {i}").unwrap();
        }
        let mut state = memory_page(home.path(), true);
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        frame_string(&mut state, 100, 25);
        crate::command_surface_actions::scroll_command_surface(&mut state, 5);
        assert_eq!(state.command_surface.as_ref().unwrap().detail_scroll, 5);
        key(&mut state, KeyCode::End, KeyModifiers::NONE);
        assert!(frame_string(&mut state, 100, 25).contains("line 99"));
    }

    #[test]
    fn memory_page_closes_stale_detail_when_the_edited_entry_disappears() {
        let home = isolate_orca_home();
        let dir = home.path().join("memory/agents/default/entries");
        entry(&dir, "edited", None, 2025);
        entry(&dir, "remaining", None, 2024);
        let mut state = memory_page(home.path(), true);
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        assert!(frame_string(&mut state, 150, 45).contains("Full edited body"));

        fs::remove_file(dir.join("edited.md")).unwrap();
        super::editor_finished(&mut state, "edited", Ok(()));

        let surface = state.command_surface.as_ref().unwrap();
        let super::SurfaceData::Memory(data) = &surface.data else {
            panic!("expected memory surface");
        };
        assert!(!surface.detail_open);
        assert!(
            data.text.is_empty(),
            "the deleted entry's text is still open"
        );
        assert_eq!(data.selected(surface.selected), Some("remaining"));
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(frame_string(&mut state, 150, 45).contains("Delete memory remaining?"));
    }

    fn skipped_secret_page(
        content: &str,
    ) -> (
        crate::test_support::OrcaHomeGuard,
        std::path::PathBuf,
        AppState,
    ) {
        let home = isolate_orca_home();
        let root = home.path().join("memory");
        entry(&root.join("agents/default/entries"), "sample", None, 2025);
        let user = root.join("user.md");
        fs::write(&user, content).unwrap();
        let state = memory_page(home.path(), true);
        (home, user, state)
    }

    #[test]
    fn skipped_secret_row_removes_the_note_from_the_old_file_after_confirming() {
        let secret = ["sk", "fixture"].join("-");
        let original = format!("- kept\n- {secret}\n");
        let (_home, user, mut state) = skipped_secret_page(&original);
        let skipped = format!(
            "Skipped a note in {}: This looks like it contains a secret; memory does not keep secrets.",
            display_cwd(&user)
        );
        let frame = frame_string(&mut state, 200, 45);
        assert!(frame.contains(&skipped), "{frame}");
        assert!(
            frame.contains("Ctrl+D to remove it from the old file"),
            "{frame}"
        );
        assert!(!frame.contains("Enter to open"), "{frame}");
        assert!(!frame.contains("o to open in editor"), "{frame}");

        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        key(&mut state, KeyCode::Char('o'), KeyModifiers::NONE);
        assert!(!state.command_surface.as_ref().unwrap().detail_open);
        assert!(state.review_editor.is_none());

        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        let frame = frame_string(&mut state, 200, 45);
        assert!(
            frame.contains("Remove this note from its old file?"),
            "{frame}"
        );
        assert!(frame.contains(&display_cwd(&user)), "{frame}");
        assert!(
            frame.contains("The rest of the file stays as it is."),
            "{frame}"
        );
        assert!(!frame.contains(&secret), "{frame}");
        assert_eq!(state.confirm.as_ref().unwrap().confirm_label, "Remove");
        key(&mut state, KeyCode::Esc, KeyModifiers::NONE);
        assert!(state.confirm.is_none());
        assert_eq!(fs::read_to_string(&user).unwrap(), original);

        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        frame_string(&mut state, 200, 45);
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(fs::read_to_string(&user).unwrap(), "- kept\n");
        let frame = frame_string(&mut state, 200, 45);
        assert!(!frame.contains("Skipped a note"), "{frame}");
        assert!(frame.contains("sample · feedback"), "{frame}");
        assert!(frame.contains("kept"), "{frame}");
        let surface = state.command_surface.as_ref().unwrap();
        assert_eq!(surface.notice, None);
    }

    #[test]
    fn removing_a_skipped_note_that_left_the_file_says_so() {
        let secret = ["sk", "fixture"].join("-");
        let (_home, user, mut state) = skipped_secret_page(&format!("- {secret}\n"));
        assert!(frame_string(&mut state, 200, 45).contains("Skipped a note"));
        // The page still lists the note, but the file has changed since.
        fs::write(&user, "- replaced\n").unwrap();
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        frame_string(&mut state, 200, 45);
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(fs::read_to_string(&user).unwrap(), "- replaced\n");
        let frame = frame_string(&mut state, 200, 45);
        assert!(!frame.contains("Skipped a note"), "{frame}");
        assert!(
            frame.contains(&format!(
                "That note is no longer in {}.",
                display_cwd(&user)
            )),
            "{frame}"
        );
    }

    #[test]
    fn removing_a_skipped_note_that_changed_since_it_was_listed_says_so() {
        let secret = ["sk", "fixture"].join("-");
        let (_home, user, mut state) = skipped_secret_page(&format!("- {secret}\n"));
        assert!(frame_string(&mut state, 200, 45).contains("Skipped a note"));
        // The note was edited after the page listed it.
        let edited = format!("- prefix {secret} suffix\n");
        fs::write(&user, &edited).unwrap();
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        frame_string(&mut state, 200, 45);
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(fs::read_to_string(&user).unwrap(), edited);
        let frame = frame_string(&mut state, 200, 45);
        assert!(
            frame.contains(&format!(
                "That note is no longer in {} as listed, so nothing was removed. The page now lists the file's notes as they are.",
                display_cwd(&user)
            )),
            "{frame}"
        );
        // The page lists the note as it is now, and removes it from there.
        assert!(frame.contains("Skipped a note"), "{frame}");
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        frame_string(&mut state, 200, 45);
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(fs::read_to_string(&user).unwrap(), "");
        let frame = frame_string(&mut state, 200, 45);
        assert!(!frame.contains("Skipped a note"), "{frame}");
    }

    #[test]
    fn removing_a_project_note_that_left_the_file_names_the_project() {
        let home = isolate_orca_home();
        let project = home
            .path()
            .join("memory")
            .join("projects")
            .join("0123456789abcdef".repeat(4));
        fs::create_dir_all(&project).unwrap();
        let cwd = dirs::home_dir().unwrap().join("code").join("app");
        fs::write(
            project.join("project.json"),
            serde_json::json!({
                "schema_version": 1,
                "project_identity": "path:/code/app",
                "last_seen_cwd": cwd,
                "updated_at_ms": 0,
            })
            .to_string(),
        )
        .unwrap();
        let notes = project.join("memory.md");
        fs::write(&notes, format!("- {}\n", ["sk", "fixture"].join("-"))).unwrap();
        let mut state = memory_page(home.path(), true);
        let name = format!("memory.md of {}", display_cwd(&cwd));
        let frame = frame_string(&mut state, 200, 45);
        assert!(
            frame.contains(&format!("Skipped a note in {name}: ")),
            "{frame}"
        );
        fs::write(&notes, "- replaced\n").unwrap();
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        frame_string(&mut state, 200, 45);
        key(&mut state, KeyCode::Enter, KeyModifiers::NONE);
        let frame = frame_string(&mut state, 200, 45);
        assert!(
            frame.contains(&format!("That note is no longer in {name}.")),
            "{frame}"
        );
    }

    #[test]
    fn other_import_failures_have_no_remove_key() {
        let home = isolate_orca_home();
        let root = home.path().join("memory");
        let old = root.join("projects").join("invalid");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("project.json"), "invalid").unwrap();
        fs::write(old.join("memory.md"), "- note").unwrap();
        fs::write(
            root.join("user.md"),
            format!("- {}\n", "x".repeat(64 * 1024)),
        )
        .unwrap();
        let mut state = memory_page(home.path(), true);
        let frame = frame_string(&mut state, 200, 45);
        assert!(frame.contains("Not imported:"), "{frame}");
        assert!(
            frame.contains("too large for one entry (over 64 KiB)"),
            "{frame}"
        );
        for row in 0..3 {
            state.command_surface.as_mut().unwrap().selected = row;
            let frame = frame_string(&mut state, 200, 45);
            assert!(!frame.contains("Ctrl+D"), "row {row}: {frame}");
            key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
            assert!(state.confirm.is_none(), "row {row}");
        }
    }

    const SECRET: &str = "This looks like it contains a secret; memory does not keep secrets.";

    /// A note in `source` skipped as a secret.
    fn skipped_secret(source: &Path) -> MemoryImportFailure {
        MemoryImportFailure {
            source: source.to_owned(),
            reason: SECRET.into(),
            item: true,
            removable: Some("0".repeat(64)),
            project_id: None,
            project_dir: None,
        }
    }

    /// The same note in a project's notes file, for a project whose
    /// directory is `dir`, if known.
    fn skipped_project_secret(dir: Option<&Path>) -> MemoryImportFailure {
        MemoryImportFailure {
            project_id: Some("0123456789abcdef".repeat(4)),
            project_dir: dir.map(Path::to_owned),
            ..skipped_secret(&project_notes_under_home())
        }
    }

    /// A page listing one note skipped as a secret in `source`, built without
    /// reading the memory store.
    fn page_with_skipped_secret(source: &Path) -> AppState {
        page_with(vec![skipped_secret(source)], None)
    }

    /// A page listing `failures`, with its files in `directory`, built
    /// without reading the memory store.
    fn page_with(failures: Vec<MemoryImportFailure>, directory: Option<PathBuf>) -> AppState {
        let page = orca_runtime::surface::MemoryPage {
            enabled: true,
            entries_dir: PathBuf::new(),
            this_project: Vec::new(),
            general: Vec::new(),
            other_projects: Vec::new(),
            broken: Vec::new(),
            failures,
        };
        let data = super::MemorySurface {
            cwd: PathBuf::new(),
            enabled: true,
            directory,
            rows: super::rows(&page),
            failures: page.failures,
            text: String::new(),
        };
        let mut state = test_state();
        crate::command_surface::open_surface(
            &mut state,
            crate::command_surface::SurfaceKind::Memory,
            0,
            "",
            crate::command_surface::SurfaceData::Memory(data),
        );
        state
    }

    /// Where a project's old notes live: `~/.risso/memory/projects/<id>/memory.md`.
    fn project_notes_under_home() -> std::path::PathBuf {
        dirs::home_dir()
            .expect("a home directory")
            .join(".risso")
            .join("memory")
            .join("projects")
            .join("0123456789abcdef".repeat(4))
            .join("memory.md")
    }

    #[test]
    fn skipped_rows_show_a_path_under_home_with_a_tilde() {
        let source = dirs::home_dir()
            .expect("a home directory")
            .join(".risso")
            .join("memory")
            .join("user.md");
        let shown = display_cwd(&source);
        assert!(shown.starts_with('~'), "{shown}");
        let mut state = page_with_skipped_secret(&source);
        let frame = frame_string(&mut state, 240, 20);
        assert!(
            frame.contains(&format!("Skipped a note in {shown}: {SECRET}")),
            "{frame}"
        );
    }

    #[test]
    fn a_project_notes_row_names_its_project_and_fits_130_columns() {
        let dir = dirs::home_dir()
            .expect("a home directory")
            .join("code")
            .join("app");
        let shown = display_cwd(&dir);
        assert!(shown.starts_with('~'), "{shown}");
        let skipped = skipped_project_secret(Some(&dir));
        let failed = MemoryImportFailure {
            reason: "invalid project memory metadata".into(),
            item: false,
            removable: None,
            ..skipped.clone()
        };
        let mut state = page_with(vec![skipped, failed], None);
        let frame = frame_string(&mut state, 130, 20);
        for row in [
            format!("Skipped a note in memory.md of {shown}: {SECRET}"),
            format!("Not imported: memory.md of {shown} (invalid project memory metadata)"),
        ] {
            assert!(
                frame.lines().any(|line| line.contains(&row)),
                "{row} in {frame}"
            );
        }
    }

    #[test]
    fn a_project_notes_row_names_the_project_by_its_id_when_its_directory_is_unknown() {
        let skipped = skipped_project_secret(None);
        let failed = MemoryImportFailure {
            reason: "invalid project memory metadata".into(),
            item: false,
            removable: None,
            ..skipped.clone()
        };
        let mut state = page_with(vec![skipped, failed], None);
        let frame = frame_string(&mut state, 130, 20);
        for row in [
            format!("Skipped a note in memory.md of project 01234567: {SECRET}"),
            "Not imported: memory.md of project 01234567 (invalid project memory metadata)".into(),
        ] {
            assert!(
                frame.lines().any(|line| line.contains(&row)),
                "{row} in {frame}"
            );
        }
    }

    #[test]
    fn the_files_line_shows_the_home_directory_as_a_tilde() {
        let dir = dirs::home_dir()
            .expect("a home directory")
            .join(".risso")
            .join("memory")
            .join("agents")
            .join("default")
            .join("entries");
        let shown = display_cwd(&dir);
        assert!(shown.starts_with('~'), "{shown}");
        let mut state = page_with(Vec::new(), Some(dir));
        let frame = frame_string(&mut state, 80, 24);
        assert!(frame.contains(&format!("Files: {shown}")), "{frame}");
    }

    #[test]
    fn the_remove_dialog_keeps_the_old_file_name_visible_at_80_columns() {
        let source = project_notes_under_home();
        // The row names the project; the dialog still shows the whole path.
        let dir = dirs::home_dir().unwrap().join("code").join("app");
        let mut state = page_with(vec![skipped_project_secret(Some(&dir))], None);
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        let frame = frame_string(&mut state, 80, 24);
        assert!(
            frame.contains("Remove this note from its old file?"),
            "{frame}"
        );
        // An 80-column terminal leaves 68 columns inside the dialog. The path
        // is longer, so it wraps, and every part of it is drawn.
        let rows = crate::display_text::wrap_path_to_display_width(&display_cwd(&source), 68);
        assert!(rows.len() > 1, "{rows:?}");
        assert!(rows.last().unwrap().ends_with("memory.md"), "{rows:?}");
        for row in &rows {
            assert!(frame.contains(row.as_str()), "{row} in {frame}");
        }
        assert!(
            frame.contains("The rest of the file stays as it is."),
            "{frame}"
        );
        assert!(frame.contains("Remove"), "{frame}");
    }

    #[test]
    fn the_remove_dialog_keeps_every_space_of_the_path_at_a_narrow_width() {
        let source = dirs::home_dir()
            .expect("a home directory")
            .join("my  project")
            .join("memory.md");
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            display_cwd(&source),
            format!("~{sep}my  project{sep}memory.md")
        );
        let mut state = page_with_skipped_secret(&source);
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        // A 24-column terminal leaves 16 columns inside the dialog.
        let frame = frame_string(&mut state, 24, 24);
        let first_row = format!("~{sep}my  project{sep}me");
        for row in [first_row.as_str(), "mory.md"] {
            assert!(
                frame.lines().any(|line| line.contains(row)),
                "{row} in {frame}"
            );
        }
        // Removing still acts on the path itself.
        let Some(crate::command_surface::ConfirmAction::RemoveSkippedMemoryNote {
            source: removed,
            ..
        }) = state.confirm.as_ref().map(|confirm| &confirm.action)
        else {
            panic!("the remove dialog is open");
        };
        assert_eq!(removed, &source);
    }

    #[test]
    fn the_remove_dialog_shows_a_control_character_in_the_path_as_an_escape() {
        // No file is made: the page is built without the store.
        let home = dirs::home_dir().expect("a home directory");
        let source = home.join("my\tproject").join("memory.md");
        let mut state = page_with_skipped_secret(&source);
        key(&mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
        let frame = frame_string(&mut state, 200, 24);
        let sep = std::path::MAIN_SEPARATOR;
        assert!(
            frame.contains(&format!("~{sep}my\\tproject{sep}memory.md")),
            "{frame}"
        );
        let confirm = state.confirm.as_ref().expect("the remove dialog is open");
        assert!(
            confirm.body.iter().all(|line| !line.contains("my project")),
            "{:?}",
            confirm.body
        );
        // Removing still acts on the path itself.
        let crate::command_surface::ConfirmAction::RemoveSkippedMemoryNote {
            source: removed, ..
        } = &confirm.action
        else {
            panic!("the remove dialog is open");
        };
        assert_eq!(removed, &source);
    }

    #[test]
    fn memory_page_missing_editor_shows_the_memory_notice() {
        let home = isolate_orca_home();
        entry(
            &home.path().join("memory/agents/default/entries"),
            "sample",
            None,
            2025,
        );
        let mut state = memory_page(home.path(), true);
        let previous = ["VISUAL", "EDITOR"].map(|name| (name, std::env::var_os(name)));
        // isolate_orca_home holds the TUI process environment lock.
        for (name, _) in &previous {
            unsafe { std::env::set_var(name, " ") };
        }
        key(&mut state, KeyCode::Char('o'), KeyModifiers::NONE);
        for (name, value) in previous {
            unsafe {
                if let Some(value) = value {
                    std::env::set_var(name, value)
                } else {
                    std::env::remove_var(name)
                }
            }
        }
        assert!(frame_string(&mut state, 150, 45).contains("Set $EDITOR to edit memory."));
    }
}
