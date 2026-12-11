use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use orca_core::config::ReasoningEffort;
use serde_json::Value;

use super::*;

pub(crate) struct VerifierServer {
    pub base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl VerifierServer {
    pub fn new(reply: String, usage: Value) -> Self {
        Self::before_verdict(reply, usage, || {})
    }

    pub fn before_verdict(
        reply: String,
        usage: Value,
        mut before_reply: impl FnMut() + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let requests = requests.clone();
            let stop = stop.clone();
            thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            let request = read_request(&mut stream);
                            let is_verifier = request["messages"][0]["content"]
                                .as_str()
                                .is_some_and(|prompt| prompt.contains("Goal terminal verifier"));
                            let content = if is_verifier {
                                requests.lock().unwrap().push(request);
                                before_reply();
                                &reply
                            } else {
                                "The requested update was submitted."
                            };
                            let content = json!({"choices":[{"delta":{"content":content}}]});
                            let finished = json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":usage});
                            let body =
                                format!("data: {content}\n\ndata: {finished}\n\ndata: [DONE]\n\n");
                            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("verifier fixture accept: {error}"),
                    }
                }
            })
        };
        Self {
            base_url,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    fn verify(&self) -> Result<GoalVerifierOutput, GoalVerifierError> {
        self.verifier(CancelToken::new())
            .with_context("fixture-session", "fixture-goal", "fixture-outer-turn")
            .verify(&super::tests::blocked_request())
    }

    fn verifier(&self, cancel: CancelToken) -> DeepSeekGoalVerifier {
        DeepSeekGoalVerifier::new(
            ProviderConfig {
                api_key: Some("test-only".into()),
                base_url: Some(self.base_url.clone()),
                model: Some(orca_core::model::FLASH_MODEL.into()),
                reasoning_effort: ReasoningEffort::Max,
                tools_override: None,
                mcp_registry: None,
                external_tools: Vec::new(),
                max_output_tokens: None,
            },
            cancel,
        )
    }
}

impl Drop for VerifierServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Value {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut length = None;
    loop {
        let mut line = String::new();
        assert_ne!(
            reader.read_line(&mut line).unwrap(),
            0,
            "incomplete request"
        );
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse().unwrap());
        }
    }
    let mut body = vec![0; length.expect("request has Content-Length")];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

pub(crate) fn reported_usage(input: u64, output: u64, cache: u64) -> Value {
    json!({"prompt_tokens":input,"completion_tokens":output,"prompt_cache_hit_tokens":cache})
}

#[test]
fn verifier_request_says_tools_are_unavailable_and_requires_only_json() {
    let server = VerifierServer::new(
        r#"{"outcome":"indeterminate","message":"No decision"}"#.into(),
        reported_usage(807, 1005, 640),
    );
    server.verify().unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let wire = &requests[0];
    assert!(wire["tools"].as_array().is_some_and(Vec::is_empty));
    let system = wire["messages"][0]["content"].as_str().unwrap();
    assert!(system.ends_with("You have no tools and cannot run commands or read files. Judge only from the JSON you are given, and reply with the JSON object and nothing else."), "verifier request gives no explicit evidence-only instruction");
    let input: Value =
        serde_json::from_str(wire["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(input["requested_state"], "blocked");
    assert_eq!(input["evidence"][0]["summary"], "permission denied");
}

fn assert_rejected_reply(index: usize, tag: &str) {
    let _env = crate::history::lock_test_env();
    let home = tempfile::tempdir().unwrap();
    let _home = crate::history::redirect_test_orca_home(home.path());
    let fixture: Value = serde_json::from_str(
        include_str!("rejected_replies.jsonl")
            .lines()
            .nth(index)
            .unwrap(),
    )
    .unwrap();
    let reply = fixture["content"].as_str().unwrap();
    assert!(reply.trim_start().starts_with(tag));
    let usage = &fixture["usage"];
    let input = usage["in"].as_u64().unwrap();
    let output = usage["out"].as_u64().unwrap();
    let cache = usage["cache"].as_u64().unwrap();
    let server = VerifierServer::new(reply.to_string(), reported_usage(input, output, cache));
    let verdict = server.verify().unwrap_or_else(|_| {
        panic!("{tag} must return a paused result with the usage already reported by the provider")
    });
    assert_eq!(
        server.requests().len(),
        1,
        "invalid verdicts must not be retried"
    );
    assert_eq!(verdict.usage.verifier_tokens, (input + output) as i64);
    assert_eq!(verdict.usage.cache_tokens, cache as i64);
    let mut tracker =
        crate::goal_tracker::GoalTracker::new(orca_core::goal_runtime::GoalId::new(), None);
    let orca_core::goal_runtime::GoalNextAction::Pause {
        reason: orca_core::goal_runtime::GoalPauseReason::Infrastructure,
        message,
    } = tracker.apply_verification(verdict.result)
    else {
        panic!("a rejected reply must pause the goal");
    };
    assert_eq!(
        message,
        "The goal verifier did not return a usable verdict. Review the goal and resume it to try again."
    );
    let diagnostic: Value = serde_json::from_slice(
        &std::fs::read(home.path().join("goal-verifier-rejected-reply.json")).unwrap(),
    )
    .unwrap();
    let excerpt = diagnostic["reply"].as_str().unwrap();
    assert!(excerpt.trim_start().starts_with(tag));
    assert!(excerpt.chars().count() <= 512);
    assert_eq!(diagnostic["session_id"], "fixture-session");
    assert_eq!(diagnostic["goal_id"], "fixture-goal");
    assert_eq!(diagnostic["outer_turn_id"], "fixture-outer-turn");
    let parse_error = verdict.parse_error.expect("sampler needs the parse error");
    if index == 3 {
        assert!(
            parse_error.starts_with("unknown field at line "),
            "sampler error: {parse_error}"
        );
        assert!(
            diagnostic["error"]
                .as_str()
                .unwrap()
                .contains("unknown field `evidence`")
        );
    } else {
        assert!(parse_error.contains("expected value"));
        assert_eq!(diagnostic["error"], parse_error);
    }
}

#[test]
fn verifier_pauses_and_charges_dsml_reply() {
    assert_rejected_reply(0, "<｜｜DSML｜｜ calls>");
}

#[test]
fn verifier_pauses_and_charges_bash_reply() {
    assert_rejected_reply(1, "<bash>");
}

#[test]
fn verifier_pauses_and_charges_tool_call_reply() {
    assert_rejected_reply(2, "<tool_call>");
}

#[test]
fn verifier_rejects_extra_top_level_fields() {
    assert_rejected_reply(3, "{");
}

#[test]
fn cancellation_before_request_has_a_distinct_failure_class() {
    let server = VerifierServer::new(String::new(), reported_usage(0, 0, 0));
    let cancel = CancelToken::new();
    cancel.cancel();
    let verifier = server.verifier(cancel);
    let mut request = super::tests::blocked_request();
    assert_eq!(
        verifier.verify(&request).unwrap_err().failure(),
        GoalVerifierFailure::CancelledBeforeRequest
    );
    request.intent.evidence.clear();
    assert_eq!(
        verifier.verify(&request).unwrap_err().failure(),
        GoalVerifierFailure::Preflight
    );
    assert!(server.requests().is_empty());
}
