//! What command tools return to the model and to exec clients.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::command_tools::{
    assert_waited, call, command_id, command_result, error, failed_command, listed_status, output,
    result, run, task_id, truncated_page,
};
use crate::risso::{TestEnv, platform_command};
use crate::scripted_model::{Reply, ScriptedModel, Stream, answer};

#[test]
fn cmd_i_001_bash_reports_the_call_and_command_outcomes_and_page_cursor() {
    let env = TestEnv::new();
    let blocked = platform_command("sleep 30", "Start-Sleep -Seconds 30");
    let print = platform_command("printf abcdef", "[Console]::Write('abcdef')");
    let requests = run(
        &env,
        [
            call(
                "live",
                "bash",
                json!({"command": blocked, "yield_time_ms": 0, "timeout_ms": 30000}),
            ),
            call(
                "done",
                "bash",
                json!({"command": print, "timeout_ms": 30000}),
            ),
            call(
                "page",
                "bash",
                json!({"command": print, "max_output_tokens": 1, "timeout_ms": 30000}),
            ),
            answer("done"),
        ],
    );

    let live = result(&requests[1]);
    let done = result(&requests[2]);
    let page = truncated_page(&requests[3]);
    for envelope in [&live, &done, &page] {
        task_id(envelope);
        assert_eq!(envelope["terminal"], "pipe");
        assert_eq!(envelope["effective_deadline_ms"], 30000);
        assert_eq!(envelope["deadline_source"], "caller timeout_ms");
        assert_eq!(envelope["next_cursor"], output(envelope).len());
    }
    assert_eq!(live["state"], "running");
    assert_eq!(live["return_reason"], "yield_elapsed");
    assert_eq!(live.get("termination_reason"), Some(&Value::Null));
    assert_eq!(live.get("exit_code"), Some(&Value::Null));
    assert_eq!(output(&live), "");
    assert_eq!(live["eof"], false);
    assert_eq!(done["state"], "completed");
    assert_eq!(done["return_reason"], "terminal_observed");
    assert_eq!(done["termination_reason"], "exited");
    assert_eq!(done["exit_code"], 0);
    assert_eq!(output(&done), "abcdef");
    assert_eq!(done["eof"], true);
    assert_eq!(output(&page), "abcd");
    assert_eq!(page["next_cursor"], 4);
    assert_eq!(page["eof"], false);
}

