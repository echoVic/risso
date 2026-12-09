//! Offer the default home migration before interactive startup opens the home.

use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::{cursor, queue, terminal};
use orca_core::brand::{
    COMMAND_NAME, invoked_as_legacy_command, launched_command_name, launched_through_npm_bridge,
};
use orca_platform::shell::executable_on_path;
use orca_runtime::command::migrate::{
    clash_lines, conflict_message, display_error, display_migration_error, display_path,
    failure_guidance,
};
use orca_runtime::home_migration::{
    self, MigrationDirection, MigrationError, MigrationEvent, MigrationPaths, MigrationReport,
    MigrationStatus, MigrationStep, PendingShape, RunningProcess, step_label,
};
use orca_runtime::update_check::{
    UpdateAction, UpdateRunOutcome, current_update_action, run_update,
};
use unicode_width::UnicodeWidthStr;

use crate::cli::RawModeGuard;
use crate::shortcuts::fold_ascii_letter;

const QUIT: i32 = 130;
const PRESS_ENTER: &str = "Press Enter to start Risso.";
const QUITTING: &str = "Finishing the migration, then quitting. Press Ctrl+C again to stop now; the next start finishes it.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OfferChoice {
    MigrateNow,
    RemindLater,
    DontAskAgain,
}

impl OfferChoice {
    const ALL: [Self; 3] = [Self::MigrateNow, Self::RemindLater, Self::DontAskAgain];

