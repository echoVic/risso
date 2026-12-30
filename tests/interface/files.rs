//! Block 2, file tools: `docs/testing/cases/02-files.md`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::command_tools::{call, command_id, error, result, run, task_id};
use crate::inspect::messages;
use crate::risso::{ExecRun, TestEnv, platform_command};
use crate::scripted_model::{Reply, Request, ScriptedModel, answer, calls};

fn tools(request: &Request) -> &[Value] {
    request.json()["tools"]
        .as_array()
        .expect("tool definitions")
}

fn tool_name(tool: &Value) -> &str {
    tool["function"]["name"].as_str().unwrap_or("<missing>")
}

// Descend only into the first unequal field, including nested schemas and enums.
fn changed_field(expected: &Value, actual: &Value) -> String {
    match (expected, actual) {
        (Value::Object(left), Value::Object(right)) => {
            for key in left.keys().chain(right.keys()) {
                match (left.get(key), right.get(key)) {
                    (Some(a), Some(b)) if a == b => continue,
                    (Some(a), Some(b)) => return format!(".{key}{}", changed_field(a, b)),
                    _ => return format!(".{key}"),
                }
            }
            unreachable!("objects differ")
        }
        (Value::Array(left), Value::Array(right)) => {
            for (index, (a, b)) in left.iter().zip(right).enumerate() {
                if a != b {
                    return format!("[{index}]{}", changed_field(a, b));
                }
            }
            ".length".to_owned()
        }
        _ => String::new(),
    }
}

fn check_tool_snapshots(default: &[Value], patch: &Value) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/interface/snapshots");
    let snapshots = [
        ("default-exec-tools.json", default),
        ("apply-patch-tool.json", std::slice::from_ref(patch)),
    ];
    let pretty = |tools: &[Value]| format!("{}\n", serde_json::to_string_pretty(tools).unwrap());
    if std::env::var_os("RISSO_UPDATE_TOOL_SNAPSHOT").as_deref() == Some("1".as_ref()) {
        fs::create_dir_all(&dir).unwrap();
        for (name, actual) in snapshots {
            fs::write(dir.join(name), pretty(actual)).unwrap();
        }
        panic!(
            "Tool snapshots in {} were rewritten and must be reviewed",
            dir.display()
        );
    }
    for (name, actual) in snapshots {
        let expected: Vec<Value> =
            serde_json::from_slice(&fs::read(dir.join(name)).unwrap()).unwrap();
        if actual == expected {
            continue;
        }
        // TestEnv removes its workspace on panic. Keep only this diagnostic.
        let file = tempfile::tempdir()
            .unwrap()
            .keep()
            .join("actual-tools.json");
        fs::write(&file, pretty(actual)).unwrap();
        let index = actual
            .iter()
            .zip(&expected)
            .take_while(|(a, b)| a == b)
            .count();
        let before = expected.get(index);
        let after = actual.get(index);
        let expected_name = before.map(tool_name).unwrap_or("<missing>");
        let actual_name = after.map(tool_name).unwrap_or("<missing>");
        let difference = match (before, after) {
            (Some(a), Some(b)) if expected_name == actual_name => {
                format!("{expected_name}{}", changed_field(a, b))
            }
            _ => format!("function.name expected {expected_name}, got {actual_name}"),
        };
        panic!(
            "{name}: tools[{index}] {difference} differs; actual tools: {}\n\
             After reviewing the tool change, rerun with RISSO_UPDATE_TOOL_SNAPSHOT=1 to regenerate the snapshots.",
            file.display()
        );
    }
}

fn workspace_contents(folder: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut contents = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            contents.extend(workspace_contents(&path));
            contents.insert(path, None);
        } else {
            contents.insert(path.clone(), Some(fs::read(path).unwrap()));
        }
    }
    contents
}

// RISSO_UPDATE_TOOL_SNAPSHOT=1 rewrites both snapshots and then fails the test.
// A green run always compared the reviewed files.
#[test]
fn file_i_001_default_exec_tools_match_the_snapshot_and_apply_patch_is_opt_in() {
    let env = TestEnv::new();
    env.git_repo(None, None);
    // The harness's full-auto mode keeps bash available even on hosts without
    // sandbox support. The empty account supplies no custom agent definitions.
    let before = workspace_contents(&env.workspace());
    let patch = "*** Begin Patch\n*** Update File: README.md\n@@\n-# Test workspace\n+changed\n*** Add File: new.txt\n+new\n*** End Patch";
    let requests = run(
        &env,
        [
            call("patch", "apply_patch", json!({"input": patch})),
            answer("done"),
        ],
    );
    let default = tools(&requests[0]);
    assert!(default.iter().any(|tool| tool_name(tool) == "git_status"));
    for hidden in ["list_files", "apply_patch", "run_script"] {
        assert!(
            !default.iter().any(|tool| tool_name(tool) == hidden),
            "advertised {hidden}"
        );
    }
    let failure = error(&requests[1]);
    assert!(failure.contains("unknown tool: apply_patch"), "{failure}");
    assert_eq!(workspace_contents(&env.workspace()), before);

    env.write_user_config("[tools]\napply_patch = true\n");
    let enabled = run(&env, [answer("done")]);
    let mut definitions = tools(&enabled[0]).to_vec();
    assert_eq!(definitions.len(), default.len() + 1);
    let patch_index = definitions
        .iter()
        .position(|tool| tool_name(tool) == "apply_patch")
        .expect("apply_patch enabled");
    let patch_tool = definitions.remove(patch_index);
    check_tool_snapshots(default, &patch_tool);
    for (original, enabled) in default.iter().zip(&definitions) {
        assert_eq!(
            original.to_string(),
            enabled.to_string(),
            "{} changed",
            tool_name(original)
        );
    }
}

