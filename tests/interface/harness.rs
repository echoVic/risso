//! Self-tests of the test harness. The scripted model is checked over a raw
//! `TcpStream`, so these tests see the bytes on the wire, not the product.
//! An isolated run is checked through the `Command` it builds, before
//! anything starts.

use std::any::Any;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::risso::{TEST_KEY, TestEnv};
use crate::scripted_model::{Reply, ScriptedModel, Stream, answer};

/// How long one exchange, or `finish()`, may take before the test fails
/// instead of hanging.
const EXCHANGE_LIMIT: Duration = Duration::from_secs(10);

#[test]
fn harness_scripted_model_plays_replies_in_order_and_records_requests() {
    let model = ScriptedModel::start([answer("first answer"), answer("second answer")]);
    let bodies = [
        json!({"model": "deepseek-flash", "messages": [{"role": "user", "content": "one"}]}),
        json!({"model": "deepseek-flash", "messages": [{"role": "user", "content": "two"}]}),
    ];
    let before_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();

    for (body, text) in bodies.iter().zip(["first answer", "second answer"]) {
        let response = Response::parse(&post(&model, body));
        assert_eq!(response.status, 200, "{}", response.body);
        assert_eq!(
            response.header("content-type"),
            Some("text/event-stream"),
            "{:?}",
            response.headers
        );
        assert_eq!(
            response.header("transfer-encoding"),
            Some("chunked"),
            "{:?}",
            response.headers
        );
        assert!(response.complete, "no final chunk: {}", response.body);
        // DeepSeek's order with `include_usage`: the finish chunk, then usage.
        assert_eq!(
            payload_kinds(&response.body),
            ["delta", "finish", "usage", "[DONE]"],
            "{}",
            response.body
        );
        assert_eq!(streamed_text(&response.body), text, "{}", response.body);
        assert!(
            response.body.ends_with("data: [DONE]\n\n"),
            "{}",
            response.body
        );
    }

    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:?}");
    for (request, body) in requests.iter().zip(&bodies) {
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/chat/completions");
        assert!(
            request
                .headers
                .iter()
                .any(|(name, value)| name == "x-harness-probe" && value == "Mixed-Case"),
            "{:?}",
            request.headers
        );
        assert!(
            request
                .headers
                .iter()
                .all(|(name, _)| *name == name.to_ascii_lowercase()),
            "{:?}",
            request.headers
        );
        assert_eq!(request.header("Authorization"), Some("Bearer harness-key"));
        assert_eq!(request.json(), body);
    }
    assert!(requests[0].received <= requests[1].received);
    assert!(requests[0].received_unix_ms >= before_ms);
    assert!(requests[1].received_unix_ms >= requests[0].received_unix_ms);
}

#[test]
fn harness_scripted_model_panics_on_an_unplayed_reply() {
    let model = ScriptedModel::start([answer("played"), answer("never requested")]);
    let response = Response::parse(&post(&model, &json!({"messages": []})));
    assert_eq!(streamed_text(&response.body), "played");

    let outcome = panic::catch_unwind(AssertUnwindSafe(move || model.finish()));

    let message = panic_message(outcome.expect_err("finish() must panic with a reply left"));
    assert!(message.contains("reply #2"), "{message}");
    assert!(message.contains("never requested"), "{message}");
    assert!(!message.contains("reply #1"), "{message}");
}

#[test]
fn harness_scripted_model_panics_on_a_request_it_has_no_reply_for() {
    let model = ScriptedModel::start([answer("the only reply")]);
    let answered = Response::parse(&post(&model, &json!({"messages": []})));
    assert_eq!(answered.status, 200, "{}", answered.body);

    let extra = Response::parse(&post(&model, &json!({"messages": []})));
    assert_eq!(extra.status, 500, "{}", extra.body);
    assert!(extra.body.contains("request #2"), "{}", extra.body);
    assert_eq!(model.requests().len(), 2);

    let outcome = panic::catch_unwind(AssertUnwindSafe(move || model.finish()));

    let message = panic_message(outcome.expect_err("finish() must panic on an extra request"));
    assert!(message.contains("request #2"), "{message}");
}

