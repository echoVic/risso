//! MODEL: the contract between Risso and DeepSeek, what goes out in each
//! request and what Risso makes of each reply. The cases are in
//! `docs/testing/cases/01-model.md`; the contract is
//! `docs/harness-contract.md` (Event Envelope, Event Types, Provider Contract
//! and Replay State).

use std::time::Duration;

use serde_json::{Value, json};

use crate::inspect::messages;
use crate::risso::{Exec, TEST_KEY, TestEnv};
use crate::scripted_model::{Reply, Request, ScriptedModel, Stream, answer, calls};
use crate::turn::READ_README;

/// What DeepSeek's beta endpoint says when it refuses a strict tool schema:
/// a 400 whose error names the tools, which the product takes as the sign to
/// resend with plain tools.
const SCHEMA_REJECTION: &str = r#"{"error":{"message":"Invalid tools: strict schema rejected","type":"invalid_request_error","param":null,"code":"invalid_request_error"}}"#;

#[test]
fn model_i_001_requests_follow_the_deepseek_contract() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([answer("done")]);

    let run = env.exec(&model).prompt("Say done.").run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{:?}", paths(&requests));
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/chat/completions");
    assert_eq!(
        request.header("authorization"),
        Some(format!("Bearer {TEST_KEY}").as_str()),
        "the key goes in the Authorization header"
    );
    let body = request.json();
    for (pointer, expected) in [
        ("/stream", json!(true)),
        ("/stream_options/include_usage", json!(true)),
        ("/thinking/type", json!("enabled")),
        ("/reasoning_effort", json!("max")),
        ("/max_tokens", json!(131_072)),
        ("/model", json!("deepseek-flash")),
    ] {
        assert_eq!(
            body.pointer(pointer),
            Some(&expected),
            "{pointer} of the request body"
        );
    }
    assert!(
        !tools(request).is_empty(),
        "the request offers no tools: {}",
        body["tools"]
    );
}

#[test]
fn model_i_002_reasoning_effort_low_from_config_or_environment() {
    let env = TestEnv::new();
    let model = ScriptedModel::start((0..3).map(|_| answer("done")));

    env.write_user_config("reasoning_effort = \"low\"\n");
    env.exec(&model)
        .prompt("Say done.")
        .run()
        .expect(0, "success");
    // Each later run has only the sources it names, so the config's `low`
    // cannot stand in for the variable's.
    env.write_user_config("");
    env.exec(&model)
        .env("DEEPSEEK_REASONING_EFFORT", "low")
        .prompt("Say done.")
        .run()
        .expect(0, "success");
    // Set in three places at once, two of them `high`: only Risso's own
    // variable can make the request `low`.
    env.write_user_config("reasoning_effort = \"high\"\n");
    env.exec(&model)
        .env("RISSO_REASONING_EFFORT", "low")
        .env("DEEPSEEK_REASONING_EFFORT", "high")
        .prompt("Say done.")
        .run()
        .expect(0, "success");

    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{:?}", paths(&requests));
    let sources = [
        "the user config",
        "DEEPSEEK_REASONING_EFFORT",
        "RISSO_REASONING_EFFORT over DEEPSEEK_REASONING_EFFORT and the user config",
    ];
    for (request, source) in requests.iter().zip(sources) {
        let body = request.json();
        assert_eq!(
            body["reasoning_effort"], "low",
            "the reasoning effort of the run that takes it from {source}"
        );
        assert_eq!(
            body["max_tokens"], 32_768,
            "the output limit of the run that takes `low` from {source}"
        );
    }
}

