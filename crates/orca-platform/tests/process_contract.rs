#[test]
fn named_or_inherited_spawn_owns_a_child_process() {
    use orca_platform::process::ProcessJob;

    let job_name = format!(
        r"Local\Orca.ProcessContract.Inherited.{}",
        std::process::id()
    );
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("cmd.exe");
        command.args(["/C", "exit", "0"]);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "exit 0"]);
        command
    };
    let (mut child, _job) = ProcessJob::spawn_named_or_inherited(&mut command, &job_name)
        .expect("spawn child in a named or inherited Job Object");
    let status = child.wait().expect("wait child");
    assert!(status.success());
}

#[cfg(windows)]
#[test]
fn detached_batch_arguments_round_trip_without_expansion() {
    use std::fs::{File, read, read_to_string, write};
    use std::process::Command;
    use std::time::{Duration, Instant};

    use orca_platform::process::{ProcessJob, ProcessStdio};

    let temp = tempfile::tempdir().expect("tempdir");
    let script = temp.path().join("write-argument.cmd");
    write(
        &script,
        "@echo off\r\n>>\"%~dp0arguments.txt\" echo \"%~1\"\r\n",
    )
    .expect("write batch fixture");
    // The last argument would close its own quotes if `%CMDCMDLINE:~-1%` expanded
    // to `"`, which would let `&echo injected` run as a second command.
    let arguments = ["100%", "%PATH%", "a%20b", "x%CMDCMDLINE:~-1%&echo injected"];
    let stdout = temp.path().join("stdout");
    let stderr = temp.path().join("stderr");

    for argument in arguments {
        let mut command = Command::new(&script);
        command
            .arg(argument)
            .env("PATH", temp.path())
            .current_dir(temp.path());
        let (mut child, _job) = ProcessJob::spawn_detached(
            &command,
            [
                ProcessStdio::Null,
                ProcessStdio::File(File::create(&stdout).unwrap()),
                ProcessStdio::File(File::create(&stderr).unwrap()),
            ],
        )
        .expect("spawn detached batch file");
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll batch child") {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().expect("stop timed-out batch child");
                child.wait().expect("reap timed-out batch child");
                panic!("detached batch did not exit within 30s");
            }
            std::thread::sleep(Duration::from_millis(10));
        };

        assert!(status.success(), "{}", read_to_string(&stderr).unwrap());
        let output = read(&stdout).unwrap();
        assert!(
            output.is_empty(),
            "batch argument {argument:?} must not run a second command: {:?}",
            String::from_utf8_lossy(&output)
        );
    }

    let expected = arguments
        .iter()
        .map(|argument| format!("\"{argument}\"\r\n"))
        .collect::<String>();
    assert_eq!(
        read_to_string(temp.path().join("arguments.txt")).unwrap(),
        expected,
        "the batch script must receive each percent-containing argument exactly"
    );
}

#[cfg(windows)]
#[test]
fn detached_stemless_batch_arguments_round_trip() {
    use std::fs::{File, read_to_string, write};
    use std::process::Command;
    use std::time::{Duration, Instant};

    use orca_platform::process::{ProcessJob, ProcessStdio};

    let temp = tempfile::tempdir().expect("tempdir");
    let script = temp.path().join(".cmd");
    write(&script, "@echo off\r\necho \"%~1\" \"%~2\" \"%~3\"\r\n")
        .expect("write stemless batch fixture");
    let stdout = temp.path().join("stdout");
    let stderr = temp.path().join("stderr");
    let mut command = Command::new(&script);
    command.args(["100%", "%PATH%", "a%20b"]);
    let (mut child, _job) = ProcessJob::spawn_detached(
        &command,
        [
            ProcessStdio::Null,
            ProcessStdio::File(File::create(&stdout).unwrap()),
            ProcessStdio::File(File::create(&stderr).unwrap()),
        ],
    )
    .expect("spawn detached stemless batch file");
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll stemless batch child") {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().expect("stop timed-out stemless batch child");
            child.wait().expect("reap timed-out stemless batch child");
            panic!("detached stemless batch did not exit within 30s");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "{}", read_to_string(&stderr).unwrap());
    assert_eq!(
        read_to_string(stdout).unwrap(),
        "\"100%\" \"%PATH%\" \"a%20b\"\r\n",
        "a batch script named .cmd must receive percent-containing arguments literally"
    );
}

