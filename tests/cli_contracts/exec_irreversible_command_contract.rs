//! Where nobody can confirm, an irreversible shell command is denied, the
//! model reads why, and the run goes on.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use crate::exec_text_tool_call_contract::{ExecRun, exec_in, text_reply};

const DENIAL: &str = "Denied: git push --force rewrites the remote branch, and nobody is here to confirm it. Do not retry it; push without --force, or tell the person what needs a force push.";

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Contract",
            "-c",
            "user.email=contract@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[test]
fn exec_denies_a_force_push_and_the_model_reads_why() {
    let remote = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "--quiet"]);
    git(workspace.path(), &["init", "--quiet"]);
    git(workspace.path(), &["checkout", "--quiet", "-B", "main"]);
    git(
        workspace.path(),
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    );
    git(
        workspace.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(workspace.path(), &["push", "--quiet", "origin", "main"]);
    let pushed = git(remote.path(), &["rev-parse", "refs/heads/main"]);
    // A local history the remote does not have: only a force push would
    // replace the remote branch with it.
    git(
        workspace.path(),
        &[
            "commit",
            "--quiet",
            "--amend",
            "--allow-empty",
            "-m",
            "rewritten",
        ],
    );

    let run = exec_in(
        workspace.path(),
        vec![
            (
                json!({
                    "tool_calls": [{"index": 0, "id": "call-push", "type": "function",
                        "function": {"name": "bash",
                            "arguments": r#"{"command":"git push --force origin main"}"#}}]
                }),
                "tool_calls",
            ),
            text_reply("I did not push."),
        ],
    );
    let ExecRun {
        status,
        events,
        stdout,
        stderr,
        requests,
    } = &run;

    assert!(status.success(), "{stderr}\n{stdout}");
    assert!(
        events.iter().any(|event| {
            event["type"] == "tool.call.completed"
                && event["payload"]["id"] == "call-push"
                && event["payload"]["status"] == "denied"
                && event["payload"]["error"] == DENIAL
        }),
        "{stdout}"
    );
    assert_eq!(requests.len(), 2, "{stdout}");
    let tool_message = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == "call-push")
        .unwrap_or_else(|| panic!("no tool message: {}", requests[1]));
    assert!(
        tool_message["content"]
            .as_str()
            .is_some_and(|content| content.contains(DENIAL)),
        "{tool_message}"
    );
    let last: &Value = events.last().unwrap();
    assert_eq!(last["type"], "session.completed");
    assert_eq!(last["payload"]["status"], "success");
    assert_eq!(
        git(remote.path(), &["rev-parse", "refs/heads/main"]),
        pushed,
        "nothing was pushed"
    );
}
