use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Local;
use ratatui::text::Line;

use super::SurfaceCommand;
use crate::branches::{
    FolderBranches, LocalBranch, create_and_switch_branch, read_branches, switch_branch,
};
use crate::chrome::MetaField;
use crate::command_surface::{
    CommandSurface, ConfirmAction, ConfirmRequest, FormField, FormFieldKind, ItemMarker,
    SurfaceData, SurfaceForm, SurfaceItem, SurfaceKind, SurfaceOutcome, SurfaceView, open_surface,
};
use crate::display_text::path_for_display;
use crate::git_gate::GitGate;
use crate::protocol::{TuiEvent, UserAction};
use crate::surface_actions::TuiHostActions;
use crate::types::AppState;
use crate::workspace_status::GitIdentity;
use crate::worktrees::{
    OrcaWorktree, ProjectHead, ProjectWorktrees, Removal, conversation_folder, create_worktree,
    new_worktree_name, orca_worktree_of, read_worktrees, remove_worktree,
};

pub(super) const SHORTCUTS: &[(char, &str)] = &[('d', "remove")];

const ATTACHED_MESSAGE: &str =
    "Only the Risso that owns this conversation can change where it works.";
const UNRECORDED_WORKTREE_MESSAGE: &str = "This worktree's .git no longer leads to the repository's record of it, so Risso starts no conversation there. Repair it with `git worktree repair`, or remove it with Ctrl+D.";
const RUNNING_MESSAGE: &str =
    "The current conversation is still running. Finish or stop it to start one elsewhere.";
const RUNNING_BRANCH_MESSAGE: &str =
    "The current conversation is still running. Finish or stop it to switch branches.";
const BUSY_WRITE_MESSAGE: &str = "Finish the active git action before switching branches.";
const REMOVE_CURRENT_MESSAGE: &str = "This conversation works here. Start one elsewhere first.";
const IGNORED_FILES_DETAIL: &str = "Ignored files such as .env are not copied.";
const WORKTREE_LIMIT_REMINDER: usize = 10;

const LOCAL_ID: &str = "__local__";
const NEW_WORKTREE_ID: &str = "__new_worktree__";
const NEW_BRANCH_ID: &str = "__new_branch__";

