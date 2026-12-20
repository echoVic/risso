//! MODEL: talking to the model service. The cases are in
//! `docs/testing/cases/01-model.md`.

use std::time::Duration;

use serde_json::{Value, json};

use crate::inspect::messages;
use crate::risso::{ExecRun, TestEnv};
use crate::scripted_model::{Reply, Request, ScriptedModel, Stream, answer, calls};
use crate::turn::READ_README;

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
    const PAUSE: Duration = Duration::from_secs(1);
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
        let reported = retries(&run);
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
        let reported = retries(&run);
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
    let reported = retries(&run);
    assert_eq!(reported.len(), 1, "{reported:#?}");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
}

/// The payloads of the run's `provider.retry` events, in order.
fn retries(run: &ExecRun) -> Vec<&Value> {
    run.events_of("provider.retry")
        .into_iter()
        .map(|event| &event["payload"])
        .collect()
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
