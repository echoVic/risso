//! MODEL: talking to the model service. The cases are in
//! `docs/testing/cases/01-model.md`.

use std::time::Duration;

use serde_json::{Value, json};

use crate::inspect::messages;
use crate::risso::{ExecRun, TestEnv};
use crate::scripted_model::{Reply, Request, ScriptedModel, Stream, answer, calls};
use crate::turn::{READ_README, rejected_key};

#[test]
fn model_e_001_streamed_pieces_join_in_order() {
    const REASONING: &str = "推理";
    const TEXT: &str = "你好，世界 🌏";
    let env = TestEnv::new();
    // DeepSeek's framing: a keep-alive comment while the request queues, then
    // CRLF line ends. Each piece is a chunk of its own: the reasoning is cut
    // between its two characters, the text between 世 and 界 and before the
    // emoji.
    let model = ScriptedModel::start([Stream::new()
        .keep_alive()
        .reasoning("推")
        .reasoning("理")
        .crlf()
        .text("你好，世")
        .text("界 ")
        .text("🌏")
        .finish("stop")
        .done()
        .into()]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(0, "success");
    assert_eq!(run.reasoning_text(), REASONING);
    assert_eq!(run.message_text(), TEXT);
    let completed = run.events_of("model.response.completed");
    assert_eq!(completed.len(), 1, "{completed:#?}");
    let payload = &completed[0]["payload"];
    assert_eq!(
        payload["assistant_reasoning"], REASONING,
        "the completed response's reasoning: {payload:#}"
    );
    assert_eq!(
        payload["assistant_content"], TEXT,
        "the completed response's text: {payload:#}"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn model_e_002_a_pause_mid_reply_does_not_cut_it() {
    // JSONL merges the text deltas that come within a second of the first, so
    // the pause is twice that: a busy runner has a second of slack.
    const PAUSE: Duration = Duration::from_millis(2000);
    let env = TestEnv::new();
    let model = ScriptedModel::start([Stream::new()
        .text("part-1")
        .pause(PAUSE)
        .text("part-2")
        .finish("stop")
        .done()
        .into()]);

    let run = env.exec(&model).prompt("Say two parts.").run();

    run.expect(0, "success");
    assert_eq!(run.message_text(), "part-1part-2");
    // Risso took the part before the pause in first: two events stamped at
    // least a second apart. JSONL writes the first line only when the second
    // part arrives, so the stamps tell, not the write times. A product that
    // held the reply back until its end would put out one event, or two
    // stamped at the same time.
    let deltas = run.events_of("assistant.message.delta");
    let texts: Vec<&str> = deltas
        .iter()
        .map(|event| event["payload"]["text"].as_str().unwrap_or("<no text>"))
        .collect();
    assert_eq!(
        texts,
        ["part-1", "part-2"],
        "the text before the pause and the text after it must be two events"
    );
    let stamp = |event: &Value| {
        event["timestamp_ms"]
            .as_u64()
            .unwrap_or_else(|| panic!("an event without a timestamp_ms: {event}"))
    };
    let gap = stamp(deltas[1]).saturating_sub(stamp(deltas[0]));
    assert!(
        gap >= 1000,
        "the text after the pause came out {gap} ms after the text before it, less than a second"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
    // A lower bound, from the arrival of the request to the end of the run: the
    // run cannot end before the reply does, and the reply holds its pause. So
    // the pause happened, in the middle of what the run took in.
    let waited = requests[0].received.elapsed();
    assert!(
        waited >= PAUSE,
        "the run ended {waited:?} after its request arrived, less than the {PAUSE:?} the reply \
         paused for"
    );
}

#[test]
fn model_e_003_transient_statuses_are_retried() {
    // 429 is a rate limit, 500 and 503 server errors, 522 a gateway's.
    const STATUSES: [u16; 4] = [429, 500, 503, 522];
    let env = TestEnv::new();
    let mut replies: Vec<Reply> = Vec::new();
    for status in STATUSES {
        // `Retry-After: 0` makes the retry immediate.
        replies.push(Reply::status(status).header("Retry-After", "0").into());
        replies.push(answer("recovered"));
    }
    let model = ScriptedModel::start(replies);

    for (index, status) in STATUSES.into_iter().enumerate() {
        let run = env.exec(&model).prompt("Say hello.").run();

        run.expect(0, "success");
        let reported = run.retries();
        assert_eq!(
            reported.len(),
            1,
            "after the status {status} the run must report one retry: {reported:#?}"
        );
        // Each run sends the request that met the status, then the retry.
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            2 * (index + 1),
            "the run for the status {status} must send two requests; all requests so far: \
             {requests:#?}"
        );
    }
    model.finish();
}

#[test]
fn model_e_004_a_stream_cut_before_any_output_is_resent() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        // Run A: a `200` with an empty body: no data, no finish reason and no
        // `[DONE]`.
        Stream::new().into(),
        answer("after-cut"),
        // Run B: a `200` whose connection breaks before any data.
        Stream::new().cut().into(),
        answer("after-cut"),
    ]);

    for (index, what) in [
        "the stream ends cleanly before any data",
        "the connection breaks before any data",
    ]
    .into_iter()
    .enumerate()
    {
        let run = env.exec(&model).prompt("Say hello.").run();

        run.expect(0, "success");
        let text = run.message_text();
        assert!(
            text.ends_with("after-cut"),
            "when {what}: the message text does not end with the answer of the second reply: \
             {text:?}"
        );
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            2 * (index + 1),
            "when {what}: the run must send the request that was cut and the resend: \
             {requests:#?}"
        );
    }
    model.finish();
}

