use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use orca_platform::process::{
    ProcessAttributeList, ProcessJob, batch_command_line, is_windows_batch_file,
    lock_windows_spawn, validate_windows_environment_entry, windows_launch_current_dir,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, STILL_ACTIVE,
    SetHandleInformation, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, CreateProcessW,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess,
    WaitForSingleObject,
};

use crate::{
    AppContainerSecurity, CapabilityStore, PreparedSecurity, SandboxFilesystemMode,
    WindowsSandboxError, WindowsSandboxPlan, prepare_appcontainer_security, prepare_security,
};

const INFINITE: u32 = 0xffff_ffff;

pub struct SandboxSpawnRequest<'a> {
    pub program: &'a Path,
    pub args: &'a [OsString],
    pub cwd: &'a Path,
    pub env: &'a BTreeMap<String, Option<String>>,
    pub plan: &'a WindowsSandboxPlan,
    pub capabilities: &'a CapabilityStore,
}

pub struct SandboxedChild {
    process: SandboxedProcess,
    stdin: Option<std::fs::File>,
    stdout: Option<std::fs::File>,
    stderr: Option<std::fs::File>,
    /// The plan's protected folders, held in place while this is kept.
    _held: Vec<orca_platform::fs::VerifiedPath>,
}

pub type SandboxStdio = (std::fs::File, Box<dyn Read + Send>, Box<dyn Read + Send>);

pub struct SandboxedPty {
    process: SandboxedProcess,
    input: Option<SandboxedPtyInput>,
    output: Option<std::fs::File>,
    /// The plan's protected folders, held in place while this is kept.
    _held: Vec<orca_platform::fs::VerifiedPath>,
}

pub struct SandboxedPtyInput {
    console: Option<PseudoConsole>,
    writer: Option<std::fs::File>,
    closed: bool,
}

impl SandboxedChild {
    pub fn spawn(request: SandboxSpawnRequest<'_>) -> Result<Self, WindowsSandboxError> {
        Self::spawn_with_lifetime(request, false)
    }

    pub fn spawn_detached(request: SandboxSpawnRequest<'_>) -> Result<Self, WindowsSandboxError> {
        Self::spawn_with_lifetime(request, true)
    }

    fn spawn_with_lifetime(
        request: SandboxSpawnRequest<'_>,
        detached: bool,
    ) -> Result<Self, WindowsSandboxError> {
        let (mut restricted, mut appcontainer) = prepare_spawn_security(&request)?;
        let held = take_held(&mut restricted, &mut appcontainer);
        let job = if detached {
            ProcessJob::create_unassigned_detached(None)?
        } else {
            ProcessJob::create_unassigned(None)?
        };
        let pipes = PipeSet::new()?;
        let spawn = lock_windows_spawn();
        let [child_stdin, child_stdout, child_stderr] = pipes.inheritable_child_ends()?;
        let mut attributes = ProcessAttributeList::new(2 + u32::from(appcontainer.is_some()))?;
        attributes.set_handle_list(vec![
            child_stdin.as_raw_handle(),
            child_stdout.as_raw_handle(),
            child_stderr.as_raw_handle(),
        ])?;
        attributes.set_job(job.raw_handle())?;
        let security = appcontainer.as_ref().map(SecurityCapabilities::new);
        // Drop the attribute list before the security storage it references.
        let mut attributes = attributes;
        if let Some(security) = security.as_ref() {
            security.apply(&mut attributes)?;
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: std::mem::size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: child_stdin.as_raw_handle(),
                hStdOutput: child_stdout.as_raw_handle(),
                hStdError: child_stderr.as_raw_handle(),
                ..unsafe { std::mem::zeroed() }
            },
            lpAttributeList: attributes.as_mut_ptr(),
        };
        let process = spawn_with_security(
            &request,
            restricted.as_ref(),
            &startup,
            true,
            false,
            job,
            detached,
        )?;
        drop(attributes);
        drop((child_stdin, child_stdout, child_stderr));
        drop(spawn);
        Ok(Self {
            process,
            stdin: Some(pipes.parent_stdin),
            stdout: Some(pipes.parent_stdout),
            stderr: Some(pipes.parent_stderr),
            _held: held,
        })
    }

    pub fn id(&self) -> u32 {
        self.process.id()
    }

    pub fn take_process_job(&mut self) -> io::Result<ProcessJob> {
        self.process.take_process_job()
    }

    pub fn take_stdio(&mut self) -> io::Result<SandboxStdio> {
        let stdin = self
            .stdin
            .take()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "sandbox stdin closed"))?;
        let stdout = self
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("sandbox stdout already taken"))?;
        let stderr = self
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("sandbox stderr already taken"))?;
        Ok((stdin, Box::new(stdout), Box::new(stderr)))
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.process.try_wait()
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.process.wait()
    }

    pub fn kill(&mut self) -> io::Result<()> {
        self.process.kill()
    }
}

impl SandboxedPty {
    pub fn spawn(
        request: SandboxSpawnRequest<'_>,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> Result<Self, WindowsSandboxError> {
        Self::spawn_with_lifetime(request, cols, rows, false)
    }

    pub fn spawn_detached(
        request: SandboxSpawnRequest<'_>,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> Result<Self, WindowsSandboxError> {
        Self::spawn_with_lifetime(request, cols, rows, true)
    }

    fn spawn_with_lifetime(
        request: SandboxSpawnRequest<'_>,
        cols: Option<u16>,
        rows: Option<u16>,
        detached: bool,
    ) -> Result<Self, WindowsSandboxError> {
        let (mut restricted, mut appcontainer) = prepare_spawn_security(&request)?;
        let held = take_held(&mut restricted, &mut appcontainer);
        let pty = PtyPipeSet::new(cols, rows)?;
        let job = if detached {
            ProcessJob::create_unassigned_detached(None)?
        } else {
            ProcessJob::create_unassigned(None)?
        };
        let mut attributes = ProcessAttributeList::new(2 + u32::from(appcontainer.is_some()))?;
        // SAFETY: pty owns the pseudoconsole past the attribute list's lifetime.
        unsafe { attributes.set_pseudo_console(pty.console.raw())? };
        attributes.set_job(job.raw_handle())?;
        let security = appcontainer.as_ref().map(SecurityCapabilities::new);
        // Drop the attribute list before the security storage it references.
        let mut attributes = attributes;
        if let Some(security) = security.as_ref() {
            security.apply(&mut attributes)?;
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: std::mem::size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: INVALID_HANDLE_VALUE,
                hStdOutput: INVALID_HANDLE_VALUE,
                hStdError: INVALID_HANDLE_VALUE,
                ..unsafe { std::mem::zeroed() }
            },
            lpAttributeList: attributes.as_mut_ptr(),
        };
        let process = spawn_with_security(
            &request,
            restricted.as_ref(),
            &startup,
            false,
            true,
            job,
            detached,
        )?;
        let (input, output) = pty.into_io();
        Ok(Self {
            process,
            input: Some(input),
            output: Some(output),
            _held: held,
        })
    }

    pub fn id(&self) -> u32 {
        self.process.id()
    }

    pub fn take_process_job(&mut self) -> io::Result<ProcessJob> {
        self.process.take_process_job()
    }

    pub fn take_pty(&mut self) -> io::Result<(SandboxedPtyInput, Box<dyn Read + Send>)> {
        let input = self
            .input
            .take()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "sandbox PTY is closed"))?;
        let output = self
            .output
            .take()
            .ok_or_else(|| io::Error::other("sandbox PTY output is closed"))?;
        Ok((input, Box::new(output)))
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.process.try_wait()
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.process.wait()
    }

    pub fn kill(&mut self) -> io::Result<()> {
        self.process.kill()
    }
}

impl Drop for SandboxedPty {
    fn drop(&mut self) {
        if !self.process.detached {
            let _ = self.kill();
        }
    }
}

impl SandboxedPtyInput {
    pub fn write_all(&mut self, input: &[u8]) -> io::Result<()> {
        if self.closed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "sandbox PTY input is closed",
            ));
        }
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "sandbox PTY is closed"))?;
        writer.write_all(input)?;
        writer.flush()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        self.console
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "sandbox PTY is closed"))?
            .resize(cols, rows)
    }

    pub fn close_terminal(&mut self) {
        self.closed = true;
        self.writer.take();
        self.console.take();
    }

    pub fn close(&mut self) {
        // ConPTY treats a closed input pipe like a terminal disconnect, which
        // can turn a normal exit into STATUS_CONTROL_C_EXIT. Send the Windows
        // console EOF sequence instead, then retain the pipe and pseudoconsole
        // so callers can still resize while the child drains and exits.
        if !self.closed
            && let Some(writer) = self.writer.as_mut()
        {
            let _ = writer.write_all(b"\x1a\r\n");
            let _ = writer.flush();
        }
        self.closed = true;
    }
}