#[test]
fn model_i_003_tool_turn_reasoning_is_sent_back() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        Stream::new()
            .reasoning("why-1")
            .tool_call("c1", "read_file", READ_README)
            .finish("tool_calls")
            .usage(100, 10, 0)
            .done()
            .into(),
        // A call without any reasoning.
        Stream::new()
            .tool_call("c2", "read_file", READ_README)
            .finish("tool_calls")
            .usage(100, 10, 0)
            .done()
            .into(),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Read README.md twice.").run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{:?}", paths(&requests));

    // Request 2: the reasoning goes back with the call it came with, both
    // unchanged, and the tool result answers that call.
    let second = messages(&requests[1]);
    let replies = assistant_messages(second);
    assert_eq!(
        replies.len(),
        1,
        "request 2's assistant messages: {replies:#?}"
    );
    assert_call_sent_back(replies[0], "c1", "request 2's assistant message");
    assert_eq!(
        replies[0]["reasoning_content"], "why-1",
        "request 2's assistant message carries the reasoning of its reply: {:#}",
        replies[0]
    );
    let call_at = second
        .iter()
        .position(|message| message["role"] == "assistant")
        .expect("request 2 has an assistant message");
    assert!(
        second[call_at + 1..]
            .iter()
            .any(|message| message["role"] == "tool" && message["tool_call_id"] == "c1"),
        "no tool message after the call answers c1: {second:#?}"
    );

    // Request 3: the reply without reasoning goes back with an empty
    // reasoning field, neither left out nor filled in.
    let replies = assistant_messages(messages(&requests[2]));
    assert_eq!(
        replies.len(),
        2,
        "request 3's assistant messages: {replies:#?}"
    );
    let unreasoned = replies[1];
    assert_call_sent_back(unreasoned, "c2", "request 3's second assistant message");
    assert!(
        unreasoned
            .as_object()
            .is_some_and(|message| message.contains_key("reasoning_content")),
        "the reasoning field of the reply without reasoning is left out: {unreasoned:#}"
    );
    assert_eq!(
        unreasoned["reasoning_content"], "",
        "the reply without reasoning goes back with an empty reasoning field: {unreasoned:#}"
    );
}

#[test]
fn model_i_004_requests_share_a_stable_prefix() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        calls(&[("c1", "read_file", READ_README)]),
        calls(&[("c2", "read_file", READ_README)]),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Read README.md twice.").run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{:?}", paths(&requests));
    let system = leading_system(messages(&requests[0]));
    assert!(
        !system.is_empty(),
        "request 1 does not start with a system message: {:#?}",
        messages(&requests[0])
    );
    let offered = tools(&requests[0]);
    // DeepSeek's prefix cache matches bytes, and parsed JSON compares objects
    // as maps whatever their key order, so the texts are compared as well.
    // Parsing keeps the wire's key order only where serde_json preserves it,
    // as in this build.
    assert_eq!(
        serde_json::from_str::<Value>(r#"{"b":0,"a":0}"#)
            .expect("the probe is JSON")
            .to_string(),
        r#"{"b":0,"a":0}"#,
        "serde_json sorts object keys in this build, so comparing texts would miss key order"
    );
    let system_text = text(system);
    let offered_text = text(offered);
    for (index, request) in requests.iter().enumerate().skip(1) {
        let number = index + 1;
        let leading = leading_system(messages(request));
        assert!(
            leading == system,
            "request {number}'s system messages differ from request 1's: {leading:#?}"
        );
        assert!(
            text(leading) == system_text,
            "request {number}'s system messages are written differently from request 1's, \
             key order included"
        );
        assert!(
            tools(request) == offered,
            "request {number}'s tools differ from request 1's: {:?}",
            tool_names(request)
        );
        assert!(
            text(tools(request)) == offered_text,
            "request {number}'s tools are written differently from request 1's, key order \
             included"
        );
    }
    let names = tool_names(&requests[0]);
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "the tools are not sorted by name");

    // Everything before the trailing overlays is sent again, unchanged, at
    // the start of the next request.
    for (index, pair) in requests.windows(2).enumerate() {
        let number = index + 1;
        let earlier = without_trailing_system(messages(&pair[0]));
        let later = without_trailing_system(messages(&pair[1]));
        if let Some(at) = (0..earlier.len()).find(|&at| later.get(at) != Some(&earlier[at])) {
            panic!(
                "request {number}'s message {at} is not the same in request {}:\nbefore: {:#}\nafter: {}",
                number + 1,
                earlier[at],
                later
                    .get(at)
                    .map_or_else(|| "(none)".to_owned(), |message| format!("{message:#}"))
            );
        }
        assert!(
            later.len() > earlier.len(),
            "request {} adds nothing to request {number}'s conversation",
            number + 1
        );
    }
}