#[derive(Default)]
pub(crate) struct WorkLocationState {
    read_locations_token: Option<u64>,
    locations_loaded: bool,
    project: Option<ProjectWorktrees>,
    root_trusted: bool,
    locations_error: Option<String>,
    creating_worktree_token: Option<u64>,
    removing_worktree_token: Option<(u64, String, String)>,
    read_branches_token: Option<u64>,
    branches_loaded: bool,
    branches: Option<FolderBranches>,
    branches_error: Option<String>,
    switching_branch_token: Option<(u64, bool)>,
    form_error: Option<String>,
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn next_token() -> u64 {
    NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn open(state: &mut AppState) {
    open_at(state, 0);
}

pub(crate) fn open_branches(state: &mut AppState) {
    open_at(state, 1);
}

fn open_at(state: &mut AppState, tab: usize) {
    open_surface(
        state,
        SurfaceKind::WorkLocation,
        tab.min(1),
        "",
        SurfaceData::WorkLocation(WorkLocationState {
            root_trusted: true,
            ..Default::default()
        }),
    );
    if state.attached_session {
        if let Some(surface) = state.command_surface.as_mut() {
            surface.notice = Some(ATTACHED_MESSAGE.into());
        }
        return;
    }
    ensure_tab_loaded(state);
}

pub(crate) fn ensure_tab_loaded(state: &mut AppState) {
    if state.attached_session {
        return;
    }
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    if surface.kind != SurfaceKind::WorkLocation {
        return;
    }
    let tab = surface.tab;
    surface.form = None;
    if let SurfaceData::WorkLocation(data) = &mut surface.data {
        data.form_error = None;
        surface.notice = if tab == 0 {
            data.locations_error.clone().or_else(|| {
                data.project
                    .as_ref()
                    .filter(|_| !data.root_trusted)
                    .map(|project| untrusted_notice(&project.root))
            })
        } else {
            data.branches_error.clone()
        };
    }
    if tab == 0 {
        start_locations_read_if_needed(state);
    } else {
        start_branches_read_if_needed(state);
    }
}

fn start_locations_read_if_needed(state: &mut AppState) {
    let Some(events) = state.console_event_tx.clone() else {
        return;
    };
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    if data.locations_loaded || data.read_locations_token.is_some() {
        return;
    }
    let token = next_token();
    data.read_locations_token = Some(token);
    let project_path = PathBuf::from(&state.project_path);
    let gate = GitGate::for_state(state);
    let _ = std::thread::Builder::new()
        .name("orca-tui-worktree-read".into())
        .spawn(move || {
            let mut root_trusted = true;
            let result = gate.check(&project_path).and_then(|()| {
                read_worktrees(&project_path)
                    .inspect(|project| {
                        root_trusted = TuiHostActions::folder_is_trusted(&project.root);
                    })
                    .map_err(|error| error.to_string())
            });
            let _ = events.send(TuiEvent::WorktreesLoaded {
                token,
                result,
                root_trusted,
            });
        });
}

fn start_branches_read_if_needed(state: &mut AppState) {
    let Some(events) = state.console_event_tx.clone() else {
        return;
    };
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    if data.branches_loaded || data.read_branches_token.is_some() {
        return;
    }
    let token = next_token();
    data.read_branches_token = Some(token);
    let folder = PathBuf::from(&state.workspace_path);
    let gate = GitGate::for_state(state);
    let _ = std::thread::Builder::new()
        .name("orca-tui-branch-read".into())
        .spawn(move || {
            let result = gate
                .check(&folder)
                .and_then(|()| read_branches(&folder).map_err(|error| error.to_string()));
            let _ = events.send(TuiEvent::BranchesLoaded { token, result });
        });
}

fn spawn_create_into(
    events: &Option<crossbeam_channel::Sender<TuiEvent>>,
    gate: GitGate,
    surface: &mut CommandSurface,
    root: PathBuf,
    taken: Vec<String>,
) {
    let Some(events) = events.clone() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    let token = next_token();
    data.creating_worktree_token = Some(token);
    surface.notice = None;
    let _ = std::thread::Builder::new()
        .name("orca-tui-worktree-create".into())
        .spawn(move || {
            let name = new_worktree_name(Local::now(), &taken);
            let result = gate
                .check(&root)
                .and_then(|()| create_worktree(&root, &name).map_err(|error| error.to_string()));
            let _ = events.send(TuiEvent::WorktreeCreated { token, result });
        });
}

fn spawn_remove_into(
    events: &Option<crossbeam_channel::Sender<TuiEvent>>,
    gate: GitGate,
    surface: &mut CommandSurface,
    root: PathBuf,
    name: String,
    branch: String,
    force: bool,
) {
    let Some(events) = events.clone() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    let token = next_token();
    data.removing_worktree_token = Some((token, name.clone(), branch));
    surface.notice = None;
    let _ = std::thread::Builder::new()
        .name("orca-tui-worktree-remove".into())
        .spawn(move || {
            let result = gate.check(&root).and_then(|()| {
                remove_worktree(&root, &name, force).map_err(|error| error.to_string())
            });
            let _ = events.send(TuiEvent::WorktreeRemoved {
                token,
                name,
                result,
            });
        });
}

fn spawn_branch_into(
    events: &Option<crossbeam_channel::Sender<TuiEvent>>,
    gate: GitGate,
    surface: &mut CommandSurface,
    folder: PathBuf,
    branch: String,
    create: bool,
) {
    let Some(events) = events.clone() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    let token = next_token();
    data.switching_branch_token = Some((token, create));
    data.form_error = None;
    if !create {
        surface.notice = None;
    }
    let _ = std::thread::Builder::new()
        .name("orca-tui-branch-switch".into())
        .spawn(move || {
            let result = gate.check(&folder).and_then(|()| {
                if create {
                    create_and_switch_branch(&folder, &branch)
                } else {
                    switch_branch(&folder, &branch)
                }
                .map_err(|error| error.to_string())
            });
            let _ = events.send(TuiEvent::BranchSwitched {
                token,
                folder,
                result,
            });
        });
}

pub(crate) fn remove_confirmed(state: &mut AppState, name: &str) {
    if state.attached_session {
        return;
    }
    let events = state.console_event_tx.clone();
    let Some(SurfaceData::WorkLocation(data)) =
        state.command_surface.as_ref().map(|surface| &surface.data)
    else {
        return;
    };
    let Some(project) = &data.project else {
        return;
    };
    let root = project.root.clone();
    let branch = project
        .worktrees
        .iter()
        .find(|wt| wt.name == name)
        .and_then(|wt| wt.branch.clone())
        .unwrap_or_else(|| format!("risso/{name}"));
    let gate = GitGate::for_state(state);
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    spawn_remove_into(&events, gate, surface, root, name.to_owned(), branch, true);
}

pub(crate) fn apply_worktrees_loaded(
    state: &mut AppState,
    token: u64,
    result: Result<ProjectWorktrees, String>,
    root_trusted: bool,
) {
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    if data.read_locations_token != Some(token) {
        return;
    }
    data.read_locations_token = None;
    data.locations_loaded = true;
    match result {
        Ok(mut project) => {
            // Newest worktrees first (wt-<MMDD>-<hex> / wt-* descending) so freshly made ones appear right under New worktree.
            project.worktrees.sort_by(|a, b| b.name.cmp(&a.name));
            data.locations_error = None;
            data.root_trusted = root_trusted;
            if !root_trusted && surface.tab == 0 && surface.notice.is_none() {
                surface.notice = Some(untrusted_notice(&project.root));
            }
            data.project = Some(project);
        }
        Err(error) => {
            data.project = None;
            data.root_trusted = true;
            data.locations_error = Some(error.clone());
            if surface.tab == 0 {
                surface.notice = Some(error);
            }
        }
    }
    state.surface_geometry = None;
}

pub(crate) fn apply_worktree_created(
    state: &mut AppState,
    token: u64,
    result: Result<OrcaWorktree, String>,
) {
    let can_switch = !state.attached_session && state.main_can_take_action();
    let attached = state.attached_session;
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    if data.creating_worktree_token != Some(token) {
        return;
    }
    data.creating_worktree_token = None;
    match result {
        Ok(worktree) => {
            let prefix = data
                .project
                .as_ref()
                .map(|project| project.prefix.as_path())
                .unwrap_or_else(|| Path::new(""));
            let cwd = conversation_folder(&worktree.path, prefix);
            let recorded = data.project.as_ref().is_none_or(|project| {
                crate::worktrees::worktree_git_file_is_recorded(&project.root, &worktree.path)
            });
            if can_switch && recorded {
                crate::console::terminal::close(state);
                let action = UserAction::NewSessionIn { cwd };
                state.enter_running_for_command(&action);
                state.command_surface = None;
                state.surface_geometry = None;
                let _ = state.event_tx.send(action);
                return;
            }
            let message = if !recorded {
                UNRECORDED_WORKTREE_MESSAGE
            } else if attached {
                ATTACHED_MESSAGE
            } else {
                RUNNING_MESSAGE
            };
            if let Some(project) = &mut data.project {
                project.taken.push(worktree.name.clone());
                project.worktrees.insert(0, worktree);
            }
            surface.notice = Some(message.into());
        }
        Err(error) => {
            surface.notice = Some(error);
        }
    }
    state.surface_geometry = None;
}

fn remove_confirm_request(
    name: String,
    branch: &str,
    changed: usize,
    commits: usize,
) -> ConfirmRequest {
    let changed_word = if changed == 1 {
        "1 changed file in this worktree is deleted.".into()
    } else {
        format!("{changed} changed files in this worktree are deleted.")
    };
    let mut body = vec![changed_word];
    if commits > 0 {
        body.push(format!(
            "Branch {branch} keeps its {}.",
            commit_count_label(commits)
        ));
    }
    ConfirmRequest {
        title: format!("Remove {name}"),
        body,
        confirm_label: "Remove".into(),
        action: ConfirmAction::RemoveWorktree { name },
    }
}

pub(crate) fn apply_worktree_removed(
    state: &mut AppState,
    token: u64,
    name: &str,
    result: Result<Removal, String>,
) {
    let Some(mut surface) = state.command_surface.take() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        state.command_surface = Some(surface);
        return;
    };
    let Some((pending_token, _, branch)) = data.removing_worktree_token.as_ref() else {
        state.command_surface = Some(surface);
        return;
    };
    if *pending_token != token {
        state.command_surface = Some(surface);
        return;
    }
    let branch = branch.clone();
    data.removing_worktree_token = None;
    match result {
        Ok(Removal::Removed {
            kept_branch_commits,
        }) => {
            if let Some(project) = &mut data.project {
                project.worktrees.retain(|wt| wt.name != name);
                if kept_branch_commits.is_none() {
                    project.taken.retain(|entry| entry != name);
                }
            }
            let item_count = location_rows(state, &surface.query, data).len();
            if item_count > 0 && surface.selected >= item_count {
                surface.selected = item_count - 1;
            }
            surface.notice = Some(match kept_branch_commits {
                Some(commits) => format!(
                    "Removed {name}. Kept branch {branch} ({}).",
                    commit_count_label(commits)
                ),
                None => format!("Removed {name}."),
            });
        }
        Ok(Removal::NeedsConfirmation { changed, commits }) => {
            if let Some(project) = &mut data.project
                && let Some(wt) = project.worktrees.iter_mut().find(|wt| wt.name == name)
            {
                wt.changed = changed;
                wt.commits = commits;
            }
            state.confirm = Some(remove_confirm_request(
                name.to_owned(),
                &branch,
                changed,
                commits,
            ));
            state.confirm_visible = false;
            state.confirm_body_scroll = 0;
        }
        Err(error) => {
            surface.notice = Some(error);
        }
    }
    state.command_surface = Some(surface);
    state.surface_geometry = None;
}

pub(crate) fn apply_branches_loaded(
    state: &mut AppState,
    token: u64,
    result: Result<FolderBranches, String>,
) {
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    if data.read_branches_token != Some(token) {
        return;
    }
    data.read_branches_token = None;
    data.branches_loaded = true;
    match result {
        Ok(branches) => {
            data.branches_error = None;
            data.branches = Some(branches);
        }
        Err(error) => {
            data.branches = None;
            data.branches_error = Some(error.clone());
            if surface.tab == 1 {
                surface.notice = Some(error);
            }
        }
    }
    state.surface_geometry = None;
}

pub(crate) fn apply_branch_switched(
    state: &mut AppState,
    token: u64,
    folder: &Path,
    result: Result<GitIdentity, String>,
) {
    if let Ok(git) = &result
        && same_folder(Path::new(&state.workspace_path), folder)
    {
        state.workspace_git = Some(git.clone());
        crate::console::review::workspace_changed(state);
    }
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    let SurfaceData::WorkLocation(data) = &mut surface.data else {
        return;
    };
    let Some((pending_token, from_form)) = data.switching_branch_token else {
        return;
    };
    if pending_token != token {
        return;
    }
    data.switching_branch_token = None;
    match result {
        Ok(_) => {
            state.command_surface = None;
            state.surface_geometry = None;
        }
        Err(error) => {
            if from_form && surface.form.is_some() {
                data.form_error = Some(error);
            } else {
                data.form_error = None;
                surface.form = None;
                surface.notice = Some(error);
            }
            state.surface_geometry = None;
        }
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

fn untrusted_notice(root: &Path) -> String {
    format!(
        "{} isn't trusted, so its worktrees aren't either. Run /trust add in a worktree conversation to trust it.",
        path_for_display(root)
    )
}

fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn head_label(head: &ProjectHead) -> String {
    match &head.git {
        GitIdentity::Branch(branch) => branch.clone(),
        GitIdentity::Detached(_) => short_sha(&head.commit).to_owned(),
    }
}

fn changed_files_label(count: usize) -> String {
    if count == 1 {
        "1 changed".into()
    } else {
        format!("{count} changed")
    }
}

fn commit_count_label(count: usize) -> String {
    if count == 1 {
        "1 commit".into()
    } else {
        format!("{count} commits")
    }
}

fn local_is_current(state: &AppState) -> bool {
    same_folder(
        Path::new(&state.workspace_path),
        Path::new(&state.project_path),
    )
}

fn worktree_is_current(state: &AppState, project: &ProjectWorktrees, wt: &OrcaWorktree) -> bool {
    let workspace = Path::new(&state.workspace_path);
    let target = conversation_folder(&wt.path, &project.prefix);
    same_folder(workspace, &target) || same_folder(workspace, &wt.path)
}

fn matches_query(query: &str, title: &str, meta: &[MetaField]) -> bool {
    if query.is_empty() {
        return true;
    }
    let needle = query.to_lowercase();
    title.to_lowercase().contains(&needle)
        || meta
            .iter()
            .any(|field| field.text.to_lowercase().contains(&needle))
}

#[derive(Clone)]
enum RowKind {
    Local,
    NewWorktree,
    Worktree(OrcaWorktree),
    NewBranch,
    Branch(LocalBranch),
}

struct Row {
    kind: RowKind,
    item: SurfaceItem,
    detail: Vec<Line<'static>>,
}

fn location_rows(state: &AppState, query: &str, data: &WorkLocationState) -> Vec<Row> {
    let mut rows = Vec::new();
    let project_display = path_for_display(Path::new(&state.project_path));
    let mut local_meta = vec![MetaField {
        text: project_display.clone(),
        priority: 5,
    }];
    if let Some(project) = &data.project {
        local_meta.push(MetaField {
            text: head_label(&project.head),
            priority: 4,
        });
    } else if orca_worktree_of(Path::new(&state.workspace_path)).is_none()
        && let Some(git) = &state.workspace_git
    {
        let label = match git {
            GitIdentity::Branch(branch) => branch.clone(),
            GitIdentity::Detached(sha) => short_sha(sha).to_owned(),
        };
        local_meta.push(MetaField {
            text: label,
            priority: 4,
        });
    }
    let local_current = local_is_current(state);
    if local_current {
        local_meta.push(MetaField {
            text: "current".into(),
            priority: 9,
        });
    }
    let mut local_detail = vec![Line::from(format!("Folder  {project_display}"))];
    if let Some(project) = &data.project {
        local_detail.push(Line::from(match &project.head.git {
            GitIdentity::Branch(branch) => format!("Branch  {branch}"),
            GitIdentity::Detached(_) => format!("Commit  {}", short_sha(&project.head.commit)),
        }));
    } else if let Some(error) = &data.locations_error {
        local_detail.push(Line::from(error.clone()));
    }
    if local_current {
        local_detail.push(Line::from("Current conversation folder"));
    }
    if matches_query(query, "Local", &local_meta) {
        rows.push(Row {
            kind: RowKind::Local,
            item: SurfaceItem {
                id: LOCAL_ID.into(),
                title: "Local".into(),
                meta: local_meta,
                marker: None,
                group: None,
            },
            detail: local_detail,
        });
    }

    let Some(project) = &data.project else {
        return rows;
    };

    let new_title = if data.creating_worktree_token.is_some() {
        "Creating worktree…"
    } else {
        "New worktree"
    };
    let head_desc = match &project.head.git {
        GitIdentity::Branch(branch) => {
            format!("from {branch} at {}", short_sha(&project.head.commit))
        }
        GitIdentity::Detached(_) => format!("from {}", short_sha(&project.head.commit)),
    };
    let mut new_meta = vec![MetaField {
        text: head_desc.clone(),
        priority: 5,
    }];
    if project.local_changes {
        new_meta.push(MetaField {
            text: "uncommitted changes stay in Local".into(),
            priority: 2,
        });
    }
    let new_detail = vec![
        Line::from(format!(
            "Folder  {}/wt-…",
            path_for_display(
                &orca_core::project_dirs::project_state_dir(&project.root).join("worktrees")
            )
        )),
        Line::from(format!("Base  {head_desc}")),
        Line::from(IGNORED_FILES_DETAIL),
    ];
    if matches_query(query, new_title, &new_meta) {
        rows.push(Row {
            kind: RowKind::NewWorktree,
            item: SurfaceItem {
                id: NEW_WORKTREE_ID.into(),
                title: new_title.into(),
                meta: new_meta,
                marker: None,
                group: None,
            },
            detail: new_detail,
        });
    }

    for wt in &project.worktrees {
        let mut meta = Vec::new();
        let branch_label = wt.branch.as_deref().unwrap_or("detached HEAD");
        meta.push(MetaField {
            text: branch_label.to_owned(),
            priority: 5,
        });
        if wt.missing {
            meta.push(MetaField {
                text: "missing".into(),
                priority: 8,
            });
        } else {
            if wt.changed > 0 {
                meta.push(MetaField {
                    text: changed_files_label(wt.changed),
                    priority: 4,
                });
            }
            if wt.commits > 0 {
                meta.push(MetaField {
                    text: commit_count_label(wt.commits),
                    priority: 3,
                });
            }
        }
        let current = worktree_is_current(state, project, wt);
        if current {
            meta.push(MetaField {
                text: "current".into(),
                priority: 9,
            });
        }
        let mut detail = vec![
            Line::from(format!("Folder  {}", path_for_display(&wt.path))),
            Line::from(format!("Branch  {branch_label}")),
        ];
        if wt.missing {
            detail.push(Line::from("Folder missing on disk · Ctrl+D to prune"));
        } else {
            if wt.changed > 0 {
                detail.push(Line::from(format!(
                    "Changes  {}",
                    changed_files_label(wt.changed)
                )));
            }
            if wt.commits > 0 {
                detail.push(Line::from(format!("Commits ahead  {}", wt.commits)));
            }
        }
        detail.push(Line::from(IGNORED_FILES_DETAIL));
        let marker = if wt.missing || wt.changed > 0 {
            Some(ItemMarker::Warning)
        } else {
            None
        };
        if matches_query(query, &wt.name, &meta) {
            rows.push(Row {
                kind: RowKind::Worktree(wt.clone()),
                item: SurfaceItem {
                    id: format!("wt:{}", wt.name),
                    title: wt.name.clone(),
                    meta,
                    marker,
                    group: None,
                },
                detail,
            });
        }
    }
    rows
}

fn branch_rows(state: &AppState, query: &str, data: &WorkLocationState) -> Vec<Row> {
    let mut rows = Vec::new();
    let Some(fb) = &data.branches else {
        return rows;
    };
    let head_desc = match &fb.head.git {
        GitIdentity::Branch(branch) => format!("from {branch} at {}", short_sha(&fb.head.commit)),
        GitIdentity::Detached(_) => format!("from {}", short_sha(&fb.head.commit)),
    };
    let new_meta = vec![MetaField {
        text: head_desc.clone(),
        priority: 5,
    }];
    let mut new_detail = vec![
        Line::from(format!("Folder  {}", path_for_display(&fb.folder))),
        Line::from(format!("Base  {head_desc}")),
    ];
    if fb.local_changes {
        new_detail.push(Line::from(
            "Uncommitted changes follow clean git switch rules.",
        ));
    }
    if matches_query(query, "New branch", &new_meta) {
        rows.push(Row {
            kind: RowKind::NewBranch,
            item: SurfaceItem {
                id: NEW_BRANCH_ID.into(),
                title: "New branch".into(),
                meta: new_meta,
                marker: None,
                group: None,
            },
            detail: new_detail,
        });
    }
    let current_workspace = Path::new(&state.workspace_path);
    for branch in &fb.branches {
        let mut meta = vec![MetaField {
            text: short_sha(&branch.commit).to_owned(),
            priority: 5,
        }];
        if !branch.subject.is_empty() {
            meta.push(MetaField {
                text: branch.subject.clone(),
                priority: 3,
            });
        }
        let occupied = branch
            .worktree_path
            .as_deref()
            .filter(|path| !same_folder(path, current_workspace));
        if let Some(wt_path) = occupied {
            let wt_name = orca_worktree_of(wt_path)
                .map(|place| place.name)
                .or_else(|| {
                    wt_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| path_for_display(wt_path));
            meta.push(MetaField {
                text: format!("in worktree {wt_name}"),
                priority: 4,
            });
        }
        if branch.current {
            meta.push(MetaField {
                text: "current".into(),
                priority: 9,
            });
        }
        let mut detail = vec![
            Line::from(format!("Branch  {}", branch.name)),
            Line::from(format!("Commit  {}", short_sha(&branch.commit))),
        ];
        if !branch.subject.is_empty() {
            detail.push(Line::from(branch.subject.clone()));
        }
        if let Some(upstream) = &branch.upstream {
            detail.push(Line::from(format!("Upstream  {upstream}")));
        }
        if let Some(wt_path) = occupied {
            detail.push(Line::from(format!(
                "Checked out at  {}",
                path_for_display(wt_path)
            )));
        }
        if matches_query(query, &branch.name, &meta) {
            rows.push(Row {
                kind: RowKind::Branch(branch.clone()),
                item: SurfaceItem {
                    id: format!("br:{}", branch.name),
                    title: branch.name.clone(),
                    meta,
                    marker: None,
                    group: None,
                },
                detail,
            });
        }
    }
    rows
}

fn active_rows(state: &AppState, tab: usize, query: &str, data: &WorkLocationState) -> Vec<Row> {
    if tab == 0 {
        location_rows(state, query, data)
    } else {
        branch_rows(state, query, data)
    }
}

pub(super) fn view(
    state: &AppState,
    surface: &CommandSurface,
    data: &WorkLocationState,
) -> SurfaceView {
    let rows = active_rows(state, surface.tab, &surface.query, data);
    let selected = rows.get(surface.selected);
    let detail = selected.map_or_else(Vec::new, |row| row.detail.clone());
    let items: Vec<SurfaceItem> = rows.into_iter().map(|row| row.item).collect();
    let title_note = if surface.tab == 0 {
        data.project
            .as_ref()
            .filter(|project| project.worktrees.len() >= WORKTREE_LIMIT_REMINDER)
            .map(|project| {
                format!(
                    "{} worktrees · remove the ones you're done with",
                    project.worktrees.len()
                )
            })
    } else {
        None
    };

    let mut hints = Vec::new();
    if !state.attached_session {
        if surface.form.is_some() {
            hints.push("Enter to create".into());
        } else if let Some(item) = items.get(surface.selected) {
            if surface.tab == 0 {
                if item.id.starts_with("wt:") {
                    hints.push("Enter to switch".into());
                    hints.push("Ctrl+D to remove".into());
                } else {
                    hints.push("Enter to switch".into());
                }
            } else if item.id == NEW_BRANCH_ID {
                hints.push("Enter to create".into());
            } else if let Some(branch_name) = item.id.strip_prefix("br:")
                && let Some(branch) = data
                    .branches
                    .as_ref()
                    .and_then(|fb| fb.branches.iter().find(|b| b.name == branch_name))
            {
                let occupied = branch
                    .worktree_path
                    .as_deref()
                    .is_some_and(|path| !same_folder(path, Path::new(&state.workspace_path)));
                if !branch.current && !occupied {
                    hints.push("Enter to switch".into());
                }
            }
        }
    }
    if surface.form.is_none() {
        hints.push("Tab to switch tabs".into());
    }

    let empty_text = if surface.tab == 1 {
        if data.read_branches_token.is_some() {
            "Loading branches…"
        } else if let Some(error) = &data.branches_error {
            error.as_str()
        } else {
            "No matching branches."
        }
    } else if data.read_locations_token.is_some() {
        "Loading worktrees…"
    } else {
        "No matching locations."
    };

    let search_placeholder = if surface.form.is_some() {
        String::new()
    } else if surface.tab == 1 {
        "Search branches".into()
    } else {
        "Search locations".into()
    };

    SurfaceView {
        title: surface.kind.title().into(),
        title_note,
        form_error: data.form_error.clone(),
        tabs: vec!["Locations".into(), "Branches".into()],
        search_placeholder,
        items,
        empty_text: empty_text.into(),
        detail,
        hints,
    }
}

fn any_write_pending(state: &AppState, data: &WorkLocationState) -> bool {
    state.review_write.is_some()
        || data.creating_worktree_token.is_some()
        || data.removing_worktree_token.is_some()
        || data.switching_branch_token.is_some()
}

fn handle_location_primary(
    state: &mut AppState,
    surface: &mut CommandSurface,
    kind: RowKind,
) -> SurfaceOutcome {
    if !state.main_can_take_action() {
        return SurfaceOutcome::Notice(RUNNING_MESSAGE.into());
    }
    let SurfaceData::WorkLocation(data) = &surface.data else {
        return SurfaceOutcome::Stay;
    };
    if any_write_pending(state, data) {
        return SurfaceOutcome::Stay;
    }
    match kind {
        RowKind::Local => {
            crate::console::terminal::close(state);
            let action = UserAction::NewSessionIn {
                cwd: PathBuf::from(&state.project_path),
            };
            state.enter_running_for_command(&action);
            SurfaceOutcome::CloseAndDispatch(action)
        }
        RowKind::NewWorktree => {
            let Some(project) = &data.project else {
                return SurfaceOutcome::Stay;
            };
            let root = project.root.clone();
            let taken = project.taken.clone();
            let gate = GitGate::for_state(state);
            spawn_create_into(&state.console_event_tx, gate, surface, root, taken);
            SurfaceOutcome::Stay
        }
        RowKind::Worktree(wt) => {
            if wt.missing {
                return SurfaceOutcome::Notice(format!(
                    "This worktree is missing on disk: {}. Press Ctrl+D to prune it.",
                    path_for_display(&wt.path)
                ));
            }
            if let Some(project) = &data.project
                && !crate::worktrees::worktree_git_file_is_recorded(&project.root, &wt.path)
            {
                return SurfaceOutcome::Notice(UNRECORDED_WORKTREE_MESSAGE.into());
            }
            let prefix = data
                .project
                .as_ref()
                .map(|project| project.prefix.as_path())
                .unwrap_or_else(|| Path::new(""));
            let cwd = conversation_folder(&wt.path, prefix);
            crate::console::terminal::close(state);
            let action = UserAction::NewSessionIn { cwd };
            state.enter_running_for_command(&action);
            SurfaceOutcome::CloseAndDispatch(action)
        }
        RowKind::NewBranch | RowKind::Branch(_) => SurfaceOutcome::Stay,
    }
}

fn handle_worktree_remove(
    state: &mut AppState,
    surface: &mut CommandSurface,
    wt: OrcaWorktree,
) -> SurfaceOutcome {
    let SurfaceData::WorkLocation(data) = &surface.data else {
        return SurfaceOutcome::Stay;
    };
    let Some(project) = &data.project else {
        return SurfaceOutcome::Stay;
    };
    if any_write_pending(state, data) {
        return SurfaceOutcome::Stay;
    }
    if worktree_is_current(state, project, &wt) {
        return SurfaceOutcome::Notice(REMOVE_CURRENT_MESSAGE.into());
    }
    if !wt.missing && wt.changed > 0 {
        let branch = wt.branch.unwrap_or_else(|| format!("risso/{}", wt.name));
        return SurfaceOutcome::Confirm(remove_confirm_request(
            wt.name, &branch, wt.changed, wt.commits,
        ));
    }
    let root = project.root.clone();
    let name = wt.name.clone();
    let branch = wt.branch.unwrap_or_else(|| format!("risso/{name}"));
    let gate = GitGate::for_state(state);
    spawn_remove_into(
        &state.console_event_tx,
        gate,
        surface,
        root,
        name,
        branch,
        false,
    );
    SurfaceOutcome::Stay
}

fn check_branch_write_ready(
    state: &AppState,
    data: &WorkLocationState,
) -> Result<(), &'static str> {
    if state.attached_session {
        return Err(ATTACHED_MESSAGE);
    }
    if !state.main_can_take_action() {
        return Err(RUNNING_BRANCH_MESSAGE);
    }
    if any_write_pending(state, data) {
        return Err(BUSY_WRITE_MESSAGE);
    }
    Ok(())
}

fn start_branch_worker(
    state: &AppState,
    surface: &mut CommandSurface,
    folder: PathBuf,
    branch: String,
    create: bool,
) -> SurfaceOutcome {
    let gate = GitGate::for_state(state);
    spawn_branch_into(
        &state.console_event_tx,
        gate,
        surface,
        folder,
        branch,
        create,
    );
    SurfaceOutcome::Stay
}

fn handle_branch_form_submit(state: &mut AppState, surface: &mut CommandSurface) -> SurfaceOutcome {
    let ready = {
        let SurfaceData::WorkLocation(data) = &surface.data else {
            return SurfaceOutcome::Stay;
        };
        check_branch_write_ready(state, data)
    };
    if let Err(message) = ready {
        surface.form = None;
        if let SurfaceData::WorkLocation(data) = &mut surface.data {
            data.form_error = None;
        }
        return SurfaceOutcome::Notice(message.into());
    }
    let name = surface
        .form
        .as_ref()
        .and_then(|form| form.fields.first())
        .and_then(|field| match &field.kind {
            FormFieldKind::Text { value, .. } => Some(value.trim().to_owned()),
            _ => None,
        })
        .unwrap_or_default();
    if name.is_empty() {
        if let SurfaceData::WorkLocation(data) = &mut surface.data {
            data.form_error = Some("Enter a branch name.".into());
        }
        return SurfaceOutcome::Stay;
    }
    let folder = PathBuf::from(&state.workspace_path);
    start_branch_worker(state, surface, folder, name, true)
}

pub(super) fn on_command(
    state: &mut AppState,
    surface: &mut CommandSurface,
    command: SurfaceCommand,
) -> SurfaceOutcome {
    if state.attached_session {
        return SurfaceOutcome::Notice(ATTACHED_MESSAGE.into());
    }
    if matches!(command, SurfaceCommand::SubmitForm) {
        return handle_branch_form_submit(state, surface);
    }
    let rows = {
        let SurfaceData::WorkLocation(data) = &surface.data else {
            return SurfaceOutcome::Stay;
        };
        active_rows(state, surface.tab, &surface.query, data)
    };
    let Some(row) = rows.get(surface.selected) else {
        return SurfaceOutcome::Stay;
    };
    let kind = row.kind.clone();
    match (surface.tab, command) {
        (0, SurfaceCommand::Primary) => handle_location_primary(state, surface, kind),
        (0, SurfaceCommand::Shortcut('d')) => {
            if let RowKind::Worktree(wt) = kind {
                handle_worktree_remove(state, surface, wt)
            } else {
                SurfaceOutcome::Stay
            }
        }
        (1, SurfaceCommand::Primary) => {
            let ready = {
                let SurfaceData::WorkLocation(data) = &surface.data else {
                    return SurfaceOutcome::Stay;
                };
                check_branch_write_ready(state, data)
            };
            if let Err(message) = ready {
                return SurfaceOutcome::Notice(message.into());
            }
            match kind {
                RowKind::NewBranch => {
                    if let SurfaceData::WorkLocation(data) = &mut surface.data {
                        data.form_error = None;
                    }
                    surface.form = Some(SurfaceForm {
                        title: "New branch".into(),
                        fields: vec![FormField {
                            label: "Name".into(),
                            kind: FormFieldKind::Text {
                                value: String::new(),
                                placeholder: "branch name".into(),
                                masked: false,
                            },
                        }],
                        focus: 0,
                    });
                    SurfaceOutcome::Stay
                }
                RowKind::Branch(branch) => {
                    if branch.current {
                        return SurfaceOutcome::Notice(format!(
                            "Already on branch {}.",
                            branch.name
                        ));
                    }
                    if let Some(wt_path) = branch
                        .worktree_path
                        .as_deref()
                        .filter(|path| !same_folder(path, Path::new(&state.workspace_path)))
                    {
                        let wt_label = orca_worktree_of(wt_path)
                            .map(|place| format!("worktree {}", place.name))
                            .unwrap_or_else(|| path_for_display(wt_path));
                        return SurfaceOutcome::Notice(format!(
                            "Branch {} is checked out in {wt_label}.",
                            branch.name
                        ));
                    }
                    let folder = PathBuf::from(&state.workspace_path);
                    start_branch_worker(state, surface, folder, branch.name, false)
                }
                RowKind::Local | RowKind::NewWorktree | RowKind::Worktree(_) => {
                    SurfaceOutcome::Stay
                }
            }
        }
        _ => SurfaceOutcome::Stay,
    }
}

#[cfg(test)]
pub(crate) fn set_fixture_worktrees(
    state: &mut AppState,
    project: ProjectWorktrees,
    root_trusted: bool,
) {
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    if let SurfaceData::WorkLocation(data) = &mut surface.data {
        data.project = Some(project);
        data.locations_loaded = true;
        data.root_trusted = root_trusted;
        data.read_locations_token = None;
    }
}

#[cfg(test)]
pub(crate) fn set_fixture_branches(state: &mut AppState, branches: FolderBranches) {
    let Some(surface) = state.command_surface.as_mut() else {
        return;
    };
    if let SurfaceData::WorkLocation(data) = &mut surface.data {
        data.branches = Some(branches);
        data.branches_loaded = true;
        data.read_branches_token = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_surface::{ConfirmAction, SurfaceKind};
    use crate::command_surface_actions::{handle_command_surface_key, handle_confirm_key};
    use crate::git_command::test_repo::{commit, init, repo_git};
    use crate::protocol::{TuiEvent, UserAction};
    use crate::test_support::isolate_orca_home;
    use crate::types::AppStatus;
    use crossbeam_channel as mpsc;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::fs;
    use std::time::Duration;

    fn wait_for_event(
        events: &mpsc::Receiver<TuiEvent>,
        mut pred: impl FnMut(&TuiEvent) -> bool,
    ) -> TuiEvent {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let event = events
                .recv_timeout(left)
                .expect("timely work_location event");
            if pred(&event) {
                return event;
            }
        }
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn open_in_repo(
        repo: &Path,
    ) -> (
        AppState,
        mpsc::Receiver<UserAction>,
        mpsc::Receiver<TuiEvent>,
        crate::test_support::OrcaHomeGuard,
    ) {
        let home = isolate_orca_home();
        let (action_tx, action_rx) = mpsc::unbounded();
        let (event_tx, event_rx) = mpsc::unbounded();
        let mut state = AppState::new(
            action_tx,
            "test-session".into(),
            "mock".into(),
            repo.display().to_string(),
        );
        state.console_event_tx = Some(event_tx);
        state.project_path = repo.display().to_string();
        state.workspace_path = repo.display().to_string();
        state.cwd = crate::workspace_status::display_cwd(repo);
        (state, action_rx, event_rx, home)
    }

    fn drain_worktrees_loaded(state: &mut AppState, event_rx: &mpsc::Receiver<TuiEvent>) {
        let event = wait_for_event(event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreesLoaded { .. })
        });
        state.update(event);
    }

    fn drain_branches_loaded(state: &mut AppState, event_rx: &mpsc::Receiver<TuiEvent>) {
        let event = wait_for_event(event_rx, |ev| matches!(ev, TuiEvent::BranchesLoaded { .. }));
        state.update(event);
    }

    #[test]
    fn work_location_lists_local_new_and_the_project_worktrees() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let wt = crate::worktrees::create_worktree(repo.path(), "wt-1207-aaaa").unwrap();
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);

        let surface = state.command_surface.as_ref().unwrap();
        assert_eq!(surface.kind, SurfaceKind::WorkLocation);
        assert_eq!(surface.kind.title(), "Work location");
        let view = super::view(
            &state,
            surface,
            match &surface.data {
                SurfaceData::WorkLocation(d) => d,
                _ => unreachable!(),
            },
        );
        assert_eq!(view.tabs, vec!["Locations", "Branches"]);
        assert_eq!(view.items.len(), 3);
        assert_eq!(view.items[0].title, "Local");
        assert!(
            view.items[0]
                .meta
                .iter()
                .any(|m| m.text.contains("current"))
        );
        assert_eq!(view.items[1].title, "New worktree");
        assert_eq!(view.items[2].title, wt.name);
    }