#[test]
fn cmd_i_002_bad_arguments_fail_before_bash_can_start_a_process() {
    let env = TestEnv::new();
    let mark = platform_command("printf ran > started", "Set-Content started ran");
    let requests = run(
        &env,
        [
            call("empty", "bash", json!({"command": ""})),
            call(
                "terminal",
                "bash",
                json!({"command": mark, "terminal": "tty"}),
            ),
            call(
                "lifetime",
                "bash",
                json!({"command": mark, "lifetime": "forever"}),
            ),
            call("zero", "bash", json!({"command": mark, "timeout_ms": 0})),
            call("list", "task_list", json!({})),
            answer("done"),
        ],
    );

    let empty = error(&requests[1]);
    assert!(
        empty.contains("command") && empty.contains("empty"),
        "{empty}"
    );
    for (request, name, bad) in [
        (&requests[2], "terminal", "tty"),
        (&requests[3], "lifetime", "forever"),
    ] {
        let reason = error(request);
        assert!(
            reason.contains("schema validation")
                && reason.contains(name)
                && reason.contains("expected one of")
                && reason.contains(bad),
            "{reason}"
        );
    }
    let zero = error(&requests[4]);
    assert!(
        zero.contains("timeout_ms") && zero.contains("positive"),
        "{zero}"
    );
    assert!(!env.exists("started"));
    let list = result(&requests[5]);
    assert!(
        list["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|task| task["task_type"] != "shell"),
        "{list}"
    );
}

#[test]
fn cmd_i_003_out_of_range_offsets_budgets_and_waits_still_run() {
    let env = TestEnv::new();
    env.write("lines", "first\nsecond\n");
    env.write_user_config("[tools]\noutput_truncation = { mode = \"bytes\", limit = 200000 }\n");
    let large = platform_command("printf '%0100000d' 0", "[Console]::Write('0' * 100000)");
    let short = platform_command("printf short", "[Console]::Write('short')");
    let background = platform_command(
        "until test -f go; do sleep 0.02; done; printf ready",
        "while (!(Test-Path go)) { Start-Sleep -Milliseconds 20 }; [Console]::Write('ready')",
    );
    let go = env.workspace().join("go");
    let requests = run(
        &env,
        [
            call("offset", "read_file", json!({"path": "lines", "offset": 0})),
            call(
                "max",
                "bash",
                json!({"command": large, "max_output_tokens": 20000}),
            ),
            call(
                "above",
                "bash",
                json!({"command": large, "max_output_tokens": 20001}),
            ),
            call(
                "yield",
                "bash",
                json!({"command": short, "yield_time_ms": 30001}),
            ),
            call(
                "start",
                "bash",
                json!({"command": background, "yield_time_ms": 0}),
            ),
            Reply::from_request(move |request| {
                let started = result(request);
                std::fs::write(go, "go").unwrap();
                call(
                    "wait",
                    "task_wait",
                    json!({"task_ids": [task_id(&started)], "wait_ms": 60001}),
                )
            }),
            answer("done"),
        ],
    );

    assert_eq!(requests[1].last_tool_content(), Some("1: first\n2: second"));
    for (id, request) in ["max", "above"].into_iter().zip(&requests[2..=3]) {
        let page = command_result(request, id);
        assert!(matches!(
            page["state"].as_str(),
            Some("completed" | "running")
        ));
        assert_eq!(output(&page).len(), 80_000);
        assert!(output(&page).bytes().all(|byte| byte == b'0'));
        assert_eq!(page["next_cursor"], 80_000);
        assert_eq!(page["eof"], false);
    }
    let yielded = result(&requests[4]);
    assert_eq!(yielded["state"], "completed");
    assert_eq!(output(&yielded), "short");
    let started = result(&requests[5]);
    assert_eq!(started["state"], "running");
    let waited = &result(&requests[6])["tasks"][0];
    assert_eq!(waited["task_id"], task_id(&started));
    assert_eq!(waited["status"], "completed");
    assert_eq!(output(waited), "ready");
}

#[test]
fn cmd_i_004_command_chunks_reach_jsonl_in_order_and_text_verbatim() {
    const EXPECTED: &str = "first-part\n  second part\n";
    // The first line is assembled by the shell, so the command in a
    // requested event cannot release the second write.
    let command = platform_command(
        "printf 'first-%s\\n' part; until test -f more; do sleep 0.02; done; printf '  second part\\n'",
        "[Console]::Write('first-' + 'part' + [char]10); while (!(Test-Path more)) { Start-Sleep -Milliseconds 20 }; [Console]::Write('  second part' + [char]10)",
    );
    for jsonl in [true, false] {
        let env = TestEnv::new();
        let model = ScriptedModel::start([
            call(
                "print",
                "bash",
                json!({"command": command, "yield_time_ms": 30000}),
            ),
            answer("done"),
        ]);
        let exec = env.exec(&model).prompt("Print both parts.");
        let exec = if jsonl { exec } else { exec.text_output() };
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || exec.run_streaming(Some(tx)));
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut seen = Vec::new();
        while let Ok(bytes) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            seen.extend(bytes);
            if String::from_utf8_lossy(&seen).contains("first-part") {
                break;
            }
        }
        env.write("more", "go");
        let run = thread.join().unwrap();
        model.finish();
        assert!(
            String::from_utf8_lossy(&seen).contains("first-part"),
            "no live output (jsonl={jsonl})"
        );
        assert_eq!(run.code, Some(0));
        if !jsonl {
            assert_eq!(run.stdout.matches(EXPECTED).count(), 1, "{}", run.stdout);
            continue;
        }
        run.expect(0, "success");
        let events: Vec<_> = run
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event["type"].as_str(),
                    Some("tool.call.requested" | "tool.output.delta" | "tool.call.completed")
                )
            })
            .collect();
        assert!(
            events.len() >= 4,
            "expected requested, at least two chunks and completed: {events:?}"
        );
        assert_eq!(events[0]["type"], "tool.call.requested");
        assert_eq!(events.last().unwrap()["type"], "tool.call.completed");
        for event in &events {
            assert_eq!(event["payload"]["id"], "print");
        }
        let mut joined = String::new();
        for event in &events[1..events.len() - 1] {
            assert_eq!(event["type"], "tool.output.delta");
            joined.push_str(event["payload"]["chunk"].as_str().unwrap());
        }
        assert_eq!(joined, EXPECTED);
    }
}