#[test]
fn model_e_005_a_stream_cut_after_some_text_is_retried() {
    const PARTIAL: &str = "partial-xyz";
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        // Run A: the text arrives, then the stream ends cleanly, with no
        // finish reason and no `[DONE]`.
        Stream::new().text(PARTIAL).into(),
        calls(&[("c1", "read_file", READ_README)]),
        answer("done-a"),
        // Run B: the text arrives, then the connection breaks.
        Stream::new().text(PARTIAL).cut().into(),
        calls(&[("c1", "read_file", READ_README)]),
        answer("done-b"),
    ]);

    for (what, first) in [
        ("the stream ended cleanly after the text", 0),
        ("the connection broke after the text", 3),
    ] {
        let run = env.exec(&model).prompt("Read README.md.").run();

        run.expect(0, "success");
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            first + 3,
            "when {what}: the run must send the cut reply's request, the retry and the one after \
             the tool: {requests:#?}"
        );
        assert_only_the_retried_reply_stays(&requests[first + 2], PARTIAL, what);
    }
    model.finish();
}

#[test]
fn model_e_006_a_tool_call_in_a_cut_stream_is_not_run() {
    let env = TestEnv::new();
    let cut = json!({ "path": "cut.txt", "content": "from the cut reply" }).to_string();
    let kept = json!({ "path": "ok.txt", "content": "from the retried reply" }).to_string();
    let model = ScriptedModel::start([
        // A whole call, and then the stream ends cleanly before its finish
        // reason and `[DONE]`.
        Stream::new().tool_call("c-cut", "write_file", &cut).into(),
        calls(&[("c-ok", "write_file", &kept)]),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Write the file.").run();

    run.expect(0, "success");
    assert_eq!(env.read("ok.txt"), "from the retried reply");
    assert!(
        !env.exists("cut.txt"),
        "the call of the cut stream ran: cut.txt exists"
    );
    let requested: Vec<&str> = run
        .events_of("tool.call.requested")
        .iter()
        .map(|event| event["payload"]["id"].as_str().unwrap_or("<no id>"))
        .collect();
    assert_eq!(
        requested,
        ["c-ok"],
        "only the retried reply's call is requested"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{requests:#?}");
    // Nor does the conversation after the retry hold the cut reply's call.
    let mentioned: Vec<&Value> = messages(&requests[2])
        .iter()
        .filter(|message| message.to_string().contains("c-cut"))
        .collect();
    assert!(
        mentioned.is_empty(),
        "the request after the retry mentions the cut reply's call: {mentioned:#?}"
    );
}

#[test]
fn model_e_007_a_dropped_connection_is_retried() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([Reply::Drop, answer("after-drop")]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
}

#[test]
fn model_e_008_an_error_chunk_is_retried_with_deepseeks_reason() {
    let env = TestEnv::new();
    // What DeepSeek sends for a generation it fails after the stream has
    // started: one chunk with the error and the usage billed so far, no choices
    // and no `[DONE]` after it. This attempt bills 500 input and 20 output
    // tokens, and the answer's usage, 100 and 10, comes on top.
    let error_chunk = format!(
        "data: {}",
        json!({
            "error": { "type": "api_error", "message": "upstream overloaded" },
            "usage": {
                "prompt_tokens": 500,
                "completion_tokens": 20,
                "total_tokens": 520,
                "prompt_cache_hit_tokens": 0,
                "prompt_cache_miss_tokens": 500,
            },
        })
    );
    let model = ScriptedModel::start([
        // Run A: the error chunk is the first data of the stream.
        Stream::new().raw(&error_chunk).into(),
        answer("recovered"),
        // Run B: the reply has started, with reasoning and the first words of
        // the answer, when the error chunk comes. DeepSeek's usual failure in
        // the middle of a reply.
        Stream::new()
            .reasoning("thinking")
            .text("partial")
            .raw(&error_chunk)
            .into(),
        answer("recovered"),
    ]);

    for (index, what) in [
        "is the first data of the stream",
        "comes after reasoning and text",
    ]
    .into_iter()
    .enumerate()
    {
        let run = env.exec(&model).prompt("Say hello.").run();

        run.expect(0, "success");
        let reported = run.retries();
        assert!(
            reported.iter().any(|retry| retry["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("upstream overloaded"))),
            "when the error chunk {what}: no retry gives DeepSeek's reason, `upstream \
             overloaded`: {reported:#?}"
        );
        // The last `usage.updated` holds the totals of the run.
        let updates = run.events_of("usage.updated");
        let Some(last) = updates.last() else {
            panic!("when the error chunk {what}: the run reported no usage.updated event");
        };
        let totals = &last["payload"];
        assert_eq!(
            totals["input_tokens"], 600,
            "when the error chunk {what}: the input tokens of both attempts: {totals:#}"
        );
        assert_eq!(
            totals["output_tokens"], 30,
            "when the error chunk {what}: the output tokens of both attempts: {totals:#}"
        );
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            2 * (index + 1),
            "when the error chunk {what}: the run must send the request that failed and the \
             retry: {requests:#?}"
        );
    }
    model.finish();
}

#[test]
fn model_e_009_an_empty_reply_is_asked_again_once() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        // Run A: a reply with nothing in it.
        Stream::new().finish("stop").done().into(),
        answer("after-empty"),
        // Run B: a reply with reasoning and nothing else.
        Stream::new()
            .reasoning("thinking and no answer")
            .finish("stop")
            .done()
            .into(),
        answer("after-reasoning"),
    ]);

    for (index, what) in ["an empty reply", "a reply of reasoning only"]
        .into_iter()
        .enumerate()
    {
        let run = env.exec(&model).prompt("Say hello.").run();

        run.expect(0, "success");
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            2 * (index + 1),
            "after {what} the run must ask the model once more: {requests:#?}"
        );
    }
    model.finish();
}

#[test]
fn model_e_010_a_stalled_error_body_does_not_hold_the_retry() {
    let env = TestEnv::new();
    // The head promises 100 bytes, 10 arrive and the connection stays open: a
    // run that waits for the rest of the body is stopped by the harness's 60 s
    // limit before it retries. How long the product may wait, 250 ms, is
    // MODEL-U-011's: a test here cannot bound the time.
    let model = ScriptedModel::start([
        Reply::status(503)
            .header("Retry-After", "0")
            .body("x".repeat(100))
            .stall_after(10)
            .into(),
        answer("recovered"),
    ]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(0, "success");
    let reported = run.retries();
    assert_eq!(reported.len(), 1, "{reported:#?}");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
}

#[test]
fn model_e_011_persistent_503_fails_after_five_sends() {
    let env = TestEnv::new();
    // A service that stays down. `Retry-After: 0` makes every retry immediate.
    // A turn sends at most five requests, so a run that sent fewer leaves a
    // reply unplayed and a run that sent more finds no reply for the sixth.
    // The request id has no `503` in it: the error must carry the status as
    // well, and a fragment found inside the id would not show that.
    let model = ScriptedModel::start((0..5).map(|_| {
        Reply::status(503)
            .header("Retry-After", "0")
            .header("x-request-id", "req-down")
            .into()
    }));

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(1, "failed");
    let reported = run.retries();
    assert_eq!(
        reported.len(),
        4,
        "one retry between each two of the five sends: {reported:#?}"
    );
    assert_error_says(&run, "after five 503s", &["503", "req-down"]);
    let requests = model.finish();
    assert_eq!(requests.len(), 5, "{requests:#?}");
}

#[test]
fn model_e_012_streams_that_keep_breaking_fail() {
    // Found by running: how many requests a turn spends on each way a stream
    // can break. A stream that ends cleanly, without a finish reason or
    // `[DONE]`, is retried once, so two requests. A stream whose connection
    // breaks is retried until the turn's five sends are used.
    const ENDS_EARLY: usize = 2;
    const BREAKS: usize = 5;
    let env = TestEnv::new();
    // Every stream says `p` before it ends. With nothing shown, the provider
    // would send the request once more by itself (MODEL-E-004) inside each of
    // the turn's attempts; once `p` is out, only the turn retries, so the
    // counts are the turn's own.
    let replies: Vec<Reply> = (0..ENDS_EARLY)
        .map(|_| Stream::new().text("p").into())
        .chain((0..BREAKS).map(|_| Stream::new().text("p").cut().into()))
        .collect();
    let model = ScriptedModel::start(replies);

    let mut sent = 0;
    for (what, sends, says) in [
        (
            "when the streams end cleanly before their end marker",
            ENDS_EARLY,
            "stream ended before",
        ),
        (
            "when the streams' connection breaks while it is read",
            BREAKS,
            "stream read error",
        ),
    ] {
        let run = env.exec(&model).prompt("Say hello.").run();

        run.expect(1, "failed");
        sent += sends;
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            sent,
            "{what}: the run must send {sends} requests and stop; all requests so far: \
             {requests:#?}"
        );
        assert_error_says(&run, what, &[says]);
    }
    model.finish();
}

#[test]
fn model_e_013_two_empty_replies_fail_and_both_are_billed() {
    let env = TestEnv::new();
    // No text, no call, finish `stop`, and the usage DeepSeek bills for it.
    let empty = || -> Reply { Stream::new().finish("stop").usage(100, 5, 0).done().into() };
    let model = ScriptedModel::start([empty(), empty()]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(1, "failed");
    assert_eq!(
        model.requests().len(),
        2,
        "after the first reply and the re-ask, both empty, the run must stop"
    );
    assert_error_says(
        &run,
        "after two empty replies",
        &["did not contain content or tool calls"],
    );
    // The last `usage.updated` holds the totals of the run.
    let updates = run.events_of("usage.updated");
    let Some(last) = updates.last() else {
        panic!("the run reported no usage.updated event");
    };
    let totals = &last["payload"];
    assert_eq!(
        totals["input_tokens"], 200,
        "the input tokens of both replies: {totals:#}"
    );
    assert_eq!(
        totals["output_tokens"], 10,
        "the output tokens of both replies: {totals:#}"
    );
    model.finish();
}

#[test]
fn model_e_014_a_malformed_data_line_fails_the_run() {
    const BAD_LINE: &str = "data: {not json";
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        // Run A: the bad line is the first data of the stream. Nothing has been
        // shown, so the provider sends the request once more, as it does for a
        // stream cut before any output (MODEL-E-004); the second stream is as
        // bad as the first.
        Stream::new().raw(BAD_LINE).done().into(),
        Stream::new().raw(BAD_LINE).done().into(),
        // Run B: some text has been shown when the bad line comes, so the run
        // goes no further.
        Stream::new().text("partial").raw(BAD_LINE).done().into(),
    ]);

    let mut sent = 0;
    for (what, sends) in [
        ("when the bad line is the first data of the stream", 2),
        ("when the bad line comes after some text", 1),
    ] {
        let run = env.exec(&model).prompt("Say hello.").run();

        run.expect(1, "failed");
        sent += sends;
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            sent,
            "{what}: the run must send {sends} requests and stop; all requests so far: \
             {requests:#?}"
        );
        assert_error_says(&run, what, &["invalid SSE data JSON"]);
        let text = run.message_text();
        assert!(
            !text.contains("not json"),
            "{what}: the bad data was taken as an answer: {text:?}"
        );
    }
    model.finish();
}

