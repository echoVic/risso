use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

/// Process IDs and executable names of processes owned by the current user.
///
/// If a process's owner cannot be read, it is included when its session matches ours.
pub fn current_user_processes() -> io::Result<Vec<(u32, String)>> {
    let current_user = token_user(unsafe { GetCurrentProcess() })?;
    let current_sid = current_user.sid();
    let current_session = session_id(unsafe { GetCurrentProcessId() })?;

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };

    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut processes = Vec::new();
    loop {
        let pid = entry.th32ProcessID;
        if !matches!(pid, 0 | 4)
            && process_owner_matches(pid, current_sid).unwrap_or_else(|_| {
                // A process in our session can be inaccessible, for example if it is elevated.
                session_id(pid).is_ok_and(|session| session == current_session)
            })
        {
            let len = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            processes.push((pid, String::from_utf16_lossy(&entry.szExeFile[..len])));
        }

        if unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                return Ok(processes);
            }
            return Err(error);
        }
    }
}

fn session_id(pid: u32) -> io::Result<u32> {
    let mut session = 0;
    if unsafe { ProcessIdToSessionId(pid, &mut session) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(session)
}

fn process_owner_matches(pid: u32, current_sid: PSID) -> io::Result<bool> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let user = token_user(process.as_raw_handle())?;
    // Both SIDs come from TokenUser buffers that remain alive for the comparison.
    Ok(unsafe { EqualSid(user.sid(), current_sid) } != 0)
}

// TOKEN_USER contains a pointer to a SID stored in the same buffer.
struct TokenUserBuffer(Vec<u64>);

impl TokenUserBuffer {
    fn sid(&self) -> PSID {
        // The buffer is aligned for TOKEN_USER and initialized by GetTokenInformation.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

fn token_user(process: HANDLE) -> io::Result<TokenUserBuffer> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };

    let mut len = 0;
    if unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut len) }
        == 0
    {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            return Err(error);
        }
    }

    let mut buffer = vec![0u64; (len as usize).div_ceil(size_of::<u64>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            len,
            &mut len,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(TokenUserBuffer(buffer))
}

#[cfg(all(test, windows))]
mod tests {
    use super::current_user_processes;
    use std::process::{self, Child, Command, Stdio};

    struct PingChild(Child);

    impl Drop for PingChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn current_user_processes_include_self_and_child() {
        let child = PingChild(
            Command::new("ping.exe")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn ping"),
        );
        let processes = current_user_processes().expect("list current user's processes");
        assert!(processes.iter().any(|(pid, name)| {
            *pid == process::id() && name.to_ascii_lowercase().ends_with(".exe")
        }));
        assert!(processes.iter().any(|(pid, _)| *pid == child.0.id()));
        assert!(processes.iter().all(|(pid, _)| !matches!(pid, 0 | 4)));
    }
}
