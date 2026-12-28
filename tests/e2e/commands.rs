//! Running commands, fetching pages and searching through risso.

use std::fs;
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;

use orca_core::config::OutputFormat;
use serde_json::{Value, json};

use crate::command_tools::{
    assert_page_cut, assert_waited, call, command_id, command_result, error, failed_command,
    listed_status, output, result, run, spill_dir, task_id, tool_text, truncated_page, unused_port,
};
use crate::inspect::messages;
use crate::risso::{TEST_KEY, TestEnv, platform_command};
use crate::scripted_model::{Reply, Request, ScriptedModel, answer, calls, saved_result_tokens};

fn wait_for(id: &'static str, command: &'static str) -> Reply {
    Reply::from_request(move |request| {
        call(
            id,
            "task_wait",
            json!({"task_ids": [command_id(request, command)], "wait_ms": 30_000}),
        )
    })
}

#[test]
fn cmd_e_001_both_streams_and_a_nonzero_exit_reach_the_model_and_the_turn_continues() {
    let env = TestEnv::new();
    let ok = platform_command(
        "printf 'out-line\n'; printf 'err-line\n' >&2",
        "[Console]::Out.WriteLine('out-line'); [Console]::Error.WriteLine('err-line')",
    );
    let fail = platform_command(
        "printf 'failed-line'; exit 3",
        "[Console]::Out.Write('failed-line'); exit 3",
    );
    let requests = run(
        &env,
        [
            call("ok", "bash", json!({"command": ok})),
            call("fail", "bash", json!({"command": fail})),
            answer("done"),
        ],
    );

    let ok = result(&requests[1]);
    assert_eq!(ok["state"], "completed");
    assert_eq!(ok["exit_code"], 0);
    assert!(output(&ok).contains("out-line"), "{ok}");
    assert!(output(&ok).contains("err-line"), "{ok}");
    let failed = failed_command(&requests[2]);
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["exit_code"], 3);
    assert_eq!(output(&failed).trim(), "failed-line");
}

#[test]
fn cmd_e_002_workdir_stays_inside_the_workspace_and_shell_state_is_per_call() {
    let env = TestEnv::new();
    let sub = env.workspace().join("sub");
    fs::create_dir(&sub).unwrap();
    let pwd = platform_command("pwd", "(Get-Location).Path");
    // Even a fallback to the workspace root would leave this absolute marker.
    let mark = platform_command(
        r#"printf ran > "$B3_MARKER""#,
        "Set-Content -LiteralPath $env:B3_MARKER -Value ran",
    );
    let change = platform_command(
        r#"cd sub && export B3_SHELL_VAR=private && pwd && echo "$B3_SHELL_VAR""#,
        "Set-Location sub; $env:B3_SHELL_VAR = 'private'; (Get-Location).Path; $env:B3_SHELL_VAR",
    );
    let check = platform_command(
        r#"pwd; if printenv B3_SHELL_VAR >/dev/null; then echo present; else echo absent; fi"#,
        "(Get-Location).Path; if (Test-Path Env:B3_SHELL_VAR) { 'present' } else { 'absent' }",
    );
    let model = ScriptedModel::start([
        call("sub", "bash", json!({"command": pwd, "workdir": "sub"})),
        call(
            "missing",
            "bash",
            json!({"command": mark, "workdir": "missing"}),
        ),
        call("parent", "bash", json!({"command": mark, "workdir": ".."})),
        call(
            "outside",
            "bash",
            json!({"command": mark, "workdir": env.account()}),
        ),
        call("change", "bash", json!({"command": change})),
        call("check", "bash", json!({"command": check})),
        answer("done"),
    ]);
    env.exec(&model)
        .env_remove("B3_SHELL_VAR")
        .env("B3_MARKER", env.workspace().join("started"))
        .prompt("Check the working directories.")
        .run()
        .expect(0, "success");
    let requests = model.finish();

    assert_eq!(output(&result(&requests[1])).trim(), sub.to_str().unwrap());
    let missing = error(&requests[2]);
    assert!(missing.contains("workdir rejected"), "{missing}");
    for request in &requests[3..=4] {
        let reason = error(request);
        assert!(reason.contains("outside the workspace"), "{reason}");
    }
    assert!(!env.exists("started"));
    assert_eq!(
        output(&result(&requests[5])).lines().collect::<Vec<_>>(),
        [sub.to_str().unwrap(), "private"]
    );
    assert_eq!(
        output(&result(&requests[6])).lines().collect::<Vec<_>>(),
        [env.workspace().to_str().unwrap(), "absent"]
    );
}

#[test]
fn cmd_e_003_default_pipe_waits_for_output_while_pty_and_explicit_yields_return_running() {
    let env = TestEnv::new();
    let short = platform_command(
        "sleep 2; printf ready",
        "Start-Sleep -Seconds 2; Write-Output ready",
    );
    let long = platform_command("sleep 3", "Start-Sleep -Seconds 3");
    let requests = run(
        &env,
        [
            call("pipe", "bash", json!({"command": short})),
            call("pty", "bash", json!({"command": long, "terminal": "pty"})),
            call(
                "explicit",
                "bash",
                json!({"command": long, "yield_time_ms": 500}),
            ),
            answer("done"),
        ],
    );

    let pipe = result(&requests[1]);
    assert_eq!(pipe["state"], "completed");
    assert_eq!(output(&pipe).trim(), "ready");
    assert_eq!(result(&requests[2])["state"], "running");
    assert_waited(&requests[1], &requests[2], 1000);
    assert_eq!(result(&requests[3])["state"], "running");
    assert_waited(&requests[2], &requests[3], 500);
}

#[test]
fn cmd_e_004_zero_yield_lists_the_running_task_and_wait_returns_its_result() {
    let env = TestEnv::new();
    let command = platform_command(
        "until test -f go; do sleep 0.05; done; printf done > done.txt; printf released",
        "while (!(Test-Path -LiteralPath go)) { Start-Sleep -Milliseconds 50 }; Set-Content done.txt done; Write-Output released",
    );
    let requests = run(
        &env,
        [
            call(
                "start",
                "bash",
                json!({"command": command, "yield_time_ms": 0}),
            ),
            call("list", "task_list", json!({})),
            call(
                "release",
                "write_file",
                json!({"path": "go", "content": "go"}),
            ),
            wait_for("wait", "start"),
            answer("done"),
        ],
    );

    let started = result(&requests[1]);
    assert_eq!(started["state"], "running");
    assert!(started["exit_code"].is_null());
    let id = task_id(&started);
    let list = result(&requests[2]);
    let listed = list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == id)
        .expect("the running command in task_list");
    assert_eq!(listed["status"], "running");
    assert!(listed["exit_code"].is_null() && listed["exitCode"].is_null());
    let waited = &result(&requests[4])["tasks"][0];
    assert_eq!(waited["task_id"], id);
    assert_eq!(waited["status"], "completed");
    assert_eq!(waited["exit_code"], 0);
    assert_eq!(output(waited).trim(), "released");
    assert!(env.exists("done.txt"));
}