#[cfg(windows)]
#[test]
fn cmd_i_005_powershell_seven_is_used_and_named_even_when_off_path() {
    let env = TestEnv::new();
    let path = std::env::var_os("PATH").unwrap();
    let without_pwsh = std::env::join_paths(
        std::env::split_paths(&path).filter(|dir| !dir.join("pwsh.exe").is_file()),
    )
    .unwrap();
    let model = ScriptedModel::start([
        call(
            "version",
            "bash",
            json!({"command": "[Console]::Write($PSVersionTable.PSVersion.Major)"}),
        ),
        answer("done"),
    ]);
    env.exec(&model)
        .env("PATH", without_pwsh)
        .prompt("Report the shell version.")
        .run()
        .expect(0, "success");
    let requests = model.finish();
    assert_eq!(output(&result(&requests[1])), "7");
    let environment = crate::inspect::messages(&requests[0])
        .iter()
        .filter(|message| message["role"] == "system")
        .filter_map(|message| message["content"].as_str())
        .find_map(|text| text.split_once("## Environment\n"))
        .expect("environment in the system prompt")
        .1
        .split("\n#")
        .next()
        .unwrap();
    assert!(
        environment.contains("Active shell: powershell (PowerShell 7"),
        "{environment}"
    );
}

fn read_page(id: &'static str, command: &'static str, cursor: Option<usize>) -> Reply {
    Reply::from_request(move |request| {
        let mut args = json!({"task_id": command_id(request, command)});
        if let Some(cursor) = cursor {
            args["cursor"] = json!(cursor);
        }
        call(id, "task_read_output", args)
    })
}