#[test]
fn model_e_015_rejected_key_and_empty_balance_fail_at_once() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        // Run A: what DeepSeek sends for a key it does not accept.
        rejected_key(),
        // Run B: what it sends for an account without balance.
        Reply::status(402)
            .body(
                r#"{"error":{"message":"Insufficient Balance","type":"unknown_error","param":null,"code":"invalid_request_error"}}"#,
            )
            .into(),
        // Run C: the same status from a gateway whose body does not say why.
        // The error quotes the body, so run B's error would hold the words
        // `insufficient balance` even if the product said nothing of its own;
        // here only the status can put them there.
        Reply::status(402).body("payment required").into(),
    ]);

    for (index, (what, says)) in [
        (
            "when the key is rejected (401)",
            &["rejected", "api key"][..],
        ),
        (
            "when the balance is empty (402)",
            &["insufficient", "balance"][..],
        ),
        (
            "when the balance is empty (402) and the body does not say so",
            &["insufficient", "balance"][..],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let run = env.exec(&model).prompt("Say hello.").run();

        run.expect(1, "failed");
        // One request per run, and no retry that would have sent another.
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            index + 1,
            "{what}: the run must send one request and stop; all requests so far: \
             {requests:#?}"
        );
        let reported = run.retries();
        assert!(
            reported.is_empty(),
            "{what}: the run reported a retry: {reported:#?}"
        );
        assert_error_says(&run, what, says);
    }
    model.finish();
}