    fn label(self, command: &str) -> String {
        match self {
            Self::MigrateNow => "Migrate now".into(),
            Self::RemindLater => "Remind me next time".into(),
            Self::DontAskAgain => format!("Don't ask again (run `{command} migrate` any time)"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum OfferKey {
    Move(OfferChoice),
    Choose(OfferChoice),
    Quit,
    Ignore,
}

fn offer_key(highlighted: OfferChoice, key: KeyEvent) -> OfferKey {
    use OfferChoice::*;
    use OfferKey::*;

    if key.kind == KeyEventKind::Release {
        return Ignore;
    }
    if is_quit_key(key) {
        return Quit;
    }
    if !key_modifiers_allow_plain_input(key) {
        return Ignore;
    }
    match fold_ascii_letter(key.code) {
        KeyCode::Up | KeyCode::Char('k') => Move(match highlighted {
            MigrateNow => DontAskAgain,
            RemindLater => MigrateNow,
            DontAskAgain => RemindLater,
        }),
        KeyCode::Down | KeyCode::Char('j') => Move(match highlighted {
            MigrateNow => RemindLater,
            RemindLater => DontAskAgain,
            DontAskAgain => MigrateNow,
        }),
        KeyCode::Char('1') => Choose(MigrateNow),
        KeyCode::Char('2') | KeyCode::Esc => Choose(RemindLater),
        KeyCode::Char('3') => Choose(DontAskAgain),
        KeyCode::Enter => Choose(highlighted),
        _ => Ignore,
    }
}

fn is_quit_key(key: KeyEvent) -> bool {
    key.kind != KeyEventKind::Release
        && key.modifiers == KeyModifiers::CONTROL
        && matches!(fold_ascii_letter(key.code), KeyCode::Char('c' | 'd'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StepState {
    Waiting,
    Running { done: u64, total: u64 },
    Done,
    Skipped,
    Failed,
}

struct ProgressView {
    steps: Vec<(MigrationStep, StepState)>,
    include_npm_switch: bool,
    npm_switch: StepState,
    warnings: Vec<String>,
    resume: Option<MigrationDirection>,
    quitting: bool,
    merge_clashes: Vec<orca_runtime::home_migration::MergeClash>,
    merge_backups: Vec<std::path::PathBuf>,
    planned_backup: Option<std::path::PathBuf>,
}

impl ProgressView {
    fn new(
        include_npm_switch: bool,
        steps: Vec<MigrationStep>,
        resume: Option<MigrationDirection>,
    ) -> Self {
        Self {
            steps: steps
                .into_iter()
                .map(|step| (step, StepState::Waiting))
                .collect(),
            include_npm_switch,
            npm_switch: StepState::Waiting,
            warnings: Vec::new(),
            resume,
            quitting: false,
            merge_clashes: Vec::new(),
            merge_backups: Vec::new(),
            planned_backup: None,
        }
    }

    fn apply(&mut self, event: &MigrationEvent) {
        let (step, next) = match event {
            MigrationEvent::StepStarted(step) => (*step, StepState::Running { done: 0, total: 0 }),
            MigrationEvent::Progress { step, done, total } => (
                *step,
                StepState::Running {
                    done: *done,
                    total: *total,
                },
            ),
            MigrationEvent::StepFinished(step) => (*step, StepState::Done),
            MigrationEvent::Warning { step, message } => {
                self.warnings.push(message.clone());
                if *step != MigrationStep::LinkLegacy {
                    return;
                }
                (*step, StepState::Failed)
            }
        };
        if let Some((_, state)) = self.steps.iter_mut().find(|(row, state)| {
            *row == step && !matches!(state, StepState::Done | StepState::Skipped)
        }) && *state != StepState::Failed
        {
            *state = next;
        } else if let MigrationEvent::StepStarted(step) = event {
            self.steps.push((*step, next));
        }
    }

    fn finish(&mut self) {
        for (_, state) in &mut self.steps {
            match state {
                StepState::Waiting => *state = StepState::Skipped,
                StepState::Running { .. } => *state = StepState::Failed,
                _ => {}
            }
        }
        self.npm_switch = StepState::Skipped;
    }

    fn is_rollback(&self) -> bool {
        self.resume == Some(MigrationDirection::Rollback)
    }
}

fn write_offer(
    out: &mut impl Write,
    from: &Path,
    to: &Path,
    shape: PendingShape,
    highlighted: OfferChoice,
    command: &str,
) -> io::Result<()> {
    let account_home = account_home(from, to);
    let from_display = display_path(account_home, from);
    let to_display = display_path(account_home, to);
    write!(out, "Orca is now Risso.\r\n")?;
    match shape {
        PendingShape::Stray => write!(
            out,
            "{to_display} already contains files. Merge them with the Orca data in {from_display}?\r\nThe Orca files take precedence. Clashing files go into a backup folder.\r\n"
        )?,
        PendingShape::RissoHome => write!(
            out,
            "An older Orca left data in {from_display}. Merge it into {to_display}?\r\nThe Risso files take precedence. Clashing files go into a backup folder.\r\n"
        )?,
        PendingShape::Absent | PendingShape::Empty => write!(
            out,
            "Your Orca data in {from_display} (settings, sessions, history, tasks, goals, memory)\r\ncan move to {to_display}.\r\n"
        )?,
    }
    write!(
        out,
        "{from_display} stays as a link so older versions still find your data.\r\n\r\n"
    )?;
    for (index, choice) in OfferChoice::ALL.into_iter().enumerate() {
        let marker = if choice == highlighted { '>' } else { ' ' };
        write!(out, "{marker} {}. {}\r\n", index + 1, choice.label(command))?;
    }
    write!(out, "\r\nUse Up/Down or j/k, then Enter")
}

fn write_progress(
    out: &mut impl Write,
    from: &Path,
    to: &Path,
    view: &ProgressView,
) -> io::Result<()> {
    let account_home = account_home(from, to);
    let (from, to) = if view.is_rollback() {
        (to, from)
    } else {
        (from, to)
    };
    match view.resume {
        None => write!(
            out,
            "Migrating {} -> {}",
            display_path(account_home, from),
            display_path(account_home, to)
        )?,
        Some(MigrationDirection::Forward) => write!(out, "Finishing the migration")?,
        Some(MigrationDirection::Rollback) => write!(out, "Finishing the rollback")?,
    }
    for (step, state) in &view.steps {
        if view.include_npm_switch && *step == MigrationStep::Finish {
            write_step(
                out,
                "Switch npm package to @blade-ai/risso",
                &view.npm_switch,
            )?;
        }
        write_step(out, step_label(*step), state)?;
    }
    for warning in &view.warnings {
        write!(out, "\r\nWarning: {}", display_error(account_home, warning))?;
    }
    if !view.is_rollback()
        && let Some(backup) = &view.planned_backup
    {
        write!(
            out,
            "\r\nBack up remaining entries in {}.",
            display_path(account_home, backup)
        )?;
    }
    for line in clash_lines(account_home, &view.merge_clashes, 20) {
        write!(out, "\r\n{line}")?;
    }
    for backup in &view.merge_backups {
        let path = display_path(account_home, backup);
        if view.is_rollback() {
            write!(out, "\r\nMerge backup left untouched at {path}.")?;
        } else {
            write!(out, "\r\nMerge backup at {path}.")?;
        }
    }
    if view.quitting {
        write!(out, "\r\n{QUITTING}")?;
    }
    Ok(())
}

fn write_step(out: &mut impl Write, label: &str, state: &StepState) -> io::Result<()> {
    let marker = match state {
        StepState::Waiting => " ",
        StepState::Running { .. } => "▸",
        StepState::Done => "✓",
        StepState::Skipped => "-",
        StepState::Failed => "✗",
    };
    write!(out, "\r\n  {marker} {label}")?;
    if let StepState::Running { done, total } = state
        && *total > 0
    {
        write!(out, "  {}  {done}/{total}", progress_bar(*done, *total, 20))?;
    }
    Ok(())
}

fn write_blocked(out: &mut impl Write, processes: &[RunningProcess]) -> io::Result<()> {
    write!(out, "Can't migrate while these are running:")?;
    for process in format_running_processes(processes) {
        write!(out, "\r\n  {process}")?;
    }
    write!(
        out,
        "\r\nQuit them, then press r to retry or l to do it later."
    )
}

fn format_running_processes(processes: &[RunningProcess]) -> Vec<String> {
    processes
        .iter()
        .map(|process| format!("{}  {}", process.pid, process.display_name()))
        .collect()
}

fn write_failed(
    out: &mut impl Write,
    error: &MigrationError,
    from: &Path,
    to: &Path,
) -> io::Result<()> {
    write!(
        out,
        "Migration failed: {}",
        display_migration_error(account_home(from, to), error)
    )
}

fn plain_key(key: KeyEvent, code: KeyCode) -> bool {
    key.kind != KeyEventKind::Release
        && key_modifiers_allow_plain_input(key)
        && fold_ascii_letter(key.code) == fold_ascii_letter(code)
}

fn key_modifiers_allow_plain_input(key: KeyEvent) -> bool {
    // Crossterm's Windows parser retains Shift on character events, and Caps
    // Lock letters arrive uppercase. Apply the same rules to both forms.
    match key.code {
        KeyCode::Char(_) => key.modifiers.difference(KeyModifiers::SHIFT).is_empty(),
        _ => key.modifiers.is_empty(),
    }
}

fn failure_screen_key(key: KeyEvent) -> bool {
    is_quit_key(key) || plain_key(key, KeyCode::Enter) || plain_key(key, KeyCode::Char('q'))
}

fn failure_screen_continuation(key: KeyEvent) -> Option<i32> {
    (plain_key(key, KeyCode::Char('q')) || is_quit_key(key)).then_some(1)
}

fn blocked_screen_key(key: KeyEvent) -> bool {
    is_quit_key(key) || plain_key(key, KeyCode::Char('r')) || plain_key(key, KeyCode::Char('l'))
}

fn progress_bar(done: u64, total: u64, width: usize) -> String {
    let filled = if total == 0 {
        0
    } else {
        // Round to the nearest cell so the display matches the visible fraction.
        let done = u128::from(done.min(total));
        let total = u128::from(total);
        ((done * width as u128 + total / 2) / total) as usize
    };
    format!("[{}{}]", "█".repeat(filled), "░".repeat(width - filled))
}

fn account_home<'a>(from: &'a Path, to: &'a Path) -> &'a Path {
    // The engine returns two sibling paths directly under the account home.
    from.parent().or_else(|| to.parent()).unwrap_or(from)
}

/// Return an exit code to stop startup, or `None` to open the interactive TUI.
pub fn run_before_launch(app_version: &str) -> Option<i32> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return None;
    }
    crate::stdio_guard::clear_stdio_nonblocking();
    let legacy = invoked_as_legacy_command();
    if legacy && io::stderr().is_terminal() {
        let bridge = launched_through_npm_bridge();
        let path = std::env::var_os("PATH");
        let pathext = std::env::var_os("PATHEXT");
        let note = legacy_launch_note(
            bridge,
            executable_on_path(COMMAND_NAME, path.as_deref(), pathext.as_deref()),
        );
        eprintln!("{note}");
    }
    let status = home_migration::migration_status();
    if io::stderr().is_terminal()
        && let Some(note) = conflict_launch_note(launched_command_name(), &status)
    {
        eprintln!("{note}");
    }
    let (paths, shape, resume) = match status {
        MigrationStatus::Pending(paths, shape) => (paths, Some(shape), None),
        MigrationStatus::Incomplete { paths, direction } => (paths, None, Some(direction)),
        _ => return None,
    };

    #[cfg(unix)]
    let _signals = crate::cli::quit_before_the_tui_on_termination_signals();
    let mut prompt = Prompt::new(io::stdout(), terminal_event, true);
    prompt.warnings = Box::new(io::stderr());
    let switch_npm = matches!(
        current_update_action(),
        UpdateAction::SwitchNpmPackage { .. }
    );
    let worker = MigrationWorker::new(list_migration_processes);
    run_prompt(
        prompt,
        &worker,
        |prompt, worker| {
            interact(
                &paths,
                shape,
                resume,
                app_version,
                prompt,
                switch_npm,
                worker,
            )
        },
        |error| {
            eprintln!(
                "warning: migration prompt: {}",
                display_error(account_home(&paths.from, &paths.to), error)
            );
        },
    )
}

fn list_migration_processes() -> io::Result<Vec<(u32, String)>> {
    #[cfg(all(debug_assertions, unix))]
    // PTY contracts use a temporary home and a fixture process table.
    if let Some(table) = std::env::var_os("RISSO_TEST_MIGRATION_PROCESS_TABLE") {
        return serde_json::from_slice(&std::fs::read(table)?).map_err(io::Error::other);
    }
    home_migration::list_system_processes()
}

fn run_prompt(
    mut prompt: Prompt<'_>,
    worker: &MigrationWorker,
    interact: impl FnOnce(&mut Prompt<'_>, &MigrationWorker) -> io::Result<Option<i32>>,
    warn: impl FnOnce(io::Error),
) -> Option<i32> {
    let result = prompt
        .enter_raw_mode()
        .and_then(|()| interact(&mut prompt, worker));
    match result {
        Ok(code) => code,
        Err(error) => {
            // Do not start the TUI while a migration worker may still change the home.
            let exit_code = worker.is_running().then_some(1);
            let _ = prompt.leave_raw_mode();
            drop(prompt);
            warn(error);
            exit_code
        }
    }
}

struct MigrationWorker {
    list: home_migration::ProcessLister,
    // A panic leaves this set, so a disconnected worker exits with code 1.
    running: Arc<AtomicBool>,
}

impl MigrationWorker {
    fn new(list: home_migration::ProcessLister) -> Self {
        Self {
            list,
            running: Arc::new(AtomicBool::new(false)),
        }
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }
}

fn terminal_event(timeout: Option<Duration>) -> io::Result<Option<Event>> {
    if let Some(timeout) = timeout
        && !event::poll(timeout)?
    {
        return Ok(None);
    }
    event::read().map(Some)
}

fn conflict_launch_note(command: &str, status: &MigrationStatus) -> Option<String> {
    let MigrationStatus::Conflict(paths) = status else {
        return None;
    };
    Some(format!("note: {}", conflict_message(command, paths)))
}

fn legacy_launch_note(bridge: bool, risso_on_path: bool) -> String {
    if risso_on_path {
        "note: Orca is now Risso. `orca` keeps working through 0.6.x; use `risso` from now on."
            .into()
    } else if bridge {
        format!(
            "note: Orca is now Risso. `orca` keeps working through 0.6.x; to switch to `risso`, run {}.",
            UpdateAction::SwitchNpmPackage { spec: "0.6".into() }.command_display()
        )
    } else {
        "note: Orca is now Risso. `orca` keeps working through 0.6.x; reinstall with the Risso installer (https://github.com/echoVic/risso) to get `risso`."
            .into()
    }
}

fn interact(
    paths: &MigrationPaths,
    shape: Option<PendingShape>,
    resume: Option<MigrationDirection>,
    app_version: &str,
    prompt: &mut Prompt<'_>,
    switch_npm: bool,
    worker: &MigrationWorker,
) -> io::Result<Option<i32>> {
    let MigrationPaths { from, to } = paths;
    if let Some(shape) = shape {
        match read_offer(prompt, paths, shape)? {
            None => {
                prompt.leave_raw_mode()?;
                return Ok(Some(QUIT));
            }
            Some(OfferChoice::RemindLater) => {
                prompt.leave_raw_mode()?;
                return Ok(None);
            }
            Some(OfferChoice::DontAskAgain) => {
                prompt.leave_raw_mode()?;
                if let Err(error) = home_migration::dismiss(paths) {
                    let _ = write_dismissal_warning(
                        &mut prompt.warnings,
                        account_home(from, to),
                        from,
                        &error,
                    );
                }
                return Ok(None);
            }
            Some(OfferChoice::MigrateNow) => {}
        }
    }

    let switch_npm = switch_npm && resume != Some(MigrationDirection::Rollback);
    loop {
        let preparation = match home_migration::migration_preparation(paths) {
            Ok(preparation) => preparation,
            Err(error) => {
                let view = ProgressView::new(switch_npm, Vec::new(), resume);
                let migration_error = home_migration::plan_error(
                    resume.unwrap_or(MigrationDirection::Forward),
                    error,
                );
                return wait_after_failure(prompt, paths, &view, &migration_error);
            }
        };
        let planned_backup = preparation.backup;
        let mut view = ProgressView::new(switch_npm, preparation.steps, resume);
        view.planned_backup = planned_backup.clone();
        let Some(result) =
            run_migration(prompt, paths, &mut view, planned_backup.as_deref(), worker)?
        else {
            prompt.leave_raw_mode()?;
            writeln!(
                prompt.out,
                "Stopped. The next start finishes the migration."
            )?;
            return Ok(Some(QUIT));
        };
        view.finish();
        view.planned_backup = None;
        if view.quitting {
            view.quitting = false;
            let status = home_migration::migration_status_in(account_home(from, to), &|_| None);
            prompt.draw(|out| write_progress(out, from, to, &view))?;
            prompt.leave_raw_mode()?;
            write_quit_outcome(
                &mut prompt.out,
                result,
                account_home(from, to),
                view.is_rollback(),
                &status,
            )?;
            return Ok(Some(QUIT));
        }
        match result {
            Ok(report) => {
                view.merge_clashes = report.merge_clashes;
                view.merge_backups = report.merge_backups;
                return finish_migration(prompt, paths, &mut view, app_version, run_update);
            }
            Err(MigrationError::Running(processes)) => {
                let key =
                    prompt.read_key(|out| write_blocked(out, &processes), blocked_screen_key)?;
                if plain_key(key, KeyCode::Char('r')) {
                    continue;
                }
                prompt.leave_raw_mode()?;
                return Ok(is_quit_key(key).then_some(QUIT));
            }
            Err(error) => return wait_after_failure(prompt, paths, &view, &error),
        }
    }
}

fn write_dismissal_warning(
    out: &mut impl Write,
    account_home: &Path,
    legacy_home: &Path,
    error: &io::Error,
) -> io::Result<()> {
    let (path, cause) = home_migration::path_error_details(error).unwrap_or((legacy_home, error));
    let path = display_path(account_home, path);
    let detail = match cause.get_ref().and_then(|error| error.downcast_ref()) {
        Some(orca_platform::PlatformError::InvalidPathIdentity { reason, .. }) => reason.clone(),
        _ => cause.to_string(),
    };
    writeln!(
        out,
        "warning: Risso couldn't save the \"Don't ask again\" choice at {path}: {detail}. The prompt will show again at the next launch."
    )
}

fn wait_after_failure(
    prompt: &mut Prompt,
    paths: &MigrationPaths,
    view: &ProgressView,
    error: &MigrationError,
) -> io::Result<Option<i32>> {
    let MigrationPaths { from, to } = paths;
    let account = account_home(from, to);
    let homes = [from, to]
        .into_iter()
        .filter(|path| path.symlink_metadata().is_ok_and(|entry| entry.is_dir()))
        .map(|path| display_path(account, path))
        .collect::<Vec<_>>();
    let status = home_migration::migration_status_in(account, &|_| None);
    let guidance = failure_guidance(
        launched_command_name(),
        account,
        &status,
        view.resume.unwrap_or(MigrationDirection::Forward),
        Some(error),
    );
    let key = prompt.read_key(
        |out| write_failure_screen(out, paths, view, error, &homes, &guidance),
        failure_screen_key,
    )?;
    prompt.leave_raw_mode()?;
    Ok(failure_screen_continuation(key))
}

fn write_failure_screen(
    out: &mut impl Write,
    paths: &MigrationPaths,
    view: &ProgressView,
    error: &MigrationError,
    homes: &[String],
    guidance: &str,
) -> io::Result<()> {
    let MigrationPaths { from, to } = paths;
    write_progress(out, from, to, view)?;
    write!(out, "\r\n\r\n")?;
    write_failed(out, error, from, to)?;
    if homes.is_empty() {
        write!(out, "\r\nData directory could not be located.")?;
    } else {
        write!(out, "\r\nData is in {}.", homes.join(" and "))?;
    }
    write!(
        out,
        "\r\n{guidance}\r\nPress Enter to continue or q to quit."
    )
}

fn read_offer(
    prompt: &mut Prompt,
    paths: &MigrationPaths,
    shape: PendingShape,
) -> io::Result<Option<OfferChoice>> {
    let mut highlighted = OfferChoice::MigrateNow;
    let draw = |prompt: &mut Prompt, highlighted| {
        prompt.draw(|out| {
            write_offer(
                out,
                &paths.from,
                &paths.to,
                shape,
                highlighted,
                launched_command_name(),
            )
        })
    };
    draw(prompt, highlighted)?;
    loop {
        match (prompt.keys)(None)? {
            Some(Event::Key(key)) => match offer_key(highlighted, key) {
                OfferKey::Move(next) => {
                    highlighted = next;
                    draw(prompt, highlighted)?;
                }
                OfferKey::Ignore => {}
                OfferKey::Choose(choice) => return Ok(Some(choice)),
                OfferKey::Quit => return Ok(None),
            },
            Some(Event::Resize(..)) => draw(prompt, highlighted)?,
            _ => {}
        }
    }
}

type MigrationResult = Result<MigrationReport, MigrationError>;

enum WorkerMessage {
    Event(MigrationEvent),
    Finished(MigrationResult),
}

fn run_migration(
    prompt: &mut Prompt<'_>,
    paths: &MigrationPaths,
    view: &mut ProgressView,
    backup: Option<&Path>,
    worker: &MigrationWorker,
) -> io::Result<Option<MigrationResult>> {
    let draw = |prompt: &mut Prompt, view: &ProgressView| {
        prompt.draw(|out| write_progress(out, &paths.from, &paths.to, view))
    };
    draw(prompt, view)?;
    let (sender, receiver) = mpsc::channel();
    let worker_paths = paths.clone();
    let worker_backup = backup.map(Path::to_path_buf);
    let list = worker.list;
    let worker_state = Arc::clone(&worker.running);
    worker.running.store(true, Ordering::Release);
    let worker_thread = std::thread::Builder::new()
        .name("home-migration".into())
        .spawn(move || {
            let result = home_migration::migrate_with_backup(
                &worker_paths,
                list,
                worker_backup.as_deref(),
                &mut |event| {
                    let _ = sender.send(WorkerMessage::Event(event));
                },
            );
            worker_state.store(false, Ordering::Release);
            let _ = sender.send(WorkerMessage::Finished(result));
        });
    if let Err(error) = worker_thread {
        worker.running.store(false, Ordering::Release);
        return Err(error);
    }
    loop {
        let mut received_update = false;
        loop {
            match receiver.try_recv() {
                Ok(WorkerMessage::Event(event)) => {
                    view.apply(&event);
                    received_update = true;
                }
                Ok(WorkerMessage::Finished(result)) => return Ok(Some(result)),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(io::Error::other("migration worker stopped unexpectedly"));
                }
            }
        }
        if received_update {
            draw(prompt, view)?;
        }
        if let Some(event) = (prompt.keys)(Some(Duration::from_millis(25)))? {
            match event {
                Event::Resize(..) => draw(prompt, view)?,
                Event::Key(key) if is_quit_key(key) => {
                    if view.quitting {
                        return Ok(None);
                    }
                    view.quitting = true;
                    draw(prompt, view)?;
                }
                _ => {}
            }
        }
    }
}

fn write_quit_outcome(
    out: &mut impl Write,
    result: MigrationResult,
    account_home: &Path,
    rollback: bool,
    status: &MigrationStatus,
) -> io::Result<()> {
    match result {
        Ok(report) if rollback => {
            writeln!(out, "Rollback finished.")?;
            for line in clash_lines(account_home, &report.merge_clashes, 20) {
                writeln!(out, "{line}")?;
            }
            for backup in report.merge_backups {
                writeln!(
                    out,
                    "Merge backup left untouched at {}.",
                    display_path(account_home, &backup)
                )?;
            }
            Ok(())
        }
        Ok(report) => {
            writeln!(out, "Migration finished.")?;
            for line in clash_lines(account_home, &report.merge_clashes, 20) {
                writeln!(out, "{line}")?;
            }
            for backup in report.merge_backups {
                writeln!(
                    out,
                    "Merge backup at {}.",
                    display_path(account_home, &backup)
                )?;
            }
            Ok(())
        }
        Err(MigrationError::Running(processes)) => {
            writeln!(
                out,
                "Can't migrate while these are running: {}",
                format_running_processes(&processes).join(", ")
            )
        }
        Err(error) => {
            writeln!(
                out,
                "Migration failed: {}",
                display_migration_error(account_home, &error)
            )?;
            let direction = if rollback {
                MigrationDirection::Rollback
            } else {
                MigrationDirection::Forward
            };
            writeln!(
                out,
                "{}",
                failure_guidance(
                    launched_command_name(),
                    account_home,
                    status,
                    direction,
                    Some(&error),
                )
            )
        }
    }
}

fn finish_migration(
    prompt: &mut Prompt,
    paths: &MigrationPaths,
    view: &mut ProgressView,
    app_version: &str,
    run_update: impl FnOnce(&UpdateAction) -> UpdateRunOutcome,
) -> io::Result<Option<i32>> {
    let MigrationPaths { from, to } = paths;
    if view.is_rollback() {
        prompt.draw(|out| write_progress(out, from, to, view))?;
        prompt.leave_raw_mode()?;
        return Ok(None);
    }
    if view.include_npm_switch {
        view.npm_switch = StepState::Running { done: 0, total: 0 };
        prompt.draw(|out| write_progress(out, from, to, view))?;
        prompt.leave_raw_mode()?;
        let action = UpdateAction::SwitchNpmPackage {
            spec: app_version.into(),
        };
        match run_update(&action) {
            UpdateRunOutcome::Updated => {
                writeln!(prompt.out, "Done. Start Risso with `risso`.")?;
                return Ok(Some(0));
            }
            UpdateRunOutcome::Started => {
                writeln!(
                    prompt.out,
                    "Upgrade started. After Risso exits, the installer will finish and print its result in this window. Start Risso with `risso` afterwards."
                )?;
                return Ok(Some(0));
            }
            UpdateRunOutcome::Failed(code) => {
                let status =
                    code.map_or_else(String::new, |code| format!(" with exit code {code}"));
                writeln!(prompt.out, "The npm package switch failed{status}.")?;
            }
            UpdateRunOutcome::StartFailed(error) => {
                writeln!(
                    prompt.out,
                    "Could not start the npm package switch: {error}"
                )?;
            }
        }
        writeln!(prompt.out, "Run {}", action.command_display())?;
        prompt.enter_raw_mode()?;
        return wait_for_enter(prompt, |out| write!(out, "{PRESS_ENTER}"));
    }
    wait_for_enter(prompt, |out| {
        write_progress(out, from, to, view)?;
        write!(out, "\r\nDone. {PRESS_ENTER}")
    })
}

fn wait_for_enter(
    prompt: &mut Prompt,
    draw: impl Fn(&mut Vec<u8>) -> io::Result<()>,
) -> io::Result<Option<i32>> {
    let key = prompt.read_key(draw, |key| {
        is_quit_key(key) || plain_key(key, KeyCode::Enter)
    })?;
    prompt.leave_raw_mode()?;
    Ok(is_quit_key(key).then_some(QUIT))
}

type KeySource<'a> = dyn FnMut(Option<Duration>) -> io::Result<Option<Event>> + 'a;

struct Prompt<'a> {
    out: Box<dyn Write + 'a>,
    warnings: Box<dyn Write + 'a>,
    keys: Box<KeySource<'a>>,
    rows: u16,
    raw_mode: Option<RawModeGuard>,
    terminal: bool,
}

impl<'a> Prompt<'a> {
    fn new(
        out: impl Write + 'a,
        keys: impl FnMut(Option<Duration>) -> io::Result<Option<Event>> + 'a,
        terminal: bool,
    ) -> Self {
        Self {
            out: Box::new(out),
            warnings: Box::new(io::sink()),
            keys: Box::new(keys),
            rows: 0,
            raw_mode: None,
            terminal,
        }
    }

    fn enter_raw_mode(&mut self) -> io::Result<()> {
        if self.terminal {
            terminal::enable_raw_mode()?;
            self.raw_mode = Some(RawModeGuard);
        }
        Ok(())
    }

    fn leave_raw_mode(&mut self) -> io::Result<()> {
        let result = (|| {
            if self.terminal {
                queue!(self.out, cursor::MoveToColumn(0))?;
            }
            self.out.write_all(b"\r\n")?;
            self.out.flush()
        })();
        self.rows = 0;
        self.raw_mode.take();
        result
    }

    fn read_key(
        &mut self,
        draw: impl Fn(&mut Vec<u8>) -> io::Result<()>,
        accepts: impl Fn(KeyEvent) -> bool,
    ) -> io::Result<KeyEvent> {
        self.draw(&draw)?;
        loop {
            match (self.keys)(None)? {
                Some(Event::Key(key)) if key.kind != KeyEventKind::Release && accepts(key) => {
                    return Ok(key);
                }
                Some(Event::Resize(..)) => self.draw(&draw)?,
                Some(_) | None => {}
            }
        }
    }

    fn draw(&mut self, write_frame: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> io::Result<()> {
        let mut frame = Vec::new();
        write_frame(&mut frame)?;
        let text = std::str::from_utf8(&frame).map_err(io::Error::other)?;
        let text = normalize_frame_line_breaks(text);
        if !self.terminal {
            self.out.write_all(text.as_bytes())?;
            return self.out.write_all(b"\r\n");
        }
        let (columns, _) = terminal::size().unwrap_or((80, 24));
        let rows = frame_rows(&text, columns.max(1).into());
        let up = self.rows.saturating_sub(1);
        if up > 0 {
            queue!(self.out, cursor::MoveUp(up))?;
        }
        queue!(
            self.out,
            cursor::MoveToColumn(0),
            terminal::Clear(terminal::ClearType::FromCursorDown)
        )?;
        self.out.write_all(text.as_bytes())?;
        self.out.flush()?;
        self.rows = u16::try_from(rows).unwrap_or(u16::MAX);
        Ok(())
    }
}

fn frame_rows(text: &str, columns: usize) -> usize {
    text.split("\r\n")
        .map(|line| line.width().div_ceil(columns).max(1))
        .sum()
}

fn normalize_frame_line_breaks(text: &str) -> String {
    text.replace("\r\n", "\n").replace(['\r', '\n'], "\r\n")
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    #[cfg(unix)]
    use std::ffi::CString;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use orca_runtime::home_migration::{MigrationEvent, MigrationStep, RunningProcess};

    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(character: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL)
    }

    fn shift(character: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(character), KeyModifiers::SHIFT)
    }

    static PROCESS_LISTER_ENTERED: AtomicBool = AtomicBool::new(false);
    static PROCESS_LISTER_RELEASED: AtomicBool = AtomicBool::new(false);
    static MERGE_QUIT_LISTER_ENTERED: AtomicBool = AtomicBool::new(false);
    static MERGE_QUIT_LISTER_RELEASED: AtomicBool = AtomicBool::new(false);
    static PANICKING_PROCESS_LISTER_ENTERED: AtomicBool = AtomicBool::new(false);

    fn latched_no_processes() -> io::Result<Vec<(u32, String)>> {
        PROCESS_LISTER_ENTERED.store(true, Ordering::Release);
        while !PROCESS_LISTER_RELEASED.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        Ok(Vec::new())
    }

    fn latched_merge_quit_no_processes() -> io::Result<Vec<(u32, String)>> {
        MERGE_QUIT_LISTER_ENTERED.store(true, Ordering::Release);
        while !MERGE_QUIT_LISTER_RELEASED.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        Ok(Vec::new())
    }

    fn panicking_process_lister() -> io::Result<Vec<(u32, String)>> {
        PANICKING_PROCESS_LISTER_ENTERED.store(true, Ordering::Release);
        panic!("fixture process lister panic");
    }

    fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while !condition() {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    struct ProcessListerLatch {
        running: Arc<AtomicBool>,
        entered: &'static AtomicBool,
        released: &'static AtomicBool,
    }

    impl ProcessListerLatch {
        fn new(worker: &MigrationWorker) -> Self {
            Self::new_with_flags(worker, &PROCESS_LISTER_ENTERED, &PROCESS_LISTER_RELEASED)
        }

        fn new_with_flags(
            worker: &MigrationWorker,
            entered: &'static AtomicBool,
            released: &'static AtomicBool,
        ) -> Self {
            entered.store(false, Ordering::Release);
            released.store(false, Ordering::Release);
            Self {
                running: Arc::clone(&worker.running),
                entered,
                released,
            }
        }

        fn is_blocked(&self) -> bool {
            self.entered.load(Ordering::Acquire)
                && !self.released.load(Ordering::Acquire)
                && self.running.load(Ordering::Acquire)
        }

        fn release_and_wait(&self) -> bool {
            self.released.store(true, Ordering::Release);
            wait_until(Duration::from_secs(10), || {
                !self.running.load(Ordering::Acquire)
            })
        }
    }

    impl Drop for ProcessListerLatch {
        fn drop(&mut self) {
            let _ = self.release_and_wait();
        }
    }

    #[cfg(unix)]
    struct DirectoryMode {
        directory: fs::File,
        original: fs::Permissions,
    }

    #[cfg(unix)]
    impl DirectoryMode {
        fn set(path: &Path, mode: libc::mode_t) -> Self {
            use std::os::unix::fs::PermissionsExt;

            let directory = fs::File::open(path).unwrap();
            let original = directory.metadata().unwrap().permissions();
            let guard = Self {
                directory,
                original,
            };
            let path = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            assert_eq!(unsafe { libc::chmod(path.as_ptr(), mode) }, 0);
            assert_eq!(
                u64::from(guard.directory.metadata().unwrap().permissions().mode() & 0o777),
                u64::from(mode)
            );
            guard
        }

        fn assert_restored(self) {
            let directory = self.directory.try_clone().unwrap();
            let original = self.original.clone();
            drop(self);
            assert_eq!(
                directory.metadata().unwrap().permissions(),
                original,
                "fixture directory permissions were not restored"
            );
        }
    }

    #[cfg(unix)]
    impl Drop for DirectoryMode {
        fn drop(&mut self) {
            let _ = self.directory.set_permissions(self.original.clone());
        }
    }

    fn test_steps(direction: MigrationDirection) -> Vec<MigrationStep> {
        use MigrationStep::*;
        let mut steps = vec![CheckProcesses, MoveHome];
        if direction == MigrationDirection::Forward {
            steps.push(LinkLegacy);
        }
        steps.extend([RewriteSessionIndex, RewriteTaskSessions, Finish]);
        steps
    }

    fn no_processes() -> io::Result<Vec<(u32, String)>> {
        Ok(Vec::new())
    }

    fn wait_for_test_poll(timeout: Duration) {
        std::thread::sleep(timeout.min(Duration::from_millis(10)));
    }

    #[test]
    fn interact_error_drops_the_prompt_before_the_launch_warning() {
        struct PromptOutput<'a> {
            dropped: &'a Cell<bool>,
            writes: &'a std::cell::RefCell<Vec<Vec<u8>>>,
        }

        impl Write for PromptOutput<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.writes.borrow_mut().push(bytes.to_vec());
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl Drop for PromptOutput<'_> {
            fn drop(&mut self) {
                self.dropped.set(true);
            }
        }

        let account = Path::new("fixture");
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        let dropped = Cell::new(false);
        let writes = std::cell::RefCell::new(Vec::<Vec<u8>>::new());
        let prompt = Prompt::new(
            PromptOutput {
                dropped: &dropped,
                writes: &writes,
            },
            |_| Err(io::Error::other("key source failed")),
            false,
        );
        let mut warned = false;
        let worker = MigrationWorker::new(no_processes);
        let outcome = run_prompt(
            prompt,
            &worker,
            |prompt, worker| {
                interact(
                    &paths,
                    Some(PendingShape::Absent),
                    None,
                    "0.6.0",
                    prompt,
                    false,
                    worker,
                )
            },
            |error| {
                // The terminal prompt releases its raw mode guard when dropped.
                assert!(
                    dropped.get(),
                    "the prompt is still alive during the warning"
                );
                let writes = writes.borrow();
                assert!(
                    writes
                        .windows(2)
                        .any(|pair| pair[0] == b"\r\n" && pair[1] == b"\r\n"),
                    "leave_raw_mode must write a separate newline after the drawn frame"
                );
                assert_eq!(error.to_string(), "key source failed");
                warned = true;
            },
        );
        assert_eq!(outcome, None);
        assert!(warned);
    }

    fn one_running_process() -> io::Result<Vec<(u32, String)>> {
        Ok(vec![(4182, "risso".into())])
    }

    #[test]
    fn key_source_error_while_worker_runs_stops_startup() {
        let account = tempfile::tempdir().unwrap();
        let paths = MigrationPaths {
            from: account.path().join(".orca"),
            to: account.path().join(".risso"),
        };
        fs::create_dir(&paths.from).unwrap();
        let worker = MigrationWorker::new(latched_no_processes);
        let latch = ProcessListerLatch::new(&worker);
        let mut offer_sent = false;
        let prompt = Prompt::new(
            io::sink(),
            |timeout| match timeout {
                None if !offer_sent => {
                    offer_sent = true;
                    Ok(Some(Event::Key(key(KeyCode::Enter))))
                }
                Some(_) => {
                    if !wait_until(Duration::from_secs(10), || {
                        PROCESS_LISTER_ENTERED.load(Ordering::Acquire)
                    }) {
                        return Err(io::Error::other("process lister did not enter its latch"));
                    }
                    Err(io::Error::other("key source failed while worker runs"))
                }
                _ => Err(io::Error::other("unexpected key poll")),
            },
            false,
        );
        let mut warned = false;
        let outcome = run_prompt(
            prompt,
            &worker,
            |prompt, worker| {
                interact(
                    &paths,
                    Some(PendingShape::Absent),
                    None,
                    "0.6.0",
                    prompt,
                    false,
                    worker,
                )
            },
            |error| {
                assert_eq!(error.to_string(), "key source failed while worker runs");
                warned = true;
            },
        );
        assert!(latch.is_blocked(), "the lister must still hold the worker");
        assert_eq!(
            outcome,
            Some(1),
            "an active migration worker must stop startup"
        );
        assert!(warned);
        assert!(
            latch.release_and_wait(),
            "the worker must return before the temporary home is removed"
        );
    }

    #[test]
    fn key_source_error_after_worker_finishes_opens_startup() {
        let account = tempfile::tempdir().unwrap();
        let paths = MigrationPaths {
            from: account.path().join(".orca"),
            to: account.path().join(".risso"),
        };
        fs::create_dir(&paths.from).unwrap();
        let mut offer_sent = false;
        let prompt = Prompt::new(
            io::sink(),
            |timeout| match timeout {
                None if !offer_sent => {
                    offer_sent = true;
                    Ok(Some(Event::Key(key(KeyCode::Enter))))
                }
                None => Err(io::Error::other("key source failed after worker")),
                Some(_) => Ok(None),
            },
            false,
        );
        let mut warned = false;
        let worker = MigrationWorker::new(one_running_process);
        let outcome = run_prompt(
            prompt,
            &worker,
            |prompt, worker| {
                let result = interact(
                    &paths,
                    Some(PendingShape::Absent),
                    None,
                    "0.6.0",
                    prompt,
                    false,
                    worker,
                );
                assert!(
                    !worker.is_running(),
                    "worker state must clear before the blocked screen reads keys"
                );
                result
            },
            |error| {
                assert_eq!(error.to_string(), "key source failed after worker");
                warned = true;
            },
        );

        assert_eq!(
            outcome, None,
            "a finished worker leaves the home safe to open"
        );
        assert!(warned);
    }

    #[test]
    fn a_panicked_migration_worker_stops_startup_and_warns() {
        let account = tempfile::tempdir().unwrap();
        let paths = MigrationPaths {
            from: account.path().join(".orca"),
            to: account.path().join(".risso"),
        };
        fs::create_dir(&paths.from).unwrap();
        PANICKING_PROCESS_LISTER_ENTERED.store(false, Ordering::Release);
        let mut offer_sent = false;
        let prompt = Prompt::new(
            io::sink(),
            |timeout| match timeout {
                None if !offer_sent => {
                    offer_sent = true;
                    Ok(Some(Event::Key(key(KeyCode::Enter))))
                }
                Some(_) => {
                    assert!(wait_until(Duration::from_secs(10), || {
                        PANICKING_PROCESS_LISTER_ENTERED.load(Ordering::Acquire)
                    }));
                    Ok(None)
                }
                _ => Err(io::Error::other("unexpected key poll")),
            },
            false,
        );
        let worker = MigrationWorker::new(panicking_process_lister);
        let mut warning = None;

        let outcome = run_prompt(
            prompt,
            &worker,
            |prompt, worker| {
                interact(
                    &paths,
                    Some(PendingShape::Absent),
                    None,
                    "0.6.0",
                    prompt,
                    false,
                    worker,
                )
            },
            |error| warning = Some(error.to_string()),
        );

        assert_eq!(
            outcome,
            Some(1),
            "an unknown worker outcome must stop startup"
        );
        assert_eq!(
            warning.as_deref(),
            Some("migration worker stopped unexpectedly")
        );
        assert!(
            worker.is_running(),
            "a panicked worker must remain marked active"
        );
    }

    #[test]
    fn failed_screen_error_names_the_step_and_path() {
        let account = Path::new("/account");
        let from = account.join(".orca");
        let to = account.join(".risso");
        let error = MigrationError::PathIo {
            step: MigrationStep::MoveHome,
            path: to.join("config.toml"),
            error: io::Error::other("fixture failure"),
        };
        let mut output = Vec::new();
        write_failed(&mut output, &error, &from, &to).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "Migration failed: Move home at ~/.risso/config.toml: fixture failure"
        );
    }

    #[test]
    fn finish_screen_prefers_the_running_app_version_and_shows_done() {
        let account = Path::new("fixture");
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        for switch_npm in [false, true] {
            let mut output = Vec::new();
            let mut prompt = Prompt::new(
                &mut output,
                |_| Ok(Some(Event::Key(key(KeyCode::Enter)))),
                false,
            );
            let mut view = ProgressView::new(switch_npm, vec![MigrationStep::Finish], None);
            let result = finish_migration(&mut prompt, &paths, &mut view, "0.6.7", |action| {
                assert!(switch_npm);
                assert_eq!(
                    *action,
                    UpdateAction::SwitchNpmPackage {
                        spec: "0.6.7".into()
                    }
                );
                UpdateRunOutcome::Updated
            });
            assert_eq!(result.unwrap(), switch_npm.then_some(0));
            drop(prompt);
            let expected = if switch_npm {
                "Done. Start Risso with `risso`."
            } else {
                "Done. Press Enter to start Risso."
            };
            assert!(
                String::from_utf8(output)
                    .unwrap()
                    .lines()
                    .any(|line| line == expected)
            );
        }
    }

    #[test]
    fn started_npm_switch_explains_result_window_and_restart_command() {
        let account = Path::new("fixture");
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        let mut output = Vec::new();
        let mut prompt = Prompt::new(&mut output, |_| Ok(None), false);
        let mut view = ProgressView::new(true, vec![MigrationStep::Finish], None);

        let result = finish_migration(&mut prompt, &paths, &mut view, "0.6.0", |_| {
            UpdateRunOutcome::Started
        });

        assert_eq!(result.unwrap(), Some(0));
        drop(prompt);
        let text = String::from_utf8(output).unwrap();
        assert!(
            text.contains("Upgrade started. After Risso exits, the installer will finish and print its result in this window."),
            "{text}"
        );
        assert!(
            text.contains("Start Risso with `risso` afterwards."),
            "{text}"
        );
    }

    #[test]
    fn failed_npm_switch_prints_both_recovery_commands() {
        let account = Path::new("fixture");
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        let mut output = Vec::new();
        let mut prompt = Prompt::new(
            &mut output,
            |_| Ok(Some(Event::Key(key(KeyCode::Enter)))),
            false,
        );
        let mut view = ProgressView::new(true, vec![MigrationStep::Finish], None);

        assert_eq!(
            finish_migration(&mut prompt, &paths, &mut view, "0.6.0", |_| {
                UpdateRunOutcome::Failed(Some(1))
            })
            .unwrap(),
            None
        );
        drop(prompt);
        let text = String::from_utf8(output).unwrap();
        assert!(
            text.contains(
                "Run `npm install -g @blade-ai/risso@0.6`, then `npm uninstall -g @blade-ai/orca`"
            ),
            "{text}"
        );
    }

    #[test]
    fn read_key_ignores_release_events() {
        let mut events = [
            Event::Key(KeyEvent::new_with_kind(
                KeyCode::Enter,
                KeyModifiers::NONE,
                KeyEventKind::Release,
            )),
            Event::Key(key(KeyCode::Enter)),
        ]
        .into_iter();
        let mut prompt = Prompt::new(
            io::sink(),
            |_| {
                events
                    .next()
                    .map(Some)
                    .ok_or_else(|| io::Error::other("missing press"))
            },
            false,
        );
        assert_eq!(
            prompt.read_key(|_| Ok(()), |_| true).unwrap().kind,
            KeyEventKind::Press
        );
    }

    #[test]
    fn failed_screen_accepts_shift_and_caps_lock_ignores_other_modifiers_and_quits_on_ctrl_c_or_d()
    {
        for quit in [
            key(KeyCode::Char('q')),
            shift('q'),
            key(KeyCode::Char('Q')),
            shift('Q'),
        ] {
            assert!(
                failure_screen_key(quit),
                "failed screen must accept {quit:?}"
            );
            assert_eq!(failure_screen_continuation(quit), Some(1));
        }
        for quit in [ctrl('c'), ctrl('d'), ctrl('C'), ctrl('D')] {
            assert_eq!(failure_screen_continuation(quit), Some(1));
        }
        assert_eq!(failure_screen_continuation(key(KeyCode::Enter)), None);
        for ignored in [
            ctrl('q'),
            ctrl('Q'),
            KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::ALT),
        ] {
            assert!(!failure_screen_key(ignored));
        }
    }