#[cfg(windows)]
#[test]
#[allow(deprecated)]
fn windows_job_object_can_terminate_a_child_tree() {
    use std::time::{Duration, Instant};

    use orca_platform::process::ProcessJob;

    let temp = tempfile::tempdir().expect("tempdir");
    let release = temp.path().join("release");
    let descendant_pid = temp.path().join("descendant-pid");
    let job_name = format!(r"Local\Orca.ProcessContract.{}", std::process::id());
    let mut command = std::process::Command::new(std::env::current_exe().expect("test executable"));
    command
        .args([
            "--exact",
            "windows_job_object_descendant_helper",
            "--nocapture",
        ])
        .env("ORCA_JOB_TEST_RELEASE", &release)
        .env("ORCA_JOB_TEST_DESCENDANT_PID", &descendant_pid);
    let (mut child, job) = ProcessJob::spawn_named(&mut command, &job_name)
        .expect("spawn Windows job helper inside named Job Object");
    let recovered_job = ProcessJob::open_named(&job_name).expect("open named Job Object");
    assert!(
        recovered_job
            .contains_process(child.id())
            .expect("inspect named Job Object"),
        "reopened Job Object must retain process identity"
    );
    std::fs::write(&release, []).expect("release helper");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !descendant_pid.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let descendant_pid = std::fs::read_to_string(&descendant_pid)
        .expect("descendant PID marker")
        .trim()
        .parse::<u32>()
        .expect("valid descendant PID");

    drop(job);
    assert!(
        child.try_wait().expect("inspect child").is_none(),
        "a recovered Job Object handle must preserve ownership"
    );
    drop(recovered_job);
    let _status = child
        .wait_timeout(Duration::from_secs(3))
        .expect("wait for terminated child")
        .expect("child must terminate");

    let deadline = Instant::now() + Duration::from_secs(3);
    while windows_process_is_running(descendant_pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !windows_process_is_running(descendant_pid),
        "closing a kill-on-close Job Object must terminate descendants"
    );
}

#[cfg(windows)]
#[test]
#[allow(deprecated)]
fn windows_spawned_child_enters_job_before_running_user_code() {
    use std::time::Duration;

    use orca_platform::process::ProcessJob;

    let temp = tempfile::tempdir().expect("tempdir");
    let result_path = temp.path().join("membership");
    let job_name = format!(
        r"Local\Orca.ProcessContract.FirstInstruction.{}",
        std::process::id()
    );
    let mut command = std::process::Command::new(std::env::current_exe().expect("test executable"));
    command
        .args(["--exact", "windows_job_membership_helper", "--nocapture"])
        .env("ORCA_JOB_TEST_NAME", &job_name)
        .env("ORCA_JOB_TEST_MEMBERSHIP", &result_path);

    let (mut child, _job) = ProcessJob::spawn_named(&mut command, &job_name)
        .expect("spawn child atomically inside named Job Object");
    let status = child
        .wait_timeout(Duration::from_secs(3))
        .expect("wait for membership helper")
        .expect("membership helper must exit");

    assert!(status.success(), "membership helper failed: {status}");
    assert_eq!(
        std::fs::read_to_string(result_path).expect("membership result"),
        "owned",
        "the child must belong to its Job Object before user code executes"
    );
}

#[cfg(windows)]
#[test]
fn windows_job_membership_helper() {
    use orca_platform::process::ProcessJob;

    let Some(job_name) = std::env::var_os("ORCA_JOB_TEST_NAME") else {
        return;
    };
    let result_path = std::env::var_os("ORCA_JOB_TEST_MEMBERSHIP").expect("membership result path");
    let owned = ProcessJob::open_named(&job_name.to_string_lossy())
        .and_then(|job| job.contains_process(std::process::id()))
        .unwrap_or(false);
    std::fs::write(result_path, if owned { "owned" } else { "escaped" })
        .expect("write membership result");
}