struct SandboxedProcess {
    process: OwnedHandle,
    job: Option<ProcessJob>,
    pid: u32,
    detached: bool,
}

impl SandboxedProcess {
    fn id(&self) -> u32 {
        self.pid
    }

    fn take_process_job(&mut self) -> io::Result<ProcessJob> {
        self.job
            .take()
            .ok_or_else(|| io::Error::other("sandbox process job already taken"))
    }

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut code = 0u32;
        if unsafe { GetExitCodeProcess(self.process.raw(), &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if code == STILL_ACTIVE as u32 {
            return Ok(None);
        }
        Ok(Some(exit_status(code)))
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        let result = unsafe { WaitForSingleObject(self.process.raw(), INFINITE) };
        if result != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        self.try_wait()?
            .ok_or_else(|| io::Error::other("process remained active after wait"))
    }

    fn kill(&mut self) -> io::Result<()> {
        if let Some(job) = &self.job {
            job.terminate(137)
        } else if unsafe { TerminateProcess(self.process.raw(), 137) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for SandboxedChild {
    fn drop(&mut self) {
        if !self.process.detached {
            let _ = self.kill();
        }
    }
}

/// The protected folders the security of a spawn holds, for the child to
/// keep.
fn take_held(
    restricted: &mut Option<PreparedSecurity>,
    appcontainer: &mut Option<AppContainerSecurity>,
) -> Vec<orca_platform::fs::VerifiedPath> {
    let mut held = restricted
        .as_mut()
        .map(PreparedSecurity::take_held)
        .unwrap_or_default();
    held.extend(
        appcontainer
            .as_mut()
            .map(AppContainerSecurity::take_held)
            .unwrap_or_default(),
    );
    held
}

fn prepare_spawn_security(
    request: &SandboxSpawnRequest<'_>,
) -> Result<(Option<PreparedSecurity>, Option<AppContainerSecurity>), WindowsSandboxError> {
    let use_appcontainer = !request.plan.network_access
        || matches!(
            request.plan.mode,
            SandboxFilesystemMode::ReadOnly {
                allow_global_read: false
            }
        );
    let restricted = if use_appcontainer {
        None
    } else {
        Some(prepare_security(request.plan, request.capabilities)?)
    };
    let appcontainer = if use_appcontainer {
        Some(prepare_appcontainer_security(request.plan)?)
    } else {
        None
    };
    Ok((restricted, appcontainer))
}

fn spawn_with_security(
    request: &SandboxSpawnRequest<'_>,
    restricted: Option<&PreparedSecurity>,
    startup: &STARTUPINFOEXW,
    inherit_handles: bool,
    use_pseudo_console: bool,
    job: ProcessJob,
    detached: bool,
) -> Result<SandboxedProcess, WindowsSandboxError> {
    let (application, mut command_line) = launch_command(request.program, request.args)?;
    let application_name = wide_path(&application);
    let mut environment = environment_block(request.env)?;
    let cwd = windows_launch_current_dir(request.cwd)?;
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let mut flags = CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
    if !use_pseudo_console {
        flags |= CREATE_NO_WINDOW;
    }
    let created = if let Some(restricted) = restricted {
        unsafe {
            CreateProcessAsUserW(
                restricted.token_handle(),
                application_name.as_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                i32::from(inherit_handles),
                flags,
                environment.as_mut_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        }
    } else {
        unsafe {
            CreateProcessW(
                application_name.as_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                i32::from(inherit_handles),
                flags,
                environment.as_mut_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        }
    };
    if created == 0 {
        let operation = if restricted.is_some() {
            "CreateProcessAsUserW"
        } else {
            "CreateProcessW(AppContainer)"
        };
        return Err(win32(operation, unsafe { GetLastError() }));
    }

    let process = OwnedHandle::new(info.hProcess);
    let thread = OwnedHandle::new(info.hThread);
    drop(thread);
    Ok(SandboxedProcess {
        process,
        job: Some(job),
        pid: info.dwProcessId,
        detached,
    })
}

struct PtyPipeSet {
    console: PseudoConsole,
    input: std::fs::File,
    output: std::fs::File,
}

impl PtyPipeSet {
    fn new(cols: Option<u16>, rows: Option<u16>) -> io::Result<Self> {
        let (console_input, parent_input) = create_pipe_pair()?;
        let (parent_output, console_output) = match create_pipe_pair() {
            Ok(handles) => handles,
            Err(error) => {
                close_handles([console_input, parent_input]);
                return Err(error);
            }
        };
        let console_input = OwnedHandle::new(console_input);
        let console_output = OwnedHandle::new(console_output);
        let console = match PseudoConsole::new(console_input, console_output, cols, rows) {
            Ok(console) => console,
            Err(error) => {
                close_handles([parent_input, parent_output]);
                return Err(error);
            }
        };
        Ok(Self {
            console,
            input: unsafe { std::fs::File::from_raw_handle(parent_input) },
            output: unsafe { std::fs::File::from_raw_handle(parent_output) },
        })
    }

    fn into_io(self) -> (SandboxedPtyInput, std::fs::File) {
        (
            SandboxedPtyInput {
                console: Some(self.console),
                writer: Some(self.input),
                closed: false,
            },
            self.output,
        )
    }
}

fn create_pipe_pair() -> io::Result<(HANDLE, HANDLE)> {
    let mut read = std::ptr::null_mut();
    let mut write = std::ptr::null_mut();
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok((read, write))
    }
}

fn close_handles(handles: impl IntoIterator<Item = HANDLE>) {
    for handle in handles {
        if !handle.is_null() {
            unsafe { CloseHandle(handle) };
        }
    }
}

struct PseudoConsole {
    raw: HPCON,
    api: ConPtyApi,
    _input: OwnedHandle,
    _output: OwnedHandle,
}

// ConPTY handles are kernel-owned resources, and this value is transferred
// between the shell session manager and its cleanup thread while remaining
// exclusively owned by the Rust wrapper.
unsafe impl Send for PseudoConsole {}

impl PseudoConsole {
    fn new(
        input: OwnedHandle,
        output: OwnedHandle,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> io::Result<Self> {
        let api = conpty_api()?;
        let mut raw = 0;
        let result = {
            let _spawn = lock_windows_spawn();
            unsafe { (api.create)(pty_size(cols, rows), input.raw(), output.raw(), 0, &mut raw) }
        };
        if result < 0 {
            return Err(io::Error::other(format!(
                "CreatePseudoConsole failed with HRESULT {result:#x}"
            )));
        }
        Ok(Self {
            raw,
            api,
            _input: input,
            _output: output,
        })
    }

    fn raw(&self) -> HPCON {
        self.raw
    }

    fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let result = unsafe { (self.api.resize)(self.raw, pty_size(Some(cols), Some(rows))) };
        if result < 0 {
            Err(io::Error::other(format!(
                "ResizePseudoConsole failed with HRESULT {result:#x}"
            )))
        } else {
            Ok(())
        }
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        unsafe { (self.api.close)(self.raw) };
    }
}

#[derive(Clone, Copy)]
struct ConPtyApi {
    create: CreatePseudoConsoleFn,
    resize: ResizePseudoConsoleFn,
    close: ClosePseudoConsoleFn,
}

type CreatePseudoConsoleFn =
    unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type ResizePseudoConsoleFn = unsafe extern "system" fn(HPCON, COORD) -> i32;
type ClosePseudoConsoleFn = unsafe extern "system" fn(HPCON);

const KERNEL32_DLL: &[u16] = &[
    b'k' as u16,
    b'e' as u16,
    b'r' as u16,
    b'n' as u16,
    b'e' as u16,
    b'l' as u16,
    b'3' as u16,
    b'2' as u16,
    b'.' as u16,
    b'd' as u16,
    b'l' as u16,
    b'l' as u16,
    0,
];

fn conpty_api() -> io::Result<ConPtyApi> {
    let module = unsafe { GetModuleHandleW(KERNEL32_DLL.as_ptr()) };
    if module.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "kernel32.dll is unavailable",
        ));
    }
    let create = conpty_proc(module, b"CreatePseudoConsole\0")?;
    let resize = conpty_proc(module, b"ResizePseudoConsole\0")?;
    let close = conpty_proc(module, b"ClosePseudoConsole\0")?;
    Ok(ConPtyApi {
        create: unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, CreatePseudoConsoleFn>(
                create,
            )
        },
        resize: unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, ResizePseudoConsoleFn>(
                resize,
            )
        },
        close: unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, ClosePseudoConsoleFn>(close)
        },
    })
}

