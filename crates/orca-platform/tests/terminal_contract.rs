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
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use orca_platform::process::{ProcessJob, ProcessStdio};
    use orca_platform::terminal::{
        PtyExitStatus, WindowsPtyChild, spawn_windows_pty, spawn_windows_pty_named,
    };

    #[test]
    #[allow(deprecated)]
    fn parent_path_keeps_native_launches_under_child_cwd_and_guards_batch() {
        const FIXTURE_CWD: &str = "RISSO_TEST_TERMINAL_PATH_CWD";
        let Some(cwd) = std::env::var_os(FIXTURE_CWD) else {
            let temp = tempfile::tempdir().unwrap();
            let bin = temp.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            std::fs::copy(
                windows_system_program("cmd.exe"),
                bin.join("risso-native-path-fixture.exe"),
            )
            .unwrap();
            std::fs::write(bin.join("risso-batch-path-fixture.cmd"), b"@exit /b 0\r\n").unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "windows::parent_path_keeps_native_launches_under_child_cwd_and_guards_batch",
                ])
                .env(FIXTURE_CWD, temp.path())
                .env("PATH", &bin)
                .env("PATHEXT", ".EXE;.CMD")
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "isolated PATH test failed or matched no tests: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            return;
        };

        let mut command = Command::new("risso-native-path-fixture");
        command.current_dir(&cwd).args(["/D", "/C", "exit 0"]);
        let (mut child, _job) = ProcessJob::spawn(
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        )
        .expect("std must find the executable through parent PATH");
        assert!(child.wait().unwrap().success());
        let (mut child, _job) = ProcessJob::spawn_scoped_worker(&command, null_streams(), None)
            .expect("the native launcher must still find executables under the child cwd");
        assert!(child.wait().unwrap().success());

        let mut pty = spawn_windows_pty(&command, Some(100), Some(30))
            .expect("ConPTY must still find executables under the child cwd");
        let (_, _, reader) = output_reader(pty.reader, None);
        let status = wait_for_exit(&mut pty.child, "ConPTY parent-PATH fixture");
        pty.input.close_terminal();
        let output = reader.join().unwrap();
        assert!(status.success(), "{status:?}: {output}");

        assert_guarded_batch_launch(&cwd);
    }

    #[test]
    fn parent_path_script_does_not_hide_a_child_path_executable() {
        const FIXTURE_ROOT: &str = "RISSO_TEST_TERMINAL_CHILD_PATH_ROOT";
        const TEST_NAME: &str = "windows::parent_path_script_does_not_hide_a_child_path_executable";
        const PROGRAM: &str = "risso-child-path-fixture";
        let Some(root) = std::env::var_os(FIXTURE_ROOT) else {
            let temp = tempfile::tempdir().unwrap();
            let parent = temp.path().join("parent");
            let child = temp.path().join("child");
            std::fs::create_dir(&parent).unwrap();
            std::fs::create_dir(&child).unwrap();
            std::fs::create_dir(temp.path().join("workspace")).unwrap();
            std::fs::write(parent.join(PROGRAM), b"#!/bin/sh\nexit 1\n").unwrap();
            std::fs::copy(
                windows_system_program("cmd.exe"),
                child.join(format!("{PROGRAM}.exe")),
            )
            .unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST_NAME])
                .env(FIXTURE_ROOT, temp.path())
                .env("PATH", &parent)
                .env("PATHEXT", ".EXE;.CMD")
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "isolated child PATH test failed or matched no tests: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            return;
        };

        let root = PathBuf::from(root);
        let workspace = root.join("workspace");
        let resolved = orca_platform::shell::resolve_program_in(PROGRAM, Some(&workspace));
        let program = resolved.unwrap_or_else(|| PathBuf::from(PROGRAM));
        let mut command = Command::new(program);
        command
            .current_dir(&workspace)
            .env("PATH", root.join("child"))
            .args(["/D", "/C", "exit 0"]);
        let output = command
            .output()
            .expect("std must find the executable in child PATH");
        assert!(output.status.success(), "{output:?}");
        let (mut child, _job) = ProcessJob::spawn_scoped_worker(&command, null_streams(), None)
            .expect("the native launcher must find the executable in child PATH");
        assert!(child.wait().unwrap().success());
    }

    fn windows_system_program(name: &str) -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").expect("Windows system root"))
            .join("System32")
            .join(name)
    }

    fn null_streams() -> [ProcessStdio; 3] {
        [ProcessStdio::Null, ProcessStdio::Null, ProcessStdio::Null]
    }

    #[allow(deprecated)]
    fn assert_guarded_batch_launch(cwd: &std::ffi::OsStr) {
        let mut command = Command::new("risso-batch-path-fixture");
        command.current_dir(cwd);
        let std = ProcessJob::spawn(&mut command)
            .expect_err("std does not discover the batch file by bare name");
        let native = ProcessJob::spawn_scoped_worker(&command, null_streams(), None)
            .expect_err("native PATH fallback must guard the child cwd");
        let conpty = spawn_windows_pty(&command, Some(100), Some(30))
            .err()
            .expect("ConPTY PATH fallback must guard the child cwd");
        for error in [std, native, conpty] {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
    }

    #[test]
    fn cmd_dotted_name_pathext_diagnostic() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::copy(
            windows_system_program("hostname.exe"),
            bin.join("tool3.12.exe"),
        )
        .unwrap();
        let output = Command::new(windows_system_program("cmd.exe"))
            .args(["/D", "/C", "tool3.12"])
            .current_dir(temp.path())
            .env("PATH", &bin)
            .env("PATHEXT", ".COM;.EXE;.BAT;.CMD")
            .output()
            .expect("run cmd.exe for the dotted-name comparison");
        println!(
            "cmd /D /C tool3.12: status={}, stdout present={}, stderr={:?}",
            output.status,
            !output.stdout.is_empty(),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    #[test]
    fn real_path_npx_runs_with_pipes_and_conpty() {
        let Some(npx) = orca_platform::shell::resolve_program("npx") else {
            assert!(
                std::env::var_os("CI").is_none(),
                "npx was not found on CI PATH"
            );
            println!("skipping npx contract: npm's npx launcher was not found on PATH");
            return;
        };
        assert!(
            orca_platform::process::is_windows_batch_file(&npx)
                && npx.file_name().unwrap().eq_ignore_ascii_case("npx.cmd"),
            "expected npm's npx.cmd on PATH, found {npx:?}"
        );
        let temp = tempfile::tempdir().unwrap();
        let output = Command::new(&npx)
            .arg("--version")
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "npx with pipes: {output:?}");
        let version = String::from_utf8(output.stdout).unwrap();
        let version = version.trim();
        assert!(
            version.starts_with(|c: char| c.is_ascii_digit()),
            "{version:?}"
        );

        let mut command = Command::new("npx");
        command.arg("--version").current_dir(temp.path());
        let mut pty = spawn_windows_pty(&command, Some(100), Some(30))
            .expect("ConPTY must find the npm shim on the parent PATH");
        let (bytes, seen, reader) = output_reader(pty.reader, Some(version));
        let status = wait_for_exit(&mut pty.child, "ConPTY npx --version");
        let printed = super::wait_for_output_quiet(&bytes, &seen, Duration::from_secs(30));
        pty.input.close_terminal();
        let output = reader.join().unwrap();
        assert!(
            status.success() && printed,
            "npx with ConPTY: {status:?}, {output:?}"
        );
        println!(
            "npx --version with pipes and ConPTY: {version} ({npx:?}), extensionless shim present: {}",
            npx.with_extension("").is_file()
        );
    }

    #[test]
    fn native_and_conpty_launch_bare_batch_names_past_posix_shims() {
        let temp = tempfile::tempdir().unwrap();
        let result = temp.path().join("arguments.txt");
        std::fs::write(temp.path().join("batch-probe"), "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::write(
            temp.path().join("batch-probe.cmd"),
            "@echo off\r\n>\"%~dp0arguments.txt\" echo \"%~1\" \"%~2\" \"%~3\"\r\n",
        )
        .unwrap();
        let mut command = Command::new("batch-probe");
        command
            .env("PATH", temp.path())
            .env("PATHEXT", ".EXE;.CMD")
            .args(["100%", "%PATH%", "a%20b"]);

        let (mut child, _job) = ProcessJob::spawn_scoped_worker(
            &command,
            [ProcessStdio::Null, ProcessStdio::Null, ProcessStdio::Null],
            None,
        )
        .expect("native launcher must find the .cmd shim by bare name");
        assert!(
            child.wait().unwrap().success(),
            "native batch launch failed"
        );
        let expected = "\"100%\" \"%PATH%\" \"a%20b\"\r\n";
        assert_eq!(std::fs::read_to_string(&result).unwrap(), expected);
        std::fs::remove_file(&result).unwrap();

        let mut process = spawn_windows_pty(&command, Some(100), Some(30))
            .expect("ConPTY must find the .cmd shim by bare name");
        let (_, _, reader) = output_reader(process.reader, None);
        let status = wait_for_exit(&mut process.child, "ConPTY bare batch child");
        process.input.close_terminal();
        let output = reader.join().unwrap();
        assert!(
            status.success(),
            "ConPTY batch launch failed: {status:?}\n{output}"
        );
        assert_eq!(std::fs::read_to_string(&result).unwrap(), expected);
    }

    #[test]
    fn native_and_conpty_launch_reject_nul_in_environment() {
        let executable = std::env::current_exe().unwrap();
        for (key, value) in [
            ("RISSO_TEST_KEY\0TAIL", "value"),
            ("RISSO_TEST_KEY", "part\0tail"),
        ] {
            let mut command = Command::new(&executable);
            command.args(["--list"]).env(key, value);
            let ordinary = ProcessJob::spawn_scoped_worker(
                &command,
                [ProcessStdio::Null, ProcessStdio::Null, ProcessStdio::Null],
                None,
            )
            .err()
            .expect("native launch must reject a NUL in the environment");
            let conpty = spawn_windows_pty(&command, Some(100), Some(30))
                .err()
                .expect("ConPTY must reject a NUL in the environment");
            for error in [ordinary, conpty] {
                assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
                assert!(
                    error.to_string().contains("environment contains NUL"),
                    "{error}"
                );
            }
        }
    }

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
