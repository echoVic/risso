#[cfg(windows)]
mod windows_spawn;
#[cfg(windows)]
pub(crate) use windows_spawn::launch_command as windows_launch_command;
#[cfg(windows)]
pub use windows_spawn::windows_launch_current_dir;
#[cfg(windows)]
pub use windows_spawn::{
    DetachedProcessOptions, ProcessAttributeList, ProcessStdio, ScopedChild, batch_command_line,
    lock_windows_spawn,
};
#[cfg(any(windows, test))]
mod windows_current_dir;
#[cfg(windows)]
mod windows_user_processes;
#[cfg(windows)]
pub use windows_user_processes::current_user_processes;

use std::io::{self, Read};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};

/// Check an environment override before it is written into a Windows block.
/// A NUL would end the entry early and could introduce another variable.
#[cfg(any(windows, test))]
pub fn validate_windows_environment_entry(
    key: &std::ffi::OsStr,
    value: Option<&std::ffi::OsStr>,
) -> io::Result<()> {
    if key.as_encoded_bytes().contains(&0)
        || value.is_some_and(|value| value.as_encoded_bytes().contains(&0))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows process environment contains NUL",
        ));
    }
    Ok(())
}

/// Tests the batch suffix of a program already normalized with
/// [`std::path::absolute`]. This follows std's case-insensitive suffix rule,
/// including `.cmd` and `.bat` names with no stem.
#[cfg(any(windows, test))]
pub fn is_windows_batch_file(program: &std::path::Path) -> bool {
    // OsStr's encoded bytes preserve these ASCII suffixes, including when the
    // Windows path contains an unpaired surrogate earlier in its name.
    matches!(
        program.as_os_str().as_encoded_bytes().last_chunk::<4>(),
        Some(
            [b'.', b'c' | b'C', b'm' | b'M', b'd' | b'D']
                | [b'.', b'b' | b'B', b'a' | b'A', b't' | b'T']
        )
    )
}

/// Owns the operating-system process-tree boundary for one spawned child.
/// Windows uses a Job Object with kill-on-close; other hosts keep this API as
/// a no-op because their process-group code remains authoritative.
#[derive(Debug)]
pub struct ProcessJob {
    platform: platform::ProcessJob,
}

impl ProcessJob {
    /// Creates an unattached Windows Job Object for use with an atomic process
    /// attribute list. The caller must include [`Self::raw_handle`] in
    /// `PROC_THREAD_ATTRIBUTE_JOB_LIST` when it creates the process.
    #[cfg(windows)]
    pub fn create_unassigned(name: Option<&str>) -> io::Result<Self> {
        Ok(Self {
            platform: platform::ProcessJob::create(name)?,
        })
    }

    /// Creates an unattached Windows Job Object without kill-on-close. The
    /// caller owns the process lifetime and must provide an explicit stop
    /// path before dropping the returned job.
    #[cfg(windows)]
    pub fn create_unassigned_detached(name: Option<&str>) -> io::Result<Self> {
        Ok(Self {
            platform: platform::ProcessJob::create_detached(name)?,
        })
    }