    #[test]
    fn blocked_screen_accepts_shift_and_caps_lock_for_retry_and_launch() {
        for letter in ['r', 'R', 'l', 'L'] {
            for action in [key(KeyCode::Char(letter)), shift(letter)] {
                assert!(
                    blocked_screen_key(action),
                    "blocked screen must accept {action:?}"
                );
            }
            assert!(!blocked_screen_key(ctrl(letter)));
        }
    }

    #[test]
    fn offer_accepts_shift_and_caps_lock_ignores_other_modifiers_and_quits_on_ctrl_c_or_d() {
        for modified in [
            ctrl('j'),
            ctrl('k'),
            ctrl('J'),
            ctrl('K'),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
            KeyEvent::new(KeyCode::Char('!'), KeyModifiers::SHIFT),
            KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
        ] {
            assert_eq!(
                offer_key(OfferChoice::MigrateNow, modified),
                OfferKey::Ignore,
                "modified key {modified:?} must not operate the offer"
            );
        }
        for quit in [ctrl('c'), ctrl('d'), ctrl('C'), ctrl('D')] {
            assert_eq!(offer_key(OfferChoice::MigrateNow, quit), OfferKey::Quit);
        }
        for (letter, choice) in [
            ('j', OfferChoice::RemindLater),
            ('J', OfferChoice::RemindLater),
            ('k', OfferChoice::DontAskAgain),
            ('K', OfferChoice::DontAskAgain),
        ] {
            for movement in [key(KeyCode::Char(letter)), shift(letter)] {
                assert_eq!(
                    offer_key(OfferChoice::MigrateNow, movement),
                    OfferKey::Move(choice),
                    "the offer must move on {movement:?}"
                );
            }
        }
        for (digit, choice) in ['1', '2', '3'].into_iter().zip(OfferChoice::ALL) {
            assert_eq!(
                offer_key(OfferChoice::MigrateNow, shift(digit)),
                OfferKey::Choose(choice)
            );
        }
    }

