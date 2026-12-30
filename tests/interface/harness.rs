//! Self-tests of the test harness. The scripted model is checked over a raw
//! `TcpStream`, so these tests see the bytes on the wire, not the product.
//! An isolated run is checked through the `Command` it builds, before
//! anything starts, and the exec runner's failure paths through runs made by
//! hand. The web fakes are checked through `risso exec` so the tests cover
//! the features compiled into the binary.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use orca_tools::{TEST_BRAVE_ORIGIN, TEST_DEEPSEEK_WEB_ORIGIN, TEST_EXA_ORIGIN};
use serde_json::{Value, json};

use crate::risso::{ExecRun, TEST_KEY, TestEnv, is_scrubbed, parse_events};
use crate::scripted_model::{
    Reply, Request, ScriptedModel, Stream, answer, calls, panic_message, saved_result_tokens,
};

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
fn harness_scripted_model_computes_the_reply_from_the_current_request() {
    let model = ScriptedModel::start([
        answer("ready"),
        Reply::from_request(|request| {
            let prompt = request.json()["messages"][0]["content"].as_str().unwrap();
            let result = request.last_tool_content().unwrap();
            answer(&format!("{prompt}: {result}"))
        }),
    ]);
    let first = json!({"messages": [{"role": "user", "content": "list files"}]});
    let response = Response::parse(&post(&model, &first));
    assert_eq!(streamed_text(&response.body), "ready");

    // Carry the recorded prompt forward, just as a client sends the history
    // back with a tool result that only the second request contains.
    let mut follow_up = model.requests()[0].json().clone();
    follow_up["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role": "tool", "content": "notes.txt"}));
    let response = Response::parse(&post(&model, &follow_up));
    assert_eq!(streamed_text(&response.body), "list files: notes.txt");
    assert_eq!(model.finish()[1].json(), &follow_up);
}

#[test]
fn harness_scripted_model_reports_a_panicking_reply() {
    let model = ScriptedModel::start([
        answer("ready"),
        Reply::from_request(|_| panic!("script failed")),
        answer("next"),
    ]);
    let body = json!({"messages": []});
    let first = Response::parse(&post(&model, &body));
    assert_eq!(streamed_text(&first.body), "ready");

    let problem = "the reply computed for request #2 panicked: script failed";
    let failed = Response::parse(&post(&model, &body));
    assert_eq!(failed.status, 400, "{}", failed.body);
    assert_eq!(failed.body, format!("scripted model: {problem}"));
    let next = Response::parse(&post(&model, &body));
    assert_eq!(streamed_text(&next.body), "next");

    let outcome = panic::catch_unwind(AssertUnwindSafe(move || model.finish()));
    let message = panic_message(outcome.expect_err("finish() must report the panic"));
    assert_eq!(message.matches(problem).count(), 1, "{message}");
    assert!(!message.contains("was never played"), "{message}");
    assert!(!message.contains("no reply for"), "{message}");
    assert!(!message.contains("thread(s) panicked"), "{message}");
}

fn request(messages: Value) -> Request {
    Request {
        method: "POST".into(),
        path: "/chat/completions".into(),
        headers: Vec::new(),
        body: Some(json!({"messages": messages})),
        multipart: None,
        received: Instant::now(),
        received_unix_ms: 0,
    }
}