#[cfg(windows)]
#[test]
fn windows_job_object_descendant_helper() {
    use std::time::{Duration, Instant};

    let Some(release) = std::env::var_os("ORCA_JOB_TEST_RELEASE") else {
        return;
    };
    let descendant_pid =
        std::env::var_os("ORCA_JOB_TEST_DESCENDANT_PID").expect("descendant PID marker path");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !std::path::Path::new(&release).exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        std::path::Path::new(&release).exists(),
        "helper release timed out"
    );

    let mut descendant = std::process::Command::new("cmd.exe")
        .args(["/D", "/S", "/C", "ping", "-n", "30", "127.0.0.1"])
        .spawn()
        .expect("spawn Windows descendant");
    std::fs::write(descendant_pid, descendant.id().to_string()).expect("write descendant PID");
    let _ = descendant.wait();
}

#[cfg(windows)]
#[test]
fn windows_background_child_does_not_hold_parent_capture_open() {
    let temp = tempfile::tempdir().expect("tempdir");
    let child_pid = temp.path().join("background-child-pid");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "windows_background_capture_parent_helper",
            "--nocapture",
        ])
        .env("ORCA_BACKGROUND_CHILD_PID", &child_pid)
        .output()
        .expect("run background capture parent");

    assert!(output.status.success(), "helper failed: {output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("parent-exit"),
        "parent marker missing: {stdout}"
    );
    let pid = std::fs::read_to_string(&child_pid)
        .expect("background child pid")
        .trim()
        .parse::<u32>()
        .expect("valid pid");
    let child_was_running = windows_process_is_running(pid);
    terminate_windows_process(pid).expect("terminate background fixture");
    // A capture writer inherited by the child would keep output() waiting for
    // EOF. Seeing the child still running proves output() returned first.
    assert!(
        child_was_running,
        "background child must outlive the capture"
    );
}

#[cfg(windows)]
#[test]
// The outer test checks that output() returns before this child exits.
#[allow(clippy::zombie_processes)]
fn windows_background_capture_parent_helper() {
    let Some(child_pid) = std::env::var_os("ORCA_BACKGROUND_CHILD_PID") else {
        return;
    };

    orca_platform::process::clear_current_process_std_handle_inheritance();
    let child = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "windows_background_capture_child_helper",
            "--nocapture",
        ])
        .env("ORCA_BACKGROUND_CAPTURE_CHILD", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn background child");
    std::fs::write(child_pid, child.id().to_string()).expect("write child pid");
    println!("parent-exit");
}

#[cfg(windows)]
#[test]
fn windows_background_capture_child_helper() {
    if std::env::var_os("ORCA_BACKGROUND_CAPTURE_CHILD").is_some() {
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}

#[cfg(windows)]
#[test]
#[allow(deprecated)]
fn windows_child_pipe_read_observes_stop_before_pipe_eof() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, Instant};

    use orca_platform::process::{ProcessJob, read_child_pipe_interruptibly};

    let mut command = std::process::Command::new("cmd.exe");
    command
        .args(["/D", "/S", "/C", "ping -n 30 127.0.0.1 > nul"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let (mut child, job) = ProcessJob::spawn(&mut command).expect("spawn pipe holder");
    let mut stdout = child.stdout.take().expect("captured stdout");
    let stop = Arc::new(AtomicBool::new(false));
    let reader_stop = Arc::clone(&stop);
    let reader = std::thread::spawn(move || {
        let mut buffer = [0_u8; 64];
        read_child_pipe_interruptibly(&mut stdout, reader_stop.as_ref(), &mut buffer)
    });

    assert!(
        child.try_wait().expect("inspect pipe holder").is_none(),
        "fixture exited before the stop request"
    );
    stop.store(true, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let stopped_before_eof = reader.is_finished();

    job.terminate(1).expect("terminate pipe holder");
    let _ = child.wait();
    let read = reader.join().expect("join pipe reader");

    assert!(
        stopped_before_eof,
        "pipe read did not observe stop until the child closed its handle"
    );
    assert_eq!(read.expect("interruptible pipe read"), 0);
}

#[cfg(windows)]
fn windows_process_is_running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return false;
    }
    let running = unsafe { WaitForSingleObject(process, 0) } != 0;
    unsafe { CloseHandle(process) };
    running
}

#[cfg(windows)]
fn terminate_windows_process(pid: u32) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

    let process = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if process.is_null() {
        return Ok(());
    }
    let terminated = unsafe { TerminateProcess(process, 1) };
    unsafe { CloseHandle(process) };
    if terminated == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(windows)]
trait ChildWaitTimeout {
    fn wait_timeout(
        &mut self,
        timeout: std::time::Duration,
    ) -> std::io::Result<Option<std::process::ExitStatus>>;
}