#[test]
fn harness_scripted_model_panics_on_a_connection_without_a_whole_request() {
    let model = ScriptedModel::start([]);

    let malformed = Response::parse(&exchange(&model, b"NOT-HTTP\r\n", false));
    assert_eq!(malformed.status, 400, "{}", malformed.body);
    assert!(
        malformed.body.contains("connection #1"),
        "{}",
        malformed.body
    );
    let cut_short = Response::parse(&exchange(
        &model,
        b"POST /chat/completions HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc",
        true,
    ));
    assert_eq!(cut_short.status, 400, "{}", cut_short.body);
    assert!(model.requests().is_empty());

    let outcome = panic::catch_unwind(AssertUnwindSafe(move || model.finish()));

    let message = panic_message(outcome.expect_err("finish() must panic on a broken request"));
    assert!(message.contains("connection #1"), "{message}");
    assert!(message.contains("connection #2"), "{message}");
}

#[test]
fn harness_scripted_model_cuts_and_drops_as_scripted() {
    let model = ScriptedModel::start([
        // `done()` after `cut()` is never sent: the connection closes at the cut.
        Stream::new().text("a").cut().done().into(),
        Stream::new().text("b").into(),
        Reply::Drop,
    ]);

    let cut = Response::parse(&post(&model, &json!({"messages": []})));
    assert_eq!(cut.status, 200, "{}", cut.body);
    assert!(!cut.complete, "a cut body must lack the final chunk");
    assert_eq!(data_payloads(&cut.body).len(), 1, "{}", cut.body);
    assert_eq!(streamed_text(&cut.body), "a", "{}", cut.body);
    assert!(cut.body.ends_with("\n\n"), "{:?}", cut.body);
    assert!(!cut.body.contains("[DONE]"), "{}", cut.body);

    // Without `finish()` or `done()` the body still ends with the final chunk.
    let early_end = Response::parse(&post(&model, &json!({"messages": []})));
    assert!(early_end.complete, "no final chunk: {}", early_end.body);
    assert_eq!(streamed_text(&early_end.body), "b", "{}", early_end.body);
    assert!(!early_end.body.contains("[DONE]"), "{}", early_end.body);

    let dropped = post(&model, &json!({"messages": []}));
    assert!(
        dropped.is_empty(),
        "a dropped connection must not answer: {:?}",
        String::from_utf8_lossy(&dropped)
    );

    assert_eq!(model.finish().len(), 3);
}

#[test]
fn harness_scripted_model_finish_releases_a_stalled_reply_and_a_paused_stream() {
    let model = ScriptedModel::start([
        Reply::status(503)
            .body("x".repeat(100))
            .stall_after(10)
            .into(),
        Stream::new()
            .pause(Duration::from_secs(600))
            .text("never sent")
            .into(),
    ]);
    let request = request_text(&model, &json!({"messages": []}));
    let mut stalled = connect(&model);
    stalled.write_all(request.as_bytes()).unwrap();
    read_until(&mut stalled, |received| {
        received
            .split_once("\r\n\r\n")
            .is_some_and(|(_, body)| body.len() == 10)
    });
    let mut paused = connect(&model);
    paused.write_all(request.as_bytes()).unwrap();
    read_until(&mut paused, |received| received.contains("\r\n\r\n"));
    assert!(
        held_open(&stalled),
        "the stalled reply must hold its connection"
    );
    assert!(
        held_open(&paused),
        "the paused stream must hold its connection"
    );

    // Both clients keep their connections open while `finish()` runs.
    let (finished, outcome) = mpsc::channel();
    let finisher = thread::spawn(move || finished.send(model.finish()).unwrap());
    let requests = match outcome.recv_timeout(EXCHANGE_LIMIT) {
        Ok(requests) => requests,
        Err(RecvTimeoutError::Timeout) => {
            panic!("finish() still runs {EXCHANGE_LIMIT:?} later: a held connection blocks it")
        }
        Err(RecvTimeoutError::Disconnected) => panic!(
            "finish() panicked: {}",
            panic_message(finisher.join().unwrap_err())
        ),
    };
    finisher.join().unwrap();
    assert_eq!(requests.len(), 2);

    // The model closed both connections without sending the rest.
    assert_eq!(read_rest(&mut stalled), "");
    let rest = read_rest(&mut paused);
    assert!(!rest.contains("never sent"), "{rest}");
}