#[test]
fn file_i_002_git_status_and_the_system_prompt_follow_the_workspace() {
    let env = TestEnv::new();
    for in_repo in [false, true] {
        if in_repo {
            env.git_repo(None, None);
        }
        let requests = run(&env, [answer("done")]);
        let first = &requests[0];
        assert_eq!(
            tools(first)
                .iter()
                .any(|tool| tool_name(tool) == "git_status"),
            in_repo
        );
        let prompt: Vec<_> = messages(first)
            .iter()
            .filter(|message| message["role"] == "system")
            .map(|message| message["content"].as_str().expect("system prompt"))
            .collect();
        assert!(!prompt.is_empty());
        let says_no = prompt
            .iter()
            .flat_map(|text| text.lines())
            .any(|line| line == "- Git repository: no");
        assert_eq!(says_no, !in_repo, "Git repository: no, in_repo={in_repo}");
    }
}

#[test]
fn file_i_003_arguments_are_validated_before_execution_and_the_model_can_correct_them() {
    let env = TestEnv::new();
    env.write("note.txt", "first\nsecond\n");
    let model = ScriptedModel::start([
        call(
            "missing",
            "edit",
            json!({"path":"note.txt", "new_text":"changed"}),
        ),
        call(
            "string",
            "read_file",
            json!({"path":"note.txt", "offset":"1"}),
        ),
        call(
            "unit",
            "read_file",
            json!({"path":"note.txt", "unit":"lines"}),
        ),
        call(
            "extra",
            "grep",
            json!({"pattern":"second", "unknown_flag":true}),
        ),
        call("empty", "glob", json!({})),
        call("pattern", "glob", json!({"pattern":"["})),
        call(
            "glob-options",
            "glob",
            json!({"pattern":"*.txt", "query":null, "path":null, "head_limit":null, "offset":null}),
        ),
        call("glob-mode", "glob", json!({"pattern":"*.txt", "mode":null})),
        call("plain-glob", "glob", json!({"pattern":"*.txt"})),
        call(
            "read-offset",
            "read_file",
            json!({"path":"note.txt", "offset":null}),
        ),
        call(
            "read-limit",
            "read_file",
            json!({"path":"note.txt", "limit":null}),
        ),
        call(
            "read-unit",
            "read_file",
            json!({"path":"note.txt", "unit":null}),
        ),
        call("plain-read", "read_file", json!({"path":"note.txt"})),
        call("search", "grep", json!({"pattern":"second"})),
        call(
            "corrected",
            "edit",
            json!({"path":"note.txt", "old_text":"first", "new_text":"changed"}),
        ),
        answer("done"),
    ]);
    let result = env.exec(&model).prompt("Find and edit the note.").run();
    let requests = model.finish();
    result.expect(0, "success");
    let completions = result.events_of("tool.call.completed");
    for (index, parameter) in ["old_text", "offset", "unit", "unknown_flag", "pattern"]
        .iter()
        .enumerate()
    {
        let payload = &completions[index]["payload"];
        assert_eq!(payload["status"], "failed", "{payload}");
        assert_eq!(payload.get("output"), Some(&Value::Null), "{payload}");
        let failure = payload["error"].as_str().expect("schema error");
        assert!(
            failure.starts_with("tool arguments failed schema validation:")
                && failure.contains(parameter),
            "{parameter}: {failure}"
        );
        assert_eq!(error(&requests[index + 1]).trim_start(), failure);
    }
    let bad_pattern = error(&requests[6]);
    assert!(
        bad_pattern.contains("invalid glob pattern"),
        "{bad_pattern}"
    );

    // Exercise each nullable read parameter separately so the first invalid
    // field cannot hide the outcome of another. Include the omitted controls.
    let outputs: Vec<_> = requests[7..=13]
        .iter()
        .map(|r| r.last_tool_content().expect("tool output"))
        .collect();
    let note = "first\nsecond\n";
    assert_eq!(
        outputs,
        ["note.txt", "note.txt", "note.txt", note, note, note, note],
        "glob options, mode, omitted; read_file offset, limit, unit, omitted"
    );
    assert_eq!(requests[14].last_tool_content(), Some("note.txt:2:second"));
    assert_eq!(env.read("note.txt"), "changed\nsecond\n");
}