#[test]
fn cmd_i_006_explicit_pages_replay_without_moving_the_commands_own_cursor() {
    let env = TestEnv::new();
    // Write past the page on Windows so both calls yield on truncation.
    // Both commands stay alive through all three reads.
    let main = platform_command(
        "printf '%08000dX%01999d' 0 1; until test -f go; do sleep 0.02; done",
        "[Console]::Write(('0' * 8000) + 'X' + ('0' * 1998) + '1'); while (!(Test-Path go)) { Start-Sleep -Milliseconds 20 }",
    );
    let other = platform_command(
        "printf SIDE; until test -f go; do sleep 0.02; done",
        "[Console]::Write('SIDE!'); while (!(Test-Path go)) { Start-Sleep -Milliseconds 20 }",
    );
    let requests = run(
        &env,
        [
            call("main", "bash", json!({"command": main})),
            call(
                "other",
                "bash",
                json!({"command": other, "max_output_tokens": 1}),
            ),
            // The pipe reader may still be collecting the tail. task_wait
            // observes the byte count without moving the command's cursor.
            Reply::poll_until(
                100,
                |request, attempt| {
                    if attempt > 1 {
                        let observation = &result(request)["tasks"][0];
                        assert_eq!(observation["status"], "running");
                        if observation["output_bytes_total"] == 10_000 {
                            return None;
                        }
                    }
                    Some(call(
                        &format!("bytes-{attempt}"),
                        "task_wait",
                        json!({"task_ids": [command_id(request, "main")], "wait_ms": 0, "max_output_tokens": 1}),
                    ))
                },
                read_page("explicit", "main", Some(8000)),
            ),
            read_page("again", "main", Some(8000)),
            read_page("implicit", "main", None),
            call(
                "release",
                "write_file",
                json!({"path": "go", "content": "go"}),
            ),
            Reply::from_request(|request| {
                let ids = ["main", "other"].map(|id| command_id(request, id));
                call(
                    "wait",
                    "task_wait",
                    json!({"task_ids": ids, "max_output_tokens": 2}),
                )
            }),
            read_page("after", "main", Some(8000)),
            answer("done"),
        ],
    );

    let first = command_result(&requests[1], "main");
    assert_eq!(first["state"], "running");
    assert_eq!(first["next_cursor"], 8000);
    assert_eq!(output(&first), "0".repeat(8000));
    let side = command_result(&requests[2], "other");
    assert_eq!(side["state"], "running");
    assert_eq!(output(&side), "SIDE");
    assert_ne!(task_id(&first), task_id(&side));
    let tail = format!("X{:01999}", 1);
    let [explicit, again, implicit, _release, wait, replay] = requests.last_chunk().unwrap();
    for request in [explicit, again, implicit] {
        let page = result(request);
        assert_eq!(task_id(&page), task_id(&first));
        assert_eq!(page["state"], "running");
        assert_eq!(output(&page), tail);
        assert_eq!(page["next_cursor"], 10000);
        assert_eq!(page["eof"], false);
    }
    let waited = result(wait);
    for task in [task_id(&first), task_id(&side)] {
        let ended = waited["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["task_id"] == task)
            .unwrap();
        assert_eq!(ended["status"], "completed");
    }
    let after = result(replay);
    assert_eq!(task_id(&after), task_id(&first));
    assert_eq!(after["state"], "completed");
    assert_eq!(after["eof"], true);
    assert_eq!(output(&after), tail);
}

#[test]
fn cmd_i_007_wait_any_identifies_the_exit_and_a_wait_timeout_leaves_the_other_running() {
    let env = TestEnv::new();
    let slow = platform_command("sleep 30", "Start-Sleep -Seconds 30");
    let fast = platform_command(
        "until test -f release; do sleep 0.02; done; printf go",
        "while (!(Test-Path release)) { Start-Sleep -Milliseconds 20 }; [Console]::Write('go')",
    );
    let release = env.workspace().join("release");
    let requests = run(
        &env,
        [
            call("b", "bash", json!({"command": slow, "yield_time_ms": 0})),
            call("a", "bash", json!({"command": fast, "yield_time_ms": 0})),
            Reply::from_request(move |request| {
                let ids = ["b", "a"].map(|id| command_id(request, id));
                std::fs::write(release, "go").unwrap();
                call(
                    "any",
                    "task_wait",
                    json!({"task_ids": ids, "condition": "any"}),
                )
            }),
            Reply::from_request(|request| {
                call(
                    "b-only",
                    "task_wait",
                    json!({"task_ids": [command_id(request, "b")], "wait_ms": 300}),
                )
            }),
            call("list", "task_list", json!({})),
            answer("done"),
        ],
    );

    let b = result(&requests[1]);
    let a = result(&requests[2]);
    assert_eq!(a["state"], "running");
    assert_eq!(b["state"], "running");
    let any = result(&requests[3]);
    assert_eq!(any["return_reason"], "target_reached_terminal");
    let tasks = any["tasks"].as_array().unwrap();
    let done = tasks
        .iter()
        .find(|task| task["task_id"] == task_id(&a))
        .unwrap();
    assert_eq!(done["status"], "completed");
    assert_eq!(output(done), "go");
    let running = tasks
        .iter()
        .find(|task| task["task_id"] == task_id(&b))
        .unwrap();
    assert_eq!(running["status"], "running");
    assert_waited(&requests[3], &requests[4], 300);
    let timed = result(&requests[4]);
    assert_eq!(timed["return_reason"], "wait_elapsed");
    assert_eq!(timed["tasks"][0]["task_id"], task_id(&b));
    assert_eq!(timed["tasks"][0]["status"], "running");
    let listed = result(&requests[5]);
    assert_eq!(listed_status(&listed, task_id(&b)), "running");
}

#[test]
fn cmd_i_008_unknown_and_missing_task_ids_fail_the_call_and_the_turn_continues() {
    let env = TestEnv::new();
    let missing = "task-absent";
    let requests = run(
        &env,
        [
            call("read", "task_read_output", json!({"task_id": missing})),
            call("wait", "task_wait", json!({"task_ids": [missing]})),
            call(
                "input",
                "task_send_input",
                json!({"task_id": missing, "chars": "hello"}),
            ),
            call("stop", "task_stop", json!({"task_id": missing})),
            call("empty", "task_stop", json!({})),
            answer("done"),
        ],
    );

    for request in &requests[1..=4] {
        let reason = error(request);
        assert!(
            reason.contains("unknown task")
                || (reason.contains(missing) && reason.contains("not found")),
            "{reason}"
        );
    }
    let absent = error(&requests[5]);
    assert!(
        absent.contains("missing") && absent.contains("task_id"),
        "{absent}"
    );
}

#[test]
fn cmd_i_009_a_late_wait_and_read_preserve_the_exit_before_the_deadline() {
    let env = TestEnv::new();
    let requests = run(
        &env,
        [
            call(
                "quick",
                "bash",
                json!({"command": "exit 3", "timeout_ms": 500, "yield_time_ms": 0}),
            ),
            Reply::from_request(|request| {
                let args = json!({"task_ids": [command_id(request, "quick")]});
                Stream::new()
                    .reasoning("Considering the next step.")
                    .pause(Duration::from_secs(1))
                    .tool_call("wait", "task_wait", &args.to_string())
                    .finish("tool_calls")
                    .usage(100, 10, 0)
                    .done()
                    .into()
            }),
            read_page("read", "quick", Some(0)),
            answer("done"),
        ],
    );

    assert_waited(&requests[1], &requests[2], 1000);
    let started = command_result(&requests[1], "quick");
    assert_eq!(started["effective_deadline_ms"], 500);
    let id = task_id(&started);
    let waited = &result(&requests[2])["tasks"][0];
    assert_eq!(waited["task_id"], id);
    assert_eq!(waited["exit_code"], 3);
    assert_eq!(waited["termination"], "exited");
    assert_eq!(waited["deadline_reached"], false);
    let read = failed_command(&requests[3]);
    assert_eq!(task_id(&read), id);
    assert_eq!(read["exit_code"], 3);
    assert_eq!(read["termination_reason"], "exited");
    assert_eq!(read["return_reason"], "terminal_observed");
}
