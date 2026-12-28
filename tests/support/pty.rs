#![allow(dead_code)]
#![cfg(unix)]
//! `risso`'s TUI on a terminal of its own, for the `e2e` tests on Unix.
//!
//! [`Tui`] starts the binary on a pseudo-terminal of 120 columns and 40 rows,
//! types into it as a person does and rebuilds the screen from what the TUI
//! draws, so a test waits for text on the screen, never for time to pass.
//!
//! The terminal plumbing under `Tui` (`PtyProcess`, `open_pty`, the screen
//! reconstruction and the screen waits) is copied from
//! `tests/tui_pty_contract.rs`, which is to move onto this file. Its
//! `--provider mock` spawns are left out, and so are its edits of the
//! environment: [`TestEnv::command`] owns the environment here.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::risso::TestEnv;
use crate::scripted_model::ScriptedModel;

/// The terminal's width.
const COLUMNS: u16 = 120;
/// The terminal's height.
const ROWS: u16 = 40;
/// How long a wait for the screen may take before its test fails.
const SCREEN_LIMIT: Duration = Duration::from_secs(10);
/// How long the TUI may take to show its first screen: on macOS the first
/// launch of the binary from a test process stalls about 5 s in a security
/// check, and parallel tests slow the start further.
const START_LIMIT: Duration = Duration::from_secs(20);
/// How long one wait for output lasts before the TUI's exit is checked.
const POLL: Duration = Duration::from_millis(250);
/// How long the TUI may take to exit once its terminal has closed, and how
/// long the last output of an exited TUI is read for a failure message.
const EXIT_LIMIT: Duration = Duration::from_secs(5);
/// How many times `exit` presses Ctrl+C before it gives up.
const CTRL_C_LIMIT: usize = 4;

/// What a new workspace shows before its first run.
const WORKSPACE_REVIEW: &str = "review this workspace security boundary";
/// The empty composer's placeholder.
const COMPOSER_PLACEHOLDER: &str = "Message Risso";
/// The end of the activity line while a turn runs:
/// ` ⠋ Running 3s · thinking · Esc interrupt`.
const TURN_RUNNING: &str = "Esc interrupt";
/// What the first Ctrl+C says when no turn runs; a second one within 2 s
/// quits.
const QUIT_NOTICE: &str = "Press Ctrl+C again to quit.";
/// The byte a terminal sends for Ctrl+C.
const CTRL_C: &[u8] = b"\x03";
/// The byte a terminal sends for Enter.
const ENTER: &[u8] = b"\r";

impl TestEnv {
    /// `risso --base-url <model>` with no prompt, in the workspace, on a
    /// terminal of its own: the TUI as a person opens it, in its default
    /// mode.
    pub fn tui(&self, model: &ScriptedModel) -> Tui {
        let mut command = self.command();
        command.arg("--base-url").arg(model.url());
        Tui::spawn(command)
    }
}

/// The TUI on a terminal of its own, and everything it has drawn.
pub struct Tui {
    process: PtyProcess,
    /// The bytes the TUI wrote to its terminal so far.
    output: Vec<u8>,
}

impl Tui {
    /// Starts `command` on a new terminal of 120 columns and 40 rows, with
    /// `TERM=xterm-256color`. The environment is otherwise the command's.
    pub fn spawn(command: Command) -> Tui {
        let process = PtyProcess::spawn(command)
            .unwrap_or_else(|error| panic!("start the TUI on a terminal: {error}"));
        Tui {
            process,
            output: Vec::new(),
        }
    }

    /// Accepts the review a new workspace gets before its first run: waits
    /// for it, presses Enter, and waits until it has given way to the empty
    /// composer.
    pub fn accept_workspace_review(&mut self) {
        self.wait_within(START_LIMIT, "the workspace review", |screen| {
            screen.contains(WORKSPACE_REVIEW)
        });
        self.process
            .write(ENTER)
            .expect("press Enter on the workspace review");
        self.wait_until("the empty composer after the review", |screen| {
            !screen.contains(WORKSPACE_REVIEW) && screen.contains(COMPOSER_PLACEHOLDER)
        });
    }

