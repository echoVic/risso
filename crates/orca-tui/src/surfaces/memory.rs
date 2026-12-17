use std::path::{Path, PathBuf};

use super::SurfaceCommand;
use crate::command_surface::{
    CommandSurface, ConfirmAction, ConfirmRequest, SurfaceData, SurfaceItem, SurfaceKind,
    SurfaceOutcome, SurfaceView, open_surface,
};
use crate::console::review::EditorCommand;
use crate::types::{AppState, EditorOrigin};
use chrono::{Datelike, Local};
use orca_runtime::surface::{MemoryPage, RuntimeSurfaceHostHandle};
use ratatui::text::Line;

pub(crate) struct MemorySurface {
    cwd: PathBuf,
    enabled: bool,
    pub(crate) directory: Option<PathBuf>,
    rows: Vec<SurfaceItem>,
    text: String,
}

fn row(name: &str, title: String, group: Option<&str>) -> SurfaceItem {
    SurfaceItem {
        id: name.into(),
        title,
        group: group.map(str::to_owned),
        marker: None,
        meta: Vec::new(),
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
    for failure in &page.failures {
        let path = failure.source.display();
        let reason = &failure.reason;
        let title = if failure.item {
            format!("Skipped a note in {path}: {reason}")
        } else {
            format!("Not imported: {path} ({reason})")
        };
        rows.push(row("", title, None));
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
        self.directory = Some(page.entries_dir.clone());
        Ok(page)
    }
    fn selected(&self, index: usize) -> Option<&str> {
        self.rows
            .get(index)
            .map(|row| row.id.as_str())
            .filter(|name| !name.is_empty())
    }
}

pub(crate) fn open(state: &mut AppState, cwd: &Path, enabled: bool) {
    let mut data = MemorySurface {
        cwd: cwd.into(),
        enabled,
        directory: None,
        rows: Vec::new(),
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
    use chrono::{Datelike, Local};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::fs;
    use std::path::Path;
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
            format!(
                "Not imported: {} (invalid project memory metadata)",
                old.join("memory.md").display()
            ),
            format!(
                "Skipped a note in {}: This looks like it contains a secret; memory does not keep secrets.",
                root.join("user.md").display()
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
            format!("Files: {}", dir.display()),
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
