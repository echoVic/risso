use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::WindowsProcessGroup;

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, HPCON, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

/// Serializes platform std spawns, the lifetime of inheritable copies for
/// native pipe launches, and `CreatePseudoConsole` starting conhost with
/// inheritable handles. The later ConPTY child launch disables inheritance.
/// Std's lock is private. A spawn outside this lock can still pick up handles
/// during either native window.
pub fn lock_windows_spawn() -> MutexGuard<'static, ()> {
    static SPAWN: Mutex<()> = Mutex::new(());
    SPAWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Owns the attribute list and the storage for its handle arrays through CreateProcessW.
pub struct ProcessAttributeList {
    buffer: Vec<usize>,
    handles: Vec<HANDLE>,
    jobs: Box<[HANDLE; 1]>,
}

impl ProcessAttributeList {
    pub fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0; size.div_ceil(size_of::<usize>())];
        if unsafe {
            InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), count, 0, &mut size)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            buffer,
            handles: Vec::new(),
            jobs: Box::new([null_mut()]),
        })
    }

    pub fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr().cast()
    }

    /// # Safety
    /// The value must meet the Windows contract for `attribute` and any referenced
    /// storage and handles must stay valid until this list is dropped.
    pub unsafe fn update(
        &mut self,
        attribute: usize,
        value: *const std::ffi::c_void,
        size: usize,
    ) -> io::Result<()> {
        if unsafe {
            UpdateProcThreadAttribute(
                self.as_mut_ptr(),
                0,
                attribute,
                value,
                size,
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn set_handle_list(&mut self, handles: Vec<HANDLE>) -> io::Result<()> {
        let value = handles.as_ptr().cast();
        let size = size_of_val(handles.as_slice());
        unsafe { self.update(PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, value, size)? };
        self.handles = handles;
        Ok(())
    }

    pub fn set_job(&mut self, job: HANDLE) -> io::Result<()> {
        let jobs = Box::new([job]);
        unsafe {
            self.update(
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                jobs.as_ptr().cast(),
                size_of::<HANDLE>(),
            )?
        };
        self.jobs = jobs;
        Ok(())
    }

    /// # Safety
    /// `console` must be a live pseudoconsole and remain valid until this
    /// attribute list is dropped.
    pub unsafe fn set_pseudo_console(&mut self, console: HPCON) -> io::Result<()> {
        // This attribute takes the HPCON itself, not the address of a handle.
        unsafe {
            self.update(
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console as _,
                size_of::<HPCON>(),
            )
        }
    }
}

impl Drop for ProcessAttributeList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}

/// Standard streams for a native launch. Stable std does not expose the stdio
/// configuration of a Command or let us construct its Child from a HANDLE.
pub enum ProcessStdio {
    Inherit,
    Null,
    Pipe,
    File(File),
}

pub struct DetachedProcessOptions {
    pub streams: [ProcessStdio; 3],
    pub process_group: WindowsProcessGroup,
}

impl From<[ProcessStdio; 3]> for DetachedProcessOptions {
    fn from(streams: [ProcessStdio; 3]) -> Self {
        Self {
            streams,
            process_group: WindowsProcessGroup::Inherit,
        }
    }
}

#[derive(Debug)]
pub struct ScopedChild {
    process: OwnedHandle,
    pid: u32,
    pub stdin: Option<File>,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
}

impl ScopedChild {
    pub fn id(&self) -> u32 {
        self.pid
    }

    pub fn kill(&mut self) -> io::Result<()> {
        if self.try_wait()?.is_none()
            && unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.wait_for(0)
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.stdin.take();
        self.wait_for(INFINITE)?
            .ok_or_else(|| io::Error::other("child remained active after wait"))
    }

    fn wait_for(&self, timeout: u32) -> io::Result<Option<ExitStatus>> {
        let process = self.process.as_raw_handle();
        match unsafe { WaitForSingleObject(process, timeout) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(process, &mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(ExitStatus::from_raw(code)))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }
}

pub(super) fn spawn(
    command: &Command,
    options: DetachedProcessOptions,
    job: Option<HANDLE>,
) -> io::Result<ScopedChild> {
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

    let cwd = command
        .get_current_dir()
        .map(windows_launch_current_dir)
        .transpose()?;
    let (program, mut line) = launch_command(command)?;
    let environment = crate::terminal::environment_block(command)?;
    let [stdin, stdout, stderr] = options.streams;
    let (stdin, parent_stdin) = prepare_stream(stdin, STD_INPUT_HANDLE)?;
    let (stdout, parent_stdout) = prepare_stream(stdout, STD_OUTPUT_HANDLE)?;
    let (stderr, parent_stderr) = prepare_stream(stderr, STD_ERROR_HANDLE)?;
    let info = {
        let _spawn = lock_windows_spawn();
        let stdin = stdin.inherit()?;
        let stdout = stdout.inherit()?;
        let stderr = stderr.inherit()?;
        let raw = |handle: &Option<OwnedHandle>| {
            handle
                .as_ref()
                .map_or(null_mut(), AsRawHandle::as_raw_handle)
        };
        let [stdin_raw, stdout_raw, stderr_raw] = [&stdin, &stdout, &stderr].map(raw);
        let handles: Vec<_> = [stdin_raw, stdout_raw, stderr_raw]
            .into_iter()
            .filter(|handle| !handle.is_null())
            .collect();
        let inherit = !handles.is_empty();
        let mut attributes = if inherit {
            let mut list = ProcessAttributeList::new(1)?;
            list.set_handle_list(handles)?;
            Some(list)
        } else {
            None
        };
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: if inherit {
                    size_of::<STARTUPINFOEXW>()
                } else {
                    size_of::<STARTUPINFOW>()
                } as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: stdin_raw,
                hStdOutput: stdout_raw,
                hStdError: stderr_raw,
                ..Default::default()
            },
            lpAttributeList: attributes
                .as_mut()
                .map_or(null_mut(), ProcessAttributeList::as_mut_ptr),
        };
        let mut info = PROCESS_INFORMATION::default();
        let mut flags = CREATE_UNICODE_ENVIRONMENT | options.process_group.creation_flags();
        if inherit {
            flags |= EXTENDED_STARTUPINFO_PRESENT;
        }
        if job.is_some() {
            flags |= CREATE_SUSPENDED;
        }
        if unsafe {
            CreateProcessW(
                program.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                i32::from(inherit),
                flags,
                environment.as_ptr().cast(),
                cwd.as_ref().map_or(null(), |path| path.as_ptr()),
                &startup.StartupInfo,
                &mut info,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        info
    };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    let mut child = ScopedChild {
        process: unsafe { OwnedHandle::from_raw_handle(info.hProcess) },
        pid: info.dwProcessId,
        stdin: parent_stdin,
        stdout: parent_stdout,
        stderr: parent_stderr,
    };
    if let Some(job) = job {
        // Resume only after the process has been assigned to its job.
        if unsafe { AssignProcessToJobObject(job, info.hProcess) } == 0
            || unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX
        {
            let error = io::Error::last_os_error();
            if child.kill().is_ok() {
                let _ = child.wait();
            }
            return Err(error);
        }
    }
    Ok(child)
}

enum ChildStream {
    Standard(u32),
    Owned(OwnedHandle),
}

impl ChildStream {
    fn inherit(&self) -> io::Result<Option<OwnedHandle>> {
        let raw = match self {
            Self::Standard(id) => unsafe { GetStdHandle(*id) },
            Self::Owned(handle) => handle.as_raw_handle(),
        };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return Ok(None);
        }
        let process = unsafe { GetCurrentProcess() };
        let mut duplicate = null_mut();
        if unsafe {
            DuplicateHandle(
                process,
                raw,
                process,
                &mut duplicate,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(unsafe { OwnedHandle::from_raw_handle(duplicate) }))
    }
}

fn prepare_stream(stream: ProcessStdio, id: u32) -> io::Result<(ChildStream, Option<File>)> {
    let input = id == STD_INPUT_HANDLE;
    let handle = match stream {
        ProcessStdio::Inherit => return Ok((ChildStream::Standard(id), None)),
        ProcessStdio::Null => OpenOptions::new()
            .read(input)
            .write(!input)
            .open("NUL")?
            .into(),
        ProcessStdio::File(file) => OwnedHandle::from(file),
        ProcessStdio::Pipe => {
            let mut read = null_mut();
            let mut write = null_mut();
            if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let read = unsafe { OwnedHandle::from_raw_handle(read) };
            let write = unsafe { OwnedHandle::from_raw_handle(write) };
            let (child, parent) = if input { (read, write) } else { (write, read) };
            return Ok((ChildStream::Owned(child), Some(File::from(parent))));
        }
    };
    Ok((ChildStream::Owned(handle), None))
}

/// Encode a NUL-terminated Win32 cwd, using the ordinary spelling when equivalent.
pub fn windows_launch_current_dir(dir: &Path) -> io::Result<Vec<u16>> {
    let path = wide(dir.as_os_str())?;
    Ok(super::windows_current_dir::normalize_windows_current_dir(
        path,
        is_absolute_exact,
    ))
}

fn is_absolute_exact(path: &[u16]) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;

    let Ok(capacity) = u32::try_from(path.len()) else {
        return false;
    };
    let mut normalized = vec![0; path.len()];
    let len =
        unsafe { GetFullPathNameW(path.as_ptr(), capacity, normalized.as_mut_ptr(), null_mut()) };
    len != 0 && len as usize == path.len() - 1 && normalized == path
}

pub(crate) fn launch_command(command: &Command) -> io::Result<(Vec<u16>, Vec<u16>)> {
    let program = resolve_program(command)?;
    for arg in command.get_args() {
        wide(arg)?;
    }
    if super::is_windows_batch_file(&program) {
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let shell = system_directory(GetSystemDirectoryW)?.join("cmd.exe");
        let line = batch_command_line(
            &program,
            &command.get_args().map(OsString::from).collect::<Vec<_>>(),
        )?;
        Ok((wide(shell.as_os_str())?, line))
    } else {
        Ok((
            wide(program.as_os_str())?,
            crate::terminal::command_line(command),
        ))
    }
}

fn resolve_program(command: &Command) -> io::Result<PathBuf> {
    use crate::shell::{executable_guard_roots, find_windows_program_on_path};
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemDirectoryW, GetWindowsDirectoryW,
    };

    let program = Path::new(command.get_program());
    wide(program.as_os_str())?;
    let Some(filename) = program.file_name() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing program file name",
        ));
    };
    if program.as_os_str() != filename {
        let mut with_exe = program.as_os_str().to_os_string();
        with_exe.push(".exe");
        let with_exe = PathBuf::from(with_exe);
        return std::path::absolute(
            if !program
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && with_exe.is_file()
            {
                &with_exe
            } else {
                program
            },
        );
    }
    let child_env = |name| {
        command
            .get_envs()
            .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value))
    };
    let child_path = child_env("PATH").flatten();
    let parent_pathext = std::env::var_os("PATHEXT");
    let pathext = child_env("PATHEXT").unwrap_or(parent_pathext.as_deref());
    let child_dirs = child_path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| !dir.as_os_str().is_empty());
    let application_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_owned));
    let parent_path = std::env::var_os("PATH");
    let directories = child_dirs
        .chain(application_dir)
        .chain(system_directory(GetSystemDirectoryW).ok())
        .chain(system_directory(GetWindowsDirectoryW).ok())
        .chain(
            parent_path
                .as_deref()
                .into_iter()
                .flat_map(std::env::split_paths),
        )
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect::<Vec<_>>();
    // Keep the pre-PATHEXT lookup used by std and the pipe launcher. Only
    // programs that need the new suffix search have to clear the cwd guards.
    let mut original_name = filename.to_os_string();
    if !filename.as_encoded_bytes().contains(&b'.') {
        original_name.push(".exe");
    }
    directories
        .iter()
        .map(|dir| dir.join(&original_name))
        .find(|candidate| candidate.is_file())
        .or_else(|| {
            let guard_roots = executable_guard_roots(command.get_current_dir());
            find_windows_program_on_path(filename, pathext, directories.into_iter(), &guard_roots)
        })
        .map(std::path::absolute)
        .transpose()?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Windows process program not found"))
}

