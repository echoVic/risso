//! Running commands through risso exec. Each scripted reply makes one call,
//! so the next request carries exactly the result the model can act on.

use std::fs;
use std::time::Duration;

use serde_json::{Value, json};

use crate::inspect::messages;
use crate::risso::{TEST_KEY, TestEnv, platform_command};
use crate::scripted_model::{Reply, Request, ScriptedModel, answer, calls};

fn call(id: &str, name: &str, args: Value) -> Reply {
    calls(&[(id, name, &args.to_string())])
}

fn run(env: &TestEnv, replies: impl IntoIterator<Item = Reply>) -> Vec<Request> {
    let model = ScriptedModel::start(replies);
    let result = env.exec(&model).prompt("Run the commands.").run();
    let requests = model.finish();
    result.expect(0, "success");
    requests
}

fn result(request: &Request) -> Value {
    request.last_tool_json().unwrap_or_else(|| {
        panic!(
            "expected a JSON tool result, got {:?}",
            request.last_tool_content()
        )
    })
}

fn output(envelope: &Value) -> &str {
    envelope["output"].as_str().expect("command output")
}

fn error(request: &Request) -> &str {
    let content = request.last_tool_content().expect("tool result");
    content
        .strip_prefix("ERROR:")
        .unwrap_or_else(|| panic!("expected an error, got {content}"))
}

fn failed_command(request: &Request) -> Value {
    serde_json::from_str(error(request)).expect("failed command envelope after ERROR:")
}

fn task_id(envelope: &Value) -> &str {
    envelope["task_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .expect("command task_id")
}

// Refer back to the command, even when the last result is from another tool.
fn wait_for(id: &'static str, command_id: &'static str) -> Reply {
    Reply::from_request(move |request| {
        let command = messages(request)
            .iter()
            .find(|message| message["role"] == "tool" && message["tool_call_id"] == command_id)
            .expect("earlier bash result");
        let envelope: Value = serde_json::from_str(command["content"].as_str().unwrap()).unwrap();
        call(
            id,
            "task_wait",
            json!({"task_ids": [task_id(&envelope)], "wait_ms": 2000}),
        )
    })
}

fn assert_waited(before: &Request, after: &Request, millis: u64) {
    let elapsed = after.received.duration_since(before.received);
    assert!(
        elapsed >= Duration::from_millis(millis),
        "returned after {elapsed:?}, expected at least {millis} ms"
    );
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
    assert!(
        missing.contains("workdir") && missing.contains("InvalidCwd"),
        "{missing}"
    );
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
        "echo before; sleep 30; echo late > late.txt",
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
        assert_waited(&requests[0], &requests[1], millis);
        assert_eq!(output(&timed_out).trim(), "before");
        assert!(!env.exists("late.txt"));
    }
}

#[cfg(unix)]
#[test]
fn cmd_e_006_timeout_removes_the_parent_and_its_term_ignoring_child() {
    use std::time::Instant;

    let env = TestEnv::new();
    // Both shells exec sleep, keeping the PIDs recorded after installing the trap.
    let command = r#"sh -c 'trap "" TERM; echo $$ > child.pid; exec sleep 30' &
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
            answer("done"),
        ],
    );

    let timed_out = failed_command(&requests[1]);
    assert_eq!(timed_out["termination_reason"], "timed_out");
    assert_eq!(timed_out["return_reason"], "deadline_exceeded");
    let deadline = Instant::now() + Duration::from_secs(10);
    for file in ["parent.pid", "child.pid"] {
        let pid = env.read(file).trim().parse::<libc::pid_t>().unwrap();
        assert!(pid > 0);
        // A killed child may still be waiting for its new parent to reap it.
        // SAFETY: signal zero checks for a process without sending a signal.
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(
                Instant::now() < deadline,
                "{file} ({pid}) survived the timeout"
            );
            std::thread::yield_now();
        }
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

#[cfg(unix)]
#[test]
fn cmd_e_007_a_child_holding_the_pipe_does_not_delay_the_shell_result() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        call(
            "held",
            "bash",
            json!({"command": "(sleep 30) & echo $! > sleeper.pid; echo finished"}),
        ),
        answer("done"),
    ]);
    let run = env.exec(&model).prompt("Run the command.").run();
    let pid = env
        .read("sleeper.pid")
        .trim()
        .parse::<libc::pid_t>()
        .unwrap();
    assert!(pid > 0);
    // SAFETY: the workspace is fresh and $! identifies only our background sleep.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let requests = model.finish();
    run.expect(0, "success");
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
            json!({"command": command, "terminal": "pty", "max_output_tokens": 20000, "yield_time_ms": 2000}),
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
#[test]
fn cmd_e_010_a_symlinked_home_supports_command_replay_and_saved_page_reads() {
    use std::os::unix::fs::symlink;

    let env = TestEnv::new();
    let link = env.root().join("linked-home");
    symlink(env.home(), &link).unwrap();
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
        r#"node -e 'process.stdin.once("end", () => console.log("reached-eof")); process.stdin.resume()'"#,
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
                json!({"command": read_to_end, "yield_time_ms": 2000}),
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

// The truncation notice follows the JSON in the model's tool message.
fn truncated_page(request: &Request) -> Value {
    let content = request.last_tool_content().expect("command result");
    let json = content
        .strip_suffix("\n[output truncated]")
        .expect("model-visible truncation marker");
    serde_json::from_str(json).expect("command page before truncation marker")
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
    assert_eq!(output(&exact), "0".repeat(8000));
    assert_eq!(exact["eof"], true);
    let over_page = truncated_page(&requests[2]);
    assert_eq!(output(&over_page), "0".repeat(8000));
    assert_eq!(over_page["next_cursor"], 8000);
    assert_eq!(over_page["eof"], false);
    assert_eq!(output(&result(&requests[3])), "Z");
    assert_eq!(output(&truncated_page(&requests[4])).len(), 400);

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