#[test]
fn cmd_e_005_the_earlier_deadline_stops_the_command_and_keeps_partial_output() {
    let command = platform_command(
        "echo $$ > shell.pid; echo before; sleep 30; echo late > late.txt",
        "[Console]::Out.WriteLine('before'); Start-Sleep -Seconds 30; Set-Content late.txt late",
    );
    for (config, timeout, source, millis) in [
        ("", 500, "caller timeout_ms", 500),
        (
            "[tools]\nshell_timeout_secs = 1\n",
            60_000,
            "administrator command cap",
            1000,
        ),
    ] {
        let env = TestEnv::new();
        env.write_user_config(config);
        let requests = run(
            &env,
            [
                call(
                    "deadline",
                    "bash",
                    json!({"command": command, "timeout_ms": timeout}),
                ),
                answer("done"),
            ],
        );

        let timed_out = failed_command(&requests[1]);
        assert_eq!(timed_out["termination_reason"], "timed_out");
        assert_eq!(timed_out["return_reason"], "deadline_exceeded");
        assert_eq!(timed_out["deadline_source"], source);
        assert_eq!(timed_out["effective_deadline_ms"], millis);
        // PowerShell startup can consume the deadline on Windows. Checking
        // for a file due 30 seconds later would only be a nominal stop check.
        #[cfg(unix)]
        {
            assert_waited(&requests[0], &requests[1], millis);
            assert_eq!(output(&timed_out).trim(), "before");
            assert_process_gone(&env.workspace(), "shell.pid");
            assert!(!env.exists("late.txt"));
        }
    }
}

#[cfg(unix)]
fn assert_process_gone(workspace: &std::path::Path, file: &str) {
    use std::time::Instant;

    let pid = fs::read_to_string(workspace.join(file))
        .unwrap()
        .trim()
        .parse::<libc::pid_t>()
        .unwrap();
    assert!(pid > 0);
    let deadline = Instant::now() + Duration::from_secs(10);
    // A stopped child may still be waiting for its new parent to reap it.
    // SAFETY: signal zero checks for a process without sending a signal.
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(Instant::now() < deadline, "{file} ({pid}) is still present");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[cfg(unix)]
#[test]
fn cmd_e_006_timeout_removes_the_parent_and_both_background_children() {
    let env = TestEnv::new();
    let workspace = env.workspace();
    // $! identifies the ordinary child. The two shells keep their PIDs across exec.
    let command = r#"sleep 30 &
        echo $! > ordinary.pid
        sh -c 'trap "" TERM; echo $$ > ignoring.pid; exec sleep 30' &
        echo $$ > parent.pid
        exec sleep 30"#;
    let requests = run(
        &env,
        [
            call(
                "tree",
                "bash",
                json!({"command": command, "timeout_ms": 500}),
            ),
            // Check before exec teardown can stop any survivors.
            Reply::from_request(move |_| {
                for file in ["parent.pid", "ordinary.pid", "ignoring.pid"] {
                    assert_process_gone(&workspace, file);
                }
                answer("done")
            }),
        ],
    );

    let timed_out = failed_command(&requests[1]);
    assert_eq!(timed_out["termination_reason"], "timed_out");
    assert_eq!(timed_out["return_reason"], "deadline_exceeded");
}

#[cfg(unix)]
#[test]
fn cmd_e_007_a_child_holding_the_pipe_does_not_delay_the_shell_result() {
    let env = TestEnv::new();
    let release = env.workspace().join("release");
    // Only the request carrying the shell result can release the pipe holder.
    // Stop polling on workspace teardown or after 90 s, beyond the 60 s run limit.
    let command = r#"(
        remaining=1800
        while test ! -f release && test -d "$PWD" && test "$remaining" -gt 0; do
            sleep 0.05
            remaining=$((remaining - 1))
        done
    ) & echo finished"#;
    let requests = run(
        &env,
        [
            call("held", "bash", json!({"command": command})),
            Reply::from_request(move |_| {
                fs::write(release, "go").unwrap();
                answer("done")
            }),
        ],
    );
    let shell = result(&requests[1]);
    assert_eq!(shell["state"], "completed");
    assert_eq!(shell["exit_code"], 0);
    assert_eq!(output(&shell).trim(), "finished");
}