fn system_directory(get: unsafe extern "system" fn(*mut u16, u32) -> u32) -> io::Result<PathBuf> {
    let mut buffer = vec![0; 260];
    loop {
        let size = unsafe { get(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        if size < buffer.len() {
            return Ok(PathBuf::from(OsString::from_wide(&buffer[..size])));
        }
        buffer.resize(size + 1, 0);
    }
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<_> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows process argument contains NUL",
        ));
    }
    units.push(0);
    Ok(units)
}

pub fn batch_command_line(program: &Path, args: &[OsString]) -> io::Result<Vec<u16>> {
    let program = wide(program.as_os_str())?;
    let program = program
        .strip_suffix(&[0])
        .expect("wide path has terminator");
    if program.contains(&(b'"' as u16)) || program.last() == Some(&(b'\\' as u16)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows batch paths may not contain quotes or end with a backslash",
        ));
    }
    // /S strips the intentional outer quote pair after /C, preserving the
    // quoted batch path and its arguments as one command string.
    let mut line: Vec<u16> = "cmd.exe /E:ON /V:OFF /D /S /C \"\""
        .encode_utf16()
        .collect();
    line.extend_from_slice(program);
    line.push(b'"' as u16);
    for arg in args {
        line.push(b' ' as u16);
        append_batch_arg(&mut line, arg)?;
    }
    line.push(b'"' as u16);
    line.push(0);
    Ok(line)
}