#[test]
fn model_e_016_a_missing_key_sends_nothing() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([]);

    let run = env
        .exec(&model)
        .env_remove("RISSO_API_KEY")
        .prompt("Say hello.")
        .run();

    run.expect(1, "failed");
    assert_error_says(
        &run,
        "without a key",
        &["RISSO_API_KEY", "DEEPSEEK_API_KEY"],
    );
    let requests = model.finish();
    assert!(
        requests.is_empty(),
        "the run sent a request without a key: {requests:#?}"
    );
}

#[test]
fn model_e_017_a_wait_longer_than_allowed_fails_at_once() {
    let env = TestEnv::new();
    // Every wait here is longer than the harness's 60 s run limit
    // (`RUN_LIMIT` in `tests/support/risso.rs`), so a run that waited at all,
    // in full or only until its deadline, fails the test, and no time is
    // measured. Keep run A's two numbers above that limit, and its
    // `Retry-After` under the 120 s the product waits at most: the refusal then
    // comes from the run's budget, not from that allowance, which run B covers.
    let model = ScriptedModel::start([
        Reply::status(429).header("Retry-After", "100").into(),
        Reply::status(429).header("Retry-After", "300").into(),
    ]);

    for (index, (what, args)) in [
        (
            "when the service asks for 100 s and the run has a budget of 80 s",
            &["--max-wall-time-secs", "80"][..],
        ),
        (
            "when the service asks for 300 s, over the 120 s the product waits at most",
            &[][..],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let run = env.exec(&model).args(args).prompt("Say hello.").run();

        run.expect(1, "failed");
        // One request per run, and no retry: a run that waited would have
        // announced it and sent another.
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            index + 1,
            "{what}: the run must send one request and stop; all requests so far: \
             {requests:#?}"
        );
        let reported = run.retries();
        assert!(
            reported.is_empty(),
            "{what}: the run reported a retry: {reported:#?}"
        );
    }
    model.finish();
}