#[test]
fn cmd_e_008_credentials_and_launch_markers_stay_out_of_pipe_and_pty_shells() {
    let env = TestEnv::new();
    env.write_user_config("[tools]\noutput_truncation = { mode = \"bytes\", limit = 80000 }\n");
    let command = platform_command(
        "env",
        r#"Get-ChildItem Env: | ForEach-Object { [Console]::WriteLine($_.Name + '=' + $_.Value) }"#,
    );
    let variables = [
        ("RISSO_API_KEY", TEST_KEY),
        ("ORCA_API_KEY", "b3-orca-provider"),
        ("DEEPSEEK_API_KEY", "b3-deepseek-provider"),
        ("BRAVE_SEARCH_API_KEY", "b3-brave-search"),
        ("RISSO_INVOKED_AS", "b3-invoked-as"),
        ("RISSO_NPM_BRIDGE", "b3-risso-bridge"),
        ("ORCA_NPM_BRIDGE", "b3-orca-bridge"),
        ("RISSO_MANAGED_BY_NPM", "b3-risso-managed"),
        ("ORCA_MANAGED_BY_NPM", "b3-orca-managed"),
    ];
    let model = ScriptedModel::start([
        call(
            "pipe",
            "bash",
            json!({"command": command, "terminal": "pipe", "max_output_tokens": 20000}),
        ),
        call(
            "pty",
            "bash",
            json!({"command": command, "terminal": "pty", "max_output_tokens": 20000, "yield_time_ms": 30_000}),
        ),
        answer("done"),
    ]);
    let mut exec = env.exec(&model).env("B3_VISIBLE", "control");
    for (name, value) in variables {
        exec = exec.env(name, value);
    }
    let run = exec.prompt("Print the environment in each terminal.").run();
    let requests = model.finish();
    assert_eq!(run.code, Some(0));

    // Keep both the header and the entire environment out of diagnostics.
    let authorization = format!("Bearer {TEST_KEY}");
    for request in &requests {
        assert!(request.header("authorization") == Some(authorization.as_str()));
    }
    for (terminal, request) in ["pipe", "pty"].into_iter().zip(&requests[1..]) {
        let shell = request.last_tool_json().expect("environment result");
        assert_eq!(shell["eof"], true, "incomplete {terminal} environment");
        let printed = output(&shell);
        assert!(
            printed.contains("B3_VISIBLE=control"),
            "missing {terminal} control"
        );
        for (name, value) in variables {
            assert!(!printed.contains(name), "{terminal} exposed {name}");
            assert!(
                !printed.contains(value),
                "{terminal} exposed the value of {name}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn cmd_e_009_cwd_uses_the_system_shell_even_with_a_workspace_sh_first_on_path() {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnv::new();
    env.write(
        "bin/sh",
        "#!/bin/sh\necho fake > \"$B3_MARKER\"\necho fake\n",
    );
    let bin = env.workspace().join("bin");
    fs::set_permissions(bin.join("sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();
    let model = ScriptedModel::start([
        call(
            "shell",
            "bash",
            json!({"command": "printf '%s-%s' real shell"}),
        ),
        answer("done"),
    ]);
    env.exec(&model)
        .current_dir(&env.account())
        .arg("--cwd")
        .arg(env.workspace())
        .env("PATH", path)
        .env("B3_MARKER", env.workspace().join("fake-ran"))
        .prompt("Run the command.")
        .run()
        .expect(0, "success");

    let requests = model.finish();
    assert_eq!(output(&result(&requests[1])), "real-shell");
    assert!(!env.exists("fake-ran"));
}

#[cfg(unix)]
fn linked_home(env: &TestEnv) -> std::path::PathBuf {
    let link = env.root().join("linked-home");
    std::os::unix::fs::symlink(env.home(), &link).unwrap();
    link
}

#[cfg(unix)]
#[test]
fn cmd_e_010_a_symlinked_home_supports_command_replay_and_saved_page_reads() {
    let env = TestEnv::new();
    let link = linked_home(&env);
    let model = ScriptedModel::start([
        call("shell", "bash", json!({"command": "printf archived"})),
        Reply::from_request(|request| {
            call(
                "replay",
                "task_read_output",
                json!({"task_id": task_id(&result(request)), "cursor": 0}),
            )
        }),
        answer("done"),
    ]);
    env.exec(&model)
        .env("RISSO_HOME", &link)
        .env("ORCA_HOME", &link)
        .prompt("Read the command output again.")
        .run()
        .expect(0, "success");
    let requests = model.finish();
    let shell = result(&requests[1]);
    assert_eq!(shell["state"], "completed");
    assert_eq!(output(&shell), "archived");
    assert_eq!(output(&result(&requests[2])), "archived");

    // Read a unique byte range in the omitted middle, beyond both preview edges.
    let half = "word ".repeat(8000);
    let middle = "saved-middle";
    let body = format!("{half}{middle} {half}");
    assert!(crate::scripted_model::saved_result_tokens(&body) > 12_500);
    let page = ScriptedModel::start([Reply::status(200)
        .header("Content-Type", "text/plain")
        .body(body)
        .into()]);
    let model = ScriptedModel::start([
        call(
            "fetch",
            "web_fetch",
            json!({"url": format!("{}/page", page.url())}),
        ),
        Reply::from_request(move |request| {
            let path = request.saved_result_path().expect("saved page path");
            call(
                "bytes",
                "read_file",
                json!({"path": path, "unit": "bytes", "offset": half.len() + 1, "limit": middle.len()}),
            )
        }),
        answer("done"),
    ]);
    let run = env
        .exec(&model)
        .env("RISSO_HOME", &link)
        .env("ORCA_HOME", &link)
        .arg("--save-history")
        .prompt("Fetch the page and read its saved middle.")
        .run();
    let requests = model.finish();
    run.expect(0, "success");
    let read = requests[2].last_tool_content().expect("byte page");
    assert!(read.contains(middle), "{read}");
}

#[cfg(unix)]
#[test]
fn cmd_e_025_a_symlinked_home_supports_foreground_and_background_commands_with_history() {
    let env = TestEnv::new();
    let link = linked_home(&env);
    let model = ScriptedModel::start([
        call("front", "bash", json!({"command": "printf foreground"})),
        Reply::from_request(|request| {
            let front = result(request);
            assert_eq!(front["state"], "completed");
            assert_eq!(output(&front), "foreground");
            call(
                "back",
                "bash",
                json!({
                    "command": "until test -f go; do sleep 0.05; done; printf background",
                    "yield_time_ms": 0,
                }),
            )
        }),
        call(
            "release",
            "write_file",
            json!({"path": "go", "content": "go"}),
        ),
        wait_for("wait", "back"),
        Reply::from_request(|request| {
            call(
                "read",
                "task_read_output",
                json!({"task_id": command_id(request, "back"), "cursor": 0}),
            )
        }),
        answer("done"),
    ]);
    // Saving history opens the persistent task registry under RISSO_HOME.
    env.exec(&model)
        .env("RISSO_HOME", &link)
        .env_remove("ORCA_HOME")
        .arg("--save-history")
        .prompt("Run both commands and read the background output.")
        .run()
        .expect(0, "success");
    let requests = model.finish();
    assert_eq!(result(&requests[2])["state"], "running");
    assert_eq!(result(&requests[4])["tasks"][0]["status"], "completed");
    assert_eq!(output(&result(&requests[5])), "background");
}

fn send_input(id: &'static str, input: Value) -> Reply {
    Reply::from_request(move |request| {
        let mut args = input;
        args["task_id"] = json!(task_id(&result(request)));
        call(id, "task_send_input", args)
    })
}

#[test]
fn cmd_e_011_pty_accepts_lines_and_eof_while_pipe_stdin_is_closed() {
    let env = TestEnv::new();
    let echo = platform_command(
        r#"IFS= read -r line && printf 'got:%s\n' "$line""#,
        r#"node -e 'const rl = require("readline").createInterface({input: process.stdin}); rl.once("line", line => {console.log("got:" + line); rl.close()})'"#,
    );
    let tty = platform_command(
        r#"test -t 0 && test -t 1 && echo terminal-ok; IFS= read -r line && printf 'value:%s\n' "$line""#,
        r#"node -e 'if (process.stdin.isTTY && process.stdout.isTTY) console.log("terminal-ok"); const rl = require("readline").createInterface({input: process.stdin}); rl.once("line", line => {console.log("value:" + line); rl.close()})'"#,
    );
    let line = platform_command("discard\u{15}kept\n", "kept\n");
    let read_to_end = platform_command(
        "if IFS= read -r line; then exit 1; else echo reached-eof; fi",
        "while ($null -ne [Console]::In.ReadLine()) {}; [Console]::Out.WriteLine('reached-eof')",
    );
    let sleep = platform_command("sleep 30", "Start-Sleep -Seconds 30");
    let requests = run(
        &env,
        [
            call("echo", "bash", json!({"command": echo, "terminal": "pty"})),
            send_input("hello", json!({"chars": "hello\n"})),
            wait_for("echo-wait", "echo"),
            call("tty", "bash", json!({"command": tty, "terminal": "pty"})),
            send_input("line", json!({"chars": line})),
            wait_for("tty-wait", "tty"),
            call(
                "eof",
                "bash",
                json!({"command": read_to_end, "terminal": "pty"}),
            ),
            send_input("close", json!({"eof": true})),
            wait_for("eof-wait", "eof"),
            call(
                "pipe",
                "bash",
                json!({"command": read_to_end, "yield_time_ms": 30_000}),
            ),
            call(
                "live",
                "bash",
                json!({"command": sleep, "yield_time_ms": 0}),
            ),
            send_input("write", json!({"chars": "input\n"})),
            answer("done"),
        ],
    );

    let echo = &result(&requests[3])["tasks"][0];
    assert!(output(echo).contains("got:hello"), "{echo}");
    let tty = &result(&requests[6])["tasks"][0];
    assert!(output(tty).contains("terminal-ok"), "{tty}");
    assert!(output(tty).contains("value:kept"), "{tty}");
    let eof = &result(&requests[9])["tasks"][0];
    let pipe = result(&requests[10]);
    let write = requests[12].last_tool_content().expect("pipe write result");
    assert_eq!(result(&requests[7])["state"], "running");
    assert_eq!(
        eof["status"], "completed",
        "EOF-only PTY: {eof}; pipe read: {pipe}; pipe write: {write}"
    );
    assert_eq!(pipe["state"], "completed", "{pipe}");
    assert_eq!(pipe["exit_code"], 0);
    assert_eq!(output(&pipe).trim(), "reached-eof");
    assert_eq!(result(&requests[11])["state"], "running");
    let reason = error(&requests[12]);
    assert!(reason.contains("stdin is closed"), "{reason}");
    assert!(reason.contains(r#"terminal: "pty""#), "{reason}");
}

#[test]
fn cmd_e_012_exact_byte_pages_resume_at_the_cursor_and_respect_both_limits() {
    let env = TestEnv::new();
    let exact = platform_command("printf '%08000d' 0", "[Console]::Out.Write(('0' * 8000))");
    let over = platform_command(
        "printf '%08000dZ' 0",
        "[Console]::Out.Write(('0' * 8000) + 'Z')",
    );
    let requests = run(
        &env,
        [
            call("exact", "bash", json!({"command": exact})),
            call("over", "bash", json!({"command": over})),
            Reply::from_request(|request| {
                let first = truncated_page(request);
                call(
                    "last",
                    "task_read_output",
                    json!({"task_id": task_id(&first), "cursor": first["next_cursor"]}),
                )
            }),
            call(
                "small",
                "bash",
                json!({"command": over, "max_output_tokens": 100}),
            ),
            answer("done"),
        ],
    );

    let exact = result(&requests[1]);
    assert_eq!(output(&exact), "0".repeat(8000), "{exact}");
    assert_eq!(exact["state"], "completed", "{exact}");
    assert_eq!(exact["eof"], true, "{exact}");
    let over_page = truncated_page(&requests[2]);
    assert_eq!(output(&over_page), "0".repeat(8000), "{over_page}");
    assert_eq!(over_page["next_cursor"], 8000, "{over_page}");
    assert_eq!(over_page["eof"], false, "{over_page}");
    let last = result(&requests[3]);
    assert_eq!(output(&last), "Z", "{last}");
    let small_page = truncated_page(&requests[4]);
    assert_eq!(output(&small_page).len(), 400, "{small_page}");

    env.write_user_config("[tools]\noutput_truncation = { mode = \"bytes\", limit = 1000 }\n");
    let capped = run(
        &env,
        [
            call(
                "capped",
                "bash",
                json!({"command": over, "max_output_tokens": 20000}),
            ),
            answer("done"),
        ],
    );
    let page = truncated_page(&capped[1]);
    assert!((1..=1000).contains(&output(&page).len()), "{page}");
}

fn stop(id: &'static str, command: &'static str, key: &'static str) -> Reply {
    Reply::from_request(move |request| {
        call(
            id,
            "task_stop",
            json!({(key): command_id(request, command)}),
        )
    })
}

fn assert_stopped(command: &str, stop: &Request, wait: &Request) {
    let started = command_result(stop, command);
    assert_eq!(started["state"], "running");
    assert_eq!(output(&started), "live");
    let id = task_id(&started);
    let stopped = result(stop);
    assert_eq!(stopped["task_id"], id);
    assert!(
        matches!(
            stopped["message"].as_str(),
            Some("Task stopped" | "Task stop requested")
        ),
        "{stopped}"
    );
    let waited = &result(wait)["tasks"][0];
    assert_eq!(waited["task_id"], id);
    assert_eq!(waited["status"], "stopped");
    assert_eq!(waited["termination"], "cancelled", "{waited}");
}

#[test]
fn cmd_e_013_stop_cancels_once_and_accepts_the_legacy_shell_id() {
    let env = TestEnv::new();
    #[cfg(unix)]
    let workspace = env.workspace();
    // Write the PID before the four-byte page. PowerShell writes a fifth
    // byte so the call can report truncation while the process stays alive.
    let start = |id: &str| {
        let command = platform_command(
            &format!("echo $$ > {id}.pid; printf live; sleep 30; printf late > late.txt"),
            &format!(
                "Set-Content {id}.pid $PID; [Console]::Write('live!'); Start-Sleep -Seconds 30; Set-Content late.txt late"
            ),
        );
        call(
            id,
            "bash",
            json!({"command": command, "max_output_tokens": 1}),
        )
    };
    let requests = run(
        &env,
        [
            start("first"),
            stop("cancel", "first", "task_id"),
            wait_for("wait", "first"),
            stop("again", "first", "task_id"),
            start("second"),
            stop("legacy", "second", "shell_id"),
            wait_for("legacy-wait", "second"),
            // Verify the stops before exec teardown could do the cleanup.
            #[cfg(unix)]
            Reply::from_request(move |_| {
                assert_process_gone(&workspace, "first.pid");
                assert_process_gone(&workspace, "second.pid");
                answer("done")
            }),
            #[cfg(windows)]
            call(
                "check",
                "bash",
                json!({"command": r#"
                $ids = Get-Content -Path first.pid,second.pid -ErrorAction Stop
                if ($ids.Count -ne 2) { exit 2 }
                if (Get-Process -Id $ids -ErrorAction SilentlyContinue) { exit 1 }
                exit 0"#}),
            ),
            #[cfg(windows)]
            answer("done"),
        ],
    );

    assert_stopped("first", &requests[2], &requests[3]);
    let again = error(&requests[4]);
    assert!(
        again.contains("already stopped") && again.contains("cannot be stopped"),
        "{again}"
    );
    assert_stopped("second", &requests[6], &requests[7]);
    #[cfg(windows)]
    assert_eq!(result(&requests[8])["exit_code"], 0);
    assert!(!env.exists("late.txt"));
}

#[test]
fn cmd_e_014_only_unobserved_background_exits_are_announced_after_tool_results() {
    let env = TestEnv::new();
    let a = platform_command(
        "until test -f go; do sleep 0.02; done; printf 'A%08191d' 3; exit 3",
        "while (!(Test-Path go)) { Start-Sleep -Milliseconds 20 }; [Console]::Write('A' + ('0' * 8190) + '3'); exit 3",
    );
    let b = platform_command(
        "until test -f go; do sleep 0.02; done; printf 'XB%08191d' 0",
        "while (!(Test-Path go)) { Start-Sleep -Milliseconds 20 }; [Console]::Write('XB' + ('0' * 8191))",
    );
    let c = platform_command(
        "until test -f finish-c; do sleep 0.02; done; printf observed",
        "while (!(Test-Path finish-c)) { Start-Sleep -Milliseconds 20 }; [Console]::Write('observed')",
    );
    let d = platform_command("sleep 30", "Start-Sleep -Seconds 30");
    let e = platform_command(
        "printf ready > go; printf foreground",
        "Set-Content go ready; [Console]::Write('foreground')",
    );
    let finish_c = env.workspace().join("finish-c");
    let requests = run(
        &env,
        [
            call("a", "bash", json!({"command": a, "yield_time_ms": 0})),
            call("b", "bash", json!({"command": b, "yield_time_ms": 0})),
            call("c", "bash", json!({"command": c, "yield_time_ms": 0})),
            call("d", "bash", json!({"command": d, "yield_time_ms": 0})),
            stop("stop-d", "d", "task_id"),
            // C can finish only once the model is about to wait for it.
            Reply::from_request(move |_| {
                fs::write(finish_c, "go").unwrap();
                wait_for("wait-c", "c")
            }),
            // E releases A and B during a batch. Its results must stay together.
            calls(&[
                ("e", "bash", &json!({"command": e}).to_string()),
                ("read", "read_file", r#"{"path":"README.md"}"#),
            ]),
            Reply::poll_until(
                "background commands A and B to finish",
                |request, attempt| {
                    // task_wait on A or B would consume the notice we want to check.
                    if attempt > 1 {
                        let list = result(request);
                        if ["a", "b"]
                            .iter()
                            .all(|id| listed_status(&list, &command_id(request, id)) != "running")
                        {
                            return None;
                        }
                    }
                    Some(call(&format!("list-{attempt}"), "task_list", json!({})))
                },
                answer("done"),
            ),
        ],
    );

    for request in &requests[1..=4] {
        assert_eq!(result(request)["state"], "running");
    }
    let last = requests.last().unwrap();
    let [a, b, c, d, e] = ["a", "b", "c", "d", "e"].map(|id| command_id(last, id));
    assert_eq!(result(&requests[5])["task_id"], d);
    let waited = &result(&requests[6])["tasks"][0];
    assert_eq!(waited["task_id"], c);
    assert_eq!(waited["status"], "completed");
    assert_eq!(waited["exit_code"], 0);
    assert_eq!(output(waited), "observed");

    let list = result(last);
    for (id, status) in [
        (&a, "failed"),
        (&b, "completed"),
        (&c, "completed"),
        (&d, "stopped"),
        (&e, "completed"),
    ] {
        assert_eq!(listed_status(&list, id), status, "{id}");
    }
    let history = messages(last);
    let read = history
        .iter()
        .position(|message| message["tool_call_id"] == "read")
        .unwrap();
    let foreground = command_result(last, "e");
    assert_eq!(foreground["task_id"], e);
    assert_eq!(foreground["state"], "completed");
    assert_eq!(foreground["exit_code"], 0);

    let mut notices = Vec::new();
    let mut pending = Vec::new();
    for (index, message) in history.iter().enumerate() {
        if let Some(calls) = message["tool_calls"].as_array() {
            pending.extend(calls.iter().map(|call| &call["id"]));
        }
        if message["role"] == "tool" {
            pending.retain(|id| **id != message["tool_call_id"]);
        }
        let text = message["content"].as_str().unwrap_or_default();
        if text.starts_with("<task-notification>") {
            assert!(
                index > read && pending.is_empty(),
                "notice before all results at {index}"
            );
            notices.push(text);
        }
    }
    assert_eq!(
        notices.len(),
        2,
        "expected one notice each for A and B only"
    );
    let notice_for = |id: &str, status: &str, exit_code: &str, tail: String| {
        let (header, body) = notices
            .iter()
            .filter_map(|notice| notice.split_once('\n'))
            .find(|(header, _)| header.split_whitespace().any(|word| word == id))
            .unwrap_or_else(|| panic!("missing end notice for {id}"));
        assert!(
            header.split_whitespace().any(|word| word == status),
            "{header}"
        );
        let code = header
            .split_once("exit code ")
            .and_then(|(_, rest)| rest.split(['.', ',', ' ']).next());
        assert_eq!(code, Some(exit_code), "{header}");
        assert!(
            body.lines().any(|line| line == tail),
            "wrong 8 KiB output in notice for {id}"
        );
        body
    };
    let failed = notice_for(&a, "failed", "3", format!("A{:08191}", 3));
    assert!(failed.contains("Inspect the output before continuing"));
    assert!(
        !failed.contains("earlier byte"),
        "A's exact 8 KiB needs no omission note"
    );
    let completed = notice_for(&b, "completed", "0", format!("B{:08191}", 0));
    assert!(completed.contains("[1 earlier byte"));
    assert!(completed.contains("task_read_output"));
    assert!(completed.contains("cursor 0"));
}

#[cfg(unix)]
#[test]
fn cmd_e_015_only_the_workspace_command_keeps_ticking_after_exec_exits() {
    use std::time::Instant;

    let env = TestEnv::new();
    // The temporary file is the stop switch. Its drop also releases any
    // surviving shell on an assertion failure, without signalling a reused PID.
    let keep_running = tempfile::NamedTempFile::new_in(env.workspace()).unwrap();
    let switch = keep_running.path().file_name().unwrap().to_str().unwrap();
    let ticker = |name: &str| {
        format!(
            "echo $$ > {name}.pid; while test -f '{switch}'; do printf . >> {name}.ticks || exit; sleep 0.03; done"
        )
    };
    let workspace = env.workspace();
    let model = ScriptedModel::start([
        call(
            "service",
            "bash",
            json!({"command": ticker("service"), "lifetime": "workspace", "yield_time_ms": 0}),
        ),
        call(
            "default",
            "bash",
            json!({"command": ticker("default"), "yield_time_ms": 0}),
        ),
        Reply::from_request(move |_| {
            let deadline = Instant::now() + Duration::from_secs(10);
            for name in ["service", "default"] {
                while !fs::metadata(workspace.join(format!("{name}.ticks")))
                    .is_ok_and(|file| file.len() > 0)
                {
                    assert!(Instant::now() < deadline, "{name} never started ticking");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            answer("done")
        }),
    ]);
    // Use the disk-backed task registry that a normal exec session reopens.
    env.exec(&model)
        .arg("--save-history")
        .prompt("Run the commands.")
        .run()
        .expect(0, "success");
    let requests = model.finish();
    assert_eq!(result(&requests[1])["state"], "running");
    assert_eq!(result(&requests[2])["state"], "running");
    assert_process_gone(&env.workspace(), "default.pid");
    let before = env.read("service.ticks");
    let deadline = Instant::now() + Duration::from_secs(10);
    while env.read("service.ticks").len() <= before.len() {
        assert!(
            Instant::now() < deadline,
            "workspace command stopped ticking after exec"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(keep_running);
    assert_process_gone(&env.workspace(), "service.pid");
}

#[test]
fn cmd_e_016_fetch_returns_readable_text_and_filters_paragraphs_by_prompt() {
    let env = TestEnv::new();
    let html = r#"<html><head><title>Field notes</title>
        <meta name="description" content="Bird sightings">head noise</head>
        <body><nav>menu</nav><style>style noise</style><script>script noise</script>
        <p>Finches &amp; wrens</p><aside>sidebar</aside><footer>credits</footer></body></html>"#;
    let plain = "First  line\n\n第二行 &amp; a tab\t\n";
    let paragraphs = "One owl.\n\nAn ox.\n\nTwo wrens.\n\nThree owls.";
    let birds = "猫头鹰在树上。\n\n海鸥在海边。\n\n喜鹊在屋顶。";
    let text_page = |text: &str| {
        Reply::status(200)
            .header("Content-Type", "text/plain")
            .body(text)
            .into()
    };
    let pages = ScriptedModel::start([
        Reply::status(200)
            .header("Content-Type", "text/html")
            .body(html)
            .into(),
        text_page(plain),
        text_page(paragraphs),
        text_page(paragraphs),
        text_page(birds),
        text_page(birds),
    ]);
    let url = |path: &str| format!("{}{path}", pages.url());
    let requests = run(
        &env,
        [
            call("html", "web_fetch", json!({"url": url("/html")})),
            call("plain", "web_fetch", json!({"url": url("/plain")})),
            call(
                "matches",
                "web_fetch",
                json!({"url": url("/notes"), "prompt": "owl ox"}),
            ),
            call(
                "none",
                "web_fetch",
                json!({"url": url("/notes"), "prompt": "eagle"}),
            ),
            call(
                "birds",
                "web_fetch",
                json!({"url": url("/birds"), "prompt": "猫头鹰 海鸥"}),
            ),
            call(
                "single",
                "web_fetch",
                json!({"url": url("/birds"), "prompt": "鹊"}),
            ),
            answer("read"),
        ],
    );

    assert_eq!(
        tool_text(&requests[1]),
        "# Field notes\n\nBird sightings\n\nFinches & wrens"
    );
    assert_eq!(tool_text(&requests[2]), plain);
    assert_eq!(tool_text(&requests[3]), "One owl.\n\nThree owls.");
    assert_eq!(tool_text(&requests[4]), paragraphs);
    assert_eq!(tool_text(&requests[5]), "猫头鹰在树上。\n\n海鸥在海边。");
    assert_eq!(tool_text(&requests[6]), "喜鹊在屋顶。");
    let fetched = pages.finish();
    let paths = ["/html", "/plain", "/notes", "/notes", "/birds", "/birds"];
    assert_eq!(fetched.len(), paths.len());
    for (request, path) in fetched.iter().zip(paths) {
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, path);
        assert_eq!(
            request.header("User-Agent"),
            Some("Risso (+https://github.com/echoVic/risso)")
        );
        assert_eq!(request.header("Accept"), Some("text/html, text/plain, */*"));
    }
}

#[test]
fn cmd_e_017_fetch_follows_ten_same_origin_redirects_and_reports_direct_failures() {
    let env = TestEnv::new();
    let other = ScriptedModel::start([]);
    let redirect = |location| Reply::Redirect {
        status: 302,
        location,
    };
    let mut replies: Vec<_> = (1..=10)
        .map(|hop| redirect(format!("/ten/{hop}")))
        .collect();
    replies.push(Reply::status(200).body("last page").into());
    replies.extend((1..=11).map(|hop| redirect(format!("/eleven/{hop}"))));
    replies.extend([
        redirect(format!("{}/elsewhere", other.url())),
        Reply::status(404).into(),
        Reply::status(500).into(),
    ]);
    let pages = ScriptedModel::start(replies);
    let fetch = |id: &str| {
        call(
            id,
            "web_fetch",
            json!({"url": format!("{}/{id}", pages.url())}),
        )
    };
    let refused = format!("http://127.0.0.1:{}/absent", unused_port());
    let requests = run(
        &env,
        [
            fetch("ten"),
            fetch("eleven"),
            fetch("cross"),
            fetch("missing"),
            fetch("broken"),
            call("refused", "web_fetch", json!({"url": refused})),
            answer("continued"),
        ],
    );

    assert_eq!(tool_text(&requests[1]), "last page");
    for (request, reason) in requests[2..].iter().zip([
        "too many redirects",
        "cross-origin redirect blocked",
        "HTTP 404",
        "HTTP 500",
        "the connection failed",
    ]) {
        let failure = error(request);
        assert!(
            failure.contains(reason) && !failure.contains("DeepSeek"),
            "{failure}"
        );
    }
    assert!(error(&requests[6]).contains(&format!("fetch failed for {refused}:")));
    let fetched = pages.finish();
    assert_eq!(fetched[10].path, "/ten/10");
    assert_eq!(fetched[21].path, "/eleven/10");
    assert!(other.finish().is_empty());
}

#[test]
fn cmd_e_018_fetch_rejects_unsupported_and_single_label_urls_before_connecting() {
    let env = TestEnv::new();
    let pages = ScriptedModel::start([]);
    let origin = pages.url();
    let host = origin.strip_prefix("http://").unwrap();
    let requests = run(
        &env,
        [
            call("file", "web_fetch", json!({"url": "file:///etc/hosts"})),
            call(
                "ftp",
                "web_fetch",
                json!({"url": format!("ftp://{host}/file")}),
            ),
            call(
                "credentials",
                "web_fetch",
                json!({"url": format!("http://{}:{}@{host}/", "reader", "test-password")}),
            ),
            call("single", "web_fetch", json!({"url": "http://intranet/"})),
            call("dot", "web_fetch", json!({"url": "https://nas./"})),
            answer("done"),
        ],
    );
    for request in &requests[1..] {
        let failure = error(request);
        assert!(failure.contains("invalid or unsupported URL"), "{failure}");
    }
    assert!(pages.finish().is_empty());
}

#[cfg(unix)]
#[test]
fn cmd_e_019_escape_interrupts_a_held_fetch_or_search_and_allows_another_message() {
    use crate::pty::Tui;

    for tool in ["web_fetch", "web_search"] {
        let env = TestEnv::new();
        env.write_user_config("auto_memory = false\n");
        let held = ScriptedModel::start([Reply::Hold]);
        let (args, path, label) = if tool == "web_fetch" {
            (
                json!({"url": format!("{}/slow", held.url())}),
                "/slow",
                "web_fetch",
            )
        } else {
            (
                json!({"query": "slow search"}),
                "/v1/tools/search",
                "search",
            )
        };
        let model = ScriptedModel::start([call("slow", tool, args), answer("next-answer")]);
        let mut command = env.command();
        command.arg("--base-url").arg(model.url());
        if tool == "web_search" {
            command.env(orca_tools::TEST_DEEPSEEK_WEB_ORIGIN, held.url());
        }
        let mut tui = Tui::spawn(command);
        tui.accept_workspace_review();
        tui.type_line("Look it up.");
        tui.wait_until("the service to receive the request", |_| {
            !held.requests().is_empty()
        });
        assert_eq!(held.requests()[0].path, path);
        tui.press_escape();
        tui.wait_until("the interrupted tool row", |screen| {
            screen
                .lines()
                .any(|line| line.contains(label) && line.contains("· interrupted"))
        });
        tui.type_line("Continue here.");
        tui.wait_for("next-answer");
        tui.exit();
        let requests = model.finish();
        assert!(messages(&requests[1]).iter().any(|message| {
            message["role"] == "user" && message["content"] == "Continue here."
        }));
        assert!(env.search_refuser.finish().is_empty());
    }
}

#[test]
fn cmd_e_020_a_blank_query_fails_before_any_search_request() {
    let env = TestEnv::new();
    let deepseek = ScriptedModel::start([]);
    let model = ScriptedModel::start([
        call("blank", "web_search", json!({"query": " \t \n "})),
        answer("done"),
    ]);
    env.exec(&model)
        .env(orca_tools::TEST_DEEPSEEK_WEB_ORIGIN, deepseek.url())
        .prompt("Search.")
        .run()
        .expect(0, "success");
    let requests = model.finish();
    let failure = error(&requests[1]);
    assert!(failure.contains("query is required"), "{failure}");
    assert!(deepseek.finish().is_empty());
    assert!(env.search_refuser.finish().is_empty());
}

#[test]
fn cmd_e_021_read_document_checks_the_file_before_requiring_deepseek_access() {
    let env = TestEnv::new();
    env.write("report.pdf", "%PDF-1.4 local document");
    env.write("notes.txt", "local notes");
    let requests = run(
        &env,
        [
            call("pdf", "read_document", json!({"path": "report.pdf"})),
            call("text", "read_document", json!({"path": "notes.txt"})),
            call("missing", "read_document", json!({"path": "missing.pdf"})),
            answer("done"),
        ],
    );
    let pdf = error(&requests[1]);
    for requirement in [
        "official DeepSeek endpoint",
        "API key",
        "[tools] deepseek_web on",
    ] {
        assert!(pdf.contains(requirement), "{pdf}");
    }
    let text = error(&requests[2]);
    assert!(text.contains("read_file"), "{text}");
    let missing = error(&requests[3]);
    assert!(
        missing.contains("failed to read") && missing.contains("missing.pdf"),
        "{missing}"
    );
    // The OS error can repeat the path, including a parent named blade-deepseek.
    let reason = missing.replace(&env.workspace().display().to_string(), "");
    assert!(
        !reason.to_ascii_lowercase().contains("deepseek"),
        "{reason}"
    );
    for request in requests {
        assert_eq!(request.path, "/chat/completions");
        assert!(request.multipart.is_none());
    }
    assert!(env.search_refuser.finish().is_empty());
}

fn plain_page(body: &str) -> Reply {
    Reply::status(200)
        .header("Content-Type", "text/plain")
        .body(body)
        .into()
}

fn fetch_page(server: &ScriptedModel) -> Reply {
    call(
        "fetch",
        "web_fetch",
        json!({"url": format!("{}/page", server.url())}),
    )
}

fn saved_page<'a>(home: &Path, request: &'a Request, expected: &str) -> (&'a Path, uuid::Uuid) {
    let path = Path::new(request.saved_result_path().expect("saved page notice"));
    let dir = path.parent().expect("spill directory");
    let session = dir
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .expect("session directory name");
    let id = uuid::Uuid::parse_str(session).expect("session UUID");
    assert_eq!(
        dir,
        home.join("session-results")
            .join(id.to_string())
            .join("spill")
    );
    assert!(
        fs::read(path).unwrap() == expected.as_bytes(),
        "wrong page saved at {}",
        path.display()
    );
    (path, id)
}

fn has_transcript(dir: &Path, suffix: &str) -> bool {
    fs::read_dir(dir).unwrap().any(|entry| {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            has_transcript(&entry.path(), suffix)
        } else {
            kind.is_file() && entry.file_name().to_string_lossy().ends_with(suffix)
        }
    })
}

#[test]
fn cmd_e_022_only_history_saves_the_full_page_and_only_the_model_gets_the_notice() {
    let body = format!(
        "start{} hidden middle{} end",
        " a".repeat(7000),
        " b".repeat(7000)
    );
    assert!(saved_result_tokens(&body) > 12_500);
    let pages = ScriptedModel::start([plain_page(&body), plain_page(&body), plain_page(&body)]);
    for mode in [OutputFormat::Text, OutputFormat::Jsonl] {
        let env = TestEnv::new();
        let model = ScriptedModel::start([fetch_page(&pages), answer("done")]);
        let exec = env.exec(&model).prompt("Fetch the page.");
        let run = match mode {
            OutputFormat::Text => exec.text_output(),
            OutputFormat::Jsonl => exec.arg("--save-history"),
        }
        .run();
        let requests = model.finish();
        let (path, session) = saved_page(&env.home(), &requests[1], &body);
        let content = tool_text(&requests[1]);
        let (preview, notice) = content.rsplit_once("\n\n").expect("notice after preview");
        let (head, tail) = preview.split_once("\n\n").expect("both ends of the page");
        assert!(!head.is_empty() && body.starts_with(head));
        assert!(!tail.is_empty() && body.ends_with(tail));
        assert!(!preview.contains("hidden middle"));
        let omitted = body.len() - head.len() - tail.len();
        assert_eq!(
            notice,
            format!(
                "[{omitted} bytes omitted. The full result is saved at {}; read it with read_file using unit=bytes, offset and limit, or search it with grep.]",
                path.display()
            )
        );
        if mode == OutputFormat::Text {
            assert_eq!(run.code, Some(0), "{}", run.stderr);
            // A successful text run reports no session id. This fresh home has only its transcript.
            let suffix = format!("-{session}.jsonl");
            assert!(
                has_transcript(&env.home().join("sessions"), &suffix),
                "missing transcript for {session}"
            );
        } else {
            run.expect(0, "success");
            assert_eq!(path.parent().unwrap(), spill_dir(&env, &run));
            let completed = &run.events_of("tool.call.completed")[0]["payload"];
            assert_eq!(completed["truncated"], true);
            assert!(
                completed["output"] == preview,
                "expected just the page preview"
            );
        }
    }

    let env = TestEnv::new();
    let model = ScriptedModel::start([fetch_page(&pages), answer("done")]);
    let run = env.exec(&model).prompt("Fetch without saving.").run();
    run.expect(0, "success");
    let requests = model.finish();
    assert_page_cut(&requests[1], &body, 8 * 1024);
    let completed = &run.events_of("tool.call.completed")[0]["payload"];
    assert_eq!(completed["truncated"], true);
    let output = completed["output"].as_str().expect("truncated page");
    assert!(tool_text(&requests[1]) == format!("{output}\n[output truncated]"));
    assert!(run.completed()["session_id"].is_null());
    assert!(!env.home().join("session-results").try_exists().unwrap());
}

#[test]
fn cmd_e_023_saved_pages_read_back_by_byte_line_and_grep_are_redacted() {
    let env = TestEnv::new();
    // Put a keyed fixture on each byte page, including the last line.
    let page = |value: &str| {
        format!(
            "token={value}\n{}\nfooter\ntoken={value}",
            "a1".repeat(7000)
        )
    };
    let fake = "fictional-spill-fixture";
    let expected = page("<redacted>");
    let pages = ScriptedModel::start([plain_page(&page(fake))]);
    const LIMIT: usize = 8 * 1024;
    let bytes = |id: &'static str, offset| {
        Reply::from_request(move |request| {
            call(
                id,
                "read_file",
                json!({
                    "path": request.saved_result_path().expect("saved page"),
                    "unit": "bytes", "offset": offset, "limit": LIMIT + 1
                }),
            )
        })
    };
    let model = ScriptedModel::start([
        fetch_page(&pages),
        bytes("head", 1),
        bytes("tail", LIMIT + 1),
        Reply::from_request(|request| {
            let path = request.saved_result_path().expect("saved page");
            call(
                "lines",
                "read_file",
                json!({"path": path, "offset": 3, "limit": 2}),
            )
        }),
        Reply::from_request(|request| {
            let path = request.saved_result_path().expect("saved page");
            call(
                "matches",
                "grep",
                json!({"path": path, "pattern": "token="}),
            )
        }),
        answer("done"),
    ]);
    let run = env
        .exec(&model)
        .arg("--save-history")
        .prompt("Read and search the saved page.")
        .run();
    run.expect(0, "success");
    let requests = model.finish();
    saved_page(&env.home(), &requests[1], &expected);
    for request in &requests[1..] {
        let content = tool_text(request);
        assert!(content.contains("token=<redacted>"));
        assert!(!content.contains(fake));
    }
    assert!(tool_text(&requests[1]).contains("footer\ntoken=<redacted>"));
    let first = tool_text(&requests[2]);
    let first = first
        .strip_suffix("\n[output truncated]")
        .expect("first page capped");
    let last = tool_text(&requests[3]);
    assert_eq!(first.len(), LIMIT);
    assert!(last.len() <= LIMIT);
    assert!(
        format!("{first}{last}") == expected,
        "byte pages did not reconstruct the saved text"
    );
    assert_eq!(tool_text(&requests[4]), "3: footer\n4: token=<redacted>");
    assert_eq!(
        tool_text(&requests[5]),
        "1:token=<redacted>\n4:token=<redacted>"
    );
}

#[test]
fn cmd_e_024_saved_results_are_readable_only_directly_in_the_current_session() {
    let env = TestEnv::new();
    let first_body = format!("previous-session-data\n{}", "a1".repeat(7000));
    let second_body = "b2".repeat(7000);
    let pages = ScriptedModel::start([plain_page(&first_body), plain_page(&second_body)]);
    let first = ScriptedModel::start([fetch_page(&pages), answer("done")]);
    let previous = env
        .exec(&first)
        .arg("--save-history")
        .prompt("Save this page.")
        .run();
    previous.expect(0, "success");
    let first_requests = first.finish();
    let (old_path, _) = saved_page(&env.home(), &first_requests[1], &first_body);

    let home = env.home();
    let second = ScriptedModel::start([
        call("previous", "read_file", json!({"path": old_path})),
        fetch_page(&pages),
        Reply::from_request(move |request| {
            // Only the new session's notice tells us where to put a real nested file.
            let (current, _) = saved_page(&home, request, &second_body);
            let nested = current.with_file_name("subfolder").join("page.txt");
            fs::create_dir(nested.parent().unwrap()).unwrap();
            fs::write(&nested, "nested-page-data").unwrap();
            call("nested", "read_file", json!({"path": nested}))
        }),
        answer("done"),
    ]);
    let run = env
        .exec(&second)
        .arg("--save-history")
        .prompt("Try both saved paths.")
        .run();
    run.expect(0, "success");
    let requests = second.finish();
    assert_ne!(
        previous.completed()["session_id"],
        run.completed()["session_id"]
    );
    let current = Path::new(requests[2].saved_result_path().unwrap());
    assert_eq!(old_path.parent().unwrap(), spill_dir(&env, &previous));
    assert_eq!(current.parent().unwrap(), spill_dir(&env, &run));
    let outside = error(&requests[1]);
    assert!(outside.contains("escapes workspace"), "{outside}");
    let nested = error(&requests[3]);
    assert!(nested.contains("invalid spill file path"), "{nested}");
    for content in ["previous-session-data", "nested-page-data"] {
        assert!(!outside.contains(content) && !nested.contains(content));
        assert!(!run.stdout.contains(content));
    }
}