    /// Sends a message as a person does: waits until no turn runs and the
    /// composer is empty, types `text`, then presses Enter.
    pub fn type_line(&mut self, text: &str) {
        self.wait_until_idle();
        self.process
            .write(format!("{text}\r").as_bytes())
            .unwrap_or_else(|error| panic!("type {text:?} into the TUI: {error}"));
    }

    /// Writes Esc immediately, skipping the wait for an idle TUI in [`type_line`](Self::type_line).
    pub fn press_escape(&mut self) {
        self.process.write(b"\x1b").expect("press Esc in the TUI");
    }

    /// Waits until the screen shows `text` and returns the screen. Panics
    /// with the screen when it does not within 10 s, or when the TUI exits
    /// first.
    pub fn wait_for(&mut self, text: &str) -> String {
        self.wait_until(&format!("{text:?}"), |screen| screen.contains(text))
    }

    /// Waits until `matches` holds for the screen and returns the screen.
    /// Panics with the screen when it does not within 10 s, or when the TUI
    /// exits first; `what` names what was awaited.
    pub fn wait_until(&mut self, what: &str, matches: impl Fn(&str) -> bool) -> String {
        self.wait_within(SCREEN_LIMIT, what, matches)
    }

    /// Quits as a person does once no turn runs: Ctrl+C until the TUI exits,
    /// then asserts that its exit code is 130. The first Ctrl+C shows "Press
    /// Ctrl+C again to quit." and the next one within 2 s quits; one that
    /// comes later shows the notice again.
    pub fn exit(mut self) {
        self.wait_until_idle();
        for _ in 0..CTRL_C_LIMIT {
            self.process.drain_output(&mut self.output);
            let start = self.output.len();
            // A failed write means the terminal has closed: the TUI has ended,
            // and `watch` says how.
            let _ = self.process.write(CTRL_C);
            let ended = self.watch(
                SCREEN_LIMIT,
                &format!("{QUIT_NOTICE:?} after Ctrl+C"),
                |output| contains_rendered_text(&output[start..], QUIT_NOTICE),
            );
            if let Err(status) = ended {
                if status.code() != Some(130) {
                    self.read_rest();
                    panic!(
                        "the TUI exited ({status}) after Ctrl+C, not with code 130; the \
                         screen:\n{}",
                        reconstruct_screen(&self.output)
                    );
                }
                return;
            }
        }
        panic!(
            "the TUI was still running after {CTRL_C_LIMIT} presses of Ctrl+C; the screen:\n{}",
            reconstruct_screen(&self.output)
        );
    }

    /// Waits until no turn runs and the composer is empty.
    fn wait_until_idle(&mut self) {
        self.wait_until("an idle TUI with an empty composer", |screen| {
            screen.contains(COMPOSER_PLACEHOLDER) && !screen.contains(TURN_RUNNING)
        });
    }

    /// Waits until `matches` holds for the screen and returns the screen.
    /// Panics with the screen when `limit` passes first or the TUI exits
    /// first; `what` names what was awaited.
    fn wait_within(
        &mut self,
        limit: Duration,
        what: &str,
        matches: impl Fn(&str) -> bool,
    ) -> String {
        match self.watch(limit, what, |output| matches(&reconstruct_screen(output))) {
            Ok(()) => reconstruct_screen(&self.output),
            Err(status) => {
                self.read_rest();
                panic!(
                    "the TUI exited ({status}) before the screen showed {what}; the screen:\n{}",
                    reconstruct_screen(&self.output)
                )
            }
        }
    }

    /// Waits until `done` holds for the output, `Ok`, or until the TUI exits,
    /// `Err` with its exit status. Panics with the screen when neither
    /// happens within `limit`; `what` names what was awaited.
    fn watch(
        &mut self,
        limit: Duration,
        what: &str,
        done: impl Fn(&[u8]) -> bool,
    ) -> Result<(), ExitStatus> {
        let deadline = Instant::now() + limit;
        loop {
            if done(&self.output) {
                return Ok(());
            }
            if let Some(status) = self
                .process
                .try_wait()
                .expect("check whether the TUI has exited")
            {
                return Err(status);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "the screen did not show {what} within {limit:?}; the screen:\n{}",
                reconstruct_screen(&self.output)
            );
            if !self.receive(remaining.min(POLL)) {
                // The terminal has closed, as the TUI's exit closes it.
                self.process.wait_for_exit(EXIT_LIMIT);
            }
        }
    }