    #[cfg(windows)]
    pub fn raw_handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.platform.raw_handle()
    }

    /// Spawns a child inside a new operating-system process-tree boundary.
    ///
    /// On Windows the child is created suspended, assigned to a Job Object,
    /// and only then resumed, so none of its code can run outside the job.
    #[deprecated(
        note = "direct process launch bypasses the capability kernel; use ExecutionBroker"
    )]
    pub fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        let (child, platform) = platform::ProcessJob::spawn(command, None)?;
        Ok((child, Self { platform }))
    }

    /// Spawns a child without the caller's terminal, with the usual process-tree lifetime.
    #[deprecated(
        note = "direct process launch bypasses the capability kernel; use ExecutionBroker"
    )]
    pub fn spawn_without_terminal(command: &mut Command) -> io::Result<(Child, Self)> {
        let (child, platform) = platform::ProcessJob::spawn_without_terminal(command)?;
        Ok((child, Self { platform }))
    }

    /// Spawns a child atomically inside a named Windows Job Object. The name
    /// allows a later Orca process to reopen and verify the ownership boundary.
    #[deprecated(
        note = "direct process launch bypasses the capability kernel; use ExecutionBroker"
    )]
    pub fn spawn_named(command: &mut Command, name: &str) -> io::Result<(Child, Self)> {
        let (child, platform) = platform::ProcessJob::spawn(command, Some(name))?;
        Ok((child, Self { platform }))
    }

    /// Spawns a child in a Windows Job Object whose lifetime is managed by the
    /// child owner rather than by this handle. This is reserved for explicitly
    /// detached user-trusted workers that must outlive their launcher process.
    #[cfg(not(windows))]
    pub fn spawn_detached(command: &mut Command) -> io::Result<(Child, Self)> {
        let (child, platform) = platform::ProcessJob::spawn_detached(command)?;
        Ok((child, Self { platform }))
    }

    /// Launches a detached job with only the configured standard streams inherited.
    ///
    /// On Windows, the native launcher starts from the parent's environment
    /// and applies the entries from `get_envs()`. It does not observe
    /// `env_clear()` or pass through `creation_flags()`.
    #[cfg(windows)]
    pub fn spawn_detached(
        command: &Command,
        options: impl Into<DetachedProcessOptions>,
    ) -> io::Result<(ScopedChild, Self)> {
        let job = Self::create_unassigned_detached(None)?;
        let child = windows_spawn::spawn(command, options.into(), Some(job.raw_handle()))?;
        Ok((child, job))
    }

    /// The Windows runner and its worker share this named lifetime boundary.
    ///
    /// On Windows, the native launcher starts from the parent's environment
    /// and applies the entries from `get_envs()`. It does not observe
    /// `env_clear()` or pass through `creation_flags()`.
    #[cfg(windows)]
    pub fn spawn_scoped_worker(
        command: &Command,
        streams: [ProcessStdio; 3],
        name: Option<&str>,
    ) -> io::Result<(ScopedChild, Self)> {
        if let Some(name) = name {
            match Self::open_named(name) {
                Ok(job) if job.platform.contains_current_process()? => {
                    let child = windows_spawn::spawn(command, streams.into(), None)?;
                    return Ok((child, job));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        let job = Self::create_unassigned(name)?;
        let child = windows_spawn::spawn(command, streams.into(), Some(job.raw_handle()))?;
        Ok((child, job))
    }

    /// Spawns into an existing named Windows Job when the current process is
    /// already a member; otherwise creates and assigns the named boundary.
    /// This is used by the Windows runner so descendants inherit the runtime's
    /// Job Object instead of attempting an invalid second assignment.
    pub fn spawn_named_or_inherited(
        command: &mut Command,
        name: &str,
    ) -> io::Result<(Child, Self)> {
        let (child, platform) = platform::ProcessJob::spawn_named_or_inherited(command, name)?;
        Ok((child, Self { platform }))
    }

    /// Creates the Windows runner's unnamed job after the runtime has already
    /// authorized the launch and handed the request to the helper.
    #[cfg(windows)]
    pub fn spawn_unnamed_runner_child(command: &mut Command) -> io::Result<(Child, Self)> {
        let (child, platform) = platform::ProcessJob::spawn(command, None)?;
        Ok((child, Self { platform }))
    }

    /// Attaches an existing process to a new boundary.
    ///
    /// This cannot contain code that ran before assignment. Prefer [`Self::spawn`]
    /// unless the process is known to still be suspended or is being recovered.
    pub fn attach(pid: u32) -> io::Result<Self> {
        Ok(Self {
            platform: platform::ProcessJob::attach(pid)?,
        })
    }

    /// Attaches an existing process to a named Windows Job Object.
    /// Prefer [`Self::spawn_named`] for newly created children.
    pub fn attach_named(pid: u32, name: &str) -> io::Result<Self> {
        Ok(Self {
            platform: platform::ProcessJob::attach_named(pid, name)?,
        })
    }

    pub fn open_named(name: &str) -> io::Result<Self> {
        Ok(Self {
            platform: platform::ProcessJob::open_named(name)?,
        })
    }

    #[cfg(unix)]
    pub fn process_group_id(&self) -> u32 {
        self.platform.process_group_id()
    }

    pub fn contains_process(&self, pid: u32) -> io::Result<bool> {
        self.platform.contains_process(pid)
    }

    pub fn terminate(&self, exit_code: u32) -> io::Result<()> {
        self.platform.terminate(exit_code)
    }
}

/// Clears inheritance on the current standard handles where possible. Explicit
/// `Stdio::inherit()` still works by duplicating the handle for the child.
/// A Windows process snapshot can enumerate other handles, but it cannot tell
/// which ones the parent meant to pass through. Long-lived launches use explicit
/// handle lists instead of modifying those handles.
pub fn clear_current_process_std_handle_inheritance() {
    #[cfg(windows)]
    platform::clear_current_process_std_handle_inheritance();
}

#[derive(Clone, Copy, Default)]
pub enum WindowsProcessGroup {
    #[default]
    Inherit,
    New,
}

impl WindowsProcessGroup {
    pub const fn creation_flags(self) -> u32 {
        match self {
            Self::Inherit => 0,
            Self::New => 0x0000_0200, // CREATE_NEW_PROCESS_GROUP
        }
    }
}

/// Environment variables that hold a credential Orca itself runs with: the
/// provider key under either name, and the Brave key `web_search` reads. The
/// shells and commands an agent starts must never inherit them, or a task
/// that prints its environment shows the key (#178).
pub const CREDENTIAL_ENV_VARS: [&str; 4] = [
    "RISSO_API_KEY",
    "ORCA_API_KEY",
    "DEEPSEEK_API_KEY",
    "BRAVE_SEARCH_API_KEY",
];

/// Removes Orca's credentials and launch markers from a user-tool command.
/// A caller that means to pass a credential sets it after this call.
pub fn remove_credential_env(command: &mut Command) {
    for name in CREDENTIAL_ENV_VARS {
        command.env_remove(name);
    }
    remove_launch_marker_env(command);
}

const LAUNCH_MARKER_ENV_VARS: [&str; 5] = [
    crate::brand::RISSO_INVOKED_AS_ENV,
    crate::brand::RISSO_NPM_BRIDGE_ENV,
    crate::brand::ORCA_NPM_BRIDGE_ENV,
    crate::brand::RISSO_MANAGED_BY_NPM_ENV,
    crate::brand::ORCA_MANAGED_BY_NPM_ENV,
];

pub fn remove_launch_marker_env(command: &mut Command) {
    for name in LAUNCH_MARKER_ENV_VARS {
        command.env_remove(name);
    }
}

pub fn is_launch_marker_env(name: &std::ffi::OsStr) -> bool {
    LAUNCH_MARKER_ENV_VARS
        .iter()
        .any(|marker| name.eq_ignore_ascii_case(marker))
}

/// Whether `name` is one of Orca's credential variables. Matching ignores
/// ASCII case, as Windows does for environment names.
pub fn is_credential_env(name: &std::ffi::OsStr) -> bool {
    CREDENTIAL_ENV_VARS
        .iter()
        .any(|credential| name.eq_ignore_ascii_case(credential))
}

/// Detaches the current process stdout from a one-shot launcher handshake.
///
/// Long-lived workers use stdout only to publish their initial launch receipt.
/// Rebinding the descriptor after that receipt lets the launcher observe EOF
/// without waiting for the worker's full execution lifetime.
pub fn detach_current_process_stdout() -> io::Result<()> {
    platform::detach_current_process_stdout()
}

/// Opens `url` in the user's browser: with `open` on macOS, `xdg-open` on
/// other Unix hosts, and `ShellExecuteW` on Windows, where no shell or
/// command line ever sees the url, so nothing in it is expanded or run. The
/// browser is started and not waited for.
///
/// Only an http or https url with no whitespace, quote, or control
/// character is opened, so a url a remote server supplied cannot launch a
/// local file or program.
pub fn open_url(url: &str) -> io::Result<()> {
    if !is_web_url(url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only http and https urls can be opened",
        ));
    }
    platform::open_url(url)
}