#[test]
fn file_i_004_malformed_patches_identify_the_bad_delimiters_or_operation_and_line() {
    let env = TestEnv::new();
    env.write_user_config("[tools]\napply_patch = true\n");
    let original = "context\r\nlast\r\n";
    env.write("README.md", original);

    // Missing delimiters and empty patches have no operation to identify.
    // Inside a patch, expect the operation number and the offending header.
    let markers = "expected *** Begin Patch and *** End Patch";
    for (input, reason) in [
        ("*** Add File: new.txt\n+new", markers),
        ("*** Add File: new.txt\n+new\n*** End Patch", markers),
        ("*** Begin Patch\n*** Add File: new.txt\n+new", markers),
        ("", "patch is empty"),
        (
            "*** Begin Patch\n*** End Patch",
            "patch has no file operations",
        ),
        (
            "*** Begin Patch\n*** Rename File: README.md\n*** End Patch",
            "operation 1 (*** Rename File: README.md): expected an Add File, Delete File or Update File header",
        ),
        (
            "*** Begin Patch\n*** Add File: first.txt\n+one\n\
             *** Update File: README.md\n@@\n context\n*** End Patch",
            "operation 2 (*** Update File: README.md): hunk has no additions or removals",
        ),
        (
            "*** Begin Patch\n*** Add File: first.txt\n+one\n*** Add File: second.txt\n+two\n\
             *** Update File: README.md\n*** End Patch",
            "operation 3 (*** Update File: README.md): expected at least one @@ hunk",
        ),
    ] {
        let requests = run(
            &env,
            [
                call("patch", "apply_patch", json!({"input": input})),
                answer("done"),
            ],
        );
        let failure = error(&requests[1]);
        assert!(
            failure.contains(reason),
            "{input:?}: expected {reason:?} in {failure}"
        );
        assert_eq!(
            fs::read_dir(env.workspace()).unwrap().count(),
            1,
            "{input:?}"
        );
        assert_eq!(env.read("README.md"), original, "{input:?}");
    }
}

// These runs issue one call at a time, including the budget-limited pair
// of commands. Check that each request has exactly one matching completion.
fn paired_completions<'a>(run: &'a ExecRun, expected: &[(&str, &str, &str)]) -> Vec<&'a Value> {
    let events: Vec<_> = run
        .events
        .iter()
        .filter(|event| {
            matches!(
                event["type"].as_str(),
                Some("tool.call.requested" | "tool.call.completed")
            )
        })
        .collect();
    assert_eq!(events.len(), 2 * expected.len(), "{events:#?}");
    let mut completions = Vec::new();
    for (pair, &(id, name, status)) in events.chunks_exact(2).zip(expected) {
        assert_eq!(pair[0]["type"], "tool.call.requested", "{id}");
        assert_eq!(pair[1]["type"], "tool.call.completed", "{id}");
        let requested = &pair[0]["payload"];
        let completed = &pair[1]["payload"];
        assert_eq!(requested["id"], id);
        assert_eq!(completed["id"], requested["id"], "{id}");
        assert_eq!(requested["name"], name, "{id}");
        assert_eq!(completed["name"], name, "{id}");
        assert_eq!(completed["status"], status, "{id}: {completed}");
        completions.push(completed);
    }
    completions
}

#[test]
fn file_i_005_jsonl_and_text_report_each_read_and_the_empty_search() {
    let env = TestEnv::new();
    let script = || {
        ScriptedModel::start([
            call("read", "read_file", json!({"path":"README.md"})),
            call("missing", "read_file", json!({"path":"missing.txt"})),
            call("search", "grep", json!({"pattern":"absent"})),
            answer("done"),
        ])
    };
    let model = script();
    let jsonl = env.exec(&model).prompt("Read and search.").run();
    model.finish();
    jsonl.expect(0, "success");
    let completed = paired_completions(
        &jsonl,
        &[
            ("read", "read_file", "completed"),
            ("missing", "read_file", "failed"),
            ("search", "grep", "completed"),
        ],
    );
    for (payload, output) in completed.iter().zip([
        json!("# Test workspace\n"),
        Value::Null,
        json!("(no matches)"),
    ]) {
        assert_eq!(payload.get("output"), Some(&output), "{payload}");
        assert_eq!(payload["truncated"], false, "{payload}");
    }

    let model = script();
    let text = env
        .exec(&model)
        .text_output()
        .prompt("Read and search.")
        .run();
    model.finish();
    assert_eq!(text.code, Some(0), "{}", text.stderr);
    let lines: Vec<_> = text
        .stdout
        .lines()
        .filter(|line| line.starts_with("tool requested:") || line.starts_with("tool completed:"))
        .collect();
    assert_eq!(
        lines,
        [
            "tool requested: read_file",
            "tool completed: read_file (completed)",
            "tool requested: read_file",
            "tool completed: read_file (failed)",
            "tool requested: grep",
            "tool completed: grep (completed)",
        ],
        "{}",
        text.stdout
    );
}

