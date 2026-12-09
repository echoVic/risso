fn wait_for_output_quiet(
    bytes_read: &std::sync::atomic::AtomicUsize,
    expected_output_seen: &std::sync::atomic::AtomicBool,
    timeout: std::time::Duration,
) -> bool {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    const QUIET_WINDOW: Duration = Duration::from_millis(200);
    let deadline = Instant::now() + timeout;
    let mut observed = 0;
    let mut quiet_since = Instant::now();
    loop {
        let current = bytes_read.load(Ordering::Acquire);
        if current != observed {
            observed = current;
            quiet_since = Instant::now();
        }
        if expected_output_seen.load(Ordering::Acquire)
            && observed > 0
            && quiet_since.elapsed() >= QUIET_WINDOW
        {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(windows)]
mod windows {
    use std::io::Read;
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use orca_platform::process::ProcessJob;
    use orca_platform::terminal::{
        PtyExitStatus, WindowsPtyChild, spawn_windows_pty, spawn_windows_pty_named,
    };

    #[test]
    fn conpty_batch_arguments_round_trip_after_path_normalization() {
        let temp = tempfile::tempdir().expect("tempdir");
        for (fixture, supplied) in [("x.cmd", "x.cmd."), ("x.cmd", "x.cmd "), (".cmd", ".cmd")] {
            std::fs::write(
                temp.path().join(fixture),
                "@echo off\r\n>\"%~dp0arguments.txt\" echo \"%~1\" \"%~2\" \"%~3\"\r\n",
            )
            .expect("write batch fixture");
            let mut command = Command::new(temp.path().join(supplied));
            command.args(["100%", "%PATH%", "a%20b"]);
            let mut process = spawn_windows_pty(&command, Some(100), Some(30))
                .expect("ConPTY must use the hardened batch launcher");
            let (_, _, reader) = output_reader(process.reader, None);
            let status = wait_for_exit(&mut process.child, "ConPTY batch child");
            process.input.close_terminal();
            let output = reader.join().expect("join ConPTY batch output reader");
            assert!(status.success(), "{supplied:?}: {status:?}\n{output}");
            assert_eq!(
                std::fs::read_to_string(temp.path().join("arguments.txt")).unwrap(),
                "\"100%\" \"%PATH%\" \"a%20b\"\r\n",
                "ConPTY must pass batch arguments literally to {supplied:?}"
            );
        }
    }

    #[test]
    fn conpty_runs_native_command_and_supports_resize() {
        let mut command = Command::new("cmd.exe");
        command.args(["/D", "/S", "/C", "echo ORCA_CONPTY_OK"]);

        let mut process = spawn_windows_pty(&command, Some(100), Some(30)).unwrap();
        let (output_bytes, expected_output_seen, reader) =
            output_reader(process.reader, Some("ORCA_CONPTY_OK"));
        process.input.resize(120, 40).unwrap();
        let status = wait_for_exit(&mut process.child, "native ConPTY command");
        assert!(
            super::wait_for_output_quiet(
                &output_bytes,
                &expected_output_seen,
                Duration::from_secs(30)
            ),
            "native ConPTY command did not produce its expected output and become quiet"
        );
        process.input.close_terminal();
        let output = reader.join().expect("join ConPTY output reader");
        assert!(status.success(), "ConPTY command failed: {status:?}");
        assert!(output.contains("ORCA_CONPTY_OK"), "output was {output:?}");
    }

    #[test]
    fn conpty_spawn_accepts_a_verbatim_drive_cwd() {
        use std::path::{Component, Prefix};

        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().canonicalize().unwrap();
        assert!(
            matches!(
                cwd.components().next(),
                Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_))
            ),
            "the ConPTY fixture needs a verbatim drive cwd: {}",
            cwd.display()
        );
        let mut command = Command::new("cmd.exe");
        command
            .args(["/D", "/S", "/C", "echo started>cwd-marker"])
            .current_dir(&cwd);

        let mut process = spawn_windows_pty(&command, Some(100), Some(30))
            .expect("ConPTY must accept a verbatim drive cwd");
        let (_, _, reader) = output_reader(process.reader, None);
        let status = wait_for_exit(&mut process.child, "ConPTY verbatim cwd command");
        process.input.close_terminal();
        let output = reader.join().unwrap();
        assert!(
            status.success(),
            "ConPTY cwd command failed: {status:?}\n{output}"
        );
        let marker = std::fs::read_to_string(cwd.join("cwd-marker"))
            .expect("ConPTY must run the command in the requested cwd");
        assert_eq!(marker.trim(), "started");
    }

    #[test]
    fn conpty_child_enters_job_before_running_user_code() {
        let temp = tempfile::tempdir().expect("tempdir");
        let result_path = temp.path().join("membership");
        let job_name = format!(r"Local\Orca.ConPtyContract.{}", std::process::id());
        let mut command = Command::new(std::env::current_exe().expect("test executable"));
        command
            .args([
                "--exact",
                "windows::conpty_job_membership_helper",
                "--nocapture",
            ])
            .env("ORCA_CONPTY_JOB_NAME", &job_name)
            .env("ORCA_CONPTY_JOB_MEMBERSHIP", &result_path);

        let mut process = spawn_windows_pty_named(&command, Some(100), Some(30), &job_name)
            .expect("spawn ConPTY child atomically inside named Job Object");
        let status = wait_for_exit(&mut process.child, "ConPTY membership helper");
        process.input.close_terminal();

        assert!(
            status.success(),
            "ConPTY membership helper failed: {status:?}"
        );
        assert_eq!(
            std::fs::read_to_string(result_path).expect("membership result"),
            "owned",
            "the ConPTY child must belong to its Job Object before user code executes"
        );
    }

    #[test]
    fn conpty_job_membership_helper() {
        let Some(job_name) = std::env::var_os("ORCA_CONPTY_JOB_NAME") else {
            return;
        };
        let result_path =
            std::env::var_os("ORCA_CONPTY_JOB_MEMBERSHIP").expect("membership result path");
        let owned = ProcessJob::open_named(&job_name.to_string_lossy())
            .and_then(|job| job.contains_process(std::process::id()))
            .unwrap_or(false);
        std::fs::write(result_path, if owned { "owned" } else { "escaped" })
            .expect("write membership result");
    }

    fn wait_for_exit(child: &mut WindowsPtyChild, label: &str) -> PtyExitStatus {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().expect("inspect ConPTY child") {
                return status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{label} did not exit before the native ConPTY deadline");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn output_reader(
        mut reader: Box<dyn Read + Send>,
        expected_output: Option<&str>,
    ) -> (
        Arc<AtomicUsize>,
        Arc<AtomicBool>,
        std::thread::JoinHandle<String>,
    ) {
        let bytes_read = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&bytes_read);
        let expected_output_seen = Arc::new(AtomicBool::new(false));
        let expected_seen = Arc::clone(&expected_output_seen);
        let expected_output = expected_output.map(|text| text.as_bytes().to_vec());
        let handle = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        bytes.extend_from_slice(&buffer[..count]);
                        observed.fetch_add(count, Ordering::Release);
                        if let Some(expected_output) = &expected_output
                            && !expected_output.is_empty()
                            && bytes
                                .windows(expected_output.len())
                                .any(|window| window == expected_output)
                        {
                            expected_seen.store(true, Ordering::Release);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) => panic!("read ConPTY output: {error}"),
                }
            }
            String::from_utf8_lossy(&bytes).into_owned()
        });
        (bytes_read, expected_output_seen, handle)
    }
}

#[test]
fn conpty_output_quiet_window_waits_for_expected_marker() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    let bytes_read = std::sync::Arc::new(AtomicUsize::new(1));
    let expected_output_seen = std::sync::Arc::new(AtomicBool::new(false));
    let delayed_bytes = std::sync::Arc::clone(&bytes_read);
    let delayed_seen = std::sync::Arc::clone(&expected_output_seen);
    let delayed_output = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        delayed_bytes.fetch_add(1, Ordering::Release);
        delayed_seen.store(true, Ordering::Release);
    });
    let completed =
        wait_for_output_quiet(&bytes_read, &expected_output_seen, Duration::from_secs(30));
    let expected_seen_before_wait_completed = expected_output_seen.load(Ordering::Acquire);
    delayed_output.join().unwrap();
    assert!(
        completed && expected_seen_before_wait_completed,
        "the quiet window ended before the expected ConPTY output arrived"
    );
}