fn is_web_url(url: &str) -> bool {
    let web_scheme = url.split_once("://").is_some_and(|(scheme, rest)| {
        (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            && !rest.is_empty()
    });
    web_scheme
        && !url.chars().any(|character| {
            character.is_whitespace() || character.is_control() || character == '"'
        })
}

/// Reads a captured child pipe without making cancellation depend on a
/// blocking operating-system read returning first.
#[cfg(not(windows))]
pub fn read_child_pipe_interruptibly<R: Read>(
    reader: &mut R,
    stop: &AtomicBool,
    buffer: &mut [u8],
) -> io::Result<usize> {
    platform::read_child_pipe_until(reader, || Ok(stop.load(Ordering::Acquire)), buffer)
}

/// Reads a captured child pipe without making cancellation depend on a
/// blocking operating-system read returning first.
#[cfg(windows)]
pub fn read_child_pipe_interruptibly<R: Read + std::os::windows::io::AsRawHandle>(
    reader: &mut R,
    stop: &AtomicBool,
    buffer: &mut [u8],
) -> io::Result<usize> {
    platform::read_child_pipe_until(reader, || Ok(stop.load(Ordering::Acquire)), buffer)
}

/// Read the first line, draining buffered bytes once the writer process exits.
/// An unrelated writer may still have the pipe open after that exit. On Unix
/// the pipe's original status flags are restored before returning.
pub fn read_child_pipe_line(
    #[cfg(not(windows))] reader: &mut (impl Read + std::os::fd::AsFd),
    #[cfg(windows)] reader: &mut (impl Read + std::os::windows::io::AsRawHandle),
    mut exited: impl FnMut() -> io::Result<bool>,
) -> io::Result<String> {
    #[cfg(not(windows))]
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

    #[cfg(not(windows))]
    let original_flags = {
        let flags = fcntl_getfl(&*reader)?;
        fcntl_setfl(&*reader, flags | OFlags::NONBLOCK)?;
        flags
    };
    let result = (|| {
        let mut line = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            let count = platform::read_child_pipe_until(reader, &mut exited, &mut buffer)?;
            if count == 0 {
                break;
            }
            let bytes = &buffer[..count];
            if let Some(newline) = bytes.iter().position(|&byte| byte == b'\n') {
                line.extend_from_slice(&bytes[..=newline]);
                break;
            }
            line.extend_from_slice(bytes);
        }
        String::from_utf8(line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    })();
    #[cfg(not(windows))]
    {
        let restored = fcntl_setfl(&*reader, original_flags);
        if result.is_ok() {
            restored?;
        }
    }
    result
}

#[cfg(not(windows))]
mod platform {
    use std::io::{self, Read};
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::Duration;

    #[derive(Debug)]
    pub(super) struct ProcessJob {
        #[cfg(unix)]
        group: u32,
    }

    pub(super) fn detach_current_process_stdout() -> io::Result<()> {
        use std::fs::OpenOptions;
        use std::os::fd::AsRawFd;

        let null = OpenOptions::new().write(true).open("/dev/null")?;
        // SAFETY: stdout is a process-local descriptor and dup2 atomically
        // replaces it, closing the inherited launcher pipe at fd 1.
        let result = unsafe { libc::dup2(null.as_raw_fd(), libc::STDOUT_FILENO) };
        if result == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// Starts `open` on macOS, or `xdg-open` elsewhere, with no stdio, and
    /// reaps it once it exits, without making the caller wait for it.
    pub(super) fn open_url(url: &str) -> io::Result<()> {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let mut child = Command::new(opener)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let _ = thread::Builder::new()
            .name("open-url".to_string())
            .spawn(move || {
                let _ = child.wait();
            });
        Ok(())
    }

    pub(super) fn read_child_pipe_until<R: Read>(
        reader: &mut R,
        mut should_stop: impl FnMut() -> io::Result<bool>,
        buffer: &mut [u8],
    ) -> io::Result<usize> {
        let mut stopping = false;
        loop {
            match reader.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if stopping {
                        return Ok(0);
                    }
                    // The worker can write between the empty read and exit observation.
                    stopping = should_stop()?;
                    if !stopping {
                        thread::sleep(Duration::from_millis(10));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
        }
    }

    impl ProcessJob {
        pub(super) fn spawn(
            command: &mut Command,
            _name: Option<&str>,
        ) -> io::Result<(Child, Self)> {
            let child = command.spawn()?;
            let job = Self::for_child(child.id());
            Ok((child, job))
        }

        pub(super) fn spawn_without_terminal(command: &mut Command) -> io::Result<(Child, Self)> {
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;

                // SAFETY: setsid only changes the newly forked child's session.
                unsafe {
                    command.pre_exec(|| {
                        if libc::setsid() == -1 {
                            return Err(io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
            }
            Self::spawn(command, None)
        }

        pub(super) fn spawn_detached(command: &mut Command) -> io::Result<(Child, Self)> {
            Self::spawn(command, None)
        }

        pub(super) fn attach(pid: u32) -> io::Result<Self> {
            Ok(Self::for_child(pid))
        }

        fn for_child(_pid: u32) -> Self {
            Self {
                #[cfg(unix)]
                group: _pid,
            }
        }

        #[cfg(unix)]
        pub(super) fn process_group_id(&self) -> u32 {
            self.group
        }

        pub(super) fn spawn_named_or_inherited(
            command: &mut Command,
            name: &str,
        ) -> io::Result<(Child, Self)> {
            Self::spawn(command, Some(name))
        }

        pub(super) fn attach_named(pid: u32, _name: &str) -> io::Result<Self> {
            Self::attach(pid)
        }

        pub(super) fn open_named(_name: &str) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "named process jobs are only available on Windows",
            ))
        }

        pub(super) fn contains_process(&self, _pid: u32) -> io::Result<bool> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "process job membership is only available on Windows",
            ))
        }

        pub(super) fn terminate(&self, _exit_code: u32) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::io;
    use std::mem::size_of;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::thread;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED,
        GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
        SetHandleInformation,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, OpenJobObjectW, SetInformationJobObject,
        TerminateJobObject,
    };
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    use windows_sys::Win32::System::SystemServices::{JOB_OBJECT_QUERY, JOB_OBJECT_TERMINATE};
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, GetCurrentProcess, OpenProcess, OpenThread,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE, ResumeThread,
        THREAD_SUSPEND_RESUME,
    };

    #[derive(Debug)]
    pub(super) struct ProcessJob {
        handle: HANDLE,
    }

    // Job Object handles are kernel-owned and may be closed or used from any
    // thread. This lets process owners move the lifetime guard to reaper
    // threads without transferring any borrowed memory.
    unsafe impl Send for ProcessJob {}

    pub(super) fn clear_current_process_std_handle_inheritance() {
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let handle = unsafe { GetStdHandle(id) };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                continue;
            }

            let mut flags = 0;
            if unsafe { GetHandleInformation(handle, &mut flags) } != 0
                && flags & HANDLE_FLAG_INHERIT != 0
            {
                unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
            }
        }
    }

    pub(super) fn detach_current_process_stdout() -> io::Result<()> {
        use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE, SetStdHandle};

        let null_name = [b'N' as u16, b'U' as u16, b'L' as u16, 0];
        let null_handle = unsafe {
            CreateFileW(
                null_name.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if null_handle.is_null() || null_handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }

        let previous = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if unsafe { SetStdHandle(STD_OUTPUT_HANDLE, null_handle) } == 0 {
            let error = io::Error::last_os_error();
            unsafe { CloseHandle(null_handle) };
            return Err(error);
        }
        if !previous.is_null() && previous != INVALID_HANDLE_VALUE && previous != null_handle {
            unsafe { CloseHandle(previous) };
        }
        // The new standard handle remains open until process exit and is
        // intentionally not wrapped in a Rust-owned file object.
        Ok(())
    }

    /// Hands `url` to the shell's `open` verb, which starts the default
    /// browser. Unlike `cmd /C start`, no command line is built, so a `%NAME%`
    /// in the url is never expanded to an environment variable's value.
    pub(super) fn open_url(url: &str) -> io::Result<()> {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let verb = to_wide_name("open");
        let file = to_wide_name(url);
        // SAFETY: both strings are NUL-terminated UTF-16 that outlives the
        // call, and the window, parameters, and directory may be null.
        let instance = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecuteW reports success with a value greater than 32.
        let code = instance as isize;
        if code > 32 {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "ShellExecuteW could not open the url (error {code})"
            )))
        }
    }

    pub(super) fn read_child_pipe_until<R: io::Read + AsRawHandle>(
        reader: &mut R,
        mut should_stop: impl FnMut() -> io::Result<bool>,
        buffer: &mut [u8],
    ) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut stopping = false;
        loop {
            let mut available = 0_u32;
            let peeked = unsafe {
                PeekNamedPipe(
                    reader.as_raw_handle().cast(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            };
            if peeked == 0 {
                let error = io::Error::last_os_error();
                if matches!(
                    error.raw_os_error(),
                    Some(code)
                        if code == ERROR_BROKEN_PIPE as i32
                            || code == ERROR_NO_DATA as i32
                            || code == ERROR_PIPE_NOT_CONNECTED as i32
                ) {
                    return Ok(0);
                }
                return Err(error);
            }
            if available == 0 {
                if stopping {
                    return Ok(0);
                }
                // Peek again after observing exit to drain any final write.
                stopping = should_stop()?;
                if !stopping {
                    thread::sleep(Duration::from_millis(10));
                }
                continue;
            }

            let read_limit = buffer.len().min(available as usize);
            match reader.read(&mut buffer[..read_limit]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
        }
    }

    impl ProcessJob {
        pub(super) fn spawn(
            command: &mut Command,
            name: Option<&str>,
        ) -> io::Result<(Child, Self)> {
            Self::spawn_with_lifetime(command, name, true, 0)
        }

        pub(super) fn spawn_without_terminal(command: &mut Command) -> io::Result<(Child, Self)> {
            Self::spawn_with_lifetime(command, None, true, CREATE_NO_WINDOW)
        }

        pub(super) fn create_detached(name: Option<&str>) -> io::Result<Self> {
            Self::create_with_lifetime(name, false)
        }

        fn spawn_with_lifetime(
            command: &mut Command,
            name: Option<&str>,
            kill_on_close: bool,
            flags: u32,
        ) -> io::Result<(Child, Self)> {
            let job = Self::create_with_lifetime(name, kill_on_close)?;
            command.creation_flags(CREATE_SUSPENDED | flags);
            let mut child = spawn_std(command)?;
            let process = child.as_raw_handle().cast();

            if unsafe { AssignProcessToJobObject(job.handle, process) } == 0 {
                let error = io::Error::last_os_error();
                terminate_suspended_child(&mut child, &job);
                return Err(error);
            }
            if let Err(error) = resume_process_threads(child.id()) {
                terminate_suspended_child(&mut child, &job);
                return Err(error);
            }

            Ok((child, job))
        }

        pub(super) fn spawn_named_or_inherited(
            command: &mut Command,
            name: &str,
        ) -> io::Result<(Child, Self)> {
            match Self::open_named(name) {
                Ok(job) if job.contains_current_process()? => Ok((spawn_std(command)?, job)),
                Ok(_) => Self::spawn(command, Some(name)),
                Err(error) if error.raw_os_error() == Some(2) => Self::spawn(command, Some(name)),
                Err(error) => Err(error),
            }
        }

        pub(super) fn attach(pid: u32) -> io::Result<Self> {
            Self::attach_with_name(pid, None)
        }

        pub(super) fn attach_named(pid: u32, name: &str) -> io::Result<Self> {
            Self::attach_with_name(pid, Some(name))
        }

        fn attach_with_name(pid: u32, name: Option<&str>) -> io::Result<Self> {
            let process = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA | PROCESS_TERMINATE,
                    0,
                    pid,
                )
            };
            if process.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = match Self::create(name) {
                Ok(job) => job,
                Err(error) => {
                    unsafe { CloseHandle(process) };
                    return Err(error);
                }
            };
            let assigned = unsafe { AssignProcessToJobObject(job.handle, process) } != 0;
            unsafe { CloseHandle(process) };
            if !assigned {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub(super) fn create(name: Option<&str>) -> io::Result<Self> {
            Self::create_with_lifetime(name, true)
        }

        fn create_with_lifetime(name: Option<&str>, kill_on_close: bool) -> io::Result<Self> {
            if let Some(name) = name {
                validate_name(name)?;
            }
            let wide_name = name.map(to_wide_name);
            let handle = unsafe {
                CreateJobObjectW(
                    std::ptr::null(),
                    wide_name
                        .as_ref()
                        .map_or(std::ptr::null(), |name| name.as_ptr()),
                )
            };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            if kill_on_close {
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let configured = unsafe {
                    SetInformationJobObject(
                        handle,
                        JobObjectExtendedLimitInformation,
                        (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                        size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    )
                };
                if configured == 0 {
                    unsafe { CloseHandle(handle) };
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(Self { handle })
        }

        pub(super) fn raw_handle(&self) -> HANDLE {
            self.handle
        }

        pub(super) fn open_named(name: &str) -> io::Result<Self> {
            validate_name(name)?;
            let wide_name = to_wide_name(name);
            let job = unsafe {
                OpenJobObjectW(
                    JOB_OBJECT_QUERY | JOB_OBJECT_TERMINATE,
                    0,
                    wide_name.as_ptr(),
                )
            };
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle: job })
        }

        pub(super) fn contains_process(&self, pid: u32) -> io::Result<bool> {
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if process.is_null() {
                return Ok(false);
            }
            let mut result = 0;
            let inspected = unsafe { IsProcessInJob(process, self.handle, &mut result) };
            unsafe { CloseHandle(process) };
            if inspected == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(result != 0)
            }
        }

        pub(super) fn contains_current_process(&self) -> io::Result<bool> {
            let mut result = 0;
            let inspected =
                unsafe { IsProcessInJob(GetCurrentProcess(), self.handle, &mut result) };
            if inspected == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(result != 0)
            }
        }

        pub(super) fn terminate(&self, exit_code: u32) -> io::Result<()> {
            if unsafe { TerminateJobObject(self.handle, exit_code) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    }

    fn spawn_std(command: &mut Command) -> io::Result<Child> {
        let _spawn = super::lock_windows_spawn();
        clear_current_process_std_handle_inheritance();
        command.spawn()
    }

    fn validate_name(name: &str) -> io::Result<()> {
        if name.is_empty() || name.encode_utf16().any(|unit| unit == 0) {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "process job name must be non-empty and contain no NUL characters",
            ))
        } else {
            Ok(())
        }
    }

    fn to_wide_name(name: &str) -> Vec<u16> {
        name.encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>()
    }

    fn terminate_suspended_child(child: &mut Child, job: &ProcessJob) {
        let _ = job.terminate(1);
        let _ = child.kill();
        let _ = child.wait();
    }

    fn resume_process_threads(pid: u32) -> io::Result<()> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }

        let result = resume_process_threads_from_snapshot(snapshot, pid);
        unsafe { CloseHandle(snapshot) };
        result
    }

    fn resume_process_threads_from_snapshot(snapshot: HANDLE, pid: u32) -> io::Result<()> {
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        if unsafe { Thread32First(snapshot, &mut entry) } == 0 {
            return Err(io::Error::last_os_error());
        }

        let mut resumed = 0usize;
        loop {
            if entry.th32OwnerProcessID == pid {
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let previous_count = unsafe { ResumeThread(thread) };
                unsafe { CloseHandle(thread) };
                if previous_count == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                resumed += 1;
            }
            if unsafe { Thread32Next(snapshot, &mut entry) } == 0 {
                break;
            }
        }

        if resumed == 0 {
            Err(io::Error::other(
                "spawned Windows process had no resumable threads",
            ))
        } else {
            Ok(())
        }
    }

    impl Drop for ProcessJob {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn windows_environment_entry_rejects_nul_in_keys_removals_and_values() {
        for (key, value) in [
            ("RISSO_TEST\0TAIL", Some("value")),
            ("RISSO_TEST\0TAIL", None),
            ("RISSO_TEST", Some("value\0tail")),
        ] {
            let error = validate_windows_environment_entry(OsStr::new(key), value.map(OsStr::new))
                .expect_err("NUL would split an environment entry");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(
                error.to_string(),
                "Windows process environment contains NUL"
            );
        }
        assert!(
            validate_windows_environment_entry(OsStr::new("RISSO_TEST"), Some(OsStr::new("")))
                .is_ok()
        );
    }

    #[test]
    fn windows_batch_suffix_includes_names_without_stems() {
        for name in [".cmd", ".BAT", "x.Cmd", "x.bAt", "C:\\Tools\\.cmd"] {
            assert!(
                is_windows_batch_file(std::path::Path::new(name)),
                "{name:?} must select the hardened Windows batch encoder"
            );
        }
        for name in ["cmd", "bat", "x.cmd.exe", "xcmd", "x.cmd ", "x.cmd."] {
            assert!(
                !is_windows_batch_file(std::path::Path::new(name)),
                "{name:?} has no batch suffix after normalization"
            );
        }
    }

    #[test]
    fn remove_credential_env_strips_every_orca_credential() {
        let mut command = Command::new("orca-test-noop");
        for name in CREDENTIAL_ENV_VARS {
            command.env(name, "sk-test-credential");
        }
        command.env("KEEP_ME", "1");

        remove_credential_env(&mut command);

        let envs = command.get_envs().collect::<Vec<_>>();
        for name in CREDENTIAL_ENV_VARS {
            assert!(
                envs.contains(&(std::ffi::OsStr::new(name), None)),
                "{name} must be removed: {envs:?}"
            );
        }
        assert!(envs.contains(&(
            std::ffi::OsStr::new("KEEP_ME"),
            Some(std::ffi::OsStr::new("1"))
        )));
    }

    #[test]
    fn child_environment_scrubs_both_api_key_names() {
        let mut command = Command::new("orca-test-noop");
        let names = ["RISSO_API_KEY", "ORCA_API_KEY"];
        for name in names {
            command.env(name, "sk-test-credential");
        }

        remove_credential_env(&mut command);

        let envs = command.get_envs().collect::<Vec<_>>();
        for name in names {
            assert!(envs.contains(&(std::ffi::OsStr::new(name), None)), "{name}");
        }
    }

    #[test]
    fn credential_env_names_match_ignoring_case() {
        for name in [
            "DEEPSEEK_API_KEY",
            "deepseek_api_key",
            "Orca_Api_Key",
            "Risso_Api_Key",
            "BRAVE_SEARCH_API_KEY",
        ] {
            assert!(is_credential_env(std::ffi::OsStr::new(name)), "{name}");
        }
        for name in [
            "GITHUB_TOKEN",
            "DEEPSEEK_MODEL",
            "PATH",
            "DEEPSEEK_API_KEY_FILE",
        ] {
            assert!(!is_credential_env(std::ffi::OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn every_npm_bridge_marker_is_in_the_launch_scrub_list() {
        let read = std::cell::RefCell::new(Vec::new());
        assert!(!crate::brand::launched_through_npm_bridge_with(|name| {
            read.borrow_mut().push(name.to_owned());
            None
        }));
        let read = read.into_inner();
        assert!(!read.is_empty());
        for name in &read {
            assert!(is_launch_marker_env(std::ffi::OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn open_url_opens_only_web_urls() {
        // Each is turned away before anything is started.
        for url in [
            "",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "calc.exe",
            "https://",
            "https://example.com/\"&calc",
            "https://example.com/a b",
            "https://example.com/\n",
        ] {
            let error = open_url(url).expect_err(url);
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{url:?}");
        }
    }
}
