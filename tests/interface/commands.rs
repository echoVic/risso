//! What command and web tools return to the model and to exec clients.

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use orca_tools::{TEST_BRAVE_ORIGIN, TEST_DEEPSEEK_WEB_ORIGIN, TEST_EXA_ORIGIN};
use serde_json::{Value, json};

use crate::command_tools::{
    assert_page_cut, assert_waited, call, command_id, command_result, error, failed_command,
    listed_status, output, result, run, spill_dir, task_id, tool_text, truncated_page, unused_port,
};
use crate::risso::{TEST_KEY, TestEnv, platform_command};
use crate::scripted_model::{Reply, Request, ScriptedModel, Stream, answer, saved_result_tokens};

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
                "the main command to produce 10,000 bytes",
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
    let deadline_ms = if cfg!(windows) { 2_000 } else { 500 };
    let wait_ms = deadline_ms + 500;
    let requests = run(
        &env,
        [
            // The deadline starts before launch. Warm PowerShell in this run
            // so a cold start cannot use up the quick command's two seconds.
            #[cfg(windows)]
            call(
                "warmup",
                "bash",
                json!({"command": "exit 0", "yield_time_ms": 30000}),
            ),
            call(
                "quick",
                "bash",
                json!({"command": "exit 3", "timeout_ms": deadline_ms, "yield_time_ms": 0}),
            ),
            Reply::from_request(move |request| {
                let args = json!({"task_ids": [command_id(request, "quick")]});
                Stream::new()
                    .reasoning("Considering the next step.")
                    .pause(Duration::from_millis(wait_ms))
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
    #[cfg(windows)]
    let requests = {
        assert_eq!(command_result(&requests[1], "warmup")["exit_code"], 0);
        &requests[1..]
    };

    assert_waited(&requests[1], &requests[2], wait_ms);
    let started = command_result(&requests[1], "quick");
    assert_eq!(started["effective_deadline_ms"], deadline_ms);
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

/// Return the id and the text between the two model-visible marker lines.
fn external_result<'a>(request: &'a Request, source: &str) -> (&'a str, &'a str) {
    let content = request.last_tool_content().expect("external tool result");
    let (open, rest) = content.split_once('\n').expect("opening line");
    let (text, close) = rest.rsplit_once('\n').expect("closing line");
    let id = open
        .strip_prefix("<external-data id=\"")
        .and_then(|line| line.strip_suffix(&format!("\" source=\"{source}\">")))
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| panic!("expected source {source} in {open}"));
    assert_eq!(close, format!("</external-data id=\"{id}\">"));
    (id, text)
}

#[test]
fn cmd_i_010_fetched_pages_have_distinct_markers_only_in_the_model_messages() {
    let env = TestEnv::new();
    let pages = ScriptedModel::start([
        Reply::status(200).body("first page").into(),
        Reply::status(200).body("second page").into(),
        Reply::status(404).into(),
    ]);
    let url = format!("{}/page", pages.url());
    let model = ScriptedModel::start([
        call("first", "web_fetch", json!({"url": url})),
        call("second", "web_fetch", json!({"url": url})),
        call(
            "failure",
            "web_fetch",
            json!({"url": format!("{}/missing", pages.url())}),
        ),
        answer("done"),
    ]);
    let run = env.exec(&model).prompt("Read the pages.").run();
    run.expect(0, "success");
    let requests = model.finish();
    let source = format!("web_fetch {url}");
    let (first, text) = external_result(&requests[1], &source);
    assert_eq!(text, "first page");
    let (second, text) = external_result(&requests[2], &source);
    assert_eq!(text, "second page");
    assert_ne!(first, second);
    let failure = error(&requests[3]);
    assert!(
        failure.contains("404") && !failure.contains("external-data"),
        "{failure}"
    );

    let completed = run.events_of("tool.call.completed");
    assert_eq!(completed.len(), 3);
    assert_eq!(completed[0]["payload"]["output"], "first page");
    assert_eq!(completed[1]["payload"]["output"], "second page");
    assert!(
        !completed[2]["payload"]
            .to_string()
            .contains("external-data")
    );
}

#[test]
fn cmd_i_011_fetch_uses_the_smaller_of_100000_bytes_and_the_output_limit() {
    let head = format!("首{}", "开".repeat(16_665));
    let tail = format!("{}末", "尾".repeat(16_665));
    let exact = format!("{head}🦀{tail}");
    let over = format!("{head}é中{tail}");
    assert_eq!((exact.len(), over.len()), (100_000, 100_001));
    let page = |text: &str| {
        Reply::status(200)
            .header("Content-Type", "text/plain")
            .body(text)
            .into()
    };
    let pages = ScriptedModel::start([page(&exact), page(&over), page(&over)]);
    let fetch = |id: &str| {
        call(
            id,
            "web_fetch",
            json!({"url": format!("{}/{id}", pages.url())}),
        )
    };

    let env = TestEnv::new();
    env.write_user_config("[tools]\noutput_truncation = { mode = \"bytes\", limit = 200000 }\n");
    let model = ScriptedModel::start([fetch("exact"), fetch("over"), answer("read")]);
    let run = env
        .exec(&model)
        .arg("--no-history")
        .prompt("Fetch both pages.")
        .run();
    run.expect(0, "success");
    let requests = model.finish();
    let completed = run.events_of("tool.call.completed");
    assert_eq!(completed[0]["payload"]["truncated"], false);
    assert!(
        tool_text(&requests[1]) == exact,
        "changed the 100,000-byte page"
    );
    assert_eq!(completed[1]["payload"]["truncated"], true);
    assert_page_cut(&requests[2], &over, 100_000);

    let defaults = TestEnv::new();
    let model = ScriptedModel::start([fetch("over"), answer("read")]);
    let run = defaults
        .exec(&model)
        .arg("--no-history")
        .prompt("Fetch the longer page.")
        .run();
    run.expect(0, "success");
    assert_eq!(
        run.events_of("tool.call.completed")[0]["payload"]["truncated"],
        true
    );
    assert_page_cut(&model.finish()[1], &over, 8 * 1024);
}

fn run_with_deepseek(
    env: &TestEnv,
    deepseek: &ScriptedModel,
    replies: impl IntoIterator<Item = Reply>,
) -> Vec<Request> {
    let model = ScriptedModel::start(replies);
    let run = env
        .exec(&model)
        .env(TEST_DEEPSEEK_WEB_ORIGIN, deepseek.url())
        .prompt("Look this up.")
        .run();
    let requests = model.finish();
    // A failed run can include the service's error body in its transcript.
    assert!(
        requests
            .iter()
            .filter_map(Request::last_tool_content)
            .all(|text| !text.contains(TEST_KEY)),
        "DeepSeek exposed the request key in a tool result"
    );
    assert!(
        !run.stdout.contains(TEST_KEY) && !run.stderr.contains(TEST_KEY),
        "DeepSeek exposed the request key in exec output"
    );
    run.expect(0, "success");
    requests
}

fn assert_deepseek_post(request: &Request, path: &str) {
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, path);
    assert!(
        request.header("Authorization") == Some(&format!("Bearer {TEST_KEY}")),
        "missing or incorrect bearer key on {path}"
    );
}

fn json_reply(value: Value) -> Reply {
    Reply::status(200).body(value.to_string()).into()
}

#[test]
fn cmd_i_012_fetch_retries_only_eligible_pages_and_reports_both_failures() {
    let env = TestEnv::new();
    let other = ScriptedModel::start([]);
    let shell = "<html><head><title>App</title></head>\
        <body><div></div><script>load()</script></body></html>";
    let pages = ScriptedModel::start([
        Reply::status(200).body(shell).into(),
        Reply::status(404).into(),
        Reply::Redirect {
            status: 302,
            location: format!("{}/blocked", other.url()),
        },
        Reply::status(403).into(),
        Reply::status(403).into(),
        Reply::status(403).into(),
    ]);
    let deepseek = ScriptedModel::start([
        json_reply(json!({"content": "connection recovered"})),
        json_reply(json!({"content": "rendered app"})),
        Reply::status(401).into(),
        Reply::status(402).into(),
        Reply::status(429).into(),
        Reply::from_request(|request| {
            let key = request
                .header("Authorization")
                .and_then(|value| value.strip_prefix("Bearer "))
                .expect("DeepSeek bearer key");
            let body = json!({"error": {"message": format!("upstream offline for key {key}")}});
            Reply::status(502).body(body.to_string()).into()
        }),
    ]);
    let port = unused_port();
    let refused = format!("http://127.0.0.1:{port}/refused");
    let upstream = format!("http://127.0.0.1:{port}/upstream");
    // With the fake enabled loopback counts as public. The unspecified
    // address stays local and still exercises the nonpublic-IP check.
    let private = format!("https://0.0.0.0:{port}/private");
    let url = |path: &str| format!("{}/{path}", pages.url());
    let fetch = |id: &str, url: &str| call(id, "web_fetch", json!({"url": url}));
    let requests = run_with_deepseek(
        &env,
        &deepseek,
        [
            fetch("refused", &refused),
            fetch("app", &url("app")),
            fetch("missing", &url("missing")),
            fetch("cross", &url("cross")),
            fetch("private", &private),
            fetch("key", &url("key")),
            fetch("balance", &url("balance")),
            fetch("rate", &url("rate")),
            fetch("upstream", &upstream),
            answer("done"),
        ],
    );
    for (request, reason, body) in [
        (
            &requests[1],
            "the connection failed",
            "connection recovered",
        ),
        (&requests[2], "no readable text", "rendered app"),
    ] {
        let result = tool_text(request);
        let (note, text) = result.split_once("\n\n").expect("retry note and page");
        assert!(
            !note.contains('\n') && note.contains(reason) && note.contains("DeepSeek Fetch"),
            "{note}"
        );
        assert_eq!(text, body);
    }
    for (request, reason) in requests[3..=5].iter().zip([
        "HTTP 404",
        "cross-origin redirect blocked",
        "fetch failed for",
    ]) {
        let failure = error(request);
        assert!(
            failure.contains(reason) && !failure.contains("DeepSeek"),
            "{failure}"
        );
    }
    assert!(error(&requests[5]).contains(&private));
    assert!(other.finish().is_empty());
    for (request, direct, status, reason) in [
        (&requests[6], "HTTP 403", 401, "rejected the API key"),
        (&requests[7], "HTTP 403", 402, "balance is too low"),
        (&requests[8], "HTTP 403", 429, "rate limit reached"),
        (
            &requests[9],
            "the connection failed",
            502,
            "upstream offline for key <redacted>",
        ),
    ] {
        let failure = error(request);
        assert!(
            failure.contains(direct)
                && failure.contains("DeepSeek Fetch also failed")
                && failure.contains(&format!("HTTP {status}"))
                && failure.contains(reason),
            "expected both failure reasons and DeepSeek's message for HTTP {status}: {failure}"
        );
    }
    let retries = deepseek.finish();
    let expected = [
        refused,
        url("app"),
        url("key"),
        url("balance"),
        url("rate"),
        upstream,
    ];
    assert_eq!(retries.len(), expected.len());
    for (request, url) in retries.iter().zip(expected) {
        assert_deepseek_post(request, "/v1/tools/fetch");
        assert_eq!(request.json()["url"], url);
    }
}

#[test]
fn cmd_i_013_search_chooses_brave_deepseek_or_exa_and_only_falls_back_on_failure() {
    fn results(request: &Request) -> &str {
        external_result(request, "web_search").1
    }

    let search = |id: &str| call(id, "web_search", json!({"query": id}));
    let env = TestEnv::new();
    let deepseek = ScriptedModel::start([]);
    let brave = ScriptedModel::start([json_reply(json!({"web": {"results": [{
        "title": "Brave hit", "description": "Brave summary", "url": "http://127.0.0.1/brave"
    }]}}))]);
    let model = ScriptedModel::start([search("priority"), answer("done")]);
    env.exec(&model)
        .env(TEST_BRAVE_ORIGIN, brave.url())
        .env("BRAVE_SEARCH_API_KEY", "test-brave-key")
        .env(TEST_DEEPSEEK_WEB_ORIGIN, deepseek.url())
        .prompt("Search.")
        .run()
        .expect(0, "success");
    assert_eq!(
        results(&model.finish()[1]),
        "1. Brave hit\nBrave summary\nhttp://127.0.0.1/brave"
    );
    assert!(deepseek.finish().is_empty());
    assert!(env.search_refuser.finish().is_empty());

    let exa_reply = || {
        json_reply(json!({"result": {"content": [{
            "type": "text", "text": "Title: Exa hit\nURL: http://127.0.0.1/exa\nText: Exa summary"
        }]}}))
    };
    let exa_text = "1. Exa hit\nExa summary\nhttp://127.0.0.1/exa";
    for disabled in [false, true] {
        let env = TestEnv::new();
        let deepseek = ScriptedModel::start([]);
        let exa = ScriptedModel::start([exa_reply()]);
        let model = ScriptedModel::start([search("direct"), answer("done")]);
        // The local model's base URL alone gives no DeepSeek web access.
        let mut exec = env.exec(&model).env(TEST_EXA_ORIGIN, exa.url());
        if disabled {
            env.write_user_config("[tools]\ndeepseek_web = false\n");
            exec = exec.env(TEST_DEEPSEEK_WEB_ORIGIN, deepseek.url());
        }
        exec.prompt("Search.").run().expect(0, "success");
        assert_eq!(results(&model.finish()[1]), exa_text);
        assert!(deepseek.finish().is_empty());
        assert!(env.search_refuser.finish().is_empty());
    }

    let env = TestEnv::new();
    let deepseek = ScriptedModel::start([
        json_reply(json!({"results": [
            {"title": "DeepSeek hit", "date": "2026-04-03T00:00:00Z", "summary": "First", "url": "http://127.0.0.1/a"},
            {"title": "More", "date": "2026-04-04", "summary": "Second", "url": "http://127.0.0.1/b"}
        ]})),
        Reply::status(429).into(),
        Reply::status(402).into(),
        json_reply(json!({"results": []})),
    ]);
    let exa = ScriptedModel::start([exa_reply(), Reply::status(503).into()]);
    let model = ScriptedModel::start([
        search("official"),
        search("fallback"),
        search("both"),
        search("empty"),
        answer("done"),
    ]);
    env.exec(&model)
        .env(TEST_DEEPSEEK_WEB_ORIGIN, deepseek.url())
        .env(TEST_EXA_ORIGIN, exa.url())
        .prompt("Search.")
        .run()
        .expect(0, "success");
    let requests = model.finish();
    assert_eq!(
        results(&requests[1]),
        "1. DeepSeek hit (2026-04-03)\nFirst\nhttp://127.0.0.1/a\n\n2. More (2026-04-04)\nSecond\nhttp://127.0.0.1/b"
    );
    let fallback = results(&requests[2]);
    let (note, text) = fallback.split_once("\n\n").expect("search fallback note");
    assert!(
        note.starts_with("[DeepSeek search failed") && note.contains("429") && note.contains("Exa"),
        "{note}"
    );
    assert_eq!(text, exa_text);
    let failure = error(&requests[3]);
    assert!(
        failure.contains("DeepSeek search failed")
            && failure.contains("402")
            && failure.contains("Exa search failed with 503"),
        "{failure}"
    );
    assert_eq!(results(&requests[4]), "(no web search results)");
    let queries = exa.finish();
    assert_eq!(queries.len(), 2);
    assert_eq!(
        queries[0].json()["params"]["arguments"]["query"],
        "fallback"
    );
    assert_eq!(queries[1].json()["params"]["arguments"]["query"], "both");
}

#[test]
fn cmd_i_014_search_limits_queries_dates_counts_and_single_line_summaries() {
    use chrono::{Days, Local};

    let env = TestEnv::new();
    let exact = "文".repeat(800);
    let half = "甲".repeat(400);
    let rest = "乙".repeat(400);
    let deepseek = ScriptedModel::start([
        json_reply(json!({"results": [
            {"title": "First\nhit", "url": "http://127.0.0.1/a", "summary": exact},
            {"title": "Second\nhit", "url": "http://127.0.0.1/b", "summary": format!("{half}\n{rest}")}
        ]})),
        json_reply(json!({"results": []})),
        json_reply(json!({"results": []})),
        json_reply(json!({"results": []})),
    ]);
    let query = format!("起{}止", "搜".repeat(198));
    let search = |id: &str, count: usize, days: Value| {
        call(
            id,
            "web_search",
            json!({"query": query, "count": count, "fresh_days": days}),
        )
    };
    // Use local calendar days, including either date if midnight falls during exec.
    let week_ago = || Local::now().date_naive() - Days::new(7);
    let before = week_ago();
    let requests = run_with_deepseek(
        &env,
        &deepseek,
        [
            search("integer", 10, json!(7)),
            search("float", 11, json!(7.0)),
            search("string", 10, json!("7")),
            call(
                "inferred",
                "web_search",
                json!({"query": "最新消息", "count": 10}),
            ),
            answer("done"),
        ],
    );
    let after = week_ago();
    let searches = deepseek.finish();
    assert_eq!(searches.len(), 4);
    for request in &searches {
        assert_deepseek_post(request, "/v1/tools/search");
        assert_eq!(request.json()["count"], 10);
    }
    for request in &searches[..3] {
        let sent = request.json()["query"].as_str().expect("search query");
        let (head, date) = sent.rsplit_once(" after:").expect("explicit date filter");
        assert!(
            date == before.to_string() || date == after.to_string(),
            "{sent}"
        );
        assert!(query.starts_with(head) && !head.is_empty(), "{sent}");
        assert!(sent.chars().count() <= 128, "{sent}");
    }
    assert_eq!(searches[3].json()["query"], "最新消息");
    assert!(env.search_refuser.finish().is_empty());
    assert_eq!(
        tool_text(&requests[1]),
        format!(
            "1. First hit\n{exact}\nhttp://127.0.0.1/a\n\n2. Second hit\n{half} {}…\nhttp://127.0.0.1/b",
            "乙".repeat(399)
        )
    );
}

/// The fixtures contain only ASCII or zero bytes. Borrow the file directly
/// from the recorded form, including for the full 100 MiB upload.
fn ocr_file(request: &Request) -> &str {
    assert_deepseek_post(request, "/v1/tools/ocr");
    let boundary = request
        .header("Content-Type")
        .and_then(|value| value.strip_prefix("multipart/form-data; boundary="))
        .expect("multipart boundary");
    let bytes = request.multipart.as_ref().expect("multipart upload");
    let body = std::str::from_utf8(bytes).expect("ASCII fixture");
    let parts = body
        .strip_prefix(&format!("--{boundary}\r\n"))
        .and_then(|form| form.strip_suffix(&format!("\r\n--{boundary}--\r\n")))
        .expect("complete multipart body");
    let mut file = None;
    let mut purpose = None;
    for part in parts.split(&format!("\r\n--{boundary}\r\n")) {
        let (headers, content) = part.split_once("\r\n\r\n").expect("part headers");
        if headers.contains("; name=\"purpose\"") {
            assert!(purpose.replace(content).is_none(), "duplicate purpose");
        } else {
            assert!(
                headers.contains("; name=\"file\""),
                "unexpected field: {headers}"
            );
            assert!(file.replace(content).is_none(), "duplicate file");
        }
    }
    assert_eq!(purpose, Some("text_recognition"));
    file.expect("file field")
}

#[test]
fn cmd_i_015_ocr_uploads_two_fields_and_preserves_page_numbers_line_ranges_and_errors() {
    let env = TestEnv::new();
    // read_document uploads these bytes as-is. The fake OCR reply determines the pages.
    let pdf = "%PDF-1.4 report";
    env.write("report.pdf", pdf);
    env.write("broken.pdf", "%PDF-1.4 incomplete");
    let result = json!({"page_count": 3, "pages": [
        {"index": 2, "text": "Gamma"}, {"index": 0, "text": "Alpha"}
    ]});
    let deepseek = ScriptedModel::start([
        Reply::status(200).body(format!("\n\n\n{result}")).into(),
        json_reply(json!({"error": {"message": "damaged page tree"}})),
    ]);
    let requests = run_with_deepseek(
        &env,
        &deepseek,
        [
            call("all", "read_document", json!({"path": "report.pdf"})),
            call(
                "range",
                "read_document",
                json!({"path": "report.pdf", "offset": 3, "limit": 2}),
            ),
            call("error", "read_document", json!({"path": "broken.pdf"})),
            answer("done"),
        ],
    );
    let whole = requests[1]
        .last_tool_content()
        .expect("recognized document");
    let (note, pages) = whole.split_once('\n').expect("recognition header");
    assert!(
        note.contains("2 of 3") && note.contains("no text for the rest"),
        "{note}"
    );
    assert_eq!(pages, "\n--- Page 1 ---\nAlpha\n\n--- Page 3 ---\nGamma\n");
    assert_eq!(
        requests[2].last_tool_content(),
        Some("3: --- Page 1 ---\n4: Alpha")
    );
    let failure = error(&requests[3]);
    assert!(failure.contains("damaged page tree"), "{failure}");
    let uploads = deepseek.finish();
    assert_eq!(uploads.len(), 2);
    assert_eq!(ocr_file(&uploads[0]), pdf);
    assert_eq!(ocr_file(&uploads[1]), "%PDF-1.4 incomplete");
}

#[test]
fn cmd_i_016_ocr_caches_successes_retries_failures_and_enforces_the_upload_limit_and_switch() {
    const ORIGINAL: &str = "%PDF-1.4 original";
    const CHANGED: &str = "%PDF-1.4 revised content";
    const RETRY: &str = "%PDF-1.4 retry";
    const LIMIT: u64 = 100 * 1024 * 1024;

    let env = TestEnv::new();
    env.write("original.pdf", ORIGINAL);
    env.write("copy.pdf", CHANGED);
    env.write("retry.pdf", RETRY);
    let path = env.workspace().join("original.pdf");
    let recognized =
        |text: &str| json_reply(json!({"page_count": 1, "pages": [{"index": 0, "text": text}]}));
    let deepseek = ScriptedModel::start([
        recognized("first version"),
        recognized("edited version"),
        json_reply(json!({"error": "recognition interrupted"})),
        recognized("successful retry"),
        recognized("accepted at limit"),
    ]);
    let read = |id: &str, path: &str| call(id, "read_document", json!({"path": path}));
    let requests = run_with_deepseek(
        &env,
        &deepseek,
        [
            read("first", "original.pdf"),
            read("same", "original.pdf"),
            Reply::from_request(move |_| {
                // Change the length too, even on filesystems with coarse mtimes.
                std::fs::write(path, CHANGED).unwrap();
                read("changed", "original.pdf")
            }),
            read("failed", "retry.pdf"),
            read("retry", "retry.pdf"),
            read("copy", "copy.pdf"),
            answer("done"),
        ],
    );
    let check_text = |request: &Request, text: &str| {
        let result = request.last_tool_content().expect("recognized document");
        assert!(
            result.ends_with(&format!("--- Page 1 ---\n{text}\n")),
            "{result}"
        );
    };
    check_text(&requests[1], "first version");
    check_text(&requests[2], "first version");
    check_text(&requests[3], "edited version");
    assert!(error(&requests[4]).contains("recognition interrupted"));
    check_text(&requests[5], "successful retry");
    check_text(&requests[6], "edited version");
    let uploads = deepseek.requests();
    let contents: Vec<_> = uploads.iter().map(ocr_file).collect();
    assert_eq!(contents, [ORIGINAL, CHANGED, RETRY, RETRY]);

    for (name, size) in [("exact.pdf", LIMIT), ("over.pdf", LIMIT + 1)] {
        let file = std::fs::File::create(env.workspace().join(name)).unwrap();
        file.set_len(size).unwrap();
    }
    let next = run_with_deepseek(
        &env,
        &deepseek,
        [
            read("next", "original.pdf"),
            read("exact", "exact.pdf"),
            read("over", "over.pdf"),
            answer("done"),
        ],
    );
    check_text(&next[1], "edited version");
    check_text(&next[2], "accepted at limit");
    let over = error(&next[3]);
    assert!(
        over.contains("100 MiB") && over.contains("104857601"),
        "{over}"
    );
    let uploads = deepseek.finish();
    assert_eq!(uploads.len(), 5);
    assert_eq!(ocr_file(&uploads[4]).len() as u64, LIMIT);

    env.write_user_config("[tools]\ndeepseek_web = false\n");
    let disabled = ScriptedModel::start([]);
    let requests = run_with_deepseek(
        &env,
        &disabled,
        [read("disabled", "original.pdf"), answer("done")],
    );
    let failure = error(&requests[1]);
    assert!(
        failure.contains("OCR") && failure.contains("deepseek_web on"),
        "{failure}"
    );
    assert!(disabled.finish().is_empty());
}

#[test]
fn cmd_i_017_fetch_saves_only_above_12500_tokens() {
    // Both plain pages exceed the byte shortcut. The rendered text reaches
    // the token counter unchanged, before the external-data markers are added.
    let exact = format!("start{}{} end", " a".repeat(6249), " b".repeat(6249));
    let over = format!("{exact}!");
    assert_eq!(saved_result_tokens(&exact), 12_500);
    assert_eq!(saved_result_tokens(&over), 12_501);
    for (body, should_save) in [(exact, false), (over, true)] {
        let env = TestEnv::new();
        let page = ScriptedModel::start([Reply::status(200)
            .header("Content-Type", "text/plain")
            .body(body.as_str())
            .into()]);
        let model = ScriptedModel::start([
            call(
                "fetch",
                "web_fetch",
                json!({"url": format!("{}/page", page.url())}),
            ),
            answer("done"),
        ]);
        let run = env
            .exec(&model)
            .arg("--save-history")
            .prompt("Read the page.")
            .run();
        run.expect(0, "success");
        let requests = model.finish();
        let dir = spill_dir(&env, &run);
        if should_save {
            let path = Path::new(
                requests[1]
                    .saved_result_path()
                    .expect("12,501 tokens saved"),
            );
            assert_eq!(path.parent(), Some(dir.as_path()));
            assert!(
                fs::read(path).unwrap() == body.as_bytes(),
                "wrong saved page"
            );
        } else {
            assert!(requests[1].saved_result_path().is_none());
            assert_page_cut(&requests[1], &body, 8 * 1024);
            assert!(!dir.try_exists().unwrap() || fs::read_dir(&dir).unwrap().next().is_none());
        }
    }
}
