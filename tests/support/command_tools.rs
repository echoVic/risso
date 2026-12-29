//! Shared helpers for command and web tool calls, model-visible results and
//! unused loopback ports for refused connections.

use std::borrow::Cow;
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use crate::inspect::messages;
use crate::risso::{ExecRun, TestEnv};
use crate::scripted_model::{Reply, Request, ScriptedModel, calls};

pub fn call(id: &str, name: &str, args: Value) -> Reply {
    calls(&[(id, name, &args.to_string())])
}

pub fn run(env: &TestEnv, replies: impl IntoIterator<Item = Reply>) -> Vec<Request> {
    let model = ScriptedModel::start(replies);
    let result = env.exec(&model).prompt("Run the commands.").run();
    let requests = model.finish();
    result.expect(0, "success");
    requests
}

pub fn result(request: &Request) -> Value {
    request.last_tool_json().unwrap_or_else(|| {
        panic!(
            "expected a JSON tool result, got {:?}",
            request.last_tool_content()
        )
    })
}

pub fn output(envelope: &Value) -> &str {
    envelope["output"].as_str().expect("command output")
}

pub fn error(request: &Request) -> &str {
    let content = request.last_tool_content().expect("tool result");
    content
        .strip_prefix("ERROR:")
        .unwrap_or_else(|| panic!("expected an error, got {content}"))
}

/// The model's tool text without the external-data lines.
pub fn tool_text(request: &Request) -> Cow<'_, str> {
    orca_core::external_content::unmark(request.last_tool_content().expect("tool result"))
}

pub fn assert_page_cut(request: &Request, original: &str, limit: usize) {
    let result = tool_text(request);
    let page = result
        .strip_suffix("\n[output truncated]")
        .expect("truncation notice");
    let (head, tail) = page
        .split_once("\n[... tool output micro-compacted ...]\n")
        .expect("omission between the two ends");
    assert!(!head.is_empty() && original.starts_with(head));
    assert!(!tail.is_empty() && original.ends_with(tail));
    // Rounding the two ends down to complete UTF-8 characters can leave
    // a few bytes unused. A smaller cap must not pass as the requested one.
    assert!(
        (limit - 7..=limit).contains(&page.len()),
        "got {} bytes with limit {limit}",
        page.len()
    );
}

pub fn spill_dir(env: &TestEnv, run: &ExecRun) -> PathBuf {
    let session = run.completed()["session_id"]
        .as_str()
        .expect("saved session");
    env.home()
        .join("session-results")
        .join(session)
        .join("spill")
}

/// Drop the listener before the direct fetch so the connection is refused.
pub fn unused_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
    listener.local_addr().unwrap().port()
}

pub fn failed_command(request: &Request) -> Value {
    serde_json::from_str(error(request)).expect("failed command envelope after ERROR:")
}

pub fn task_id(envelope: &Value) -> &str {
    envelope["task_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .expect("command task_id")
}

pub fn assert_waited(before: &Request, after: &Request, millis: u64) {
    let elapsed = after.received.duration_since(before.received);
    assert!(
        elapsed >= Duration::from_millis(millis),
        "returned after {elapsed:?}, expected at least {millis} ms"
    );
}

// The truncation notice follows the JSON in the model's tool message.
pub fn truncated_page(request: &Request) -> Value {
    let content = request.last_tool_content().expect("command result");
    let json = content
        .strip_suffix("\n[output truncated]")
        .unwrap_or_else(|| panic!("missing truncation marker in {content}"));
    serde_json::from_str(json)
        .unwrap_or_else(|error| panic!("invalid command page ({error}): {json}"))
}

/// A bash result in the history, even after other tools have returned.
/// A fast nonzero exit may already have arrived in the initial response.
pub fn command_result(request: &Request, call_id: &str) -> Value {
    let message = messages(request)
        .iter()
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == call_id)
        .unwrap_or_else(|| panic!("missing bash result for {call_id}"));
    let content = message["content"].as_str().expect("bash message");
    let content = content.strip_prefix("ERROR:").unwrap_or(content);
    let json = content
        .strip_suffix("\n[output truncated]")
        .unwrap_or(content);
    serde_json::from_str(json)
        .unwrap_or_else(|_| panic!("expected a bash result for {call_id}, got {content}"))
}

pub fn command_id(request: &Request, call_id: &str) -> String {
    task_id(&command_result(request, call_id)).to_owned()
}

pub fn listed_status<'a>(list: &'a Value, id: &str) -> &'a str {
    list["tasks"]
        .as_array()
        .expect("task list")
        .iter()
        .find(|task| task["id"] == id)
        .and_then(|task| task["status"].as_str())
        .unwrap_or_else(|| panic!("no status for {id} in {list}"))
}