fn append_batch_arg(line: &mut Vec<u16>, arg: &OsStr) -> io::Result<()> {
    let units: Vec<u16> = arg.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows process argument contains NUL",
        ));
    }
    // Reject CR and LF before encoding: cmd can truncate the argument list
    // at either. Only regular arguments are accepted by this builder.
    if units.iter().any(|unit| matches!(unit, 0x0d | 0x0a)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows batch arguments may not contain newlines",
        ));
    }
    let safe_punctuation = "#$*+-./:?@\\_";
    let quote = units.is_empty()
        || units.last() == Some(&(b'\\' as u16))
        || char::decode_utf16(units.iter().copied()).any(|decoded| {
            let Ok(ch) = decoded else {
                return false;
            };
            (ch.is_ascii() && !(ch.is_ascii_alphanumeric() || safe_punctuation.contains(ch)))
                || ch.is_control()
        });
    if quote {
        line.push(b'"' as u16);
    }
    let mut backslashes = 0;
    for unit in units {
        if unit == b'\\' as u16 {
            backslashes += 1;
        } else {
            if unit == b'"' as u16 {
                line.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
                line.push(b'"' as u16);
            } else if unit == b'%' as u16 {
                // Match std's append_bat_arg. The percent below completes
                // the empty substring expansion used to preserve a literal %.
                line.extend("%%cd:~,".encode_utf16());
            }
            backslashes = 0;
        }
        line.push(unit);
    }
    if quote {
        line.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
        line.push(b'"' as u16);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let mut command = Command::new(script);
            command.args(["100%", "%PATH%", "a%20b"]);
            let (application, line) = launch_command(&command).expect("batch launch");
            let application =
                PathBuf::from(OsString::from_wide(&application[..application.len() - 1]));
            assert!(application.ends_with("cmd.exe"), "{application:?}");
            assert_eq!(
                String::from_utf16(&line[..line.len() - 1]).unwrap(),
                expected,
                "{script:?} must select the hardened encoder"
            );
        }
    }
}