#[test]
fn harness_poll_until_enforces_the_deadline_even_on_the_final_poll() {
    // Drive the computed replies directly so the two request timestamps can
    // straddle the exact deadline without spending 30 seconds on a timeout.
    for (elapsed_ms, finished) in [(29_999, true), (30_000, true), (30_001, false)] {
        let reply = Reply::poll_until(
            "completion",
            move |_, attempt| (attempt == 1 || !finished).then_some(Reply::Drop),
            Reply::Hold,
        );
        let mut observation = request(json!([]));
        let Reply::FromRequest(first) = reply else {
            panic!("expected a computed poll");
        };
        let (Reply::Drop, Some(Reply::FromRequest(second))) = first(&observation) else {
            panic!("expected a second poll");
        };
        observation.received += Duration::from_millis(elapsed_ms);
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| second(&observation)));
        if elapsed_ms < 30_000 {
            assert!(matches!(outcome, Ok((Reply::Hold, None))));
        } else {
            let Err(payload) = outcome else {
                panic!("accepted a poll at {elapsed_ms} ms (finished: {finished})");
            };
            assert_eq!(
                panic_message(payload),
                "timed out after 30s waiting for completion (2 polls)"
            );
        }
    }
}

#[test]
fn harness_request_reads_the_latest_tool_result_and_saved_path() {
    let notice = "preview\n\n[42 bytes omitted. The full result is saved at /a folder/one;two.txt; \
                  read it with read_file using unit=bytes, offset and limit, or search it with grep.]";
    let envelope = json!({"task_id": "task-2", "next_cursor": 8000});
    let bash = request(json!([
        {"role": "tool", "content": r#"{"task_id":"task-1"}"#},
        {"role": "tool", "content": envelope.to_string()},
        {"role": "user", "content": notice}
    ]));
    assert_eq!(bash.last_tool_json(), Some(envelope));
    assert_eq!(bash.saved_result_path(), None);

    let saved = request(json!([
        {"role": "tool", "content": r#"{"task_id":"task-1"}"#},
        {"role": "tool", "content": notice},
        {"role": "tool", "content": "page one"},
        {"role": "assistant", "content": "The full result is saved at /wrong;"}
    ]));
    assert_eq!(saved.last_tool_content(), Some("page one"));
    assert_eq!(saved.last_tool_json(), None);
    assert_eq!(saved.saved_result_path(), Some("/a folder/one;two.txt"));

    for malformed in [
        "[12 bytes omitted. The full result is saved at /broken; read it with read_file.]",
        "[12 bytes omitted. The full result is saved at /cut-off",
    ] {
        let newer = request(json!([
            {"role": "tool", "content": notice},
            {"role": "tool", "content": malformed}
        ]));
        assert_eq!(newer.saved_result_path(), None, "{malformed}");
    }
}

#[test]
fn harness_saved_results_count_ordinary_cl100k_tokens() {
    assert_eq!(saved_result_tokens("お誕生日おめでとう"), 9);
    assert_eq!(saved_result_tokens("<|endoftext|>"), 7);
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
fn harness_scripted_model_holds_without_headers_until_drop() {
    let (recorded, received) = mpsc::channel();
    let model = ScriptedModel::start([Reply::from_request(move |_| {
        recorded.send(()).unwrap();
        Reply::Hold
    })]);
    let mut client = connect(&model);
    let request = request_text(&model, &json!({"messages": []}));
    client.write_all(request.as_bytes()).unwrap();
    received
        .recv_timeout(EXCHANGE_LIMIT)
        .expect("request recorded");

    client
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let error = client
        .read(&mut [0; 1])
        .expect_err("a held request must neither answer nor close");
    assert!(
        matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        "{error}"
    );

    client.set_read_timeout(Some(EXCHANGE_LIMIT)).unwrap();
    drop(model);
    assert_eq!(read_rest(&mut client), "");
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
fn harness_web_fetch_returns_a_local_http_page_to_the_model() {
    let env = TestEnv::new();
    let page = ScriptedModel::start([Reply::status(200)
        .header("Content-Type", "text/plain")
        .body("Text from the local page")
        .into()]);
    let args = json!({"url": format!("{}/page", page.url())});
    let model = ScriptedModel::start([
        calls(&[("c1", "web_fetch", &args.to_string())]),
        answer("read"),
    ]);

    env.exec(&model)
        .prompt("Read the page.")
        .run()
        .expect(0, "success");

    let requests = model.finish();
    let result = requests[1].last_tool_content().expect("web_fetch result");
    assert!(result.contains("Text from the local page"), "{result}");
    let fetched = page.finish();
    assert_eq!(fetched[0].method, "GET");
    assert_eq!(fetched[0].path, "/page");
}

#[test]
fn harness_web_search_defaults_to_the_local_exa_refuser() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        calls(&[("c1", "web_search", r#"{"query":"local search"}"#)]),
        answer("done"),
    ]);

    env.exec(&model)
        .prompt("Search.")
        .run()
        .expect(0, "success");

    let searches = env.search_refuser.finish();
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].method, "POST");
    assert_eq!(searches[0].path, "/mcp");
    assert_eq!(
        searches[0].json()["params"]["arguments"]["query"],
        "local search"
    );
    let requests = model.finish();
    let result = requests[1].last_tool_content().expect("web_search result");
    assert!(result.contains("Exa search failed with 503"), "{result}");
}

#[test]
fn harness_web_search_uses_the_scripted_deepseek_origin() {
    let env = TestEnv::new();
    let deepseek = ScriptedModel::start([Reply::status(200)
        .body(
            json!({"results": [{"title": "Local hit", "url": "http://127.0.0.1/result"}]})
                .to_string(),
        )
        .into()]);
    let model = ScriptedModel::start([
        calls(&[("c1", "web_search", r#"{"query":"local search"}"#)]),
        answer("done"),
    ]);

    env.exec(&model)
        .env(TEST_DEEPSEEK_WEB_ORIGIN, deepseek.url())
        .prompt("Search.")
        .run()
        .expect(0, "success");

    let searches = deepseek.finish();
    assert_eq!(searches[0].method, "POST");
    assert_eq!(searches[0].path, "/v1/tools/search");
    assert_eq!(searches[0].json()["query"], "local search");
    assert!(env.search_refuser.finish().is_empty());
    let requests = model.finish();
    let result = requests[1].last_tool_content().expect("web_search result");
    assert!(result.contains("Local hit"), "{result}");
}

#[test]
fn harness_web_search_rejects_malformed_exa_origins() {
    for host in ["localhost", "127.0.0.1"] {
        let env = TestEnv::new();
        let malformed = if host == "localhost" {
            let refuser_url = env.search_refuser.url();
            let port = refuser_url.rsplit(':').next().expect("search refuser port");
            format!("http://{host}:{port}")
        } else {
            "http://127.0.0.1:0".to_owned()
        };
        let model = ScriptedModel::start([calls(&[(
            "c1",
            "web_search",
            r#"{"query":"local search"}"#,
        )])]);

        let run = env
            .exec(&model)
            .env(TEST_EXA_ORIGIN, &malformed)
            .prompt("Search.")
            .run();
        run.expect(1, "failed");
        let tool_error = run
            .events_of("tool.call.completed")
            .last()
            .and_then(|event| event["payload"]["error"].as_str())
            .expect("failed web_search tool result");
        assert!(tool_error.contains(TEST_EXA_ORIGIN), "{tool_error}");
        let failure = run.completed()["terminal"]["failed"]["message"]
            .as_str()
            .expect("failed completion message");
        assert!(failure.contains(TEST_EXA_ORIGIN), "{failure}");

        assert_eq!(model.finish().len(), 1);
        assert!(env.search_refuser.finish().is_empty());
    }
}

#[test]
fn harness_web_search_uses_the_brave_origin_override() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        calls(&[("c1", "web_search", r#"{"query":"local search"}"#)]),
        answer("done"),
    ]);

    env.exec(&model)
        .env("BRAVE_SEARCH_API_KEY", "test-brave-key")
        .prompt("Search.")
        .run()
        .expect(0, "success");

    let searches = env.search_refuser.finish();
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].method, "GET");
    assert_eq!(
        searches[0].path.split('?').next(),
        Some("/res/v1/web/search")
    );
    let requests = model.finish();
    let result = requests[1].last_tool_content().expect("web_search result");
    assert!(
        result.contains("web search request failed with 503"),
        "{result}"
    );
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
        ("GIT_CONFIG_GLOBAL", env.account().join(".gitconfig").into()),
        (
            "GIT_CONFIG_SYSTEM",
            env.account().join("gitconfig-system").into(),
        ),
        ("XDG_CONFIG_HOME", env.account().join(".config").into()),
        ("NO_PROXY", "127.0.0.1,localhost".into()),
        ("RISSO_API_KEY", TEST_KEY.into()),
        ("RISSO_PRICING_URL", "off".into()),
        (TEST_BRAVE_ORIGIN, env.search_refuser.url().into()),
        (TEST_EXA_ORIGIN, env.search_refuser.url().into()),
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
    for name in [
        "RISSO_HOME",
        "ORCA_HOME",
        "HOME",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "XDG_CONFIG_HOME",
    ] {
        let value = changes[&env_key(name)].as_deref().unwrap();
        assert!(
            Path::new(value).starts_with(env.root()),
            "{name} = {value:?} is outside the test root {}",
            env.root().display()
        );
    }
    assert!(
        std::fs::read(env.account().join("gitconfig-system"))
            .unwrap()
            .is_empty()
    );
    assert!(
        std::fs::read(env.account().join(".config/git/ignore"))
            .unwrap()
            .is_empty()
    );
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

// Keep this list independent of the product's Git guard. The first group is
// from git rev-parse --local-env-vars, the last three locate ignore rules.
const GIT_VARIABLES: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "XDG_CONFIG_HOME",
];

/// Whether a variable could steer a run away from what its test scripted.
fn steers_a_run(name: impl AsRef<OsStr>) -> bool {
    let name = name.as_ref().to_string_lossy().to_ascii_uppercase();
    ["RISSO_", "ORCA_", "DEEPSEEK_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || GIT_VARIABLES.contains(&name.as_str())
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

#[test]
fn harness_scrub_covers_prefixes_proxies_search_and_git_in_any_case() {
    // A fixed list: `harness_runs_ignore_the_callers_risso_environment` checks
    // only the variables this process happens to have, and CI sets none.
    for name in [
        "RISSO_HOME",
        "risso_api_key",
        "ORCA_HOME",
        "Orca_Model",
        "DEEPSEEK_API_KEY",
        "deepseek_base_url",
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
        "BRAVE_SEARCH_API_KEY",
        "brave_search_api_key",
        "Git_Work_Tree",
        "git_config_global",
        "xdg_config_home",
    ]
    .into_iter()
    .chain(GIT_VARIABLES.iter().copied())
    {
        assert!(
            is_scrubbed(OsStr::new(name)),
            "the caller's {name} would reach a run"
        );
    }
    for name in [
        "PATH",
        "HOME",
        "GIT_CONFIG_NOSYSTEM",
        "XDG_DATA_HOME",
        "USERPROFILE",
    ] {
        assert!(
            !is_scrubbed(OsStr::new(name)),
            "the scrub must leave {name} alone"
        );
    }
}

#[test]
fn harness_scrub_removes_or_replaces_only_the_matching_injected_variables() {
    let env = TestEnv::new();
    let names = [
        "risso_model",
        "PATH",
        "Orca_Home",
        "DEEPSEEK_API_KEY",
        "https_proxy",
        "SystemRoot",
        "BRAVE_SEARCH_API_KEY",
        "Git_Index_File",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "XDG_CONFIG_HOME",
    ];
    let variables = names.map(|name| (OsString::from(name), OsString::from("caller")));
    let command = env.workspace_command("git", variables);
    let changes: HashMap<_, _> = command
        .get_envs()
        .map(|(name, value)| (env_key(name), value))
        .collect();
    for name in names {
        let key = env_key(name);
        match name {
            "PATH" | "SystemRoot" => assert!(!changes.contains_key(&key), "must inherit {name}"),
            "GIT_CONFIG_GLOBAL" => assert_eq!(
                changes[&key],
                Some(env.account().join(".gitconfig").as_os_str())
            ),
            "GIT_CONFIG_SYSTEM" => assert_eq!(
                changes[&key],
                Some(env.account().join("gitconfig-system").as_os_str())
            ),
            "XDG_CONFIG_HOME" => assert_eq!(
                changes[&key],
                Some(env.account().join(".config").as_os_str())
            ),
            _ => assert_eq!(changes.get(&key), Some(&None), "must remove {name}"),
        }
    }
}

#[test]
fn harness_expect_reports_the_events_and_stderr_on_a_wrong_code_or_status() {
    let run = failed_run();
    run.expect(1, "failed");

    for (code, status) in [(0, "failed"), (1, "success")] {
        let message = panic_message(
            panic::catch_unwind(AssertUnwindSafe(|| run.expect(code, status)))
                .expect_err("expect() must panic on a wrong code or status"),
        );
        assert!(
            message.contains(&format!(
                "expected exit code {code} and status {status:?}, got Some(1) and Some(\"failed\")"
            )),
            "{message}"
        );
        assert!(message.contains("exit code: 1\n"), "{message}");
        assert!(
            message.contains("event types (3 events): session.started, error, session.completed\n"),
            "{message}"
        );
        assert!(message.contains("\"status\": \"failed\""), "{message}");
        assert!(
            message.contains("stderr:\nfirst stderr line\nlast stderr line\n"),
            "{message}"
        );
    }
}

#[test]
fn harness_completed_requires_session_completed_to_be_the_last_event() {
    let mut run = failed_run();
    assert_eq!(run.completed()["status"], "failed");
    assert_eq!(run.status(), "failed");

    run.events.push(event(
        "assistant.message.delta",
        json!({"text": "after the end"}),
    ));
    let completed = panic_message(
        panic::catch_unwind(AssertUnwindSafe(|| {
            run.completed();
        }))
        .expect_err("completed() must panic when session.completed is not the last event"),
    );
    assert!(
        completed.contains("the run's last event is not session.completed"),
        "{completed}"
    );
    assert!(
        completed.contains("session.completed, assistant.message.delta\n"),
        "{completed}"
    );
    let status = panic_message(
        panic::catch_unwind(AssertUnwindSafe(|| {
            run.status();
        }))
        .expect_err("status() must panic when session.completed is not the last event"),
    );
    assert!(
        status.contains("the run's last event is not session.completed"),
        "{status}"
    );

    // Text output has no events; the message shows its stdout instead.
    let text = ExecRun {
        code: Some(0),
        stdout: "assistant: hello\nstatus: success\n".to_owned(),
        stderr: String::new(),
        events: Vec::new(),
    };
    let message = panic_message(
        panic::catch_unwind(AssertUnwindSafe(|| {
            text.completed();
        }))
        .expect_err("completed() must panic without events"),
    );
    assert!(
        message.contains("no events; stdout:\nassistant: hello\nstatus: success\n"),
        "{message}"
    );
}

#[test]
fn harness_message_text_requires_text_in_every_delta() {
    let mut run = failed_run();
    let deltas = [
        event("assistant.message.delta", json!({"text": "Hel"})),
        event("assistant.reasoning.delta", json!({"text": "Thinking"})),
        event("assistant.message.delta", json!({"text": "lo"})),
    ];
    run.events.splice(1..1, deltas);
    assert_eq!(run.message_text(), "Hello");
    assert_eq!(run.reasoning_text(), "Thinking");

    run.events.insert(
        2,
        event(
            "assistant.message.delta",
            json!({"content": "no text field"}),
        ),
    );
    let message = panic_message(
        panic::catch_unwind(AssertUnwindSafe(|| run.message_text()))
            .expect_err("a message delta without text must fail message_text()"),
    );
    assert!(
        message.contains("assistant.message.delta without a payload.text string"),
        "{message}"
    );
    assert!(message.contains("no text field"), "{message}");
}

#[test]
fn harness_error_messages_lists_the_error_events_in_order() {
    let mut run = failed_run();
    assert_eq!(run.error_messages(), ["the model refused the key"]);

    // Only `error` events count, and the new one comes first.
    run.events.splice(
        1..1,
        [
            event("subagent.completed", json!({"message": "not an error"})),
            event("error", json!({"message": "the first error"})),
        ],
    );
    assert_eq!(
        run.error_messages(),
        ["the first error", "the model refused the key"]
    );

    run.events
        .insert(1, event("error", json!({"code": "no message field"})));
    let message = panic_message(
        panic::catch_unwind(AssertUnwindSafe(|| run.error_messages()))
            .expect_err("an error event without a message must fail error_messages()"),
    );
    assert!(
        message.contains("error without a payload.message string"),
        "{message}"
    );
    assert!(message.contains("no message field"), "{message}");
}

#[test]
fn harness_retries_lists_the_retry_payloads_in_order() {
    let mut run = failed_run();
    assert!(run.retries().is_empty(), "{:?}", run.retries());

    // Only `provider.retry` events count, each as its payload, in order.
    run.events.splice(
        1..1,
        [
            event("provider.retry", json!({"attempt": 1})),
            event("error", json!({"message": "not a retry"})),
            event("provider.retry", json!({"attempt": 2})),
        ],
    );
    assert_eq!(
        run.retries(),
        [&json!({"attempt": 1}), &json!({"attempt": 2})]
    );
}

#[test]
fn harness_jsonl_lines_must_be_event_objects() {
    let first = r#"{"type":"session.started","payload":{}}"#;
    let last = r#"{"type":"session.completed","payload":{"status":"success"}}"#;
    let events = parse_events("risso exec", &format!("{first}\n{last}\n"), "");
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["payload"]["status"], "success");

    for (line, problem) in [
        ("not json", "invalid JSON"),
        ("", "invalid JSON"),
        ("42", "not an object with a string `type`"),
        (r#""session.started""#, "not an object with a string `type`"),
        (r#"{"payload":{}}"#, "not an object with a string `type`"),
        (
            r#"{"type":7,"payload":{}}"#,
            "not an object with a string `type`",
        ),
    ] {
        let stdout = format!("{first}\n{line}\n{last}\n");
        let message = panic_message(
            panic::catch_unwind(AssertUnwindSafe(|| {
                parse_events("risso exec", &stdout, "why it went wrong\n")
            }))
            .expect_err("a line that is not an event must fail the run"),
        );
        assert!(
            message.contains(&format!(
                "risso exec: stdout line 2 is not a JSONL event ({problem}"
            )),
            "{message}"
        );
        assert!(
            message.contains(&format!(":\n{line}\nstderr:\n")),
            "{message}"
        );
        assert!(message.contains("why it went wrong"), "{message}");
    }
}

/// A run as `Exec::run` returns it: exit code 1, three events ending with a
/// failed `session.completed`, and two lines on stderr.
fn failed_run() -> ExecRun {
    let events = vec![
        event("session.started", json!({})),
        event("error", json!({"message": "the model refused the key"})),
        event(
            "session.completed",
            json!({"status": "failed", "terminal": {"failed": {"message": "the model refused the key"}}}),
        ),
    ];
    ExecRun {
        code: Some(1),
        stdout: events.iter().map(|event| format!("{event}\n")).collect(),
        stderr: "first stderr line\nlast stderr line\n".to_owned(),
        events,
    }
}

/// A JSONL event as `risso exec` writes it.
fn event(kind: &str, payload: Value) -> Value {
    json!({
        "version": "1",
        "run_id": "run-harness",
        "seq": 0,
        "timestamp_ms": 0,
        "type": kind,
        "payload": payload,
    })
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