    /// Adds what the TUI draws within `timeout`, and what came with it, to
    /// the output. False once its terminal has closed and all of its output
    /// has been read.
    fn receive(&mut self, timeout: Duration) -> bool {
        match self.process.next_output(timeout) {
            Ok(chunk) => {
                self.output.extend_from_slice(&chunk);
                self.process.drain_output(&mut self.output);
                true
            }
            Err(RecvTimeoutError::Timeout) => true,
            Err(RecvTimeoutError::Disconnected) => false,
        }
    }

    /// Reads what an exited TUI drew last, for a failure message: until its
    /// terminal closes, which a process holding it can delay, at most
    /// `EXIT_LIMIT`.
    fn read_rest(&mut self) {
        let deadline = Instant::now() + EXIT_LIMIT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || !self.receive(remaining.min(POLL)) {
                return;
            }
        }
    }
}

pub struct PtyProcess {
    child: Option<Child>,
    writer: Option<File>,
    reader: Option<JoinHandle<()>>,
    output_rx: Receiver<Vec<u8>>,
    /// Stops the reader, which then closes its end of the terminal.
    stop_reading: Arc<AtomicBool>,
}

impl PtyProcess {
    /// Runs `command` on a terminal of its own, 120 columns by 40 rows, with
    /// `TERM=xterm-256color`; the rest of its environment is the caller's.
    pub fn spawn(mut command: Command) -> io::Result<Self> {
        let (master, slave) = open_pty(COLUMNS, ROWS)?;
        let stdout = duplicate_fd(&slave)?;
        let stderr = duplicate_fd(&slave)?;
        let writer = File::from(duplicate_fd(&master)?);
        let mut terminal_reader = File::from(master);
        let stdin = File::from(slave);

        let child = command
            .env("TERM", "xterm-256color")
            .stdin(Stdio::from(stdin))
            .stdout(Stdio::from(File::from(stdout)))
            .stderr(Stdio::from(File::from(stderr)))
            .spawn()?;

        let (output_tx, output_rx) = mpsc::channel();
        let stop_reading = Arc::new(AtomicBool::new(false));
        let reader = std::thread::spawn({
            let stop_reading = Arc::clone(&stop_reading);
            move || {
                let mut buffer = [0_u8; 4096];
                // It waits for output a little at a time, so that `hang_up`
                // can stop it while the TUI still runs.
                while !stop_reading.load(Ordering::SeqCst) {
                    if !readable(&terminal_reader, Duration::from_millis(25)) {
                        continue;
                    }
                    match terminal_reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => {
                            if output_tx.send(buffer[..read].to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
                        Err(error) => panic!("read TUI PTY: {error}"),
                    }
                }
            }
        });

        Ok(Self {
            child: Some(child),
            writer: Some(writer),
            reader: Some(reader),
            output_rx,
            stop_reading,
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.as_ref().expect("PTY child remains owned").id()
    }

    pub fn sigterm(&self) {
        self.signal(libc::SIGTERM);
    }

    /// Sends `signal` to the TUI, as `kill` does.
    pub fn signal(&self, signal: libc::c_int) {
        let pid = libc::pid_t::try_from(self.pid()).expect("the TUI's pid");
        assert_eq!(
            unsafe { libc::kill(pid, signal) },
            0,
            "send signal {signal} to the TUI"
        );
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        let master = self.writer.as_ref().ok_or(io::ErrorKind::BrokenPipe)?;
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) } == -1 {
            return Err(io::Error::last_os_error());
        }
        // The TUI uses the slave for I/O without acquiring it as a
        // controlling terminal, so the resize needs an explicit wakeup.
        let pid = libc::pid_t::try_from(self.pid()).expect("the TUI's pid");
        if unsafe { libc::kill(pid, libc::SIGWINCH) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "PTY writer is closed"))?;
        writer.write_all(bytes)?;
        writer.flush()
    }