#[test]
fn model_i_005_beta_endpoints_use_strict_tools() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([answer("done"), answer("done")]);

    let beta = beta(&env, &model).prompt("Say done.").run();
    let plain = env.exec(&model).prompt("Say done.").run();

    beta.expect(0, "success");
    plain.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
    assert_eq!(requests[0].path, "/beta/chat/completions");
    assert!(
        tools(&requests[0]).iter().any(is_strict),
        "no tool is strict on the /beta endpoint: {:?}",
        tool_names(&requests[0])
    );
    assert_eq!(requests[1].path, "/chat/completions");
    let marked: Vec<&Value> = tools(&requests[1])
        .iter()
        .filter(|tool| names_strict(tool))
        .collect();
    assert!(
        marked.is_empty(),
        "tools with `strict` on the plain endpoint: {marked:#?}"
    );
}

#[test]
fn model_i_006_a_rejected_strict_schema_falls_back_to_plain_tools() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        Reply::status(400).body(SCHEMA_REJECTION).into(),
        answer("done"),
    ]);

    let run = beta(&env, &model).prompt("Say done.").run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
    assert!(
        tools(&requests[0]).iter().any(is_strict),
        "request 1 has no strict tool: {:?}",
        tool_names(&requests[0])
    );
    let marked: Vec<&Value> = tools(&requests[1])
        .iter()
        .filter(|tool| names_strict(tool))
        .collect();
    assert!(
        marked.is_empty(),
        "the resend after the rejection still has tools with `strict`: {marked:#?}"
    );
    assert!(
        !tools(&requests[1]).is_empty(),
        "the resend offers no tools at all"
    );
}

#[test]
fn model_i_007_the_empty_reply_follow_up_joins_the_user_prompt() {
    const PROMPT: &str = "Say hello.";
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        // No text, no call, finish `stop`.
        Stream::new().finish("stop").done().into(),
        answer("hello"),
    ]);

    let run = env.exec(&model).prompt(PROMPT).run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
    let asked = messages(&requests[0]);
    let asked_again = messages(&requests[1]);
    let prompt_at = asked
        .iter()
        .position(|message| {
            message["role"] == "user"
                && message["content"]
                    .as_str()
                    .is_some_and(|content| content.contains(PROMPT))
        })
        .unwrap_or_else(|| panic!("request 1 has no user message with the prompt: {asked:#?}"));
    // The follow-up adds no message of its own: everything but the prompt's
    // message is sent again as it was.
    assert_eq!(
        asked_again.len(),
        asked.len(),
        "the follow-up added or removed a message: {asked_again:#?}"
    );
    for (at, (before, after)) in asked.iter().zip(asked_again).enumerate() {
        if at != prompt_at {
            assert_eq!(after, before, "message {at} changed in the follow-up");
        }
    }
    let prompt = &asked_again[prompt_at];
    assert_eq!(prompt["role"], "user", "{prompt:#}");
    let original = asked[prompt_at]["content"]
        .as_str()
        .expect("the prompt's content is text");
    let content = prompt["content"]
        .as_str()
        .unwrap_or_else(|| panic!("the follow-up's prompt message has no text: {prompt:#}"));
    let added = content.strip_prefix(original).unwrap_or_else(|| {
        panic!("the follow-up's prompt message does not start with the prompt: {content:?}")
    });
    assert!(
        !added.trim().is_empty(),
        "the follow-up's prompt message has no instruction after the prompt: {content:?}"
    );
}