#[cfg(windows)]
impl ChildWaitTimeout for std::process::Child {
    fn wait_timeout(
        &mut self,
        timeout: std::time::Duration,
    ) -> std::io::Result<Option<std::process::ExitStatus>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(Some(status));
            }
            if std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

#[cfg(windows)]
mod windows_handle_inheritance {
    use std::io::{Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use orca_platform::process::{
        ProcessJob, ProcessStdio, clear_current_process_std_handle_inheritance,
        read_child_pipe_interruptibly,
    };
    use windows_sys::Win32::Foundation::{
        HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    fn helper(role: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "windows_handle_inheritance::fixture",
            "--nocapture",
        ]);
        command.env("RISSO_PROCESS_CONTRACT_ROLE", role);
        command
    }

    #[test]
    fn fixture() {
        match std::env::var("RISSO_PROCESS_CONTRACT_ROLE").as_deref() {
            Ok("block") => {
                std::io::stdout().write_all(b"fixture ready\n").unwrap();
                let _ = std::io::stdin().read(&mut [0]).unwrap();
            }
            Ok("detached") => check_detached_pipe_inheritance(),
            Ok("stale") => check_stale_standard_handle(),
            Ok("cwd") => std::fs::write("cwd-marker", b"started").unwrap(),
            Ok("spawn-lock") => check_spawn_lock(),
            Ok("inherit") => {
                clear_current_process_std_handle_inheritance();
                let status = helper("echo").stdout(Stdio::inherit()).status().unwrap();
                assert!(status.success());
            }
            Ok("echo") => std::io::stdout()
                .write_all(b"explicit stdout works\n")
                .unwrap(),
            Ok("hold") => {
                let marker = std::env::var_os("RISSO_PROCESS_CONTRACT_RELEASE").unwrap();
                let deadline = Instant::now() + Duration::from_secs(90);
                while !std::path::Path::new(&marker).exists() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            // The outer test owns the job and releases this child after EOF.
            #[allow(clippy::zombie_processes)]
            Ok("redirect") => {
                clear_current_process_std_handle_inheritance();
                let marker = std::env::var_os("RISSO_PROCESS_CONTRACT_RELEASE").unwrap();
                let child = helper("hold")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
                let pid_path = std::path::PathBuf::from(marker).with_extension("pid");
                std::fs::write(pid_path, child.id().to_string()).unwrap();
            }
            _ => {}
        }
    }

    #[test]
    fn detached_launch_does_not_inherit_an_extra_pipe() {
        assert_helper("detached");
    }

    fn check_detached_pipe_inheritance() {
        let (mut reader, writer) = std::io::pipe().unwrap();
        assert_ne!(
            unsafe {
                SetHandleInformation(
                    writer.as_raw_handle(),
                    HANDLE_FLAG_INHERIT,
                    HANDLE_FLAG_INHERIT,
                )
            },
            0
        );
        let (mut child, job) = ProcessJob::spawn_detached(
            &helper("block"),
            [ProcessStdio::Pipe, ProcessStdio::Null, ProcessStdio::Null],
        )
        .unwrap();
        drop(writer);
        let eof = pipe_eof(&mut reader);
        let alive = child.try_wait().unwrap().is_none();
        job.terminate(1).unwrap();
        child.wait().unwrap();
        assert!(alive, "detached fixture exited before the check");
        assert!(eof, "detached child retained an unlisted pipe writer");
    }

    fn assert_helper(role: &str) {
        let output = helper(role).output().unwrap();
        assert!(
            output.status.success(),
            "{role} role failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    #[test]
    fn a_stale_standard_handle_does_not_prevent_managed_spawn() {
        assert_helper("stale");
    }

    #[allow(deprecated)]
    fn check_stale_standard_handle() {
        use windows_sys::Win32::Foundation::GetHandleInformation;
        use windows_sys::Win32::System::Console::{STD_INPUT_HANDLE, SetStdHandle};

        let (reader, writer) = std::io::pipe().unwrap();
        let stale = reader.as_raw_handle();
        drop(reader);
        // SAFETY: SetStdHandle stores the value. The spawn below redirects stdin.
        assert_ne!(unsafe { SetStdHandle(STD_INPUT_HANDLE, stale) }, 0);
        assert_eq!(
            unsafe { GetHandleInformation(stale, &mut 0) },
            0,
            "fixture handle must be stale"
        );
        clear_current_process_std_handle_inheritance();
        let (mut child, _job) = ProcessJob::spawn(helper("echo").stdin(Stdio::null()))
            .expect("a stale standard handle must not prevent managed spawn");
        drop(writer);
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn native_worker_spawn_accepts_a_verbatim_drive_cwd() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().canonicalize().unwrap();
        assert!(cwd.to_string_lossy().starts_with(r"\\?\"));
        let (mut child, _job) = ProcessJob::spawn_scoped_worker(
            helper("cwd").current_dir(&cwd),
            [ProcessStdio::Null, ProcessStdio::Null, ProcessStdio::Null],
            None,
        )
        .expect("native worker must accept a verbatim drive cwd");
        assert!(child.wait().unwrap().success());
        assert_eq!(std::fs::read(cwd.join("cwd-marker")).unwrap(), b"started");
    }

    #[test]
    fn native_and_managed_spawns_share_a_poison_tolerant_lock() {
        assert_helper("spawn-lock");
    }

    #[allow(deprecated)]
    fn check_spawn_lock() {
        use orca_platform::process::lock_windows_spawn;
        use std::sync::mpsc;

        // This role runs no sibling test, so the deliberate poison stays here.
        std::panic::catch_unwind(|| {
            let _spawn = lock_windows_spawn();
            panic!("poison spawn lock");
        })
        .unwrap_err();
        let locked = lock_windows_spawn();
        let (attempting, started) = mpsc::channel();
        let (done, results) = mpsc::channel();
        // A deadlocked spawn must not block unwinding in this isolated role.
        let threads = [false, true].map(|native| {
            let attempting = attempting.clone();
            let done = done.clone();
            std::thread::spawn(move || {
                attempting.send(()).unwrap();
                if native {
                    let (mut child, _job) = ProcessJob::spawn_detached(
                        &helper("echo"),
                        [ProcessStdio::Null, ProcessStdio::Null, ProcessStdio::Null],
                    )
                    .unwrap();
                    done.send(()).unwrap();
                    assert!(child.wait().unwrap().success());
                } else {
                    let (mut child, _job) = ProcessJob::spawn(&mut helper("echo")).unwrap();
                    done.send(()).unwrap();
                    assert!(child.wait().unwrap().success());
                }
            })
        });
        drop((attempting, done));
        started.recv().unwrap();
        started.recv().unwrap();
        let early = results.recv_timeout(Duration::from_millis(500));
        drop(locked);
        assert!(
            matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
            "native and managed spawns must wait for the same platform lock"
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        for _ in 0..2 {
            results
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("native and managed spawns must return after the lock is released");
        }
        for thread in threads {
            thread.join().unwrap();
        }
    }

    fn pipe_eof<R: Read + AsRawHandle + Send>(reader: &mut R) -> bool {
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                let mut buffer = [0; 1024];
                while read_child_pipe_interruptibly(reader, &stop, &mut buffer).unwrap() != 0 {}
            });
            let deadline = Instant::now() + Duration::from_secs(30);
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let finished = handle.is_finished();
            stop.store(true, Ordering::Release);
            handle.join().unwrap();
            finished
        })
    }

    #[test]
    fn redirected_child_does_not_keep_its_launchers_output_pipes_open() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("release");
        // Give the launcher only its own pipes. A plain std spawn can also
        // copy nextest's inheritable capture handles as extra handles.
        let (mut parent, _job) = ProcessJob::spawn_scoped_worker(
            helper("redirect").env("RISSO_PROCESS_CONTRACT_RELEASE", &marker),
            [ProcessStdio::Null, ProcessStdio::Pipe, ProcessStdio::Pipe],
            None,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = parent.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "redirect launcher did not exit");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(status.success(), "redirect launcher failed: {status}");
        let pid = std::fs::read_to_string(marker.with_extension("pid"))
            .unwrap()
            .parse::<u32>()
            .unwrap();
        // SAFETY: The PID comes from the fixture. OpenProcess returns an
        // owned process handle on success, with permission to wait on it.
        let child = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(
            !child.is_null(),
            "open redirected child {pid}: {}",
            std::io::Error::last_os_error()
        );
        let child = unsafe { OwnedHandle::from_raw_handle(child) };

        let stdout_eof = pipe_eof(parent.stdout.as_mut().unwrap());
        let stderr_eof = pipe_eof(parent.stderr.as_mut().unwrap());
        // SAFETY: The owned handle remains valid and has SYNCHRONIZE access.
        let was_running = unsafe { WaitForSingleObject(child.as_raw_handle(), 0) } == WAIT_TIMEOUT;
        std::fs::write(&marker, b"release").unwrap();
        // SAFETY: The test still owns the synchronizable handle.
        let exit = unsafe { WaitForSingleObject(child.as_raw_handle(), 30_000) };
        assert_eq!(
            exit, WAIT_OBJECT_0,
            "redirected child did not exit after release"
        );
        assert!(
            was_running,
            "redirected child exited before both EOF checks"
        );
        assert!(
            stdout_eof,
            "redirected child retained the launcher's stdout"
        );
        assert!(
            stderr_eof,
            "redirected child retained the launcher's stderr"
        );
    }

    #[test]
    fn clearing_standard_handles_preserves_explicit_stdout_inheritance() {
        let output = helper("inherit").output().unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("explicit stdout works"));
    }
}

