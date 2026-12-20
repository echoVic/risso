//! Self-tests of the test harness. The scripted model is checked over a raw
//! `TcpStream`, so these tests see the bytes on the wire, not the product.

use std::any::Any;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::scripted_model::{Reply, ScriptedModel, Stream, answer};

/// How long one exchange may take before the test fails instead of hanging.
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

    let outcome = panic::catch_unwind(AssertUnwindSafe(move || model.finish()));

    let message = panic_message(outcome.expect_err("finish() must panic on an extra request"));
    assert!(message.contains("request #2"), "{message}");
}

#[test]
fn harness_scripted_model_cuts_and_drops_as_scripted() {
    // `done()` after `cut()` is never sent: the connection closes at the cut.
    let model = ScriptedModel::start([Stream::new().text("a").cut().done().into(), Reply::Drop]);

    let cut = Response::parse(&post(&model, &json!({"messages": []})));
    assert_eq!(cut.status, 200, "{}", cut.body);
    assert_eq!(data_payloads(&cut.body).len(), 1, "{}", cut.body);
    assert_eq!(streamed_text(&cut.body), "a", "{}", cut.body);
    assert!(cut.body.ends_with("\n\n"), "{:?}", cut.body);
    assert!(!cut.body.contains("[DONE]"), "{}", cut.body);

    let dropped = post(&model, &json!({"messages": []}));
    assert!(
        dropped.is_empty(),
        "a dropped connection must not answer: {:?}",
        String::from_utf8_lossy(&dropped)
    );

    assert_eq!(model.finish().len(), 2);
}

/// Sends one POST to `/chat/completions` with a JSON body and returns every
/// byte the scripted model wrote before it closed the connection.
fn post(model: &ScriptedModel, body: &Value) -> Vec<u8> {
    let url = model.url();
    let address = url.strip_prefix("http://").expect("an http URL");
    let mut connection = TcpStream::connect(address).expect("connect to the scripted model");
    connection.set_read_timeout(Some(EXCHANGE_LIMIT)).unwrap();
    let body = body.to_string();
    let request = format!(
        "POST /chat/completions HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer harness-key\r\nContent-Type: application/json\r\nX-Harness-Probe: Mixed-Case\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    connection.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    connection
        .read_to_end(&mut response)
        .expect("read until the scripted model closes the connection");
    response
}

struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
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
        Response {
            status,
            headers,
            body: body.to_owned(),
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }
}

/// The payloads of the `data: ` lines of an SSE body, in order.
fn data_payloads(body: &str) -> Vec<&str> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data: "))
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