    pub fn receive_output(&self, timeout: Duration) -> Option<Vec<u8>> {
        self.output_rx.recv_timeout(timeout).ok()
    }

    /// Like `receive_output`, but tells a wait that ended because the
    /// terminal has closed, and all of its output was taken, from one that
    /// ran out of time.
    pub fn next_output(&self, timeout: Duration) -> Result<Vec<u8>, RecvTimeoutError> {
        self.output_rx.recv_timeout(timeout)
    }

    pub fn drain_output(&self, output: &mut Vec<u8>) {
        output.extend(self.output_rx.try_iter().flatten());
    }

    pub fn wait_for_exit(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self
                .child
                .as_mut()
                .expect("PTY child remains owned")
                .try_wait()
                .expect("poll TUI process")
            {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "TUI did not exit within {timeout:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child
            .as_mut()
            .expect("PTY child remains owned")
            .try_wait()
    }

    pub fn close_io_and_join(&mut self) {
        self.writer.take();
        if let Some(reader) = self.reader.take() {
            reader.join().expect("join PTY reader");
        }
    }

    /// Closes the terminal from this end while the TUI runs, as closing its
    /// window does: stops reading it and closes every descriptor of the
    /// PTY's master, so the TUI's reads end and its writes fail. What it
    /// writes from then on is lost.
    pub fn hang_up(&mut self) {
        self.stop_reading.store(true, Ordering::SeqCst);
        self.writer.take();
        if let Some(reader) = self.reader.take() {
            reader.join().expect("join PTY reader");
        }
    }
}

impl Drop for PtyProcess {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        self.child.take();
        // A process the TUI started, or one that inherited the terminal
        // while it was being opened, can keep it open after the TUI is gone;
        // the reader must not wait for it.
        self.stop_reading.store(true, Ordering::SeqCst);
        self.writer.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

pub fn wait_for_screen(
    process: &PtyProcess,
    output: &mut Vec<u8>,
    matches: impl Fn(&str) -> bool,
    failure: &str,
) -> String {
    wait_for_screen_until(
        process,
        output,
        Instant::now() + Duration::from_secs(10),
        matches,
        failure,
    )
}

pub fn wait_for_screen_until(
    process: &PtyProcess,
    output: &mut Vec<u8>,
    deadline: Instant,
    matches: impl Fn(&str) -> bool,
    failure: &str,
) -> String {
    loop {
        let screen = reconstruct_screen(output);
        if matches(&screen) {
            return screen;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "{failure}; reconstructed screen=\n{screen}"
        );
        if let Some(chunk) = process.receive_output(remaining.min(Duration::from_millis(250))) {
            output.extend_from_slice(&chunk);
        }
    }
}

pub fn contains_rendered_text(output: &[u8], expected: &str) -> bool {
    let rendered = String::from_utf8_lossy(output);
    let mut cursor = 0;
    for token in expected.split_whitespace() {
        let Some(offset) = rendered[cursor..].find(token) else {
            return false;
        };
        cursor += offset + token.len();
    }
    true
}

pub fn screen_contains(output: &[u8], expected: &str) -> bool {
    let screen = reconstruct_screen(output);
    let mut cursor = 0;
    for token in expected.split_whitespace() {
        let Some(offset) = screen[cursor..].find(token) else {
            return false;
        };
        cursor += offset + token.len();
    }
    true
}

// Minimal ANSI interpreter: honours cursor positioning (CSI row;col H) and the
// erase-screen (CSI 2 J) sequence and alternate-screen switches. Other CSI/OSC
// controls are ignored.
pub fn reconstruct_screen(output: &[u8]) -> String {
    use std::collections::BTreeMap;
    let text = String::from_utf8_lossy(output);
    let mut grid: BTreeMap<(usize, usize), char> = BTreeMap::new();
    let (mut row, mut col) = (1usize, 1usize);
    let mut inactive = BTreeMap::new();
    let mut alternate = None;
    let mut saved_cursor = None;
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == '\u{1b}' {
            // OSC: ESC ] ... (BEL | ESC \)
            if bytes.get(i + 1) == Some(&']') {
                i += 2;
                while i < bytes.len() && bytes[i] != '\u{07}' && bytes[i] != '\u{1b}' {
                    i += 1;
                }
                if bytes.get(i) == Some(&'\u{1b}') {
                    i += 1;
                }
                i += 1;
                continue;
            }
            // CSI: ESC [ params final
            if bytes.get(i + 1) == Some(&'[') {
                let mut j = i + 2;
                let mut params = String::new();
                while j < bytes.len() && !bytes[j].is_ascii_alphabetic() {
                    params.push(bytes[j]);
                    j += 1;
                }
                let final_byte = bytes.get(j).copied().unwrap_or(' ');
                match final_byte {
                    'H' | 'f' => {
                        let mut parts = params.split(';');
                        row = parts
                            .next()
                            .and_then(|p| p.parse().ok())
                            .unwrap_or(1)
                            .max(1);
                        col = parts
                            .next()
                            .and_then(|p| p.parse().ok())
                            .unwrap_or(1)
                            .max(1);
                    }
                    'h' if matches!(params.as_str(), "?47" | "?1047" | "?1049")
                        && alternate != Some(true) =>
                    {
                        std::mem::swap(&mut grid, &mut inactive);
                        alternate = Some(true);
                        if params == "?1049" {
                            saved_cursor = Some((row, col));
                            grid.clear();
                        }
                    }
                    'l' if matches!(params.as_str(), "?47" | "?1047" | "?1049")
                        && alternate != Some(false) =>
                    {
                        if params == "?1047" {
                            grid.clear();
                        }
                        std::mem::swap(&mut grid, &mut inactive);
                        alternate = Some(false);
                        if params == "?1049"
                            && let Some(cursor) = saved_cursor.take()
                        {
                            (row, col) = cursor;
                        }
                    }
                    'J' if params == "2" => grid.clear(),
                    _ => {}
                }
                i = j + 1;
                continue;
            }
            i += 2;
            continue;
        }
        match ch {
            '\n' => {
                row += 1;
                col = 1;
            }
            '\r' => col = 1,
            _ => {
                grid.insert((row, col), ch);
                col += 1;
            }
        }
        i += 1;
    }
    let max_row = grid.keys().map(|(r, _)| *r).max().unwrap_or(0);
    let mut lines = Vec::new();
    for r in 1..=max_row {
        let cols: Vec<usize> = grid
            .range((r, 0)..(r + 1, 0))
            .map(|((_, c), _)| *c)
            .collect();
        let max_col = cols.iter().copied().max().unwrap_or(0);
        let line: String = (1..=max_col)
            .map(|c| grid.get(&(r, c)).copied().unwrap_or(' '))
            .collect();
        lines.push(line.trim_end().to_string());
    }
    lines.join("\n")
}

pub fn open_pty(columns: u16, rows: u16) -> io::Result<(OwnedFd, OwnedFd)> {
    let mut master = -1;
    let mut slave = -1;
    let mut size = libc::winsize {
        ws_row: rows,
        ws_col: columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let result = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // Tests spawn their TUIs in parallel: an inheritable PTY would leak into
    // every other test's child, and a detached subagent worker outliving that
    // child would hold this terminal open so its reader never saw EOF. Keep
    // close-on-exec duplicates and let the inheritable originals close; each
    // child still gets its own terminal, which spawning puts on fds 0-2.
    Ok((duplicate_fd(&master)?, duplicate_fd(&slave)?))
}

/// Whether `file` has something to read, or has reached its end, within
/// `timeout`.
pub fn readable(file: &File, timeout: Duration) -> bool {
    let mut poll = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let timeout = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    unsafe { libc::poll(&mut poll, 1, timeout) > 0 }
}

pub fn duplicate_fd(fd: &OwnedFd) -> io::Result<OwnedFd> {
    // `try_clone` duplicates with close-on-exec.
    fd.try_clone()
}