#[test]
fn file_i_006_completions_match_call_ids_and_report_errors_exit_codes_diffs_and_cancellation() {
    let env = TestEnv::new();
    env.write_user_config("[tools]\napply_patch = true\n");
    env.write("large.txt", &"x".repeat(8 * 1024 * 1024));
    let patch = "*** Begin Patch\n*** Update File: note.txt\n@@\n-after\n+patched\n*** End Patch";
    // Allow for a cold PowerShell start before checking the exit code.
    let command =
        |unix, windows| json!({"command": platform_command(unix, windows), "yield_time_ms": 30000});
    let success = command("exit 0", "exit 0");
    let failure = command("exit 3", "exit 3");
    let model = ScriptedModel::start([
        call("read", "read_file", json!({"path":"README.md"})),
        call("missing", "read_file", json!({"path":"missing.txt"})),
        call(
            "new",
            "write_file",
            json!({"path":"note.txt", "content":"before\n"}),
        ),
        call(
            "change",
            "edit",
            json!({"path":"note.txt", "old_text":"before", "new_text":"after"}),
        ),
        call("patch", "apply_patch", json!({"input": patch})),
        call(
            "overwrite",
            "write_file",
            json!({"path":"note.txt", "content":"replaced\n"}),
        ),
        call(
            "large",
            "write_file",
            json!({"path":"large.txt", "content":"small\n"}),
        ),
        call("zero", "bash", success.clone()),
        call("three", "bash", failure),
        answer("done"),
    ]);
    let jsonl = env
        .exec(&model)
        .prompt("Read, write, edit and run commands.")
        .run();
    model.finish();
    jsonl.expect(0, "success");
    let completed = paired_completions(
        &jsonl,
        &[
            ("read", "read_file", "completed"),
            ("missing", "read_file", "failed"),
            ("new", "write_file", "completed"),
            ("change", "edit", "completed"),
            ("patch", "apply_patch", "completed"),
            ("overwrite", "write_file", "completed"),
            ("large", "write_file", "completed"),
            ("zero", "bash", "completed"),
            ("three", "bash", "failed"),
        ],
    );
    for payload in &completed {
        if payload["status"] == "completed" {
            assert_eq!(payload.get("error"), Some(&Value::Null), "{payload}");
        } else {
            assert!(
                payload["error"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()),
                "{payload}"
            );
        }
    }
    assert_eq!(completed[7]["exit_code"], 0);
    assert_eq!(completed[8]["exit_code"], 3);
    for (payload, changes) in [
        (completed[2], &["+before"][..]),
        (completed[3], &["-before", "+after"][..]),
        (completed[4], &["-after", "+patched"][..]),
        (completed[5], &["-patched", "+replaced"][..]),
    ] {
        let diff = payload["diff"]
            .as_str()
            .unwrap_or_else(|| panic!("missing unified diff: {payload}"));
        let mut lines = diff.lines();
        let old = lines.next().expect("old file header");
        let new = lines.next().expect("new file header");
        assert!(
            matches!(old, "--- a/note.txt" | "--- note.txt")
                || (payload["id"] == "new" && old == "--- /dev/null"),
            "{diff}"
        );
        assert!(matches!(new, "+++ b/note.txt" | "+++ note.txt"), "{diff}");
        let hunk = lines.next().expect("hunk header");
        assert!(
            hunk.starts_with("@@ -") && hunk.contains(" +") && hunk.ends_with(" @@"),
            "{diff}"
        );
        assert_eq!(lines.collect::<Vec<_>>(), changes, "{diff}");
    }
    let note = completed[6]["diff"].as_str().expect("omitted diff note");
    assert!(
        note.starts_with("[Diff preview omitted for large.txt: input exceeds ")
            && note.ends_with(" bytes]"),
        "{note}"
    );

    let marker = command("printf ran > skipped", "Set-Content skipped ran");
    let model = ScriptedModel::start([calls(&[
        ("first", "bash", &success.to_string()),
        ("second", "bash", &marker.to_string()),
    ])]);
    let limited = env
        .exec(&model)
        .args(["--max-tool-calls", "1"])
        .prompt("Run both commands.")
        .run();
    model.finish();
    limited.expect(4, "budget_exhausted");
    let pair = paired_completions(
        &limited,
        &[
            ("first", "bash", "completed"),
            ("second", "bash", "cancelled"),
        ],
    );
    assert_eq!(pair[0].get("error"), Some(&Value::Null));
    let reason = pair[1]["error"].as_str().expect("cancellation reason");
    assert!(reason.contains("was not started"), "{reason}");
    assert!(!env.exists("skipped"));
}