#[test]
fn harness_runs_ignore_the_callers_risso_environment() {
    let env = TestEnv::new();
    let command = env.command();
    // What the command changes, by name as the platform compares names.
    let changes: HashMap<String, Option<OsString>> = command
        .get_envs()
        .map(|(name, value)| (env_key(name), value.map(OsStr::to_os_string)))
        .collect();
    let mut harness_values: Vec<(&str, OsString)> = vec![
        ("RISSO_HOME", env.home().into()),
        ("ORCA_HOME", env.home().into()),
        ("HOME", env.account().into()),
        ("NO_PROXY", "127.0.0.1,localhost".into()),
        ("RISSO_API_KEY", TEST_KEY.into()),
        ("RISSO_PRICING_URL", "off".into()),
    ];
    if cfg!(windows) {
        harness_values.push(("USERPROFILE", env.account().into()));
    }
    let is_harness_value = |key: &str| harness_values.iter().any(|(name, _)| env_key(name) == key);

    for (name, value) in &harness_values {
        assert_eq!(
            changes.get(&env_key(name)),
            Some(&Some(value.clone())),
            "{name}"
        );
    }
    for name in ["RISSO_HOME", "ORCA_HOME", "HOME"] {
        let value = changes[&env_key(name)].as_deref().unwrap();
        assert!(
            Path::new(value).starts_with(env.root()),
            "{name} = {value:?} is outside the test root {}",
            env.root().display()
        );
    }
    // Every variable of this process that could steer a run is removed or
    // replaced; none reaches the run as the caller set it.
    for (name, _) in std::env::vars_os() {
        if !steers_a_run(&name) {
            continue;
        }
        match changes.get(&env_key(&name)) {
            Some(None) => {}
            Some(Some(_)) if is_harness_value(&env_key(&name)) => {}
            Some(Some(value)) => panic!("the caller's {name:?} reaches the run as {value:?}"),
            None => panic!("the caller's {name:?} reaches the run: the harness leaves it as it is"),
        }
    }
    // And the harness sets no such variable beyond its own values.
    for (key, value) in &changes {
        assert!(
            value.is_none() || !steers_a_run(key) || is_harness_value(key),
            "the harness sets {key} = {value:?}"
        );
    }
    assert_eq!(command.get_current_dir(), Some(env.workspace().as_path()));
}

/// Whether a variable could steer a run away from what its test scripted:
/// Risso's and Orca's settings, DeepSeek's, the web search key and proxies.
fn steers_a_run(name: impl AsRef<OsStr>) -> bool {
    let name = name.as_ref().to_string_lossy().to_ascii_uppercase();
    ["RISSO_", "ORCA_", "DEEPSEEK_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "BRAVE_SEARCH_API_KEY",
        ]
        .contains(&name.as_str())
}

/// A variable's name as the platform compares names: Windows ignores case.
fn env_key(name: impl AsRef<OsStr>) -> String {
    let name = name.as_ref().to_string_lossy();
    if cfg!(windows) {
        name.to_ascii_uppercase()
    } else {
        name.into_owned()
    }
}

/// Sends one POST to `/chat/completions` with a JSON body and returns every
/// byte the scripted model wrote before it closed the connection.
fn post(model: &ScriptedModel, body: &Value) -> Vec<u8> {
    exchange(model, request_text(model, body).as_bytes(), false)
}

/// A POST of `body` to `/chat/completions`, with the headers the tests check.
fn request_text(model: &ScriptedModel, body: &Value) -> String {
    let body = body.to_string();
    format!(
        "POST /chat/completions HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer harness-key\r\nContent-Type: application/json\r\nX-Harness-Probe: Mixed-Case\r\nContent-Length: {}\r\n\r\n{body}",
        address(model),
        body.len()
    )
}

/// Writes `request`, closes the sending side when asked, and reads until the
/// scripted model closes the connection.
fn exchange(model: &ScriptedModel, request: &[u8], close_after_sending: bool) -> Vec<u8> {
    let mut connection = connect(model);
    connection.write_all(request).unwrap();
    if close_after_sending {
        connection.shutdown(Shutdown::Write).unwrap();
    }
    let mut response = Vec::new();
    connection
        .read_to_end(&mut response)
        .expect("read until the scripted model closes the connection");
    response
}

fn connect(model: &ScriptedModel) -> TcpStream {
    let connection = TcpStream::connect(address(model)).expect("connect to the scripted model");
    connection.set_read_timeout(Some(EXCHANGE_LIMIT)).unwrap();
    connection
}

fn address(model: &ScriptedModel) -> String {
    model
        .url()
        .strip_prefix("http://")
        .expect("an http URL")
        .to_owned()
}