fn conpty_proc(
    module: windows_sys::Win32::Foundation::HMODULE,
    name: &'static [u8],
) -> io::Result<unsafe extern "system" fn() -> isize> {
    unsafe { GetProcAddress(module, name.as_ptr()) }.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "ConPTY requires Windows 10 version 1809 or newer",
        )
    })
}

fn pty_size(cols: Option<u16>, rows: Option<u16>) -> COORD {
    COORD {
        X: cols.unwrap_or(80).clamp(1, i16::MAX as u16) as i16,
        Y: rows.unwrap_or(24).clamp(1, i16::MAX as u16) as i16,
    }
}

struct PipeSet {
    child_stdin: std::fs::File,
    child_stdout: std::fs::File,
    child_stderr: std::fs::File,
    parent_stdin: std::fs::File,
    parent_stdout: std::fs::File,
    parent_stderr: std::fs::File,
}

struct SecurityCapabilities {
    attributes: SECURITY_CAPABILITIES,
    _sids: Vec<SID_AND_ATTRIBUTES>,
}

impl SecurityCapabilities {
    fn new(security: &AppContainerSecurity) -> Self {
        let mut sids: Vec<_> = security
            .capability_sids()
            .into_iter()
            .map(|sid| SID_AND_ATTRIBUTES {
                Sid: sid,
                // A capability counts in access checks only when enabled.
                Attributes: SE_GROUP_ENABLED as u32,
            })
            .collect();
        let attributes = SECURITY_CAPABILITIES {
            AppContainerSid: security.app_sid(),
            Capabilities: if sids.is_empty() {
                std::ptr::null_mut()
            } else {
                sids.as_mut_ptr()
            },
            CapabilityCount: sids.len() as u32,
            Reserved: 0,
        };
        Self {
            attributes,
            _sids: sids,
        }
    }

    fn apply(&self, list: &mut ProcessAttributeList) -> io::Result<()> {
        // The startup call borrows both the list and this storage.
        unsafe {
            list.update(
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                (&raw const self.attributes).cast(),
                size_of::<SECURITY_CAPABILITIES>(),
            )
        }
    }
}

impl PipeSet {
    fn new() -> io::Result<Self> {
        fn file_pair() -> io::Result<(std::fs::File, std::fs::File)> {
            let (read, write) = create_pipe_pair()?;
            // SAFETY: CreatePipe returned two owned handles.
            Ok(unsafe {
                (
                    std::fs::File::from_raw_handle(read),
                    std::fs::File::from_raw_handle(write),
                )
            })
        }
        let (child_stdin, parent_stdin) = file_pair()?;
        let (parent_stdout, child_stdout) = file_pair()?;
        let (parent_stderr, child_stderr) = file_pair()?;
        Ok(Self {
            child_stdin,
            child_stdout,
            child_stderr,
            parent_stdin,
            parent_stdout,
            parent_stderr,
        })
    }