    #[test]
    fn wait_for_enter_ignores_modified_enter_keys() {
        let reads = Cell::new(0);
        let mut events = [
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)),
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            Event::Key(key(KeyCode::Enter)),
        ]
        .into_iter();
        let mut prompt = Prompt::new(
            io::sink(),
            |_| {
                reads.set(reads.get() + 1);
                Ok(events.next())
            },
            false,
        );

        assert_eq!(wait_for_enter(&mut prompt, |_| Ok(())).unwrap(), None);
        assert_eq!(reads.get(), 4, "only plain Enter should confirm");
    }

    #[test]
    fn quit_outcome_running_processes_lists_each_process() {
        let mut output = Vec::new();
        write_quit_outcome(
            &mut output,
            Err(MigrationError::Running(vec![
                RunningProcess {
                    pid: 4182,
                    name: "orca".into(),
                },
                RunningProcess {
                    pid: 5120,
                    name: "risso".into(),
                },
                RunningProcess {
                    pid: 6384,
                    name: "orca-subagent-worker-task-1234".into(),
                },
            ])),
            Path::new("/account"),
            false,
            &MigrationStatus::NotNeeded,
        )
        .unwrap();

        assert_eq!(
            String::from_utf8(output).unwrap(),
            "Can't migrate while these are running: 4182  orca, 5120  risso, 6384  Risso background subagent worker task-1234\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn dont_ask_again_warning_names_the_refusing_home_and_future_prompt() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = tempfile::tempdir().unwrap();
        let paths = MigrationPaths {
            from: account.path().join(".orca"),
            to: account.path().join(".risso"),
        };
        fs::create_dir(&paths.from).unwrap();
        let permissions = DirectoryMode::set(&paths.from, 0o555);
        assert_eq!(
            choose_dont_ask_again(&paths),
            "warning: Risso couldn't save the \"Don't ask again\" choice at ~/.orca: create atomic temporary file in destination directory: Permission denied (os error 13). The prompt will show again at the next launch.\n"
        );
        permissions.assert_restored();
    }

    #[test]
    fn dont_ask_again_warning_names_the_blocked_marker_and_cause() {
        let account = tempfile::tempdir().unwrap();
        let paths = MigrationPaths {
            from: account.path().join(".orca"),
            to: account.path().join(".risso"),
        };
        fs::create_dir_all(paths.from.join(home_migration::DISMISSED_FILE)).unwrap();
        assert_eq!(
            choose_dont_ask_again(&paths),
            "warning: Risso couldn't save the \"Don't ask again\" choice at ~/.orca/.risso-migration-dismissed: destination exists and is not a regular file. The prompt will show again at the next launch.\n"
        );
    }

    fn choose_dont_ask_again(paths: &MigrationPaths) -> String {
        let mut warnings = Vec::new();
        let mut prompt = Prompt::new(
            io::sink(),
            |timeout| {
                assert!(timeout.is_none(), "dismissal should never start migration");
                Ok(Some(Event::Key(key(KeyCode::Char('3')))))
            },
            false,
        );
        prompt.warnings = Box::new(&mut warnings);
        assert_eq!(
            interact(
                paths,
                Some(PendingShape::Absent),
                None,
                "0.6.0",
                &mut prompt,
                false,
                &MigrationWorker::new(no_processes),
            )
            .unwrap(),
            None,
            "dismissal failure should allow launch"
        );
        drop(prompt);
        String::from_utf8(warnings).unwrap()
    }

    #[test]
    fn quit_outcome_permission_error_includes_recovery_guidance() {
        let account = Path::new("/account");
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        let status = MigrationStatus::NotNeeded;
        let error = MigrationError::PathIo {
            step: MigrationStep::MoveHome,
            path: paths.to,
            error: io::Error::new(io::ErrorKind::PermissionDenied, "permission denied"),
        };
        let mut output = Vec::new();
        write_quit_outcome(&mut output, Err(error), account, true, &status).unwrap();
        let command = launched_command_name();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            format!(
                "Migration failed: Move home at ~/.risso: permission denied\nFix the permissions of ~/.risso, then run `{command} migrate --rollback`.\n"
            )
        );
    }

    #[cfg(windows)]
    #[test]
    fn quit_outcome_windows_access_denied_includes_combined_guidance() {
        let account = Path::new(r"C:\account");
        let status = MigrationStatus::Incomplete {
            paths: MigrationPaths {
                from: account.join(".orca"),
                to: account.join(".risso"),
            },
            direction: MigrationDirection::Forward,
        };
        let kind = io::Error::from_raw_os_error(5).kind();
        let error = MigrationError::PathIo {
            step: MigrationStep::MoveHome,
            path: account.join(".risso"),
            error: io::Error::new(
                kind,
                orca_platform::PlatformError::Io {
                    kind,
                    raw_os_error: Some(5),
                    message: "fixture denied".into(),
                },
            ),
        };
        let mut output = Vec::new();
        write_quit_outcome(&mut output, Err(error), account, false, &status).unwrap();
        let command = launched_command_name();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            format!(
                "Migration failed: Move home at ~/.risso: fixture denied\nClose every Risso or Orca window, including any running as administrator, and any other program that uses files in the Orca or Risso home, or fix the permissions of ~/.risso, then run `{command} migrate` to continue.\n"
            )
        );
    }

    #[cfg(windows)]
    #[test]
    fn quit_outcome_windows_sharing_violation_only_advises_closing_programs() {
        let account = Path::new(r"C:\account");
        let status = MigrationStatus::Incomplete {
            paths: MigrationPaths {
                from: account.join(".orca"),
                to: account.join(".risso"),
            },
            direction: MigrationDirection::Forward,
        };
        let error = MigrationError::PathIo {
            step: MigrationStep::MoveHome,
            path: account.join(".risso"),
            error: io::Error::new(
                io::ErrorKind::PermissionDenied,
                orca_platform::PlatformError::Io {
                    kind: io::ErrorKind::PermissionDenied,
                    raw_os_error: Some(32),
                    message: "fixture sharing violation".into(),
                },
            ),
        };
        let mut output = Vec::new();
        write_quit_outcome(&mut output, Err(error), account, false, &status).unwrap();
        let command = launched_command_name();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            format!(
                "Migration failed: Move home at ~/.risso: fixture sharing violation\nClose every Risso or Orca window, including any running as administrator, and any other program that uses files in the Orca or Risso home, then run `{command} migrate` to continue.\n"
            )
        );
    }

    fn resumed_merge_fixture(account: &Path) -> MigrationPaths {
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        fs::create_dir(&paths.from).unwrap();
        fs::create_dir(&paths.to).unwrap();
        fs::write(paths.to.join(home_migration::HOME_MARKER_FILE), b"").unwrap();
        fs::write(paths.to.join("config.toml"), b"winner").unwrap();
        fs::write(paths.from.join("config.toml"), b"clash").unwrap();
        fs::write(paths.from.join("older-only"), b"move").unwrap();
        fs::write(
            paths.to.join(home_migration::JOURNAL_FILE),
            serde_json::json!({
                "from": &paths.from,
                "to": &paths.to,
                "direction": "Forward",
                "startedAtMs": 1,
                "merges": [{
                    "winner": "Risso",
                    "keepIndex": false,
                    "backup": null,
                    "clashes": [],
                    "walked": false,
                    "complete": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        paths
    }

    #[test]
    fn interact_handoff_uses_the_planned_backup_name() {
        let account = tempfile::tempdir().unwrap();
        let paths = resumed_merge_fixture(account.path());
        home_migration::set_test_backup_stamps(&paths.to, &["20261208-120000", "20261208-120001"]);
        let mut output = Vec::new();
        let mut prompt = Prompt::new(
            &mut output,
            |timeout| match timeout {
                Some(timeout) => {
                    wait_for_test_poll(timeout);
                    Ok(None)
                }
                None => Ok(Some(Event::Key(key(KeyCode::Enter)))),
            },
            false,
        );
        let result = interact(
            &paths,
            None,
            Some(MigrationDirection::Forward),
            "0.6.0",
            &mut prompt,
            false,
            &MigrationWorker::new(no_processes),
        );
        drop(prompt);
        home_migration::set_test_backup_stamps(&paths.to, &[]);

        assert_eq!(result.unwrap(), None);
        let text = String::from_utf8(output).unwrap();
        let expected = "~/.risso/merge-backups/20261208-120000";
        assert!(
            text.contains(&format!("Back up remaining entries in {expected}.")),
            "{text}"
        );
        assert!(
            text.contains(&format!("Merge backup at {expected}.")),
            "{text}"
        );
        assert_eq!(
            fs::read(
                paths
                    .to
                    .join("merge-backups")
                    .join("20261208-120000")
                    .join("config.toml")
            )
            .unwrap(),
            b"clash"
        );
    }

    #[test]
    fn quitting_during_a_merge_clears_the_plan_and_reports_the_backup() {
        let account = tempfile::tempdir().unwrap();
        let paths = resumed_merge_fixture(account.path());
        let mut output = Vec::new();
        let worker = MigrationWorker::new(latched_merge_quit_no_processes);
        let latch = ProcessListerLatch::new_with_flags(
            &worker,
            &MERGE_QUIT_LISTER_ENTERED,
            &MERGE_QUIT_LISTER_RELEASED,
        );
        let mut quit_sent = false;
        let mut prompt = Prompt::new(
            &mut output,
            |timeout| {
                let timeout = timeout.expect("quitting should continue polling the worker");
                if !quit_sent {
                    wait_for_test_poll(timeout);
                    assert!(wait_until(Duration::from_secs(10), || {
                        MERGE_QUIT_LISTER_ENTERED.load(Ordering::Acquire)
                    }));
                    quit_sent = true;
                    return Ok(Some(Event::Key(ctrl('c'))));
                }
                if MERGE_QUIT_LISTER_RELEASED.load(Ordering::Acquire) {
                    return Ok(None);
                }
                assert!(
                    latch.is_blocked(),
                    "the worker must wait after Ctrl+C, entered={}, released={}, running={}",
                    MERGE_QUIT_LISTER_ENTERED.load(Ordering::Acquire),
                    MERGE_QUIT_LISTER_RELEASED.load(Ordering::Acquire),
                    worker.is_running()
                );
                MERGE_QUIT_LISTER_RELEASED.store(true, Ordering::Release);
                Ok(None)
            },
            false,
        );
        let result = interact(
            &paths,
            None,
            Some(MigrationDirection::Forward),
            "0.6.0",
            &mut prompt,
            false,
            &worker,
        )
        .unwrap();
        drop(prompt);
        assert!(latch.release_and_wait(), "migration worker must finish");

        assert_eq!(result, Some(QUIT));
        assert!(quit_sent);
        let text = String::from_utf8(output).unwrap();
        let (before, final_frame) = text.rsplit_once("Finishing the migration\r\n").unwrap();
        assert!(before.contains(QUITTING), "{text}");
        assert!(!final_frame.contains("Press Ctrl+C again"), "{final_frame}");
        assert!(
            before.contains("Back up remaining entries in ~/.risso/merge-backups/"),
            "{text}"
        );
        assert!(
            !final_frame.contains("Back up remaining entries in "),
            "{final_frame}"
        );
        assert!(final_frame.contains("Migration finished."), "{final_frame}");
        assert!(
            final_frame.contains("Clash: config.toml saved at ~/.risso/merge-backups/"),
            "{final_frame}"
        );
        assert!(
            final_frame.contains("Merge backup at ~/.risso/merge-backups/"),
            "{final_frame}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn incomplete_case_a_plan_error_screen_continues_after_enter() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let account = tempfile::tempdir().unwrap();
        let paths = MigrationPaths {
            from: account.path().join(".orca"),
            to: account.path().join(".risso"),
        };
        fs::create_dir_all(paths.from.join("private")).unwrap();
        let blocked = paths.to.join("private");
        fs::create_dir_all(&blocked).unwrap();
        fs::write(blocked.join("data"), b"loser").unwrap();
        fs::write(
            paths.from.join(home_migration::JOURNAL_FILE),
            serde_json::json!({
                "from": &paths.from,
                "to": &paths.to,
                "direction": "Forward",
                "startedAtMs": 1,
                "merges": [{
                    "winner": "Orca",
                    "keepIndex": false,
                    "backup": null,
                    "clashes": [],
                    "walked": false,
                    "complete": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        let permissions = DirectoryMode::set(&blocked, 0o000);
        let mut output = Vec::new();
        let mut prompt = Prompt::new(
            &mut output,
            |timeout| {
                assert!(
                    timeout.is_none(),
                    "a plan error should stop before starting the worker"
                );
                Ok(Some(Event::Key(key(KeyCode::Enter))))
            },
            false,
        );
        let result = interact(
            &paths,
            None,
            Some(MigrationDirection::Forward),
            "0.6.0",
            &mut prompt,
            false,
            &MigrationWorker::new(no_processes),
        );
        drop(prompt);

        assert_eq!(result.unwrap(), None);
        let text = String::from_utf8(output).unwrap();
        assert!(text.starts_with("Finishing the migration"), "{text}");
        let failure = text
            .lines()
            .find(|line| line.starts_with("Migration failed:"))
            .unwrap();
        assert!(
            failure.starts_with("Migration failed: Merge homes at ~/.risso/private:"),
            "{text}"
        );
        assert_eq!(failure.matches("~/.risso/private").count(), 1, "{text}");
        assert!(
            text.contains("Fix the permissions of ~/.risso/private"),
            "{text}"
        );
        assert!(
            text.contains("Press Enter to continue or q to quit."),
            "{text}"
        );
        assert!(paths.from.join(home_migration::JOURNAL_FILE).is_file());
        permissions.assert_restored();
    }

    #[test]
    fn finish_screens_show_result_backups_and_clashes_without_planning_text() {
        let account = Path::new("/account");
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        let backup = paths.to.join("merge-backups").join("20261208-120000");
        let mut view = ProgressView::new(false, Vec::new(), None);
        view.planned_backup = Some(backup.clone());
        let mut before = Vec::new();
        write_progress(&mut before, &paths.from, &paths.to, &view).unwrap();
        let before = String::from_utf8(before).unwrap();
        assert!(
            before.contains("Back up remaining entries in ~/.risso/merge-backups/20261208-120000")
        );

        view.planned_backup = None;
        view.merge_backups = vec![backup.clone()];
        view.merge_clashes = vec![orca_runtime::home_migration::MergeClash {
            relative_path: PathBuf::from("config.toml"),
            backup_path: backup.join("config.toml"),
        }];
        let mut after = Vec::new();
        write_progress(&mut after, &paths.from, &paths.to, &view).unwrap();
        let after = String::from_utf8(after).unwrap();
        assert!(!after.contains("Back up remaining entries in"), "{after}");
        assert!(
            after.contains("Merge backup at ~/.risso/merge-backups/20261208-120000"),
            "{after}"
        );
        assert!(
            after.contains(
                "Clash: config.toml saved at ~/.risso/merge-backups/20261208-120000/config.toml"
            ),
            "{after}"
        );

        let mut rollback = ProgressView::new(false, Vec::new(), Some(MigrationDirection::Rollback));
        rollback.planned_backup = Some(backup);
        let mut rollback_text = Vec::new();
        write_progress(&mut rollback_text, &paths.from, &paths.to, &rollback).unwrap();
        assert!(
            !String::from_utf8(rollback_text)
                .unwrap()
                .contains("Back up remaining entries")
        );
    }

    #[test]
    fn resumed_merge_records_the_planned_backup_before_the_walk() {
        let account = tempfile::tempdir().unwrap();
        let paths = resumed_merge_fixture(account.path());
        let journal_path = paths.to.join(home_migration::JOURNAL_FILE);
        let preparation = home_migration::migration_preparation(&paths).unwrap();
        let planned_backup = preparation.backup.unwrap();
        let mut observed_backup = None;
        let report = home_migration::migrate_with_backup(
            &paths,
            no_processes,
            Some(&planned_backup),
            &mut |event| {
                if matches!(
                    event,
                    MigrationEvent::StepStarted(MigrationStep::MergeHomes)
                ) {
                    let journal: serde_json::Value =
                        serde_json::from_slice(&fs::read(&journal_path).unwrap()).unwrap();
                    observed_backup = journal["merges"][0]["backup"].as_str().map(PathBuf::from);
                }
            },
        )
        .unwrap();

        assert_eq!(observed_backup.as_deref(), Some(planned_backup.as_path()));
        assert_eq!(report.merge_backups, [planned_backup]);
    }

    #[test]
    fn offer_keys_move_choose_and_quit() {
        use OfferChoice::*;
        assert_eq!(
            offer_key(MigrateNow, key(KeyCode::Down)),
            OfferKey::Move(RemindLater)
        );
        assert_eq!(
            offer_key(MigrateNow, key(KeyCode::Up)),
            OfferKey::Move(DontAskAgain)
        );
        assert_eq!(
            offer_key(RemindLater, key(KeyCode::Char('k'))),
            OfferKey::Move(MigrateNow)
        );
        assert_eq!(
            offer_key(RemindLater, key(KeyCode::Enter)),
            OfferKey::Choose(RemindLater)
        );
        assert_eq!(
            offer_key(MigrateNow, key(KeyCode::Char('3'))),
            OfferKey::Choose(DontAskAgain)
        );
        assert_eq!(
            offer_key(MigrateNow, key(KeyCode::Esc)),
            OfferKey::Choose(RemindLater)
        );
        assert_eq!(offer_key(MigrateNow, ctrl('c')), OfferKey::Quit);
        assert_eq!(offer_key(MigrateNow, ctrl('d')), OfferKey::Quit);
    }

    #[test]
    fn offer_screen_text() {
        let mut out = Vec::new();
        write_offer(
            &mut out,
            Path::new("~/.orca"),
            Path::new("~/.risso"),
            PendingShape::Absent,
            OfferChoice::MigrateNow,
            "orca",
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Orca is now Risso."));
        assert!(text.contains("> 1. Migrate now"));
        assert!(text.contains("  2. Remind me next time"));
        assert!(text.contains("  3. Don't ask again (run `orca migrate` any time)"));
        assert!(!text.replace("\r\n", "").contains('\n'));
        assert!(text.contains("\r\n"));
    }

    #[test]
    fn legacy_launch_notes_cover_bridge_and_path_states() {
        let cases = [
            (false, false, "Risso installer"),
            (false, true, "use `risso` from now on"),
            (true, false, "npm install -g @blade-ai/risso@0.6"),
            (true, true, "use `risso` from now on"),
        ];
        for (bridge, on_path, expected) in cases {
            assert!(legacy_launch_note(bridge, on_path).contains(expected));
        }
        assert_eq!(
            legacy_launch_note(true, false),
            "note: Orca is now Risso. `orca` keeps working through 0.6.x; to switch to `risso`, run `npm install -g @blade-ai/risso@0.6`, then `npm uninstall -g @blade-ai/orca`."
        );
    }

    #[test]
    fn failure_screen_uses_the_recovery_command_for_each_state() {
        let account = Path::new("/fixture");
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        let mk_incomplete = |direction| MigrationStatus::Incomplete {
            paths: paths.clone(),
            direction,
        };
        let cases = [
            (
                MigrationStatus::Pending(paths.clone(), PendingShape::Absent),
                "Close programs that use either home, resolve the error above, then run `orca migrate`.",
            ),
            (
                MigrationStatus::Dismissed(paths.clone(), PendingShape::Absent),
                "Close programs that use either home, resolve the error above, then run `orca migrate`.",
            ),
            (
                mk_incomplete(MigrationDirection::Forward),
                "Resolve the error above, then run `orca migrate` to continue.",
            ),
            (
                mk_incomplete(MigrationDirection::Rollback),
                "Resolve the error above, then run `orca migrate --rollback` to continue.",
            ),
        ];
        let error = MigrationError::Io {
            step: MigrationStep::MoveHome,
            error: io::Error::other("fixture error"),
        };
        for (status, expected) in cases {
            let mut out = Vec::new();
            let resume = match &status {
                MigrationStatus::Incomplete { direction, .. } => Some(*direction),
                _ => None,
            };
            let view = ProgressView::new(false, test_steps(MigrationDirection::Forward), resume);
            let guidance = failure_guidance(
                "orca",
                account,
                &status,
                resume.unwrap_or(MigrationDirection::Forward),
                Some(&error),
            );
            write_failure_screen(
                &mut out,
                &paths,
                &view,
                &error,
                &["~/.orca".into()],
                &guidance,
            )
            .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(
                text.contains(&format!("\r\n{expected}\r\nPress Enter")),
                "{text}"
            );
        }
    }

    #[test]
    fn conflict_launch_note_is_only_shown_for_conflict() {
        let account = Path::new("/fixture");
        let paths = MigrationPaths {
            from: account.join(".orca"),
            to: account.join(".risso"),
        };
        for status in [
            MigrationStatus::NotNeeded,
            MigrationStatus::Pending(paths.clone(), PendingShape::Absent),
            MigrationStatus::Dismissed(paths.clone(), PendingShape::Absent),
            MigrationStatus::Incomplete {
                paths: paths.clone(),
                direction: MigrationDirection::Forward,
            },
            MigrationStatus::Incomplete {
                paths: paths.clone(),
                direction: MigrationDirection::Rollback,
            },
        ] {
            assert!(conflict_launch_note("orca", &status).is_none());
        }
        let text = conflict_launch_note("orca", &MigrationStatus::Conflict(paths)).unwrap();
        assert!(text.contains("Your Orca data is in ~/.orca"));
        assert!(text.contains("run `orca migrate`"));
    }

    #[test]
    fn progress_view_follows_events() {
        let mut view = ProgressView::new(false, test_steps(MigrationDirection::Forward), None);
        view.apply(&MigrationEvent::StepStarted(MigrationStep::CheckProcesses));
        view.apply(&MigrationEvent::StepFinished(MigrationStep::CheckProcesses));
        view.apply(&MigrationEvent::StepStarted(
            MigrationStep::RewriteSessionIndex,
        ));
        view.apply(&MigrationEvent::Progress {
            step: MigrationStep::RewriteSessionIndex,
            done: 812,
            total: 1630,
        });
        let mut out = Vec::new();
        write_progress(&mut out, Path::new("~/.orca"), Path::new("~/.risso"), &view).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("✓ Check processes"));
        assert!(text.contains("▸ Update session index"));
        assert!(text.contains("812/1630"));
        assert!(!text.contains("Switch npm package"));
        assert!(!text.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn running_steps_without_counts_show_only_the_step_and_marker() {
        let mut output = Vec::new();
        write_step(
            &mut output,
            "Check processes",
            &StepState::Running { done: 0, total: 0 },
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "\r\n  ▸ Check processes"
        );
    }

    #[test]
    fn npm_switch_row_only_for_bridge_installs() {
        let view = ProgressView::new(true, test_steps(MigrationDirection::Forward), None);
        let mut out = Vec::new();
        write_progress(&mut out, Path::new("~/.orca"), Path::new("~/.risso"), &view).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Switch npm package to @blade-ai/risso"));
        assert!(!text.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn progress_bar_is_bounded() {
        assert_eq!(progress_bar(0, 0, 10), "[░░░░░░░░░░]");
        assert_eq!(progress_bar(5, 10, 10), "[█████░░░░░]");
        assert_eq!(progress_bar(12, 10, 10), "[██████████]");
    }

    #[test]
    fn blocked_screen_lists_processes_and_keys() {
        let mut out = Vec::new();
        write_blocked(
            &mut out,
            &[RunningProcess {
                pid: 4182,
                name: "orca".into(),
            }],
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("4182  orca"));
        assert!(text.contains("press r to retry or l to do it later"));
        assert!(!text.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn completed_checklist_marks_unstarted_and_failed_steps() {
        // Build paths with join and display so this test uses the native separators on Windows.
        let account = Path::new("/account");
        let from = account.join(".orca");
        let to = account.join(".risso");
        let account_display = account.display().to_string();
        let mut view = ProgressView::new(
            false,
            test_steps(MigrationDirection::Forward),
            Some(MigrationDirection::Forward),
        );
        view.apply(&MigrationEvent::StepStarted(MigrationStep::LinkLegacy));
        view.apply(&MigrationEvent::Warning {
            step: MigrationStep::LinkLegacy,
            message: format!("could not link {} to {}", from.display(), to.display()),
        });
        view.apply(&MigrationEvent::StepFinished(MigrationStep::LinkLegacy));
        view.finish();
        let mut out = Vec::new();
        write_progress(&mut out, &from, &to, &view).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("Finishing the migration\r\n"));
        assert!(text.contains("- Move home"));
        assert!(text.contains("✗ Link legacy home"));
        assert!(text.contains("Warning: could not link ~/.orca to ~/.risso"));
        assert!(!text.contains(account_display.as_str()));
        assert!(!text.contains("0/0"));
        assert!(!text.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn rollback_checklist_uses_the_recorded_direction() {
        let view = ProgressView::new(
            false,
            test_steps(MigrationDirection::Rollback),
            Some(MigrationDirection::Rollback),
        );
        let mut out = Vec::new();
        write_progress(&mut out, Path::new("~/.orca"), Path::new("~/.risso"), &view).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("Finishing the rollback\r\n"));
        assert!(text.contains("Move home"));
        assert!(!text.contains("Link legacy home"));
        assert!(!text.contains("Switch npm package"));
        assert!(!text.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn wrapped_frame_rows_include_blank_lines_and_wide_characters() {
        assert_eq!(frame_rows("✓ row\r\n\r\n界界界", 4), 5);
        assert_eq!(frame_rows("abcd\r\nabcd", 4), 2);
        let mut output = Vec::new();
        let mut prompt = Prompt::new(&mut output, |_| Ok(None), false);
        prompt
            .draw(|out| write!(out, "first\r\nsecond\nthird\rfourth"))
            .unwrap();
        drop(prompt);
        let normalized = String::from_utf8(output).unwrap();
        assert_eq!(normalized, "first\r\nsecond\r\nthird\r\nfourth\r\n");
        assert_eq!(frame_rows(normalized.trim_end_matches("\r\n"), 80), 4);
    }
}