#[test]
fn model_i_008_a_retry_is_announced_before_the_wait() {
    let env = TestEnv::new();
    // The request id has no `503` in it, so the status in the reason cannot
    // come from the id.
    let model = ScriptedModel::start([
        Reply::status(503)
            .header("Retry-After", "1")
            .header("x-request-id", "req-1")
            .into(),
        answer("recovered"),
    ]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
    let announced = run.events_of("provider.retry");
    assert_eq!(announced.len(), 1, "{announced:#?}");
    let retry = &announced[0]["payload"];
    assert_eq!(retry["attempt"], 1, "{retry:#}");
    assert_eq!(retry["max_attempts"], 5, "{retry:#}");
    // The wait that is left when the event goes out: the cooldown started
    // when the 503 arrived, a moment earlier (ruling R27).
    let delay = retry["delay_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("no delay_ms integer: {retry:#}"));
    assert!(
        delay >= 900,
        "the announced wait is not about Retry-After's second: {retry:#}"
    );
    assert_eq!(retry["kind"], "server", "{retry:#}");
    let reason = retry["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("no reason string: {retry:#}"));
    assert!(
        reason.contains("503") && reason.contains("req-1"),
        "the reason does not name both the status 503 and the request id req-1: {reason:?}"
    );
    // Announced, then the wait: the next send comes no sooner than the wait
    // the event announced. No slack is needed: both times are the machine's
    // wall clock cut to the millisecond, the event is stamped before the wait
    // starts (the provider waits until the runtime has taken it), and the wait
    // lasts at least `delay_ms`.
    let announced_at = u128::from(
        announced[0]["timestamp_ms"]
            .as_u64()
            .expect("timestamp_ms is an integer"),
    );
    let resent_at = requests[1].received_unix_ms;
    assert!(
        resent_at >= announced_at + u128::from(delay),
        "the retry was announced at {announced_at} with a wait of {delay} ms, and the request \
         was sent again at {resent_at}, {} ms later: it was not announced before the wait",
        resent_at.saturating_sub(announced_at)
    );
}

#[test]
fn model_i_009_retry_after_is_honoured() {
    // Two seconds, beyond the default first backoff of up to 1.1 s, so a run
    // that ignored the header could not pass by its own wait (ruling R29).
    const ASKED: Duration = Duration::from_secs(2);
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        Reply::status(429).header("Retry-After", "2").into(),
        answer("recovered"),
    ]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
    let gap = requests[1].received.duration_since(requests[0].received);
    assert!(
        gap >= ASKED,
        "the request was sent again {gap:?} after the first, sooner than the {ASKED:?} \
         Retry-After asked for"
    );
}

#[test]
fn model_i_010_the_default_backoff_is_about_one_second() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([Reply::status(503).into(), answer("recovered")]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(0, "success");
    let reported = run.retries();
    assert_eq!(reported.len(), 1, "{reported:#?}");
    let delay = reported[0]["delay_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("no delay_ms integer: {:#}", reported[0]));
    assert!(
        (900..=1100).contains(&delay),
        "the first wait without Retry-After is {delay} ms, not about a second (900 to 1100)"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
}

#[test]
fn model_i_011_usage_counts_the_failed_attempt_but_context_does_not() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        // DeepSeek bills this attempt, then the stream ends cleanly before its
        // finish reason and `[DONE]`. Its text is out, so the attempt fails
        // instead of being resent quietly.
        Stream::new().usage(1000, 10, 0).text("p").into(),
        Stream::new()
            .text("done")
            .finish("stop")
            .usage(1000, 10, 0)
            .done()
            .into(),
    ]);

    let run = env.exec(&model).prompt("Say done.").run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
    // The last of each holds where the run ended.
    let usage = &run
        .events_of("usage.updated")
        .last()
        .unwrap_or_else(|| panic!("no usage.updated event"))["payload"];
    assert_eq!(
        usage["input_tokens"], 2000,
        "the input tokens of both attempts: {usage:#}"
    );
    assert_eq!(
        usage["output_tokens"], 20,
        "the output tokens of both attempts: {usage:#}"
    );
    let context = &run
        .events_of("context.updated")
        .last()
        .unwrap_or_else(|| panic!("no context.updated event"))["payload"];
    assert_eq!(
        context["used_tokens"], 1000,
        "the context of the attempt that answered, not of both: {context:#}"
    );
}

#[test]
fn model_i_012_errors_name_the_request_id_by_priority() {
    // Per run: the id the error must name, and the id headers of the reply in
    // their order on the wire. The product prefers x-request-id, then
    // request-id, then x-deepseek-request-id.
    const RUNS: [(&str, &[(&str, &str)]); 3] = [
        // x-request-id between the other two, so a product that took the
        // first or the last id header it read would name the wrong id.
        (
            "req-aaa",
            &[
                ("request-id", "req-bbb"),
                ("x-request-id", "req-aaa"),
                ("x-deepseek-request-id", "req-ccc"),
            ],
        ),
        // Lowest priority first.
        (
            "req-bbb",
            &[
                ("x-deepseek-request-id", "req-ccc"),
                ("request-id", "req-bbb"),
            ],
        ),
        ("req-ccc", &[("x-deepseek-request-id", "req-ccc")]),
    ];
    let env = TestEnv::new();
    let model = ScriptedModel::start(RUNS.iter().map(|(_, headers)| {
        headers
            .iter()
            .fold(Reply::status(401), |reply, (name, id)| {
                reply.header(name, id)
            })
            .into()
    }));

    for (index, (expected, headers)) in RUNS.iter().enumerate() {
        let what = format!("when the reply carries {headers:?}");
        let run = env.exec(&model).prompt("Say hello.").run();

        run.expect(1, "failed");
        let errors = run.error_messages();
        assert!(
            errors.iter().any(|message| message.contains(expected)),
            "{what}: no error names {expected}: {errors:?}"
        );
        for (_, lower) in headers.iter().filter(|(_, id)| id != expected) {
            assert!(
                errors.iter().all(|message| !message.contains(lower)),
                "{what}: an error names {lower}, an id of lower priority: {errors:?}"
            );
        }
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            index + 1,
            "{what}: the run must send one request; all requests so far: {:?}",
            paths(&requests)
        );
    }
    model.finish();
}

#[test]
fn model_i_013_same_service_redirects_keep_the_request() {
    const MOVED: &str = "/v2/chat/completions";
    // A turn sends at most five requests, and every hop is one.
    const SENDS: usize = 5;
    let env = TestEnv::new();
    let redirect = |status: u16, location: &str| Reply::Redirect {
        status,
        location: location.to_owned(),
    };
    let mut replies = vec![
        redirect(307, MOVED),
        answer("done"),
        redirect(308, MOVED),
        answer("done"),
    ];
    // Run C: the service sends every request to `/loop`, `/loop` included.
    replies.extend((0..SENDS).map(|_| redirect(307, "/loop")));
    let model = ScriptedModel::start(replies);

    for (index, status) in [307, 308].into_iter().enumerate() {
        let run = env.exec(&model).prompt("Say done.").run();

        run.expect(0, "success");
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            2 * (index + 1),
            "after a {status}: the request and the one that follows it; all requests so far: \
             {:?}",
            paths(&requests)
        );
        let (sent, followed) = (&requests[2 * index], &requests[2 * index + 1]);
        assert_eq!(sent.path, "/chat/completions", "after a {status}");
        assert_eq!(followed.method, "POST", "after a {status}");
        assert_eq!(followed.path, MOVED, "after a {status}");
        assert!(
            followed.body.is_some() && followed.body == sent.body,
            "after a {status}: the followed request does not carry the same body"
        );
        assert_eq!(
            followed.header("authorization"),
            Some(format!("Bearer {TEST_KEY}").as_str()),
            "after a {status}: the followed request does not carry the key"
        );
    }

    let looped = env.exec(&model).prompt("Say done.").run();

    looped.expect(1, "failed");
    let errors = looped.error_messages();
    assert!(
        errors
            .iter()
            .any(|message| message.to_lowercase().contains("send budget")),
        "when the redirects loop: no error says the send budget ran out: {errors:?}"
    );
    let requests = model.finish();
    let hops: Vec<&str> = requests[4..]
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        hops,
        ["/chat/completions", "/loop", "/loop", "/loop", "/loop"],
        "when the redirects loop: the run must stop after {SENDS} sends"
    );
}

#[test]
fn model_i_014_cross_service_redirects_drop_the_key() {
    let env = TestEnv::new();
    let other = ScriptedModel::start([answer("done")]);
    let model = ScriptedModel::start([Reply::Redirect {
        status: 307,
        location: format!("{}/chat/completions", other.url()),
    }]);

    let run = env.exec(&model).prompt("Say done.").run();

    run.expect(0, "success");
    let sent = model.finish();
    assert_eq!(sent.len(), 1, "{:?}", paths(&sent));
    assert_eq!(
        sent[0].header("authorization"),
        Some(format!("Bearer {TEST_KEY}").as_str()),
        "the first service gets the key"
    );
    let followed = other.finish();
    assert_eq!(followed.len(), 1, "{:?}", paths(&followed));
    assert_eq!(
        followed[0].header("authorization"),
        None,
        "the key went on to another service"
    );
    let carrying: Vec<&(String, String)> = followed[0]
        .headers
        .iter()
        .filter(|(_, value)| value.contains(TEST_KEY))
        .collect();
    assert!(
        carrying.is_empty(),
        "the key went on to another service in other headers: {carrying:?}"
    );
    assert!(
        followed[0].body.is_some() && followed[0].body == sent[0].body,
        "the other service did not get the same request"
    );
}

#[test]
fn model_i_015_split_arguments_and_empty_error_fields_assemble() {
    const PIECES: [&str; 3] = ["{\"path\":\"p", "iece.txt\",\"con", "tent\":\"ok\"}"];
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        Stream::new()
            .with_empty_error_fields()
            .tool_call_in_pieces("c1", "write_file", &PIECES)
            .finish("tool_calls")
            .usage(100, 10, 0)
            .done()
            .into(),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Write piece.txt.").run();

    run.expect(0, "success");
    assert_eq!(env.read("piece.txt"), "ok");
    let requested = run.events_of("tool.call.requested");
    assert_eq!(requested.len(), 1, "{requested:#?}");
    let call = &requested[0]["payload"];
    assert_eq!(call["id"], "c1", "{call:#}");
    assert_eq!(
        call["raw_arguments"],
        PIECES.concat(),
        "the call's arguments are not its pieces joined: {call:#}"
    );
    // An empty `error` field is no error.
    let errors = run.error_messages();
    assert!(errors.is_empty(), "the run reported errors: {errors:?}");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
}

#[test]
fn model_i_016_long_tool_arguments_report_progress() {
    const PIECE: usize = 1024;
    let env = TestEnv::new();
    let content: String = (0..20 * 1024)
        .map(|index| char::from(b'a' + (index % 26) as u8))
        .collect();
    let arguments = json!({ "path": "long.txt", "content": content }).to_string();
    // ASCII, so every 1 KiB cut falls between characters.
    let pieces: Vec<&str> = arguments
        .as_bytes()
        .chunks(PIECE)
        .map(|piece| std::str::from_utf8(piece).expect("the arguments are ASCII"))
        .collect();
    let model = ScriptedModel::start([
        Stream::new()
            .tool_call_in_pieces("c1", "write_file", &pieces)
            .finish("tool_calls")
            .usage(100, 10, 0)
            .done()
            .into(),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Write long.txt.").run();

    run.expect(0, "success");
    let progress: Vec<&Value> = run
        .events_of("tool.call.progress")
        .into_iter()
        .map(|event| &event["payload"])
        .collect();
    assert!(
        progress.len() >= 2,
        "{} pieces of arguments brought fewer than two progress events: {progress:#?}",
        pieces.len()
    );
    for update in &progress {
        assert_eq!(update["id"], "c1", "{update:#}");
        assert_eq!(update["name"], "write_file", "{update:#}");
    }
    let received: Vec<Option<u64>> = progress
        .iter()
        .map(|update| update["arguments_bytes"].as_u64())
        .collect();
    assert!(
        received.iter().all(Option::is_some) && received.windows(2).all(|pair| pair[0] < pair[1]),
        "the bytes received do not grow from one progress event to the next: {received:?}"
    );
    // The call itself came through whole.
    assert_eq!(env.read("long.txt"), content);
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{:?}", paths(&requests));
}

#[test]
fn model_i_017_many_reasoning_pieces_coalesce_into_few_events() {
    const PIECES: usize = 200;
    // Words in five scripts, each piece numbered so that no two are alike,
    // and every fourth piece whitespace only. The first and the last piece
    // are words.
    const WORDS: [&str; 5] = ["思考", "think", "размышление", "تفكير", "🧠"];
    const SPACES: [&str; 4] = [" ", "\n", "\t", "  "];
    const TEXT: [&str; 4] = ["答案", " is ", "42", " ✅"];
    let env = TestEnv::new();
    let reasoning: Vec<String> = (0..PIECES)
        .map(|index| {
            if index % 4 == 2 {
                SPACES[index / 4 % SPACES.len()].to_owned()
            } else {
                format!("{}{index}", WORDS[index % WORDS.len()])
            }
        })
        .collect();
    let stream = reasoning
        .iter()
        .fold(Stream::new(), |stream, piece| stream.reasoning(piece));
    let stream = TEXT
        .iter()
        .fold(stream, |stream, piece| stream.text(piece))
        .finish("stop")
        .usage(100, 10, 0)
        .done();
    let model = ScriptedModel::start([stream.into()]);

    let run = env.exec(&model).prompt("Think it over, then answer.").run();

    run.expect(0, "success");
    let reasoning = reasoning.concat();
    let text = TEXT.concat();
    for (kind, pieces) in [
        ("assistant.reasoning.delta", PIECES),
        ("assistant.message.delta", TEXT.len()),
    ] {
        let events = run.events_of(kind).len();
        assert!(
            (1..=3).contains(&events),
            "{pieces} pieces came out as {events} {kind} events, not 1 to 3"
        );
    }
    assert_eq!(run.reasoning_text(), reasoning);
    assert_eq!(run.message_text(), text);
    let completed = run.events_of("model.response.completed");
    assert_eq!(completed.len(), 1, "{completed:#?}");
    let response = &completed[0]["payload"];
    assert_eq!(
        response["assistant_reasoning"], reasoning,
        "the completed response's reasoning"
    );
    assert_eq!(
        response["assistant_content"], text,
        "the completed response's text"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{:?}", paths(&requests));
}

#[test]
fn model_i_018_reasoning_with_a_tool_call_emits_a_replay_event() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        Stream::new()
            .reasoning("why")
            .tool_call("c1", "read_file", READ_README)
            .finish("tool_calls")
            .usage(100, 10, 0)
            .done()
            .into(),
        // A call without reasoning: nothing to replay, and none is made up.
        Stream::new()
            .tool_call("c2", "read_file", READ_README)
            .finish("tool_calls")
            .usage(100, 10, 0)
            .done()
            .into(),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Read README.md twice.").run();

    run.expect(0, "success");
    let replays = run.events_of("provider.replay.updated");
    assert_eq!(
        replays.len(),
        1,
        "only the first reply has reasoning and a call, so one replay event: {replays:#?}"
    );
    let replay = &replays[0]["payload"];
    assert_eq!(replay["provider"], "deepseek", "{replay:#}");
    assert_eq!(replay["reasoning_content"], "why", "{replay:#}");
    assert_eq!(replay["tool_call_ids"], json!(["c1"]), "{replay:#}");
    // It belongs to the first reply, and comes before that reply completes.
    let position = |kind: &str| run.events.iter().position(|event| event["type"] == kind);
    let replayed = position("provider.replay.updated").expect("the replay event is there");
    let completed = position("model.response.completed")
        .unwrap_or_else(|| panic!("no model.response.completed event"));
    assert!(
        replayed < completed,
        "the replay event (event {replayed}) comes after the first reply completed (event \
         {completed})"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{:?}", paths(&requests));
}

#[test]
fn model_i_019_completed_responses_carry_observations() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        // Run A: reasoning first.
        Stream::new()
            .reasoning("thinking")
            .text("done")
            .finish("stop")
            .usage(100, 10, 0)
            .done()
            .into(),
        // Run B: text first.
        answer("done"),
        // Run C: a tool call first, with no reasoning before it, then the
        // answer.
        Stream::new()
            .tool_call("c1", "read_file", READ_README)
            .finish("tool_calls")
            .usage(100, 10, 0)
            .done()
            .into(),
        answer("done"),
    ]);

    for (first, kind) in [
        ("reasoning", "reasoning"),
        ("text", "text"),
        ("a tool call", "tool"),
    ] {
        let what = format!("when the reply starts with {first}");
        let run = env.exec(&model).prompt("Say done.").run();

        run.expect(0, "success");
        let completed = run.events_of("model.response.completed");
        let Some(response) = completed.first() else {
            panic!("{what}: no model.response.completed event");
        };
        let observation = &response["payload"]["observation"];
        let elapsed = observation["elapsed_ms"].as_u64();
        let first_delta = observation["first_delta_ms"].as_u64();
        assert!(
            elapsed.is_some() && first_delta.is_some(),
            "{what}: elapsed_ms or first_delta_ms is not an integer: {observation:#}"
        );
        assert!(
            first_delta <= elapsed,
            "{what}: the first delta is reported after the response ended: {observation:#}"
        );
        assert_eq!(
            observation["first_delta_kind"], kind,
            "{what}: {observation:#}"
        );
    }
    let requests = model.finish();
    assert_eq!(requests.len(), 4, "{:?}", paths(&requests));
}

/// `risso exec` with `--base-url <model>/beta`, DeepSeek's beta endpoint,
/// instead of the model's own address.
fn beta(env: &TestEnv, model: &ScriptedModel) -> Exec {
    env.exec(model)
        .without_base_url()
        .arg("--base-url")
        .arg(format!("{}/beta", model.url()))
}

/// The method and path of each request, for failure messages: a whole body
/// holds every tool's schema.
fn paths(requests: &[Request]) -> Vec<String> {
    requests
        .iter()
        .map(|request| format!("{} {}", request.method, request.path))
        .collect()
}

/// The `tools` of a request. Panics when the body has none.
fn tools(request: &Request) -> &[Value] {
    request.json()["tools"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| panic!("the request body has no tools array: {}", request.path))
}

/// The names of a request's tools, in the order it lists them.
fn tool_names(request: &Request) -> Vec<&str> {
    tools(request)
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap_or("<no name>"))
        .collect()
}