    /// In a session whose commands run in a sandbox, the work location runs
    /// no git that reads the repository's configuration for a project in a
    /// folder the person has not trusted: the repository may have come with
    /// the folder.
    #[test]
    fn work_location_runs_no_git_in_a_folder_that_is_not_trusted() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        state.git_trust_config = Some(std::sync::Arc::new(std::sync::Mutex::new(
            orca_core::config::RunConfig {
                approval_mode: orca_core::approval_types::ApprovalMode::AutoEdit,
                cwd: Some(repo.path().to_path_buf()),
                ..Default::default()
            },
        )));

        open(&mut state);

        let TuiEvent::WorktreesLoaded { result, .. } = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreesLoaded { .. })
        }) else {
            unreachable!()
        };
        let refused = result.err().expect("the read is refused");
        assert!(refused.contains("this folder is not trusted"), "{refused}");
    }

    /// In a conversation that works in a managed worktree, in a session
    /// whose commands run in a sandbox, the work location still reads the
    /// project: its repository is outside what that conversation's commands
    /// can write.
    #[test]
    fn work_location_reads_the_project_from_a_worktree_conversation() {
        // Outside the temporary folders, which sandboxed commands can write.
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tui-git-gate-tests");
        fs::create_dir_all(&base).unwrap();
        let repo = tempfile::tempdir_in(base.canonicalize().unwrap()).unwrap();
        let root = repo.path().canonicalize().unwrap();
        let Some(probe) = init() else { return };
        drop(probe);
        repo_git(&root, &["init", "-q", "-b", "main"]);
        repo_git(
            &root,
            &[
                "config",
                "core.hooksPath",
                root.join(".git/hooks").to_str().unwrap(),
            ],
        );
        commit(&root, "first commit", None);
        let worktree = crate::worktrees::create_worktree(&root, "wt-0102-aaaa").unwrap();
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(&root);
        TuiHostActions::set_folder_trust(&root, true).unwrap();
        state.workspace_path = worktree.path.display().to_string();
        state.accepted_git_dir = crate::git_gate::accepted_git_dir(&worktree.path);
        state.git_trust_config = Some(std::sync::Arc::new(std::sync::Mutex::new(
            orca_core::config::RunConfig {
                approval_mode: orca_core::approval_types::ApprovalMode::AutoEdit,
                cwd: Some(worktree.path.clone()),
                ..Default::default()
            },
        )));

        open(&mut state);

        let TuiEvent::WorktreesLoaded { result, .. } = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreesLoaded { .. })
        }) else {
            unreachable!()
        };
        let project = result.expect("the project is read");
        assert!(
            project
                .worktrees
                .iter()
                .any(|listed| listed.name == "wt-0102-aaaa")
        );
    }

    #[test]
    fn enter_on_new_worktree_creates_it_then_starts_a_conversation_there() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let (mut state, action_rx, event_rx, _home) = open_in_repo(repo.path());
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);

        // Move to "New worktree" (index 1) and press Enter.
        let tx = state.event_tx.clone();
        handle_command_surface_key(&mut state, key(KeyCode::Down, KeyModifiers::NONE), &tx);
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        let surface = state
            .command_surface
            .as_ref()
            .expect("surface waits while creating");
        let view = crate::surfaces::view(&state, surface, 120);
        assert!(view.items.iter().any(|i| i.title == "Creating worktree…"));

        let created = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreeCreated { .. })
        });
        let created_path = match &created {
            TuiEvent::WorktreeCreated { result: Ok(wt), .. } => wt.path.clone(),
            other => panic!("expected WorktreeCreated Ok, got {other:?}"),
        };
        state.update(created);
        assert!(state.command_surface.is_none());
        let sent = action_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("NewSessionIn");
        assert!(matches!(sent, UserAction::NewSessionIn { cwd } if cwd == created_path));
    }

    #[test]
    fn enter_on_local_starts_a_conversation_in_the_project_folder() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let wt = crate::worktrees::create_worktree(repo.path(), "wt-1207-loc1").unwrap();
        let (mut state, action_rx, event_rx, _home) = open_in_repo(repo.path());
        state.workspace_path = wt.path.display().to_string();
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);

        let tx = state.event_tx.clone();
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        assert!(state.command_surface.is_none());
        let sent = action_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("NewSessionIn Local");
        assert!(matches!(sent, UserAction::NewSessionIn { cwd } if cwd == repo.path()));
    }

    #[test]
    fn new_worktree_is_refused_while_the_conversation_runs() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let (mut state, action_rx, event_rx, _home) = open_in_repo(repo.path());
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);
        state.status = AppStatus::Running;

        let tx = state.event_tx.clone();
        handle_command_surface_key(&mut state, key(KeyCode::Down, KeyModifiers::NONE), &tx);
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        let surface = state
            .command_surface
            .as_ref()
            .expect("stays open with notice");
        assert_eq!(surface.notice.as_deref(), Some(RUNNING_MESSAGE));
        assert!(action_rx.try_recv().is_err());
    }

    #[test]
    fn ctrl_d_removes_a_clean_worktree_and_confirms_a_changed_one() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let clean = crate::worktrees::create_worktree(repo.path(), "wt-1207-cln1").unwrap();
        let dirty = crate::worktrees::create_worktree(repo.path(), "wt-1207-drt1").unwrap();
        fs::write(dirty.path.join("untracked.txt"), "dirty").unwrap();

        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);

        // Select clean worktree and Ctrl+D -> immediate remove without confirmation.
        let clean_idx = {
            let s = state.command_surface.as_ref().unwrap();
            crate::surfaces::view(&state, s, 120)
                .items
                .iter()
                .position(|i| i.title == clean.name)
                .unwrap()
        };
        let tx = state.event_tx.clone();
        state.command_surface.as_mut().unwrap().selected = clean_idx;
        handle_command_surface_key(
            &mut state,
            key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            &tx,
        );
        assert!(state.confirm.is_none());
        let removed = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreeRemoved { .. })
        });
        state.update(removed);
        assert!(!clean.path.exists());
        assert_eq!(
            state.command_surface.as_ref().unwrap().notice.as_deref(),
            Some(format!("Removed {}.", clean.name).as_str())
        );

        // Select dirty worktree and Ctrl+D -> confirmation dialog, then Confirm removes it.
        let dirty_idx = {
            let s = state.command_surface.as_ref().unwrap();
            crate::surfaces::view(&state, s, 120)
                .items
                .iter()
                .position(|i| i.title == dirty.name)
                .unwrap()
        };
        state.command_surface.as_mut().unwrap().selected = dirty_idx;
        handle_command_surface_key(
            &mut state,
            key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            &tx,
        );
        let confirm = state
            .confirm
            .as_ref()
            .expect("dirty remove requires confirmation");
        assert_eq!(confirm.title, format!("Remove {}", dirty.name));
        assert_eq!(confirm.confirm_label, "Remove");
        assert!(
            matches!(&confirm.action, ConfirmAction::RemoveWorktree { name } if name == &dirty.name)
        );
        state.confirm_visible = true;
        handle_confirm_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        let removed_dirty = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreeRemoved { .. })
        });
        state.update(removed_dirty);
        assert!(!dirty.path.exists());
    }

    #[test]
    fn the_current_folder_cannot_be_removed() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let current = crate::worktrees::create_worktree(repo.path(), "wt-1207-cur1").unwrap();
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        state.workspace_path = current.path.display().to_string();
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);

        let idx = {
            let s = state.command_surface.as_ref().unwrap();
            crate::surfaces::view(&state, s, 120)
                .items
                .iter()
                .position(|i| i.title == current.name)
                .unwrap()
        };
        let tx = state.event_tx.clone();
        state.command_surface.as_mut().unwrap().selected = idx;
        handle_command_surface_key(
            &mut state,
            key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            &tx,
        );
        assert!(state.confirm.is_none());
        assert_eq!(
            state.command_surface.as_ref().unwrap().notice.as_deref(),
            Some(REMOVE_CURRENT_MESSAGE)
        );
        assert!(current.path.exists());
    }

    #[test]
    fn an_attached_session_cannot_change_location() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let (mut state, action_rx, event_rx, _home) = open_in_repo(repo.path());
        state.attached_session = true;
        open(&mut state);
        assert!(event_rx.try_recv().is_err());
        assert_eq!(
            state.command_surface.as_ref().unwrap().notice.as_deref(),
            Some(ATTACHED_MESSAGE)
        );
        let tx = state.event_tx.clone();
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        assert!(state.command_surface.is_some());
        assert!(action_rx.try_recv().is_err());
    }

    #[test]
    fn outside_a_repository_only_local_is_offered() {
        let dir = tempfile::tempdir().unwrap();
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(dir.path());
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);

        let surface = state.command_surface.as_ref().unwrap();
        let view = crate::surfaces::view(&state, surface, 120);
        assert_eq!(view.items.len(), 1);
        assert_eq!(view.items[0].title, "Local");
        assert_eq!(
            surface.notice.as_deref(),
            Some("Worktrees need a git repository.")
        );
    }

    #[test]
    fn an_untrusted_top_level_says_its_worktrees_are_untrusted() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);
        let notice = state
            .command_surface
            .as_ref()
            .unwrap()
            .notice
            .as_deref()
            .unwrap();
        assert!(
            notice.contains("isn't trusted, so its worktrees aren't either. Run /trust add in a worktree conversation to trust it."),
            "unexpected notice: {notice}"
        );
    }

    #[test]
    fn a_stale_worktree_read_is_dropped() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open(&mut state);
        let first = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreesLoaded { .. })
        });
        let wrong_token = match first {
            TuiEvent::WorktreesLoaded {
                token,
                result,
                root_trusted,
            } => TuiEvent::WorktreesLoaded {
                token: token + 999,
                result,
                root_trusted,
            },
            _ => unreachable!(),
        };
        state.update(wrong_token);
        let surface = state.command_surface.as_ref().unwrap();
        let SurfaceData::WorkLocation(data) = &surface.data else {
            unreachable!();
        };
        assert!(!data.locations_loaded);
    }

    #[test]
    fn branch_tab_switches_and_creates_local_branch() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        repo_git(repo.path(), &["checkout", "-b", "feature/existing"]);
        commit(repo.path(), "feature commit", None);
        repo_git(repo.path(), &["checkout", "-"]);

        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open_branches(&mut state);
        drain_branches_loaded(&mut state, &event_rx);

        let existing_idx = {
            let s = state.command_surface.as_ref().unwrap();
            assert_eq!(s.tab, 1);
            crate::surfaces::view(&state, s, 120)
                .items
                .iter()
                .position(|i| i.title == "feature/existing")
                .unwrap()
        };
        let tx = state.event_tx.clone();
        state.command_surface.as_mut().unwrap().selected = existing_idx;
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        let switched = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::BranchSwitched { .. })
        });
        state.update(switched);
        assert!(state.command_surface.is_none());
        assert_eq!(
            state.workspace_git,
            Some(GitIdentity::Branch("feature/existing".into()))
        );

        // Open branches again and create a new branch via inline form.
        open_branches(&mut state);
        drain_branches_loaded(&mut state, &event_rx);
        let tx = state.event_tx.clone();
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        assert!(state.command_surface.as_ref().unwrap().form.is_some());
        for ch in "topic/new-branch".chars() {
            handle_command_surface_key(&mut state, key(KeyCode::Char(ch), KeyModifiers::NONE), &tx);
        }
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        let created = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::BranchSwitched { .. })
        });
        state.update(created);
        assert!(state.command_surface.is_none());
        assert_eq!(
            state.workspace_git,
            Some(GitIdentity::Branch("topic/new-branch".into()))
        );
    }

    #[test]
    fn branch_switch_refuses_occupied_worktree_branch_and_active_review_write() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let wt = crate::worktrees::create_worktree(repo.path(), "wt-1207-occ1").unwrap();
        let wt_branch = wt.branch.expect("created worktree branch");
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open_branches(&mut state);
        drain_branches_loaded(&mut state, &event_rx);

        let wt_idx = {
            let s = state.command_surface.as_ref().unwrap();
            crate::surfaces::view(&state, s, 120)
                .items
                .iter()
                .position(|i| i.title == wt_branch)
                .unwrap()
        };
        let tx = state.event_tx.clone();
        state.command_surface.as_mut().unwrap().selected = wt_idx;
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        let notice = state
            .command_surface
            .as_ref()
            .unwrap()
            .notice
            .as_deref()
            .unwrap();
        assert!(notice.contains("worktree"), "{notice}");

        // Switching while review_write is active is refused.
        state.review_write = Some(crate::console::review::PendingWrite::for_test());
        state.command_surface.as_mut().unwrap().selected = 0;
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        assert!(state.command_surface.as_ref().unwrap().form.is_none());
        assert!(state.command_surface.as_ref().unwrap().notice.is_some());
    }

    #[test]
    fn ten_worktrees_show_a_cleanup_reminder_and_missing_worktree_prunes_keeping_commits() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let doomed = crate::worktrees::create_worktree(repo.path(), "wt-1207-miss").unwrap();
        commit(&doomed.path, "unmerged worktree commit", None);
        fs::remove_dir_all(&doomed.path).unwrap();

        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);

        // Verify missing worktree row and prune via Ctrl+D keeping unmerged branch.
        let miss_idx = {
            let s = state.command_surface.as_ref().unwrap();
            let v = crate::surfaces::view(&state, s, 120);
            let idx = v.items.iter().position(|i| i.title == doomed.name).unwrap();
            assert!(
                v.items[idx].meta.iter().any(|m| m.text == "missing"),
                "{:?}",
                v.items[idx]
                    .meta
                    .iter()
                    .map(|m| &m.text)
                    .collect::<Vec<_>>()
            );
            idx
        };
        let tx = state.event_tx.clone();
        state.command_surface.as_mut().unwrap().selected = miss_idx;
        handle_command_surface_key(
            &mut state,
            key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            &tx,
        );
        let removed = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreeRemoved { .. })
        });
        state.update(removed);
        let notice = state
            .command_surface
            .as_ref()
            .unwrap()
            .notice
            .as_deref()
            .unwrap();
        assert_eq!(
            notice,
            "Removed wt-1207-miss. Kept branch risso/wt-1207-miss (1 commit)."
        );

        // Verify >= 10 worktrees title_note reminder.
        let worktrees = (0..10)
            .map(|idx| OrcaWorktree {
                name: format!("wt-1207-{idx:04}"),
                path: repo
                    .path()
                    .join(format!(".risso/worktrees/wt-1207-{idx:04}")),
                branch: Some(format!("risso/wt-1207-{idx:04}")),
                changed: 0,
                commits: 0,
                missing: false,
            })
            .collect();
        set_fixture_worktrees(
            &mut state,
            ProjectWorktrees {
                root: repo.path().to_path_buf(),
                prefix: PathBuf::new(),
                head: ProjectHead {
                    git: GitIdentity::Branch("main".into()),
                    commit: "1234567".into(),
                },
                local_changes: false,
                worktrees,
                taken: Vec::new(),
            },
            true,
        );
        let s = state.command_surface.as_ref().unwrap();
        let v = crate::surfaces::view(&state, s, 120);
        assert_eq!(
            v.title_note.as_deref(),
            Some("10 worktrees · remove the ones you're done with")
        );
    }

    #[test]
    fn branch_switch_still_updates_workspace_git_after_closing_surface() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        repo_git(repo.path(), &["checkout", "-b", "feature/in-flight"]);
        repo_git(repo.path(), &["checkout", "-"]);

        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open_branches(&mut state);
        drain_branches_loaded(&mut state, &event_rx);

        let target_idx = {
            let s = state.command_surface.as_ref().unwrap();
            crate::surfaces::view(&state, s, 120)
                .items
                .iter()
                .position(|i| i.title == "feature/in-flight")
                .unwrap()
        };
        let tx = state.event_tx.clone();
        state.command_surface.as_mut().unwrap().selected = target_idx;
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        // Close the surface while git switch runs in the background.
        handle_command_surface_key(&mut state, key(KeyCode::Esc, KeyModifiers::NONE), &tx);
        assert!(state.command_surface.is_none());

        let switched = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::BranchSwitched { .. })
        });
        state.update(switched);
        assert_eq!(
            state.workspace_git,
            Some(GitIdentity::Branch("feature/in-flight".into()))
        );
    }

    #[test]
    fn removal_needs_confirmation_updates_worktree_and_opens_confirm_and_form_omits_tab_hint() {
        let Some(repo) = init() else { return };
        commit(repo.path(), "first commit", None);
        let wt = crate::worktrees::create_worktree(repo.path(), "wt-1207-race").unwrap();
        let (mut state, _action_rx, event_rx, _home) = open_in_repo(repo.path());
        open(&mut state);
        drain_worktrees_loaded(&mut state, &event_rx);

        // Worktree becomes dirty after initial load before Ctrl+D runs.
        fs::write(wt.path.join("late.txt"), "dirty").unwrap();
        let idx = {
            let s = state.command_surface.as_ref().unwrap();
            crate::surfaces::view(&state, s, 120)
                .items
                .iter()
                .position(|i| i.title == wt.name)
                .unwrap()
        };
        let tx = state.event_tx.clone();
        state.command_surface.as_mut().unwrap().selected = idx;
        handle_command_surface_key(
            &mut state,
            key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            &tx,
        );
        let needs_confirm = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreeRemoved { .. })
        });
        state.update(needs_confirm);
        let confirm = state
            .confirm
            .as_ref()
            .expect("confirmation opened directly");
        assert_eq!(confirm.title, format!("Remove {}", wt.name));
        if let SurfaceData::WorkLocation(data) = &state.command_surface.as_ref().unwrap().data {
            let cached = data
                .project
                .as_ref()
                .unwrap()
                .worktrees
                .iter()
                .find(|entry| entry.name == wt.name)
                .unwrap();
            assert!(cached.changed > 0);
        }
        state.confirm_visible = true;
        handle_confirm_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        let removed = wait_for_event(&event_rx, |ev| {
            matches!(ev, TuiEvent::WorktreeRemoved { .. })
        });
        state.update(removed);
        assert!(!wt.path.exists());

        // Switching to Branches and opening New branch form hides "Tab to switch tabs".
        open_branches(&mut state);
        drain_branches_loaded(&mut state, &event_rx);
        handle_command_surface_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE), &tx);
        let s = state.command_surface.as_ref().unwrap();
        assert!(s.form.is_some());
        let v = crate::surfaces::view(&state, s, 120);
        assert!(
            !v.hints.iter().any(|h| h == "Tab to switch tabs"),
            "{:?}",
            v.hints
        );
    }
}