#[test]
fn file_i_007_a_batch_returns_all_five_results_in_call_order() {
    let env = TestEnv::new();
    env.write("a.txt", "alpha");
    env.write("b.txt", "bravo");
    env.write("c.txt", "charlie");
    let requests = run(
        &env,
        [
            calls(&[
                ("third", "read_file", r#"{"path":"c.txt"}"#),
                ("first", "read_file", r#"{"path":"a.txt"}"#),
                ("second", "read_file", r#"{"path":"b.txt"}"#),
                ("paths", "glob", r#"{"pattern":"*.txt"}"#),
                ("search", "grep", r#"{"pattern":"bravo"}"#),
            ]),
            answer("done"),
        ],
    );
    let results: Vec<_> = messages(&requests[1])
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| {
            (
                message["tool_call_id"].as_str().unwrap(),
                message["content"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        results,
        [
            ("third", "charlie"),
            ("first", "alpha"),
            ("second", "bravo"),
            ("paths", "a.txt\nb.txt\nc.txt"),
            ("search", "b.txt:1:bravo"),
        ]
    );
}

// Only the reminder following this call is new. Earlier reminders may still
// appear in the conversation sent to the model.
fn latest_reminders<'a>(request: &'a Request, id: &str) -> Vec<&'a str> {
    let history = messages(request);
    let last = history
        .iter()
        .rposition(|message| message["role"] == "tool")
        .expect("tool result");
    assert_eq!(history[last]["tool_call_id"], id);
    history[last + 1..]
        .iter()
        .filter(|message| message["role"] == "system")
        .filter_map(|message| message["content"].as_str())
        .filter(|text| text.starts_with("You have called "))
        .collect()
}

#[test]
fn file_i_008_repeat_reminders_count_consecutive_reads_and_ignore_task_polls() {
    let env = TestEnv::new();
    env.write("other.txt", "another file");
    let reads = (1..=11).map(|n| {
        let path = if n <= 8 { "README.md" } else { "other.txt" };
        call(&format!("read-{n}"), "read_file", json!({"path":path}))
    });
    let requests = run(&env, reads.chain([answer("done")]));
    for (n, request) in requests.iter().enumerate().skip(1) {
        let (count, content) = if n <= 8 {
            (n, "# Test workspace\n")
        } else {
            (n - 8, "another file")
        };
        let reminders = latest_reminders(request, &format!("read-{n}"));
        assert_eq!(request.last_tool_content(), Some(content), "read {n}");
        let expected = match count {
            3 | 5 | 8 => {
                let mut message = format!(
                    "You have called read_file with the same arguments {count} times in a row. The result will not change; use what you already have, change the arguments, or try a different approach."
                );
                if count > 3 {
                    message.push_str(r#" Arguments: {"path":"README.md"}"#);
                }
                vec![message]
            }
            _ => Vec::new(),
        };
        assert_eq!(reminders, expected, "read {n}");
    }

    let third = latest_reminders(&requests[3], "read-3");
    // Poll a finished command. Running calls are exempt even without the polling rule.
    let mut replies = vec![call(
        "command",
        "bash",
        json!({"command":"exit 0", "yield_time_ms":30000}),
    )];
    let paths = [
        "README.md",
        "README.md",
        "other.txt",
        "README.md",
        "README.md",
    ];
    for (i, path) in paths.iter().enumerate() {
        replies.push(call(
            &format!("read-{i}"),
            "read_file",
            json!({"path":path}),
        ));
    }
    let tools = ["task_wait", "task_read_output", "task_list"];
    for tool in tools {
        for n in 1..=8 {
            replies.push(Reply::from_request(move |request| {
                let args = match tool {
                    "task_wait" => {
                        json!({"task_ids":[command_id(request, "command")], "wait_ms":0})
                    }
                    "task_read_output" => {
                        json!({"task_id":command_id(request, "command"), "cursor":0})
                    }
                    _ => json!({}),
                };
                call(&format!("{tool}-{n}"), tool, args)
            }));
        }
    }
    replies.push(call(
        "after-polls",
        "read_file",
        json!({"path":"README.md"}),
    ));
    replies.push(answer("done"));

    let requests = run(&env, replies);
    let command = result(&requests[1]);
    assert_eq!(command["exit_code"], 0);
    let mut results = requests[2..].iter();
    for (i, path) in paths.iter().enumerate() {
        let request = results.next().expect("read result");
        assert_eq!(request.last_tool_content(), Some(env.read(path).as_str()));
        let reminders = latest_reminders(request, &format!("read-{i}"));
        assert!(reminders.is_empty(), "A,A,B,A,A at {i}: {reminders:?}");
    }
    for tool in tools {
        for n in 1..=8 {
            let request = results.next().expect("poll result");
            let poll = result(request);
            if tool == "task_list" {
                assert!(poll["tasks"].is_array());
            } else {
                let task = if tool == "task_wait" {
                    &poll["tasks"][0]
                } else {
                    &poll
                };
                assert_eq!(task_id(task), task_id(&command));
                assert_eq!(task["exit_code"], 0, "{tool} {n}: {poll}");
            }
            let reminders = latest_reminders(request, &format!("{tool}-{n}"));
            assert!(reminders.is_empty(), "{tool} {n}: {reminders:?}");
        }
    }
    let after = results.next().expect("read after the polls");
    assert_eq!(after.last_tool_content(), Some("# Test workspace\n"));
    assert_eq!(
        latest_reminders(after, "after-polls"),
        third,
        "polls must preserve the two-read streak"
    );

    let batch = calls(&[
        ("a1", "read_file", r#"{"path":"README.md"}"#),
        ("a2", "read_file", r#"{"path":"README.md"}"#),
        ("a3", "read_file", r#"{"path":"README.md"}"#),
        ("b", "read_file", r#"{"path":"other.txt"}"#),
    ]);
    let long_args = json!({"path": "界".repeat(310)});
    let long_reads = (1..=8).map(|n| call(&format!("long-{n}"), "read_file", long_args.clone()));
    let requests = run(
        &env,
        [batch]
            .into_iter()
            .chain(long_reads)
            .chain([answer("done")]),
    );
    let history = messages(&requests[1]);
    let assistant = history
        .iter()
        .rposition(|message| message["role"] == "assistant")
        .expect("reply with four reads");
    for (index, id) in ["a1", "a2", "a3", "b"].into_iter().enumerate() {
        let message = &history[assistant + 1 + index];
        assert_eq!(message["role"], "tool", "expected result {id}: {message}");
        assert_eq!(message["tool_call_id"], id);
    }
    assert_eq!(
        latest_reminders(&requests[1], "b"),
        third,
        "four-read batch"
    );

    // The opening {"path":" uses nine characters of the 300-character allowance.
    let excerpt = format!(r#"{{"path":"{}"#, "界".repeat(291));
    for n in [5, 8] {
        let reminder = third[0].replace("3 times", &format!("{n} times"));
        assert_eq!(
            latest_reminders(&requests[n + 1], &format!("long-{n}")),
            [format!("{reminder} Arguments: {excerpt}")],
            "long arguments on read {n}"
        );
    }
}

#[test]
fn file_i_009_glob_applies_ignores_and_matches_only_named_or_reincluded_hidden_entries() {
    let env = TestEnv::new();
    env.git_repo(
        Some("ignored.rs\nbuild/\n!.keep.toml\n"),
        Some("skip.rs\n!.git/\n"),
    );
    for path in [
        "ignored.rs",
        "build/unique_artifact.rs",
        "skip.rs",
        ".env",
        ".github/ci.yml",
        ".keep.toml",
        ".git/private.rs",
        "src/artifact.rs",
    ] {
        env.write(path, "");
    }
    let requests = run(
        &env,
        [
            call("all", "glob", json!({"pattern": "**/*"})),
            call("rust", "glob", json!({"pattern": "*.rs"})),
            call("ci", "glob", json!({"pattern": ".github/**"})),
            call("env", "glob", json!({"pattern": "**/.env"})),
            call("git", "glob", json!({"pattern": ".git/**"})),
            call(
                "ignored",
                "glob",
                json!({"mode": "fuzzy", "query": "unique_artifact"}),
            ),
            call(
                "fuzzy",
                "glob",
                json!({"mode": "fuzzy", "query": "artifact"}),
            ),
            answer("done"),
        ],
    );
    assert_eq!(
        requests[1].last_tool_content(),
        Some(".keep.toml\nREADME.md\nsrc\nsrc/artifact.rs")
    );
    assert_eq!(requests[2].last_tool_content(), Some("src/artifact.rs"));
    assert_eq!(requests[3].last_tool_content(), Some(".github/ci.yml"));
    assert_eq!(requests[4].last_tool_content(), Some(".env"));
    assert_eq!(requests[5].last_tool_content(), Some("(no matches)"));
    assert_eq!(requests[6].last_tool_content(), Some("(no matches)"));
    assert_eq!(requests[7].last_tool_content(), Some("src/artifact.rs"));

    let plain = TestEnv::new();
    plain.write(".gitignore", "git.rs\n");
    plain.write(".ignore", "skip.rs\n");
    plain.write("git.rs", "");
    plain.write("skip.rs", "");
    let requests = run(
        &plain,
        [
            call("plain", "glob", json!({"pattern": "*.rs"})),
            answer("done"),
        ],
    );
    assert_eq!(requests[1].last_tool_content(), Some("git.rs"));
}

#[test]
fn file_i_010_unadvertised_list_files_lists_one_level_including_hidden_entries() {
    let env = TestEnv::new();
    for path in ["dir/z", "dir/.hidden", "dir/nested/deeper", "dir/a"] {
        env.write(path, "");
    }
    fs::create_dir(env.workspace().join("empty")).unwrap();
    let list = |path: &str| call(path, "list_files", json!({"path": path}));
    let model = ScriptedModel::start([list("dir"), list("empty"), list("missing"), answer("done")]);
    let result = env.exec(&model).prompt("List each folder.").run();
    result.expect(0, "success");
    let requests = model.finish();
    let tools = requests[0].json()["tools"]
        .as_array()
        .expect("tool definitions");
    assert!(tools.iter().any(|tool| tool["function"]["name"] == "glob"));
    assert!(
        tools
            .iter()
            .all(|tool| tool["function"]["name"] != "list_files")
    );
    assert_eq!(
        requests[1].last_tool_content(),
        Some(".hidden\na\nnested\nz")
    );
    let completions = result.events_of("tool.call.completed");
    for (index, id) in [(2, "empty"), (3, "missing")] {
        assert_eq!(requests[index].last_tool_content(), Some("(empty)"), "{id}");
        assert!(
            completions
                .iter()
                .any(|event| event["payload"]["id"] == id
                    && event["payload"]["status"] == "completed"),
            "{id}: {completions:?}"
        );
    }
}

#[test]
fn file_i_011_grep_zero_uses_the_default_page_and_large_limits_stop_at_1000() {
    let env = TestEnv::new();
    env.write_user_config("[tools]\noutput_truncation = { mode = \"bytes\", limit = 80000 }\n");
    env.write("hits", &"needle\n".repeat(1500));
    let requests = run(
        &env,
        [
            call("default", "grep", json!({"pattern": "needle"})),
            call(
                "zero",
                "grep",
                json!({"pattern": "needle", "head_limit": 0}),
            ),
            call(
                "ceiling",
                "grep",
                json!({"pattern": "needle", "head_limit": 1000}),
            ),
            call(
                "over",
                "grep",
                json!({"pattern": "needle", "head_limit": 1001}),
            ),
            answer("done"),
        ],
    );
    for (index, count) in [(1, 250), (2, 250), (3, 1000), (4, 1000)] {
        let page = requests[index].last_tool_content().expect("grep page");
        let (hits, notice) = page.rsplit_once('\n').expect("page and continuation");
        let expected = (1..=count)
            .map(|n| format!("hits:{n}:needle"))
            .collect::<Vec<_>>();
        assert_eq!(hits, expected.join("\n"), "request {index}");
        assert!(
            notice.contains(&format!("use offset={count} to continue")),
            "{notice}"
        );
    }
}

#[test]
fn file_i_012_grep_decodes_boms_and_crlf_and_supports_unicode_and_raw_byte_patterns() {
    let env = TestEnv::new();
    env.write("utf8", "\u{feff}needle\n");
    let utf16: Vec<u8> = "\u{feff}needle\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    env.write_bytes("utf16", &utf16);
    env.write("crlf", "needle\r\n");
    env.write_bytes("mixed", b"caf\xc3\xa9\n\nraw\xff\n");
    let grep = |id: &str, pattern: &str| call(id, "grep", json!({"pattern": pattern}));
    let requests = run(
        &env,
        [
            grep("anchored", "^needle$"),
            grep("unicode", "é"),
            grep("byte", r"(?-u:\xff)"),
            call("empty", "grep", json!({"pattern": "", "path": "mixed"})),
            grep("newline", "one\ntwo"),
            grep("nul", "a\0b"),
            answer("done"),
        ],
    );
    assert_eq!(
        requests[1].last_tool_content(),
        Some("crlf:1:needle\nutf16:1:needle\nutf8:1:needle")
    );
    assert_eq!(requests[2].last_tool_content(), Some("mixed:1:café"));
    assert_eq!(requests[3].last_tool_content(), Some("mixed:3:raw�"));
    assert_eq!(
        requests[4].last_tool_content(),
        Some("mixed:1:café\nmixed:2:\nmixed:3:raw�")
    );
    let newline = error(&requests[5]);
    assert!(
        newline.contains("line break") && newline.contains("does not support"),
        "{newline}"
    );
    let nul = error(&requests[6]);
    assert!(nul.contains("NUL"), "{nul}");
}

#[cfg(unix)]
#[test]
fn file_i_013_grep_skips_binary_and_unreadable_files_unless_explicitly_requested() {
    let env = TestEnv::new();
    env.write_bytes("data.bin", b"needle\n\0more\n");
    env.write(r"one\two", "needle\n");
    env.write("locked", "needle\n");
    let read_error = env.make_unreadable("locked").to_string();
    let requests = run(
        &env,
        [
            call("all", "grep", json!({"pattern": "needle"})),
            call(
                "binary",
                "grep",
                json!({"pattern": "needle", "path": "data.bin"}),
            ),
            call(
                "locked",
                "grep",
                json!({"pattern": "needle", "path": "locked"}),
            ),
            answer("done"),
        ],
    );
    assert_eq!(requests[1].last_tool_content(), Some(r"one\two:1:needle"));
    assert_eq!(
        requests[2].last_tool_content(),
        Some("data.bin: binary file matches")
    );
    let failure = error(&requests[3]);
    assert!(
        failure.contains("locked") && failure.contains(&read_error),
        "{failure}"
    );
}

#[test]
fn file_i_014_grep_searches_a_full_16_mib_line_and_reports_the_one_byte_longer_line() {
    const LIMIT: usize = 16 * 1024 * 1024;
    let env = TestEnv::new();
    let tail = b"needle\n";
    let mut lines = Vec::with_capacity(2 * LIMIT + 3);
    for length in [LIMIT, LIMIT + 1] {
        lines.resize(lines.len() + length + 1 - tail.len(), b'x');
        lines.extend_from_slice(tail);
    }
    env.write_bytes("long", &lines);
    let requests = run(
        &env,
        [
            call("long", "grep", json!({"pattern": "needle"})),
            answer("done"),
        ],
    );
    let result = requests[1].last_tool_content().expect("grep result");
    let (first, notes) = result
        .split_once('\n')
        .expect("shortened match and notices");
    let preview = first
        .strip_prefix("long:1:")
        .expect("the first line matched");
    assert!(!preview.is_empty() && preview.bytes().all(|b| b == b'x'));
    let omitted = LIMIT - preview.len();
    assert!(
        notes.starts_with(&format!("[{omitted} bytes of output omitted")),
        "{notes}"
    );
    assert!(!notes.contains("long:2:"), "{notes}");
    assert!(
        notes
            .strip_suffix("\n[output truncated]")
            .unwrap_or(notes)
            .ends_with("\n1 lines longer than 16 MiB were not searched"),
        "{notes}"
    );
}

#[test]
fn file_i_015_grep_reads_a_one_mib_gitignore_and_discards_a_larger_one_in_full() {
    let env = TestEnv::new();
    env.git_repo(None, None);
    env.write("ignored", "needle\n");
    env.write("visible", "needle\n");
    let mut rules = b"ignored\n#".to_vec();
    rules.resize(1024 * 1024, b'x');
    for expected in ["visible:1:needle", "ignored:1:needle\nvisible:1:needle"] {
        env.write_bytes(".gitignore", &rules);
        let requests = run(
            &env,
            [
                call("search", "grep", json!({"pattern": "needle"})),
                answer("done"),
            ],
        );
        assert_eq!(
            requests[1].last_tool_content(),
            Some(expected),
            "{} bytes",
            rules.len()
        );
        rules.push(b'x');
    }
}

#[cfg(windows)]
#[test]
fn file_i_016_windows_rejects_drive_relative_paths_and_uses_slashes_in_search_results() {
    let env = TestEnv::new();
    env.write("src/lib.rs", "needle\n");
    let requests = run(
        &env,
        [
            call("read", "read_file", json!({"path": "C:foo"})),
            call(
                "search",
                "grep",
                json!({"pattern": "needle", "path": "C:foo"}),
            ),
            call("find", "glob", json!({"pattern": "*.rs", "path": "C:foo"})),
            call("grep", "grep", json!({"pattern": "needle"})),
            call("glob", "glob", json!({"pattern": "**/*.rs"})),
            answer("done"),
        ],
    );
    for request in &requests[1..=3] {
        let failure = error(request);
        assert!(
            failure.contains("drive-relative paths are not supported"),
            "{failure}"
        );
    }
    assert_eq!(requests[4].last_tool_content(), Some("src/lib.rs:1:needle"));
    assert_eq!(requests[5].last_tool_content(), Some("src/lib.rs"));
}

#[test]
fn harness_link_reaches_the_target_folder() {
    let env = TestEnv::new();
    env.write("real folder/file", "original");
    env.link("real folder", "alias");
    assert_eq!(env.read("alias/file"), "original");
    env.write("real folder/file", "changed");
    assert_eq!(env.read("alias/file"), "changed");

    #[cfg(unix)]
    {
        env.link("../missing", "real folder/dangling");
        let target = fs::read_link(env.workspace().join("real folder/dangling")).unwrap();
        assert_eq!(target, std::path::Path::new("../missing"));
        env.write("missing", "created later");
        assert_eq!(env.read("real folder/dangling"), "created later");
    }
}

#[test]
fn harness_hard_link_shares_writes_and_survives_removing_the_original() {
    let env = TestEnv::new();
    env.hard_link("README.md", "alias");
    env.write("README.md", "changed");
    fs::remove_file(env.workspace().join("README.md")).unwrap();
    assert_eq!(env.read("alias"), "changed");
}

#[test]
fn harness_write_bytes_preserves_binary_content_and_line_endings() {
    let env = TestEnv::new();
    let bytes = b"\xff\xfe\0a\r\n\n";
    env.write_bytes("nested/bytes", bytes);
    assert_eq!(
        fs::read(env.workspace().join("nested/bytes")).unwrap(),
        bytes
    );
}

#[cfg(unix)]
#[test]
fn harness_read_only_dir_restores_permissions_before_cleanup() {
    let env = TestEnv::new();
    env.write("locked/file", "original");
    let folder = env.workspace().join("locked");
    let original = folder.metadata().unwrap().permissions();
    let guard = env.read_only_dir("locked");
    assert!(folder.metadata().unwrap().permissions().readonly());
    assert_eq!(env.read("locked/file"), "original");
    drop(guard);
    assert_eq!(folder.metadata().unwrap().permissions(), original);
    env.write("locked/another", "after");
    drop(env);
    assert!(!folder.exists());
}

#[test]
fn harness_git_repo_commits_the_workspace_with_local_identity_and_ignore_rules() {
    use std::ffi::OsStr;

    let env = TestEnv::new();
    // Check the overrides even on runners with no global or system config.
    let git = env.git_command();
    let sets = |name: &str, value: &OsStr| {
        git.get_envs()
            .any(|(key, setting)| key == name && setting == Some(value))
    };
    assert!(sets("HOME", env.account().as_os_str()));
    assert!(sets("GIT_CONFIG_NOSYSTEM", OsStr::new("1")));

    env.write("sub/tracked", "first");
    env.git_repo(Some("sub/ignored\n"), Some("search-only\n"));
    let config = env.git(&["config", "--list", "--show-scope"]);
    assert!(!config.is_empty());
    let ignore = env.account().join(".config").join("git").join("ignore");
    assert_eq!(
        env.git(&["config", "--global", "--get", "core.excludesFile"])
            .trim_end(),
        ignore.to_str().unwrap()
    );
    for entry in config.lines() {
        let (scope, setting) = entry.split_once(char::is_whitespace).unwrap();
        if scope == "global" {
            assert_eq!(
                setting.trim_start(),
                format!("core.excludesfile={}", ignore.display())
            );
        } else {
            assert_eq!(scope, "local");
        }
    }
    for setting in ["maintenance.auto=false", "gc.auto=0"] {
        assert!(
            config.split_whitespace().any(|field| field == setting),
            "missing local Git setting {setting}"
        );
    }
    assert_eq!(env.read(".gitignore"), "sub/ignored\n");
    assert_eq!(env.read(".ignore"), "search-only\n");
    assert_eq!(
        env.git(&["config", "--local", "user.name"]).trim(),
        "Fixture"
    );
    assert_eq!(
        env.git(&["log", "-1", "--format=%ae"]).trim(),
        "fixture@example.org"
    );
    env.write("sub/ignored", "untracked");
    assert_eq!(env.git(&["status", "--short"]), "");
    env.write("新文件", "untracked");
    assert_eq!(env.git(&["status", "--short", "-z"]), "?? 新文件\0");
    env.write("sub/tracked", "second");
    env.write("search-only", "Git can see this");
    env.git_commit("second commit");
    assert_eq!(env.git(&["show", "HEAD^:sub/tracked"]), "first");
    assert_eq!(env.git(&["show", "HEAD:sub/tracked"]), "second");
    assert_eq!(env.git(&["show", "HEAD:search-only"]), "Git can see this");
    assert_eq!(env.git(&["status", "--short"]), "");
}