#[test]
fn model_e_018_an_output_limit_cut_keeps_the_text() {
    let env = TestEnv::new();
    // Some text and a call whose arguments are cut off by the output limit.
    let model = ScriptedModel::start([Stream::new()
        .text("long text")
        .tool_call_in_pieces("c1", "write_file", &["{\"pa"])
        .finish("length")
        .done()
        .into()]);

    let run = env.exec(&model).prompt("Write the file.").run();

    run.expect(1, "failed");
    assert_error_says(&run, "after the output limit", &["truncated"]);
    let completed = run.events_of("model.response.completed");
    assert_eq!(completed.len(), 1, "{completed:#?}");
    let payload = &completed[0]["payload"];
    assert_eq!(
        payload["cut_short"], "output_limit",
        "the kept reply is marked as cut by the limit: {payload:#}"
    );
    assert_eq!(
        payload["assistant_content"], "long text",
        "the kept reply holds the text: {payload:#}"
    );
    assert_eq!(
        payload["tool_calls"],
        json!([]),
        "the half-written call is not kept: {payload:#}"
    );
    let requested = run.events_of("tool.call.requested");
    assert!(
        requested.is_empty(),
        "the half-written call was requested: {requested:#?}"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn model_e_019_a_content_filter_stop_fails_the_run() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([Stream::new()
        .text("x")
        .finish("content_filter")
        .done()
        .into()]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(1, "failed");
    assert_error_says(&run, "after the content filter", &["content filter"]);
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn model_e_020_a_huge_error_page_is_cut_short() {
    const MEBIBYTE: usize = 1024 * 1024;
    // The most an error message may hold, 5 KiB.
    const LIMIT: usize = 5 * 1024;
    let env = TestEnv::new();
    // 4 MiB of HTML, as a gateway answers. It holds neither the status nor
    // the request id, so the message has them only if the product adds them.
    let line = "<p>The gateway could not handle this request.</p>\n";
    let page = format!(
        "<html><head><title>Bad Request</title></head><body>\n{}</body></html>\n",
        line.repeat(4 * MEBIBYTE / line.len() + 1)
    );
    assert!(
        page.len() >= 4 * MEBIBYTE,
        "the page is {} bytes",
        page.len()
    );
    let model = ScriptedModel::start([Reply::status(400)
        .header("x-request-id", "req-big")
        .header("Content-Type", "text/html")
        .body(page)
        .into()]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(1, "failed");
    for message in run.error_messages() {
        assert!(
            message.len() <= LIMIT,
            "an error message holds the page: {} bytes, over the {LIMIT} the case allows: {}",
            message.len(),
            excerpt(message)
        );
    }
    // The same text reaches `session.completed` and the task events too, and
    // none of them may hold the page: the whole output stays far below it, and
    // so does what the run says on stderr.
    assert!(
        run.stdout.len() < MEBIBYTE,
        "the page reached the JSONL: the run wrote {} bytes to stdout",
        run.stdout.len()
    );
    assert!(
        run.stderr.len() < MEBIBYTE,
        "the page reached stderr: the run wrote {} bytes to stderr",
        run.stderr.len()
    );
    assert_error_says(
        &run,
        "after the huge page",
        &["400", "req-big", "[truncated]"],
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn model_e_022_an_empty_final_report_is_asked_for_once_more() {
    // An explicitly read-only task. Once the child it delegated has ended,
    // Risso takes the tools away and asks the model for its final report.
    const PROMPT: &str = "Read-only review: do not edit files. What does README.md say?";
    let env = TestEnv::new();
    // The parent waits for this child (`"mode": "sync"`), so the child's one
    // request comes between the parent's. A child the parent did not wait for
    // would send it in a race with the parent's next request.
    let delegate = json!({
        "description": "Read README.md",
        "prompt": "Read README.md and report what it says.",
        "mode": "sync",
    })
    .to_string();
    // No text, no call, finish `stop`, and the usage DeepSeek bills for it.
    let empty = || -> Reply { Stream::new().finish("stop").usage(100, 5, 0).done().into() };
    let model = ScriptedModel::start([
        // Run A: the report comes back empty twice.
        calls(&[("c1", "subagent", &delegate)]),
        answer("child-report"),
        empty(),
        empty(),
        // Run B: empty, then the report.
        calls(&[("c1", "subagent", &delegate)]),
        answer("child-report"),
        empty(),
        answer("final-report"),
    ]);

    let run_a = env.exec(&model).prompt(PROMPT).run();

    run_a.expect(1, "failed");
    assert_error_says(
        &run_a,
        "after two empty final reports",
        &["did not contain content or tool calls"],
    );
    // The parent's request and the child's offer tools; the two asks for the
    // report offer none, and no third ask follows.
    assert_eq!(
        offers_tools(&model.requests()),
        [true, true, false, false],
        "run A: whether each request offers tools"
    );
    // The child ran inside the call (`"mode": "sync"`, ruling R41): the first
    // ask for the report carries the child's report as the call's result, and
    // the instruction to report. A child started in the background would leave
    // a task id there, and this test would race.
    let requests_a = model.requests();
    let first_ask = requests_a[2].json();
    let messages = first_ask["messages"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        messages.iter().any(|message| message["role"] == "tool"
            && message["tool_call_id"] == "c1"
            && message.to_string().contains("child-report")),
        "the subagent call did not return the child's report (did `\"mode\": \"sync\"` stop \
         being honoured? see ruling R41): {:#?}",
        messages
    );
    assert!(
        first_ask
            .to_string()
            .contains("[Read-only investigation finalization]"),
        "the first request without tools is not the ask for the final report"
    );

    let run_b = env.exec(&model).prompt(PROMPT).run();

    run_b.expect(0, "success");
    assert_eq!(run_b.message_text(), "final-report");
    let requests = model.finish();
    assert_eq!(
        offers_tools(&requests[4..]),
        [true, true, false, false],
        "run B: whether each request offers tools"
    );
}

/// Asserts that one `error` event of the run has a message that holds every
/// fragment, whatever the case. `what` says what the run did, for the failure
/// message.
fn assert_error_says(run: &ExecRun, what: &str, fragments: &[&str]) {
    let errors = run.error_messages();
    let says = errors.iter().any(|message| {
        let message = message.to_lowercase();
        fragments
            .iter()
            .all(|fragment| message.contains(&fragment.to_lowercase()))
    });
    assert!(
        says,
        "{what}: no error event says {fragments:?}; the error messages are {:?}",
        errors
            .iter()
            .map(|message| excerpt(message))
            .collect::<Vec<_>>()
    );
}

/// Whether each request offers the model tools. A turn's request always does
/// (MODEL-I-001); the ask for the final report offers none.
fn offers_tools(requests: &[Request]) -> Vec<bool> {
    requests
        .iter()
        .map(|request| {
            request.json()["tools"]
                .as_array()
                .is_some_and(|tools| !tools.is_empty())
        })
        .collect()
}

/// `text` quoted, its first and last 200 characters only when it is longer,
/// with its length in bytes: an error page of 4 MiB must not fill a failure
/// message.
fn excerpt(text: &str) -> String {
    const SHOWN: usize = 200;
    let Some((head_end, _)) = text.char_indices().nth(SHOWN) else {
        return format!("{text:?}");
    };
    let tail_start = text
        .char_indices()
        .rev()
        .nth(SHOWN - 1)
        .map_or(0, |(start, _)| start);
    if tail_start <= head_end {
        return format!("{text:?}");
    }
    format!(
        "{:?} … {:?} ({} bytes)",
        &text[..head_end],
        &text[tail_start..],
        text.len()
    )
}

/// Asserts that `request`, sent after the retried reply's tool call ran,
/// carries the retried reply and nothing of the cut one: exactly one
/// `assistant` message, the retried reply's, comes before the tool result, and
/// `partial`, the text only the cut reply said, is in no message. `what` says
/// how the first reply was cut.
fn assert_only_the_retried_reply_stays(request: &Request, partial: &str, what: &str) {
    let messages = messages(request);
    let tool_result = messages
        .iter()
        .position(|message| message["role"] == "tool")
        .unwrap_or_else(|| panic!("when {what}: the request has no tool message: {request:#?}"));
    let assistants = messages[..tool_result]
        .iter()
        .filter(|message| message["role"] == "assistant")
        .count();
    assert_eq!(
        assistants, 1,
        "when {what}: the assistant messages before the tool result: {messages:#?}"
    );
    let holding: Vec<&Value> = messages
        .iter()
        .filter(|message| message.to_string().contains(partial))
        .collect();
    assert!(
        holding.is_empty(),
        "when {what}: {partial:?}, the cut reply's text, is still in the conversation: {holding:#?}"
    );
}
