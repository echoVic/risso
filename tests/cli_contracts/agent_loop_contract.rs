use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use tempfile::tempdir;

use super::parse_jsonl;

#[test]
fn synchronous_subagent_batch_has_one_terminal_per_assistant_call() {
    let home = tempdir().expect("temporary ORCA_HOME");
    let output = Command::new(env!("CARGO_BIN_EXE_risso"))
        .env("ORCA_HOME", home.path())
        .env_remove("RISSO_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE")
        .args([
            "exec",
            "--output-format",
            "jsonl",
            "--save-history",
            "--provider",
            "mock",
            "subagent batch terminal_boundary",
        ])
        .output()
        .expect("run orca");

    assert_eq!(output.status.code(), Some(0));

    let events = parse_jsonl(&output.stdout);
    let records = parse_jsonl(&fs::read(only_session_file(home.path())).expect("read session"));
    let assistant_call_ids = records
        .iter()
        .flat_map(|record| {
            if record["type"] == "conversation.message" && record["message"]["role"] == "assistant"
            {
                record["message"]["tool_calls"].as_array()
            } else if record["type"] == "event.semantic"
                && record["event"]["type"] == "model.response.completed"
            {
                record["event"]["payload"]["tool_calls"].as_array()
            } else {
                None
            }
            .into_iter()
            .flatten()
        })
        .filter_map(|call| call["id"].as_str())
        .collect::<Vec<_>>();
    let persisted_terminal_ids = records
        .iter()
        .filter(|record| {
            record["type"] == "conversation.message" && record["message"]["role"] == "tool"
        })
        .filter_map(|record| record["message"]["tool_call_id"].as_str())
        .collect::<Vec<_>>();
    let requested_event_ids = event_ids(&events, "tool.call.requested");
    let terminal_result_ids = event_ids(&events, "tool.call.completed");

    assert_eq!(
        assistant_call_ids,
        ["mock-tool-1", "mock-tool-2", "mock-tool-3"]
    );
    assert_eq!(persisted_terminal_ids, assistant_call_ids);
    assert_eq!(requested_event_ids, assistant_call_ids);
    assert_eq!(terminal_result_ids, assistant_call_ids);
    for id in assistant_call_ids {
        assert_eq!(
            events
                .iter()
                .filter(|event| {
                    event["type"] == "tool.call.requested" && event["payload"]["id"] == id
                })
                .count(),
            1,
            "expected one requested event for {id}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| {
                    event["type"] == "tool.call.completed" && event["payload"]["id"] == id
                })
                .count(),
            1,
            "expected one terminal event for {id}"
        );
    }

    let statuses = events
        .iter()
        .filter(|event| event["type"] == "tool.call.completed")
        .map(|event| event["payload"]["status"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    assert_eq!(statuses, ["failed", "completed", "completed"]);
    assert_eq!(events.last().unwrap()["payload"]["status"], "success");
}

fn event_ids<'a>(events: &'a [Value], event_type: &str) -> Vec<&'a str> {
    events
        .iter()
        .filter(|event| event["type"] == event_type)
        .filter_map(|event| event["payload"]["id"].as_str())
        .collect()
}

fn only_session_file(home: &Path) -> PathBuf {
    let mut files = Vec::new();
    collect_jsonl_files(&home.join("sessions"), &mut files);
    let mut roots = files
        .into_iter()
        .filter(|path| {
            fs::read_to_string(path)
                .ok()
                .and_then(|content| content.lines().next().map(str::to_string))
                .and_then(|line| serde_json::from_str::<Value>(&line).ok())
                .is_some_and(|meta| {
                    meta["type"] == "session.meta" && meta.get("parent_id").is_none()
                })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        roots.len(),
        1,
        "expected exactly one persisted root session"
    );
    roots.pop().unwrap()
}

fn collect_jsonl_files(path: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(path).expect("read session directory") {
        let path = entry.expect("session entry").path();
        if path.is_dir() {
            collect_jsonl_files(&path, files);
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("jsonl") {
            files.push(path);
        }
    }
}