/// Whether a tool definition asks for strict mode.
fn is_strict(tool: &Value) -> bool {
    tool["function"]["strict"] == true
}

/// Whether a tool definition has a `strict` field at all, in the function or
/// beside it.
fn names_strict(tool: &Value) -> bool {
    tool.get("strict").is_some() || tool["function"].get("strict").is_some()
}

/// `values` written out as JSON text, keys in the order the request had them.
fn text(values: &[Value]) -> String {
    serde_json::to_string(values).expect("JSON values can be written out")
}

/// The `system` messages a request starts with.
fn leading_system(messages: &[Value]) -> &[Value] {
    let end = messages
        .iter()
        .position(|message| message["role"] != "system")
        .unwrap_or(messages.len());
    &messages[..end]
}

/// A request's messages without the `system` messages at their end: the
/// overlays, such as the date and the plan, that each request adds after the
/// conversation.
fn without_trailing_system(messages: &[Value]) -> &[Value] {
    let end = messages
        .iter()
        .rposition(|message| message["role"] != "system")
        .map_or(0, |last| last + 1);
    &messages[..end]
}

/// The `assistant` messages among `messages`, in order.
fn assistant_messages(messages: &[Value]) -> Vec<&Value> {
    messages
        .iter()
        .filter(|message| message["role"] == "assistant")
        .collect()
}

/// Asserts that an assistant message sends back one call, the `read_file`
/// call `id` the model made, as the model sent it: its id, its type, its name
/// and its arguments byte for byte. `READ_README` has a space after its colon,
/// so arguments parsed and written out again would differ.
fn assert_call_sent_back(message: &Value, id: &str, what: &str) {
    let calls = message["tool_calls"]
        .as_array()
        .unwrap_or_else(|| panic!("{what} has no tool_calls array: {message:#}"));
    assert_eq!(calls.len(), 1, "{what}'s calls: {message:#}");
    let call = &calls[0];
    assert_eq!(call["id"], id, "{what}'s call: {call:#}");
    assert_eq!(call["type"], "function", "{what}'s call: {call:#}");
    assert_eq!(
        call["function"]["name"], "read_file",
        "{what}'s call: {call:#}"
    );
    assert_eq!(
        call["function"]["arguments"], READ_README,
        "{what}'s call does not carry the model's arguments byte for byte: {call:#}"
    );
}