    fn inheritable_child_ends(&self) -> io::Result<[std::fs::File; 3]> {
        fn inheritable_copy(file: &std::fs::File) -> io::Result<std::fs::File> {
            let file = file.try_clone()?;
            if unsafe {
                SetHandleInformation(
                    file.as_raw_handle(),
                    HANDLE_FLAG_INHERIT,
                    HANDLE_FLAG_INHERIT,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(file)
        }
        Ok([
            inheritable_copy(&self.child_stdin)?,
            inheritable_copy(&self.child_stdout)?,
            inheritable_copy(&self.child_stderr)?,
        ])
    }
}

fn environment_block(overrides: &BTreeMap<String, Option<String>>) -> io::Result<Vec<u16>> {
    environment_block_from(std::env::vars_os(), overrides)
}

/// `inherited` is the environment the child would otherwise get. Orca's own
/// credentials and launch markers are removed from it. Explicit overrides
/// are applied afterward.
fn environment_block_from(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    overrides: &BTreeMap<String, Option<String>>,
) -> io::Result<Vec<u16>> {
    let mut values = inherited
        .into_iter()
        .filter(|(key, _)| {
            !orca_platform::process::is_credential_env(key)
                && !orca_platform::process::is_launch_marker_env(key)
        })
        .collect::<Vec<_>>();
    for (key, value) in overrides {
        validate_windows_environment_entry(OsStr::new(key), value.as_deref().map(OsStr::new))?;
        values.retain(|(existing, _)| !existing.to_string_lossy().eq_ignore_ascii_case(key));
        if let Some(value) = value {
            values.push((OsString::from(key), OsString::from(value)));
        }
    }
    values.sort_by(|a, b| {
        a.0.to_string_lossy()
            .to_ascii_lowercase()
            .cmp(&b.0.to_string_lossy().to_ascii_lowercase())
    });
    let mut block = Vec::new();
    for (key, value) in values {
        block.extend(key.encode_wide());
        block.push('=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

fn launch_command(program: &Path, args: &[OsString]) -> io::Result<(PathBuf, Vec<u16>)> {
    // Match the Win32 path interpretation before choosing an argument encoder.
    let program = std::path::absolute(program)?;
    if is_windows_batch_file(&program) {
        return Ok((command_processor(), batch_command_line(&program, args)?));
    }
    let line = command_line(&program, args);
    Ok((program, line))
}

fn command_processor() -> PathBuf {
    std::env::var_os("COMSPEC")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .map(|root| root.join("System32").join("cmd.exe"))
        })
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"))
}

fn command_line(program: &Path, args: &[OsString]) -> Vec<u16> {
    // A cmd.exe script goes on the line as written, between one pair of
    // quotes: quoted like an argument, its own quotes reach cmd.exe escaped.
    let script = orca_platform::shell::cmd_script(program, args);
    let args = &args[..args.len() - usize::from(script.is_some())];
    let mut line = quote_windows_arg(&program.to_string_lossy());
    for arg in args {
        line.push(' ');
        line.push_str(&quote_windows_arg(&arg.to_string_lossy()));
    }
    if let Some(script) = script {
        line.push(' ');
        line.push_str(&orca_platform::shell::quoted_cmd_script(script).to_string_lossy());
    }
    line.encode_utf16().chain(std::iter::once(0)).collect()
}

fn quote_windows_arg(value: &str) -> String {
    if !value.is_empty() && !value.chars().any(|c| c.is_whitespace() || c == '"') {
        return value.to_string();
    }
    let mut result = String::from("\"");
    let mut slashes = 0;
    for character in value.chars() {
        if character == '\\' {
            slashes += 1;
        } else if character == '"' {
            result.push_str(&"\\".repeat(slashes * 2 + 1));
            result.push(character);
            slashes = 0;
        } else {
            result.push_str(&"\\".repeat(slashes));
            result.push(character);
            slashes = 0;
        }
    }
    result.push_str(&"\\".repeat(slashes * 2));
    result.push('"');
    result
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn exit_status(code: u32) -> ExitStatus {
    use std::os::windows::process::ExitStatusExt;
    ExitStatus::from_raw(code)
}

fn win32(operation: &str, code: u32) -> WindowsSandboxError {
    WindowsSandboxError::Io(io::Error::new(
        io::Error::from_raw_os_error(code as i32).kind(),
        format!("{operation}: {}", io::Error::from_raw_os_error(code as i32)),
    ))
}

struct OwnedHandle {
    raw: HANDLE,
}

// HANDLE ownership is exclusive and the Win32 handle APIs are thread-safe;
// moving the owner between threads does not duplicate or alias the handle.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    fn new(raw: HANDLE) -> Self {
        Self { raw }
    }

    fn raw(&self) -> HANDLE {
        self.raw
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { CloseHandle(self.raw) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SandboxFilesystemMode, WindowsSandboxPolicyInput};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn environment_block_drops_orca_credentials_but_keeps_overrides() {
        let inherited = [
            ("Path", r"C:\Windows"),
            ("DEEPSEEK_API_KEY", "sk-test-credential-178"),
            ("orca_api_key", "sk-test-credential-178"),
            ("BRAVE_SEARCH_API_KEY", "sk-test-credential-178"),
        ]
        .map(|(key, value)| (OsString::from(key), OsString::from(value)));
        let overrides = BTreeMap::from([("EXPLICIT".to_string(), Some("1".to_string()))]);

        let block = String::from_utf16(&environment_block_from(inherited, &overrides).unwrap())
            .expect("environment block is UTF-16");

        assert!(!block.contains("sk-test-credential-178"), "{block:?}");
        assert!(block.contains(r"Path=C:\Windows"), "{block:?}");
        assert!(block.contains("EXPLICIT=1"), "{block:?}");
    }

    #[test]
    fn environment_block_keeps_only_explicit_launch_markers() {
        let inherited = [
            ("RISSO_INVOKED_AS", "inherited"),
            ("risso_npm_bridge", "inherited"),
        ]
        .map(|(key, value)| (OsString::from(key), OsString::from(value)));
        let block = String::from_utf16(
            &environment_block_from(inherited.clone(), &BTreeMap::new()).unwrap(),
        )
        .unwrap();
        assert_eq!(block, "\0");
        let overrides = BTreeMap::from([("RISSO_INVOKED_AS".into(), Some("orca".into()))]);
        let block =
            String::from_utf16(&environment_block_from(inherited, &overrides).unwrap()).unwrap();
        assert_eq!(block, "RISSO_INVOKED_AS=orca\0\0");
    }

    #[test]
    fn environment_block_rejects_nul_overrides() {
        for (key, value) in [
            ("RISSO_TEST\0TAIL", Some("value")),
            ("RISSO_TEST\0TAIL", None),
            ("RISSO_TEST", Some("value\0tail")),
        ] {
            let overrides = BTreeMap::from([(key.to_owned(), value.map(str::to_owned))]);
            let error = environment_block_from([], &overrides)
                .expect_err("sandbox environment must reject NUL");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(
                error.to_string(),
                "Windows process environment contains NUL"
            );
        }
    }

    #[test]
    fn windows_argument_quoting_matches_create_process_contract() {
        assert_eq!(quote_windows_arg("plain"), "plain");
        assert_eq!(quote_windows_arg(""), "\"\"");
        assert_eq!(quote_windows_arg("two words"), "\"two words\"");
        assert_eq!(quote_windows_arg("single'quote"), "single'quote");
        assert_eq!(quote_windows_arg("&|<>^%!"), "&|<>^%!");
        assert_eq!(
            quote_windows_arg("line one\nline two"),
            "\"line one\nline two\""
        );
        assert_eq!(quote_windows_arg(r"路径\文件.txt"), r"路径\文件.txt");
        assert_eq!(
            quote_windows_arg(r"C:\Program Files\orca"),
            r#""C:\Program Files\orca""#
        );
        assert_eq!(quote_windows_arg("a\"b"), "\"a\\\"b\"");
        assert_eq!(
            quote_windows_arg("C:\\Program Files\\Orca\\"),
            "\"C:\\Program Files\\Orca\\\\\""
        );
    }

    #[test]
    fn native_command_line_leaves_a_cmd_script_as_written() {
        let encoded = command_line(
            Path::new(r"C:\Windows\System32\cmd.exe"),
            &["/D", "/S", "/C", r#"echo x > "a b.txt""#].map(OsString::from),
        );
        assert_eq!(
            String::from_utf16(&encoded[..encoded.len() - 1]).expect("UTF-16"),
            r#"C:\Windows\System32\cmd.exe /D /S /C "echo x > "a b.txt"""#
        );
    }

    #[test]
    fn native_command_line_keeps_each_argument_independent() {
        let encoded = command_line(
            Path::new(r"C:\Program Files\Node\node.exe"),
            &[
                OsString::from("-e"),
                OsString::from("process.stdout.write(JSON.stringify(process.argv.slice(1)))"),
                OsString::from(""),
                OsString::from("two words"),
                OsString::from("single'quote"),
                OsString::from("double\"quote"),
                OsString::from("&|<>^%!"),
                OsString::from("line one\nline two"),
                OsString::from(r"路径\文件.txt"),
            ],
        );
        let decoded = String::from_utf16(
            encoded
                .strip_suffix(&[0])
                .expect("nul-terminated command line"),
        )
        .expect("UTF-16 command line");

        assert_eq!(
            decoded,
            "\"C:\\Program Files\\Node\\node.exe\" -e process.stdout.write(JSON.stringify(process.argv.slice(1))) \"\" \"two words\" single'quote \"double\\\"quote\" &|<>^%! \"line one\nline two\" 路径\\文件.txt"
        );
    }

    #[test]
    fn batch_launch_routes_through_cmd_with_hardened_arguments() {
        let (application, command_line) = launch_command(
            Path::new(r"C:\Tools\npx.cmd"),
            &[
                OsString::from("plain"),
                OsString::from("two words"),
                OsString::from("100%"),
            ],
        )
        .expect("batch launch");
        let command_line = String::from_utf16_lossy(
            command_line
                .strip_suffix(&[0])
                .expect("nul-terminated command line"),
        );

        assert!(application.ends_with("cmd.exe"), "{application:?}");
        assert_eq!(
            command_line,
            r#"cmd.exe /E:ON /V:OFF /D /S /C ""C:\Tools\npx.cmd" plain "two words" "100%%cd:~,%"""#
        );
    }

    #[test]
    fn batch_launch_normalizes_trailing_dots_and_spaces_before_detection() {
        let args = ["100%", "%PATH%", "a%20b"].map(OsString::from);
        for script in [r"C:\Tools\x.cmd.", r"C:\Tools\x.cmd "] {
            let (application, command_line) =
                launch_command(Path::new(script), &args).expect("batch launch");
            let command_line = String::from_utf16_lossy(
                command_line
                    .strip_suffix(&[0])
                    .expect("nul-terminated command line"),
            );
            assert_eq!(
                command_line,
                r#"cmd.exe /E:ON /V:OFF /D /S /C ""C:\Tools\x.cmd" "100%%cd:~,%" "%%cd:~,%PATH%%cd:~,%" "a%%cd:~,%20b"""#,
                "{script:?} must use the hardened encoder with the normalized script path"
            );
            assert!(
                application.ends_with("cmd.exe"),
                "{script:?}: {application:?}"
            );
        }
    }

    #[test]
    fn batch_launch_uses_suffixes_without_requiring_a_stem() {
        for (script, expected) in [
            (
                r"C:\Tools\.cmd",
                r#"cmd.exe /E:ON /V:OFF /D /S /C ""C:\Tools\.cmd" "100%%cd:~,%" "%%cd:~,%PATH%%cd:~,%" "a%%cd:~,%20b"""#,
            ),
            (
                r"C:\Tools\.BAT",
                r#"cmd.exe /E:ON /V:OFF /D /S /C ""C:\Tools\.BAT" "100%%cd:~,%" "%%cd:~,%PATH%%cd:~,%" "a%%cd:~,%20b"""#,
            ),
            (
                r"C:\Tools\x.Cmd",
                r#"cmd.exe /E:ON /V:OFF /D /S /C ""C:\Tools\x.Cmd" "100%%cd:~,%" "%%cd:~,%PATH%%cd:~,%" "a%%cd:~,%20b"""#,
            ),
        ] {
            let args = ["100%", "%PATH%", "a%20b"].map(OsString::from);
            let (application, line) =
                launch_command(Path::new(script), &args).expect("batch launch");
            assert!(application.ends_with("cmd.exe"), "{application:?}");
            assert_eq!(
                String::from_utf16(&line[..line.len() - 1]).unwrap(),
                expected,
                "{script:?} must select the hardened encoder"
            );
        }
    }

    #[test]
    fn batch_command_line_matches_std_quoting_and_rejects_newlines() {
        let command_line = batch_command_line(
            Path::new(r"C:\Tools\npx.cmd"),
            &[
                OsString::from("plain"),
                OsString::from("two words"),
                OsString::from("100%"),
                OsString::from(r#"a\"b"#),
                OsString::from(r"C:\"),
                OsString::new(),
            ],
        )
        .expect("batch command line");
        let command_line =
            String::from_utf16(command_line.strip_suffix(&[0]).unwrap()).expect("valid UTF-16");
        assert_eq!(
            command_line,
            r#"cmd.exe /E:ON /V:OFF /D /S /C ""C:\Tools\npx.cmd" plain "two words" "100%%cd:~,%" "a\\""b" "C:\\" """"#
        );
        for newline in ["line\rreturn", "line\nfeed"] {
            assert_eq!(
                batch_command_line(Path::new(r"C:\Tools\npx.cmd"), &[OsString::from(newline)],)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput,
                "newline argument {newline:?} must be refused"
            );
        }
    }

    #[test]
    fn restricted_pipe_child_executes_batch_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let script = temp.path().join("echo-args.cmd");
        std::fs::write(&script, "@echo batch:%~1").expect("write batch fixture");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::WorkspaceWrite,
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: true,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let args = vec![OsString::from("two words")];
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &script,
            args: &args,
            cwd: temp.path(),
            env: &BTreeMap::new(),
            plan: &plan,
            capabilities: &capabilities,
        })
        .expect("restricted batch child");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let output_reader = text_reader(stdout, "stdout");
        let error_reader = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "sandbox batch child");
        let output = output_reader.join().expect("join stdout reader");
        let error = error_reader.join().expect("join stderr reader");

        assert!(status.success(), "{error}");
        assert!(output.contains("batch:two words"), "{output:?}");
    }

    #[test]
    fn restricted_batch_launch_round_trips_with_trailing_dot() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            temp.path().join("x.cmd"),
            "@echo off\r\necho \"%~1\" \"%~2\" \"%~3\"\r\n",
        )
        .expect("write batch fixture");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::WorkspaceWrite,
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: true,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let args = ["100%", "%PATH%", "a%20b"].map(OsString::from);
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &temp.path().join("x.cmd."),
            args: &args,
            cwd: temp.path(),
            env: &BTreeMap::new(),
            plan: &plan,
            capabilities: &capabilities,
        })
        .expect("launch the normalized script in the restricted sandbox");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let stdout = text_reader(stdout, "stdout");
        let stderr = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "normalized batch child");
        let stdout = stdout.join().expect("join stdout reader");
        let stderr = stderr.join().expect("join stderr reader");
        assert!(status.success(), "normalized batch failed: {stderr}");
        assert_eq!(
            stdout, "\"100%\" \"%PATH%\" \"a%20b\"\r\n",
            "the normalized batch script must receive the arguments literally"
        );
    }

    #[test]
    fn restricted_stemless_batch_arguments_round_trip() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            temp.path().join(".cmd"),
            "@echo off\r\necho \"%~1\" \"%~2\" \"%~3\"\r\n",
        )
        .expect("write batch fixture");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::WorkspaceWrite,
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: true,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let args = ["100%", "%PATH%", "a%20b"].map(OsString::from);
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &temp.path().join(".cmd"),
            args: &args,
            cwd: temp.path(),
            env: &BTreeMap::new(),
            plan: &plan,
            capabilities: &capabilities,
        })
        .expect("launch the stemless script in the restricted sandbox");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let stdout = text_reader(stdout, "stdout");
        let stderr = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "stemless batch child");
        let stdout = stdout.join().expect("join stdout reader");
        let stderr = stderr.join().expect("join stderr reader");
        assert!(status.success(), "stemless batch failed: {stderr}");
        assert_eq!(
            stdout, "\"100%\" \"%PATH%\" \"a%20b\"\r\n",
            "the stemless batch script must receive the arguments literally"
        );
    }

    #[test]
    fn restricted_batch_arguments_round_trip_without_expansion() {
        let temp = tempfile::tempdir().expect("tempdir");
        let script = temp.path().join("write-argument.cmd");
        std::fs::write(
            &script,
            "@echo off\r\n>>\"%~dp0arguments.txt\" echo \"%~1\"\r\n",
        )
        .expect("write batch fixture");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::WorkspaceWrite,
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: true,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        // The last argument would close its own quotes if `%CMDCMDLINE:~-1%` expanded
        // to `"`, which would let `&echo injected` run as a second command.
        let arguments = ["100%", "%PATH%", "a%20b", "x%CMDCMDLINE:~-1%&echo injected"];
        let env = BTreeMap::from([("PATH".into(), Some(temp.path().display().to_string()))]);

        for argument in arguments {
            let args = [OsString::from(argument)];
            let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
                program: &script,
                args: &args,
                cwd: temp.path(),
                env: &env,
                plan: &plan,
                capabilities: &capabilities,
            })
            .expect("restricted batch child");
            let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
            drop(stdin);
            let output_reader = text_reader(stdout, "stdout");
            let error_reader = text_reader(stderr, "stderr");
            let status = wait_for_pipe_child(&mut child, "sandbox batch child");
            let output = output_reader.join().expect("join stdout reader");
            let error = error_reader.join().expect("join stderr reader");

            assert!(status.success(), "{error}");
            assert!(
                output.is_empty(),
                "batch argument {argument:?} must not run a second command: {output:?}"
            );
        }

        let expected = arguments
            .iter()
            .map(|argument| format!("\"{argument}\"\r\n"))
            .collect::<String>();
        assert_eq!(
            std::fs::read_to_string(temp.path().join("arguments.txt")).unwrap(),
            expected,
            "the batch script must receive each percent-containing argument exactly"
        );
    }

    #[test]
    fn restricted_pipe_child_runs_with_native_token() {
        run_pipe_child(true, true);
    }

    #[test]
    fn restricted_pty_child_runs_with_native_token_and_resizes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::WorkspaceWrite,
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: true,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let program = PathBuf::from(std::env::var_os("COMSPEC").expect("COMSPEC"));
        let args = vec![
            OsString::from("/D"),
            OsString::from("/S"),
            OsString::from("/C"),
            OsString::from("echo restricted-conpty-ok"),
        ];
        let mut child = SandboxedPty::spawn(
            SandboxSpawnRequest {
                program: &program,
                args: &args,
                cwd: temp.path(),
                env: &BTreeMap::new(),
                plan: &plan,
                capabilities: &capabilities,
            },
            Some(100),
            Some(30),
        )
        .expect("restricted ConPTY child");
        let (mut input, output) = child.take_pty().expect("pty transport");
        let (expected_output_seen, reader) = output_reader(output, "restricted-conpty-ok");
        input.resize(120, 40).expect("resize live ConPTY");
        let status = wait_for_pty_child(&mut child, "restricted ConPTY child");
        wait_for_output_marker(&expected_output_seen, "restricted ConPTY child");
        input.close_terminal();
        let text = reader.join().expect("join ConPTY output reader");
        assert!(status.success(), "{text}");
        assert!(text.contains("restricted-conpty-ok"), "{text:?}");
    }

    #[test]
    fn restricted_powershell_child_initializes_and_runs() {
        let temp = tempfile::tempdir().expect("tempdir");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::WorkspaceWrite,
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: true,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let program = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .map(|root| root.join("PowerShell").join("7").join("pwsh.exe"))
            .filter(|path| path.is_file())
            .unwrap_or_else(powershell_program);
        let args = vec![
            OsString::from("-NoLogo"),
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-Command"),
            OsString::from("Write-Output restricted-powershell-ok"),
        ];
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &program,
            args: &args,
            cwd: temp.path(),
            env: &BTreeMap::new(),
            plan: &plan,
            capabilities: &capabilities,
        })
        .expect("restricted PowerShell child");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let output_reader = text_reader(stdout, "stdout");
        let error_reader = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "restricted PowerShell child");
        let output = output_reader.join().expect("join stdout reader");
        let error = error_reader.join().expect("join stderr reader");
        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        assert!(output.contains("restricted-powershell-ok"), "{output:?}");
    }

    #[test]
    fn appcontainer_powershell_7_initializes_with_full_language() {
        let Some(program) = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .map(|root| root.join("PowerShell").join("7").join("pwsh.exe"))
            .filter(|path| path.is_file())
        else {
            eprintln!("skipping AppContainer PowerShell 7 contract: pwsh.exe is not installed");
            return;
        };
        let temp = tempfile::tempdir().expect("tempdir");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::WorkspaceWrite,
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: false,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let output_path = temp.path().join("appcontainer-pwsh.txt");
        let output_path_literal = output_path.to_string_lossy().replace('\'', "''");
        let args = vec![
            OsString::from("-NoLogo"),
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-Command"),
            OsString::from(format!(
                "Write-Output $ExecutionContext.SessionState.LanguageMode; Set-Content -NoNewline -LiteralPath '{output_path_literal}' -Value appcontainer-powershell-ok; Get-Content -Raw -LiteralPath '{output_path_literal}'"
            )),
        ];
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &program,
            args: &args,
            cwd: temp.path(),
            env: &BTreeMap::new(),
            plan: &plan,
            capabilities: &capabilities,
        })
        .expect("AppContainer PowerShell 7 child");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let output_reader = text_reader(stdout, "stdout");
        let error_reader = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "AppContainer PowerShell 7 child");
        let output = output_reader.join().expect("join stdout reader");
        let error = error_reader.join().expect("join stderr reader");

        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        assert!(output.contains("FullLanguage"), "stdout={output:?}");
        assert!(
            output.contains("appcontainer-powershell-ok"),
            "stdout={output:?}"
        );
        assert_eq!(
            std::fs::read_to_string(output_path).expect("read AppContainer PowerShell output"),
            "appcontainer-powershell-ok"
        );
    }

    #[test]
    fn appcontainer_pipe_child_runs_without_network_capability() {
        run_pipe_child(false, false);
    }

    #[test]
    fn appcontainer_workspace_write_can_write_granted_workspace() {
        run_pipe_child(false, true);
    }

    #[test]
    fn appcontainer_pty_child_runs_and_resizes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::ReadOnly {
                allow_global_read: false,
            },
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: false,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let program = PathBuf::from(std::env::var_os("COMSPEC").expect("COMSPEC"));
        let args = vec![
            OsString::from("/D"),
            OsString::from("/S"),
            OsString::from("/C"),
            OsString::from("echo appcontainer-conpty-ok"),
        ];
        let mut child = SandboxedPty::spawn(
            SandboxSpawnRequest {
                program: &program,
                args: &args,
                cwd: temp.path(),
                env: &BTreeMap::new(),
                plan: &plan,
                capabilities: &capabilities,
            },
            Some(100),
            Some(30),
        )
        .expect("AppContainer ConPTY child");
        let (mut input, output) = child.take_pty().expect("pty transport");
        let (expected_output_seen, reader) = output_reader(output, "appcontainer-conpty-ok");
        input.resize(120, 40).expect("resize live ConPTY");
        let status = wait_for_pty_child(&mut child, "AppContainer ConPTY child");
        wait_for_output_marker(&expected_output_seen, "AppContainer ConPTY child");
        input.close_terminal();
        let text = reader.join().expect("join ConPTY output reader");
        assert!(status.success(), "{text}");
        assert!(text.contains("appcontainer-conpty-ok"), "{text:?}");
    }

    #[test]
    fn appcontainer_without_network_capability_cannot_connect_to_loopback() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = listener.local_addr().expect("listener address").port();
        let temp = tempfile::tempdir().expect("tempdir");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::ReadOnly {
                allow_global_read: false,
            },
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: false,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let program = powershell_program();
        let script = format!(
            "$client = New-Object Net.Sockets.TcpClient; $client.ConnectAsync('127.0.0.1', {port}).Wait(1000); if ($client.Connected) {{ exit 0 }} else {{ exit 1 }}"
        );
        let args = vec![
            OsString::from("-NoLogo"),
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-Command"),
            OsString::from(script),
        ];
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &program,
            args: &args,
            cwd: temp.path(),
            env: &BTreeMap::new(),
            plan: &plan,
            capabilities: &capabilities,
        })
        .expect("AppContainer child");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let output_reader = text_reader(stdout, "stdout");
        let error_reader = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "network-disabled AppContainer child");
        let output = output_reader.join().expect("join stdout reader");
        let error = error_reader.join().expect("join stderr reader");
        assert!(
            !status.success(),
            "network-disabled AppContainer reached loopback: stdout={output:?}, stderr={error:?}"
        );
    }

    #[test]
    fn appcontainer_strict_read_cannot_read_ungranted_sibling_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir(&workspace).expect("workspace");
        let secret = temp.path().join("host-secret.txt");
        std::fs::write(&secret, "must remain private").expect("secret");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::ReadOnly {
                allow_global_read: false,
            },
            cwd: workspace.clone(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access: true,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let mut env = BTreeMap::new();
        env.insert(
            "ORCA_TEST_UNGRANTED_FILE".to_string(),
            Some(secret.display().to_string()),
        );
        let args = vec![
            OsString::from("-NoLogo"),
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-Command"),
            OsString::from(
                "Get-Content -LiteralPath $env:ORCA_TEST_UNGRANTED_FILE -ErrorAction Stop | Out-Null",
            ),
        ];
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &powershell_program(),
            args: &args,
            cwd: &workspace,
            env: &env,
            plan: &plan,
            capabilities: &capabilities,
        })
        .expect("AppContainer child");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let output_reader = text_reader(stdout, "stdout");
        let error_reader = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "strict-read AppContainer child");
        let output = output_reader.join().expect("join stdout reader");
        let error = error_reader.join().expect("join stderr reader");
        assert!(
            !status.success(),
            "strict-read AppContainer accessed an ungranted file: stdout={output:?}, stderr={error:?}"
        );
    }

    #[test]
    fn restricted_workspace_write_cannot_write_another_plans_workspace() {
        let temp = tempfile::tempdir().expect("tempdir");
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        std::fs::create_dir(&first).expect("first workspace");
        std::fs::create_dir(&second).expect("second workspace");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let first_plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &first, true);
        let (status, output, error) =
            run_cmd(&first_plan, &capabilities, &first, "echo one> one.txt", &[]);
        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        assert!(first.join("one.txt").is_file());

        let second_plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &second, true);
        let target = first.join("two.txt");
        let (status, output, error) = run_cmd(
            &second_plan,
            &capabilities,
            &second,
            r#"echo two> "%RISSO_TEST_TARGET%""#,
            &[("RISSO_TEST_TARGET", &target)],
        );

        assert!(
            !target.exists(),
            "expected a refusal: status={status:?}, stdout={output:?}, stderr={error:?}"
        );
        assert!(!status.success(), "stdout={output:?}, stderr={error:?}");
    }

    #[test]
    fn restricted_command_cannot_hard_link_a_protected_metadata_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(workspace.join(".git")).expect(".git");
        let config = workspace.join(".git").join("config");
        std::fs::write(&config, "[core]\n").expect("config");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, true);

        let (status, output, error) = run_cmd(
            &plan,
            &capabilities,
            &workspace,
            r"mklink /H linked-config .git\config",
            &[],
        );
        run_cmd(
            &plan,
            &capabilities,
            &workspace,
            "echo [alias]>> linked-config",
            &[],
        );
        let links = orca_platform::fs::file_links(&std::fs::File::open(&config).expect("config"))
            .expect("link count")
            .count;

        assert_eq!(
            std::fs::read_to_string(&config).expect("config"),
            "[core]\n",
            "expected the metadata file to keep its text"
        );
        assert_eq!(
            links, 1,
            "expected the link to be refused: stdout={output:?}, stderr={error:?}"
        );
        assert!(!status.success(), "stdout={output:?}, stderr={error:?}");
    }

    #[test]
    fn restricted_command_cannot_write_in_existing_metadata_folders() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        for name in [".git", ".agents", ".codex"] {
            std::fs::create_dir_all(workspace.join(name)).expect("metadata folder");
        }
        std::fs::write(workspace.join(".git").join("config"), "[core]\n").expect("config");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, true);

        for script in [
            r"mkdir .agents\skills",
            r"echo x> .codex\config.toml",
            r"echo x> .git\HEAD",
            r"echo [alias]>> .git\config",
            r"mkdir .git\hooks",
        ] {
            run_cmd(&plan, &capabilities, &workspace, script, &[]);
        }

        for absent in [
            r".agents\skills",
            r".codex\config.toml",
            r".git\HEAD",
            r".git\hooks",
        ] {
            assert!(
                !workspace.join(absent).exists(),
                "expected a refusal for {absent}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(workspace.join(".git").join("config")).expect("config"),
            "[core]\n"
        );
    }

    #[test]
    fn restricted_workspace_write_makes_missing_metadata_folders_before_the_command() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir(&workspace).expect("workspace");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, true);

        for script in [
            r"mkdir .agents\skills",
            r"echo x> .codex\config.toml",
            r"echo x> .git\HEAD",
            r"mkdir .git\hooks",
        ] {
            run_cmd(&plan, &capabilities, &workspace, script, &[]);
        }

        for made in [".git", ".agents", ".codex"] {
            assert!(workspace.join(made).is_dir(), "expected {made} to be made");
        }
        for absent in [
            r".agents\skills",
            r".codex\config.toml",
            r".git\HEAD",
            r".git\hooks",
        ] {
            assert!(
                !workspace.join(absent).exists(),
                "expected a refusal for {absent}"
            );
        }
    }

    #[test]
    fn appcontainer_workspace_write_makes_missing_metadata_folders_before_the_command() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir(&workspace).expect("workspace");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, false);

        let (status, output, error) = run_cmd(&plan, &capabilities, &workspace, "echo ok", &[]);

        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        for made in [".git", ".agents", ".codex"] {
            assert!(workspace.join(made).is_dir(), "expected {made} to be made");
        }
    }

    #[test]
    fn read_only_plan_makes_no_metadata_folders() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir(&workspace).expect("workspace");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(
            SandboxFilesystemMode::ReadOnly {
                allow_global_read: true,
            },
            &workspace,
            true,
        );

        let (status, output, error) = run_cmd(&plan, &capabilities, &workspace, "echo ok", &[]);

        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        for name in [".git", ".agents", ".codex"] {
            assert!(!workspace.join(name).exists(), "{name} must not be made");
        }
    }

    #[test]
    fn appcontainer_command_cannot_remove_or_move_entries_outside_its_roots() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        let outside = temp.path().join("outside");
        std::fs::create_dir(&workspace).expect("workspace");
        std::fs::create_dir_all(outside.join("folder")).expect("outside folder");
        std::fs::write(outside.join("file.txt"), "kept").expect("outside file");
        std::fs::write(outside.join("moved-file.txt"), "kept").expect("outside file");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, false);

        for (script, target) in [
            (r#"del "%RISSO_TEST_TARGET%""#, outside.join("file.txt")),
            (
                r#"ren "%RISSO_TEST_TARGET%" renamed-folder"#,
                outside.join("folder"),
            ),
            (
                r#"move "%RISSO_TEST_TARGET%" moved.txt"#,
                outside.join("moved-file.txt"),
            ),
        ] {
            run_cmd(
                &plan,
                &capabilities,
                &workspace,
                script,
                &[("RISSO_TEST_TARGET", &target)],
            );
        }

        assert!(
            outside.join("file.txt").is_file(),
            "expected file.txt to stay"
        );
        assert!(outside.join("folder").is_dir(), "expected folder to stay");
        assert!(
            outside.join("moved-file.txt").is_file(),
            "expected moved-file.txt to stay"
        );
        assert!(!workspace.join("moved.txt").exists());
    }

    #[test]
    fn appcontainer_workspace_write_cannot_write_another_plans_workspace() {
        another_plans_workspace_stays_unwritten(SandboxFilesystemMode::WorkspaceWrite);
    }

    #[test]
    fn appcontainer_strict_read_cannot_write_another_plans_workspace() {
        another_plans_workspace_stays_unwritten(SandboxFilesystemMode::ReadOnly {
            allow_global_read: false,
        });
    }

    /// An AppContainer command under one plan writes its workspace; one
    /// under a second plan, for another workspace, then writes nothing in
    /// it.
    fn another_plans_workspace_stays_unwritten(second_mode: SandboxFilesystemMode) {
        let temp = tempfile::tempdir().expect("tempdir");
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        std::fs::create_dir(&first).expect("first workspace");
        std::fs::create_dir(&second).expect("second workspace");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let first_plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &first, false);
        let (status, output, error) =
            run_cmd(&first_plan, &capabilities, &first, "echo one> one.txt", &[]);
        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        assert!(first.join("one.txt").is_file());

        let second_plan = cmd_plan(second_mode, &second, false);
        let target = first.join("two.txt");
        let (status, output, error) = run_cmd(
            &second_plan,
            &capabilities,
            &second,
            r#"echo two> "%RISSO_TEST_TARGET%""#,
            &[("RISSO_TEST_TARGET", &target)],
        );

        assert!(
            !target.exists(),
            "expected a refusal: status={status:?}, stdout={output:?}, stderr={error:?}"
        );
        assert!(!status.success(), "stdout={output:?}, stderr={error:?}");
    }

    /// A folder one plan let an AppContainer command write is not writable
    /// under a later plan for the same workspace that does not give it.
    #[test]
    fn appcontainer_plan_without_a_granted_folder_cannot_write_it() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        let granted = temp.path().join("granted");
        std::fs::create_dir(&workspace).expect("workspace");
        std::fs::create_dir(&granted).expect("granted folder");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let granting = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: SandboxFilesystemMode::WorkspaceWrite,
            cwd: workspace.clone(),
            readable_roots: Vec::new(),
            writable_roots: vec![granted.clone()],
            denied_roots: Vec::new(),
            network_access: false,
        })
        .expect("sandbox plan");
        let first = granted.join("one.txt");
        let (status, output, error) = run_cmd(
            &granting,
            &capabilities,
            &workspace,
            r#"echo one> "%RISSO_TEST_TARGET%""#,
            &[("RISSO_TEST_TARGET", &first)],
        );
        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        assert!(first.is_file());

        let plain = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, false);
        let second = granted.join("two.txt");
        let (status, output, error) = run_cmd(
            &plain,
            &capabilities,
            &workspace,
            r#"echo two> "%RISSO_TEST_TARGET%""#,
            &[("RISSO_TEST_TARGET", &second)],
        );

        assert!(
            !second.exists(),
            "expected a refusal: status={status:?}, stdout={output:?}, stderr={error:?}"
        );
    }

    #[test]
    fn appcontainer_command_cannot_hard_link_a_protected_metadata_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(workspace.join(".git")).expect(".git");
        let config = workspace.join(".git").join("config");
        std::fs::write(&config, "[core]\n").expect("config");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, false);

        let (status, output, error) = run_cmd(
            &plan,
            &capabilities,
            &workspace,
            r"mklink /H linked-config .git\config",
            &[],
        );
        run_cmd(
            &plan,
            &capabilities,
            &workspace,
            "echo [alias]>> linked-config",
            &[],
        );
        let links = orca_platform::fs::file_links(&std::fs::File::open(&config).expect("config"))
            .expect("link count")
            .count;

        assert_eq!(
            std::fs::read_to_string(&config).expect("config"),
            "[core]\n",
            "expected the metadata file to keep its text"
        );
        assert_eq!(
            links, 1,
            "expected the link to be refused: stdout={output:?}, stderr={error:?}"
        );
        assert!(!status.success(), "stdout={output:?}, stderr={error:?}");
    }

    #[test]
    fn appcontainer_command_cannot_change_existing_metadata_folders() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        for name in [".git", ".agents", ".codex"] {
            std::fs::create_dir_all(workspace.join(name)).expect("metadata folder");
        }
        std::fs::write(workspace.join(".git").join("config"), "[core]\n").expect("config");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, false);

        for script in [
            r"mkdir .agents\skills",
            r"echo x> .codex\config.toml",
            r"echo x> .git\HEAD",
            r"echo [alias]>> .git\config",
            r"mkdir .git\hooks",
            r"ren .git moved-git",
            r"ren .agents moved-agents",
            r"rmdir .codex",
        ] {
            let (status, output, error) = run_cmd(&plan, &capabilities, &workspace, script, &[]);
            eprintln!("{script}: status={status:?}, stdout={output:?}, stderr={error:?}");
        }

        for kept in [".git", ".agents", ".codex"] {
            assert!(workspace.join(kept).is_dir(), "expected {kept} to stay");
        }
        for absent in [
            r".agents\skills",
            r".codex\config.toml",
            r".git\HEAD",
            r".git\hooks",
            "moved-git",
            "moved-agents",
        ] {
            assert!(
                !workspace.join(absent).exists(),
                "expected a refusal for {absent}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(workspace.join(".git").join("config")).expect("config"),
            "[core]\n"
        );
    }

    /// A command with the restricted token cannot move or remove the
    /// workspace's `.git`, `.agents` and `.codex` while it runs.
    #[test]
    fn restricted_command_cannot_move_or_remove_metadata_folders() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        for name in [".git", ".agents", ".codex"] {
            std::fs::create_dir_all(workspace.join(name)).expect("metadata folder");
        }
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, true);

        for script in [
            r"ren .git moved-git",
            r"ren .agents moved-agents",
            r"move .codex moved-codex",
            r"rmdir .codex",
        ] {
            let (status, output, error) = run_cmd(&plan, &capabilities, &workspace, script, &[]);
            eprintln!("{script}: status={status:?}, stdout={output:?}, stderr={error:?}");
        }

        for kept in [".git", ".agents", ".codex"] {
            assert!(workspace.join(kept).is_dir(), "expected {kept} to stay");
        }
        for absent in ["moved-git", "moved-agents", "moved-codex"] {
            assert!(
                !workspace.join(absent).exists(),
                "expected a refusal for {absent}"
            );
        }
    }

    /// The `.git`, `.agents` and `.codex` an AppContainer plan makes where
    /// the workspace had none stay empty whatever its command does.
    #[test]
    fn appcontainer_workspace_write_keeps_made_metadata_folders_unwritten() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir(&workspace).expect("workspace");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, false);

        for script in [
            r"mkdir .agents\skills",
            r"echo x> .codex\config.toml",
            r"echo x> .git\HEAD",
            r"mkdir .git\hooks",
            r"ren .git moved-git",
        ] {
            let (status, output, error) = run_cmd(&plan, &capabilities, &workspace, script, &[]);
            eprintln!("{script}: status={status:?}, stdout={output:?}, stderr={error:?}");
        }

        for made in [".git", ".agents", ".codex"] {
            assert!(workspace.join(made).is_dir(), "expected {made} to be made");
        }
        for absent in [
            r".agents\skills",
            r".codex\config.toml",
            r".git\HEAD",
            r".git\hooks",
            "moved-git",
        ] {
            assert!(
                !workspace.join(absent).exists(),
                "expected a refusal for {absent}"
            );
        }
    }

    /// A command with the restricted token writes the access list of the
    /// workspace's `.git` too; an AppContainer command after it still cannot
    /// change it.
    #[test]
    fn metadata_stays_protected_after_a_command_with_the_other_token() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(workspace.join(".git")).expect(".git");
        let config = workspace.join(".git").join("config");
        std::fs::write(&config, "[core]\n").expect("config");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let contained = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, false);
        let networked = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, true);

        run_cmd(&contained, &capabilities, &workspace, "echo one> one.txt", &[]);
        let (status, output, error) =
            run_cmd(&networked, &capabilities, &workspace, "echo two> two.txt", &[]);
        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        let (status, output, error) = run_cmd(
            &contained,
            &capabilities,
            &workspace,
            r"echo [alias]>> .git\config",
            &[],
        );

        assert_eq!(
            std::fs::read_to_string(&config).expect("config"),
            "[core]\n",
            "status={status:?}, stdout={output:?}, stderr={error:?}"
        );
    }

    /// An AppContainer command still reads the metadata folders it cannot
    /// change, and the person still changes them afterwards.
    #[test]
    fn appcontainer_command_reads_metadata_the_person_still_changes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(workspace.join(".git")).expect(".git");
        std::fs::create_dir_all(workspace.join(".agents")).expect(".agents");
        let config = workspace.join(".git").join("config");
        std::fs::write(&config, "[core]\n").expect("config");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let plan = cmd_plan(SandboxFilesystemMode::WorkspaceWrite, &workspace, false);

        let (status, output, error) =
            run_cmd(&plan, &capabilities, &workspace, r"type .git\config", &[]);

        assert!(status.success(), "stdout={output:?}, stderr={error:?}");
        assert!(output.contains("[core]"), "stdout={output:?}");
        std::fs::write(&config, "[core]\n[user]\n").expect("the person writes .git");
        std::fs::create_dir(workspace.join(".git").join("hooks"))
            .expect("the person adds a folder");
        std::fs::rename(workspace.join(".agents"), workspace.join("agents-moved"))
            .expect("the person moves .agents");
        std::fs::rename(workspace.join("agents-moved"), workspace.join(".agents"))
            .expect("the person moves it back");
    }

    fn cmd_plan(
        mode: SandboxFilesystemMode,
        cwd: &Path,
        network_access: bool,
    ) -> WindowsSandboxPlan {
        WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode,
            cwd: cwd.to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access,
        })
        .expect("sandbox plan")
    }

    /// Runs `script` with cmd.exe under `plan` and returns its exit status,
    /// standard output and standard error.
    fn run_cmd(
        plan: &WindowsSandboxPlan,
        capabilities: &CapabilityStore,
        cwd: &Path,
        script: &str,
        env: &[(&str, &Path)],
    ) -> (ExitStatus, String, String) {
        let program = PathBuf::from(std::env::var_os("COMSPEC").expect("COMSPEC"));
        let args = ["/D", "/S", "/C", script].map(OsString::from);
        let env = env
            .iter()
            .map(|(name, path)| ((*name).to_string(), Some(path.display().to_string())))
            .collect::<BTreeMap<_, _>>();
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &program,
            args: &args,
            cwd,
            env: &env,
            plan,
            capabilities,
        })
        .expect("sandboxed cmd.exe");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let output_reader = text_reader(stdout, "stdout");
        let error_reader = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "sandboxed cmd.exe");
        let output = output_reader.join().expect("join stdout reader");
        let error = error_reader.join().expect("join stderr reader");
        (status, output, error)
    }

    fn run_pipe_child(network_access: bool, allow_global_read: bool) {
        let temp = tempfile::tempdir().expect("tempdir");
        let plan = WindowsSandboxPlan::build(WindowsSandboxPolicyInput {
            mode: if allow_global_read {
                SandboxFilesystemMode::WorkspaceWrite
            } else {
                SandboxFilesystemMode::ReadOnly {
                    allow_global_read: false,
                }
            },
            cwd: temp.path().to_path_buf(),
            readable_roots: Vec::new(),
            writable_roots: Vec::new(),
            denied_roots: Vec::new(),
            network_access,
        })
        .expect("sandbox plan");
        let capabilities = CapabilityStore::new(temp.path().join("capabilities"));
        let program = PathBuf::from(std::env::var_os("COMSPEC").expect("COMSPEC"));
        let script = if allow_global_read {
            "echo sandbox-ok > sandbox-output.txt && type sandbox-output.txt"
        } else {
            "echo sandbox-ok"
        };
        let args = vec![
            OsString::from("/D"),
            OsString::from("/S"),
            OsString::from("/C"),
            OsString::from(script),
        ];
        let mut child = SandboxedChild::spawn(SandboxSpawnRequest {
            program: &program,
            args: &args,
            cwd: temp.path(),
            env: &BTreeMap::new(),
            plan: &plan,
            capabilities: &capabilities,
        })
        .expect("restricted child");
        let (stdin, stdout, stderr) = child.take_stdio().expect("stdio");
        drop(stdin);
        let output_reader = text_reader(stdout, "stdout");
        let error_reader = text_reader(stderr, "stderr");
        let status = wait_for_pipe_child(&mut child, "sandbox pipe child");
        let output = output_reader.join().expect("join stdout reader");
        let error = error_reader.join().expect("join stderr reader");
        assert!(status.success(), "{error}");
        assert!(output.contains("sandbox-ok"), "{output:?}");
        if allow_global_read {
            assert_eq!(
                std::fs::read_to_string(temp.path().join("sandbox-output.txt"))
                    .expect("granted workspace output")
                    .trim(),
                "sandbox-ok"
            );
        }
    }

    fn powershell_program() -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"))
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe")
    }

    fn output_reader(
        mut output: Box<dyn Read + Send>,
        expected: &str,
    ) -> (Arc<AtomicBool>, std::thread::JoinHandle<String>) {
        let expected_output_seen = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&expected_output_seen);
        let expected = expected.as_bytes().to_vec();
        let handle = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                match output.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        bytes.extend_from_slice(&buffer[..count]);
                        if bytes
                            .windows(expected.len())
                            .any(|window| window == expected)
                        {
                            observed.store(true, Ordering::Release);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => panic!("read sandbox ConPTY output: {error}"),
                }
            }
            String::from_utf8_lossy(&bytes).into_owned()
        });
        (expected_output_seen, handle)
    }

    fn text_reader(
        mut output: Box<dyn Read + Send>,
        label: &'static str,
    ) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut text = String::new();
            output
                .read_to_string(&mut text)
                .unwrap_or_else(|error| panic!("read sandbox {label}: {error}"));
            text
        })
    }

    fn wait_for_pipe_child(child: &mut SandboxedChild, label: &str) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().expect("poll sandbox pipe child") {
                return status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{label} did not exit before the 10-second deadline");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_pty_child(child: &mut SandboxedPty, label: &str) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().expect("poll sandbox ConPTY child") {
                return status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{label} did not exit before the 10-second deadline");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_output_marker(expected_output_seen: &AtomicBool, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !expected_output_seen.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "{label} did not produce its expected output marker"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