#[test]
fn launch_receipt_pipe_fixture() {
    use std::io::{Read, Write};

    match std::env::var("RISSO_RECEIPT_PIPE_ROLE").as_deref() {
        Ok("hold") => {
            let _ = std::io::stdin().read(&mut [0]).unwrap();
        }
        Ok("receipt") => std::io::stderr().write_all(b"receipt").unwrap(),
        Ok("silent") => {}
        _ => return,
    }
    // Test harness status text must not close over the receipt protocol.
    std::process::exit(0);
}

fn launch_receipt_fixture(role: &str) -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "launch_receipt_pipe_fixture", "--quiet"])
        .env("RISSO_RECEIPT_PIPE_ROLE", role);
    command
}

#[test]
fn launch_receipt_read_ends_when_the_worker_exits_with_another_writer_alive() {
    // A quiet libtest still writes its banner to stdout. Send only the fixture
    // protocol through the test pipe by using an inherited stderr instead.
    use std::process::Stdio;
    use std::time::Duration;

    for (role, expected) in [("silent", ""), ("receipt", "receipt")] {
        let (mut reader, writer) = std::io::pipe().unwrap();
        let mut holder = launch_receipt_fixture("hold")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(writer.try_clone().unwrap()))
            .spawn()
            .unwrap();
        let mut worker = launch_receipt_fixture(role)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(writer))
            .spawn()
            .unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let read = std::thread::spawn(move || {
            let result = orca_platform::process::read_child_pipe_line(&mut reader, || {
                Ok(worker.try_wait()?.is_some())
            });
            send.send(result).unwrap();
            assert!(worker.wait().unwrap().success());
        });
        let result = receive.recv_timeout(Duration::from_secs(30));
        let was_alive = holder.try_wait().unwrap().is_none();
        holder.stdin.take();
        holder.wait().unwrap();
        read.join().unwrap();
        assert!(was_alive, "the other writer must still be alive");
        assert_eq!(
            result
                .expect("the receipt read waited for an unrelated pipe writer")
                .unwrap(),
            expected,
            "the read must drain a partial line written before worker exit",
        );
    }
}

#[cfg(unix)]
#[test]
fn child_pipe_line_restores_unix_status_flags() {
    use std::io::{self, Write};

    use orca_platform::process::read_child_pipe_line;
    use rustix::fs::fcntl_getfl;

    let (mut reader, mut writer) = io::pipe().unwrap();
    let original_flags = fcntl_getfl(&reader).unwrap();
    writer.write_all(b"receipt\n").unwrap();

    let line = read_child_pipe_line(&mut reader, || Ok(false)).unwrap();
    assert_eq!(line, "receipt\n");
    assert_eq!(
        fcntl_getfl(&reader).unwrap(),
        original_flags,
        "a successful receipt read must restore the pipe's original status flags"
    );

    let error = read_child_pipe_line(&mut reader, || Err(io::Error::other("exit check failed")))
        .unwrap_err();
    assert_eq!(error.to_string(), "exit check failed");
    assert_eq!(
        fcntl_getfl(&reader).unwrap(),
        original_flags,
        "a failed receipt read must restore the pipe's original status flags"
    );
}