/// Reads until `enough` holds for what arrived, and returns it.
fn read_until(connection: &mut TcpStream, enough: impl Fn(&str) -> bool) -> String {
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&received).into_owned();
        if enough(&text) {
            return text;
        }
        match connection.read(&mut buffer) {
            Ok(0) => panic!("the connection closed after {text:?}"),
            Ok(read) => received.extend_from_slice(&buffer[..read]),
            Err(error) => panic!("nothing more after {text:?}: {error}"),
        }
    }
}

/// Whether the connection is open with nothing to read, checked without
/// waiting.
fn held_open(connection: &TcpStream) -> bool {
    connection.set_nonblocking(true).unwrap();
    let peeked = connection.peek(&mut [0; 1]);
    connection.set_nonblocking(false).unwrap();
    matches!(peeked, Err(error) if error.kind() == ErrorKind::WouldBlock)
}

/// Reads until the scripted model closes the connection.
fn read_rest(connection: &mut TcpStream) -> String {
    let mut rest = Vec::new();
    connection
        .read_to_end(&mut rest)
        .expect("the scripted model closes the connection");
    String::from_utf8_lossy(&rest).into_owned()
}

struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    /// The body, with any chunked framing removed.
    body: String,
    /// False when a chunked body stopped before its final empty chunk.
    complete: bool,
}

impl Response {
    fn parse(bytes: &[u8]) -> Response {
        let text = std::str::from_utf8(bytes).expect("a UTF-8 response");
        let (head, body) = text
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("no response head in {text:?}"));
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap();
        let status = status_line
            .strip_prefix("HTTP/1.1 ")
            .and_then(|rest| rest.split(' ').next())
            .and_then(|code| code.parse().ok())
            .unwrap_or_else(|| panic!("bad status line {status_line:?}"));
        let headers = lines
            .map(|line| {
                let (name, value) = line.split_once(':').unwrap();
                (name.trim().to_ascii_lowercase(), value.trim().to_owned())
            })
            .collect();
        let mut response = Response {
            status,
            headers,
            body: body.to_owned(),
            complete: true,
        };
        if response.header("transfer-encoding") == Some("chunked") {
            (response.body, response.complete) = dechunk(body);
        }
        response
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }
}

/// The data of a chunked body, and whether its final empty chunk arrived.
fn dechunk(mut raw: &str) -> (String, bool) {
    let mut data = String::new();
    while let Some((size, rest)) = raw.split_once("\r\n") {
        let size =
            usize::from_str_radix(size, 16).unwrap_or_else(|_| panic!("bad chunk size {size:?}"));
        if size == 0 {
            return (data, rest == "\r\n");
        }
        let chunk = rest
            .get(..size)
            .unwrap_or_else(|| panic!("a chunk cut short: {rest:?}"));
        data.push_str(chunk);
        raw = rest[size..]
            .strip_prefix("\r\n")
            .unwrap_or_else(|| panic!("no line end after a chunk: {rest:?}"));
    }
    assert!(raw.is_empty(), "a chunk size cut short: {raw:?}");
    (data, false)
}

/// The payloads of the `data: ` lines of an SSE body, in order.
fn data_payloads(body: &str) -> Vec<&str> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .collect()
}

/// What each payload of an SSE body is: `delta`, `finish`, `usage` or `[DONE]`.
fn payload_kinds(body: &str) -> Vec<&'static str> {
    data_payloads(body)
        .into_iter()
        .map(|payload| {
            if payload == "[DONE]" {
                return "[DONE]";
            }
            let chunk: Value = serde_json::from_str(payload).expect("a JSON chunk");
            if chunk["usage"].is_object() {
                "usage"
            } else if chunk["choices"][0]["finish_reason"].is_string() {
                "finish"
            } else {
                "delta"
            }
        })
        .collect()
}

/// The `delta.content` pieces of an SSE body, joined.
fn streamed_text(body: &str) -> String {
    data_payloads(body)
        .into_iter()
        .filter(|payload| *payload != "[DONE]")
        .filter_map(|payload| {
            let chunk: Value = serde_json::from_str(payload).expect("a JSON chunk");
            chunk["choices"][0]["delta"]["content"]
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(message) => *message,
        Err(payload) => payload
            .downcast_ref::<&str>()
            .map_or_else(String::new, |message| (*message).to_owned()),
    }
}
