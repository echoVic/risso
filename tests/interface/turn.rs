//! TURN: the contract that scripts and CI rely on. The cases are in
//! `docs/testing/cases/00-turn.md`; the contract is
//! `docs/harness-contract.md`.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::inspect::messages;
use crate::risso::{ExecRun, TestEnv, platform_command};
use crate::scripted_model::{Reply, Request, ScriptedModel, Stream, answer, calls};

/// The arguments of a `read_file` call on the workspace's `README.md`.
pub(crate) const READ_README: &str = r#"{"path": "README.md"}"#;

/// What every budget reminder starts with: the product's tag for the `system`
/// messages it adds to the conversation when a budget runs low.
const REMINDER_MARKER: &str = "[Budget soft landing]";

/// How text output starts the line that says how to continue a saved session
/// (contract, Run Status): the session id follows, launched as `risso`.
const RESUME_HINT: &str = "To continue this session, run: risso exec resume ";

/// What the resume hint ends with when the blocker asked a question: a place
/// for the answer, which is the resumed run's prompt.
const ANSWER_PLACE: &str = " \"<your answer>\"";

/// Whether the product can hash a workspace's files on this target: Apple,
/// Linux and Android walk directories by handle. Elsewhere, Windows included,
/// the observation holds no file evidence and says so (contract,
/// `workspace_observation`).
const OBSERVES_FILES: bool = cfg!(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android"
));

#[test]
fn turn_i_001_every_jsonl_line_is_an_enveloped_event() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([calls(&[("c1", "read_file", READ_README)]), answer("seen")]);
    let before = unix_ms();

    let run = env.exec(&model).prompt("What does README.md say?").run();

    let after = unix_ms();
    run.expect(0, "success");
    let run_id = run.events[0]["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the first event has no run_id string: {}", run.events[0]));
    assert!(!run_id.is_empty(), "the run_id is empty");
    let mut last_seq: Option<u64> = None;
    for (index, line) in run.stdout.lines().enumerate() {
        let number = index + 1;
        let event: Value = serde_json::from_str(line)
            .unwrap_or_else(|error| panic!("stdout line {number} is not JSON ({error}): {line}"));
        assert_eq!(event["version"], "1", "line {number}: {line}");
        assert_eq!(
            event["run_id"], run_id,
            "line {number} has another run_id: {line}"
        );
        let seq = event["seq"]
            .as_u64()
            .unwrap_or_else(|| panic!("line {number}: seq is not an integer: {line}"));
        assert!(
            last_seq.is_none_or(|last| seq > last),
            "line {number}: seq {seq} does not follow {last_seq:?}: {line}"
        );
        last_seq = Some(seq);
        // Unix time in milliseconds, so every event falls between the
        // readings this test took before and after the run.
        let timestamp = event["timestamp_ms"]
            .as_u64()
            .unwrap_or_else(|| panic!("line {number}: timestamp_ms is not an integer: {line}"));
        assert!(
            (before..=after).contains(&timestamp),
            "line {number}: timestamp_ms {timestamp} is not in {before}..={after}, the \
             Unix time (ms) while the run went on: {line}"
        );
        assert!(event["type"].is_string(), "line {number}: no type: {line}");
        assert!(
            event["payload"].is_object(),
            "line {number}: payload is not an object: {line}"
        );
    }
    assert!(
        run.stderr.is_empty(),
        "stderr is not empty:\n{}",
        run.stderr
    );
    model.finish();
}

#[test]
fn turn_i_002_events_follow_the_contract_order() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([calls(&[("c1", "read_file", READ_README)]), answer("seen")]);

    let run = env.exec(&model).prompt("What does README.md say?").run();

    run.expect(0, "success");
    let kinds: Vec<&str> = run
        .events
        .iter()
        .map(|event| event["type"].as_str().unwrap_or("<no type>"))
        .collect();
    let positions = |kind: &str| -> Vec<usize> {
        kinds
            .iter()
            .enumerate()
            .filter(|(_, candidate)| **candidate == kind)
            .map(|(position, _)| position)
            .collect()
    };
    assert_eq!(kinds.first(), Some(&"session.started"), "{kinds:?}");
    assert_eq!(kinds.last(), Some(&"session.completed"), "{kinds:?}");
    assert_eq!(positions("session.completed").len(), 1, "{kinds:?}");
    // The model answers twice: the call, then the answer.
    let turns = positions("turn.started");
    let responses = positions("model.response.completed");
    let requested = positions("tool.call.requested");
    let completed = positions("tool.call.completed");
    assert_eq!(turns.len(), 2, "{kinds:?}");
    assert_eq!(responses.len(), 2, "{kinds:?}");
    assert_eq!(requested.len(), 1, "{kinds:?}");
    assert_eq!(completed.len(), 1, "{kinds:?}");
    // Turn 1: the response is complete, then its call is requested and
    // completed, and only then does turn 2 start.
    assert!(
        turns[0] < responses[0]
            && responses[0] < requested[0]
            && requested[0] < completed[0]
            && completed[0] < turns[1],
        "turn 1 is out of order: {kinds:?}"
    );
    // Turn 2: the answer completes before the session does.
    assert!(
        turns[1] < responses[1] && responses[1] < kinds.len() - 1,
        "turn 2 is out of order: {kinds:?}"
    );
    // The deltas come inside the turn whose response they belong to.
    let inside = |kind: &str, after: usize, before: usize| {
        let at = positions(kind);
        !at.is_empty()
            && at
                .iter()
                .all(|position| after < *position && *position < before)
    };
    assert!(
        inside("assistant.reasoning.delta", turns[0], responses[0]),
        "the reasoning is not inside turn 1: {kinds:?}"
    );
    assert!(
        inside("assistant.message.delta", turns[1], responses[1]),
        "the answer's text is not inside turn 2: {kinds:?}"
    );
    model.finish();
}

#[test]
fn turn_i_003_requested_tool_calls_carry_name_action_target_and_arguments() {
    let env = TestEnv::new();
    // Arguments as nobody's serializer writes them: spaces around the colons
    // and braces, and `path` before `content`, which is not alphabetical. Only
    // a product that keeps the model's text can report them unchanged.
    let write = r#"{ "path" : "a.txt",   "content" : "x" }"#;
    // Double quotes, so that the command is spelled differently in the
    // arguments, where it is escaped, than in `target`.
    let command = platform_command(r#"echo "hi""#, r#"Write-Output "hi""#);
    let shell = format!(
        r#"{{ "command" :  {} }}"#,
        serde_json::to_string(&command).expect("a string is JSON")
    );
    assert!(
        command.contains('"'),
        "the command must need escaping in the arguments"
    );
    for arguments in [write, shell.as_str()] {
        let rewritten = serde_json::from_str::<Value>(arguments)
            .expect("the arguments are JSON")
            .to_string();
        assert_ne!(
            rewritten, arguments,
            "the arguments must differ from what a serializer writes back"
        );
    }
    let model = ScriptedModel::start([
        calls(&[("c1", "write_file", write), ("c2", "bash", &shell)]),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Write a.txt and say hi.").run();

    run.expect(0, "success");
    let requested = run.events_of("tool.call.requested");
    assert_eq!(requested.len(), 2, "{requested:#?}");
    let expected = [
        ("c1", "write_file", "write", "a.txt", write),
        ("c2", "bash", "shell", command.as_str(), shell.as_str()),
    ];
    for (event, (id, name, action, target, arguments)) in requested.iter().zip(expected) {
        let payload = &event["payload"];
        assert_eq!(payload["id"], id, "{payload:#}");
        assert_eq!(payload["name"], name, "the name of {id}: {payload:#}");
        assert_eq!(payload["action"], action, "the action of {id}: {payload:#}");
        assert_eq!(payload["target"], target, "the target of {id}: {payload:#}");
        assert_eq!(
            payload["raw_arguments"], arguments,
            "the raw arguments of {id}: {payload:#}"
        );
    }
    assert_ne!(
        requested[0]["payload"]["action"], requested[1]["payload"]["action"],
        "a file write and a shell command have different actions"
    );
    // The requests were carried out, so they are not a description of calls
    // that never ran.
    assert_eq!(env.read("a.txt"), "x");
    model.finish();
}

#[test]
fn turn_i_004_a_budget_stop_carries_the_typed_terminal() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([calls(&[("c1", "read_file", READ_README)])]);

    let run = env
        .exec(&model)
        .args(["--max-turns", "1"])
        .prompt("Read README.md.")
        .run();

    run.expect(4, "budget_exhausted");
    let terminal = &run.completed()["terminal"];
    // One variant, `stopped`, and what it carries.
    assert_eq!(
        terminal
            .as_object()
            .map(|variants| variants.keys().map(String::as_str).collect::<Vec<_>>()),
        Some(vec!["stopped"]),
        "{terminal:#}"
    );
    let stopped = &terminal["stopped"];
    assert_eq!(
        stopped["reason"],
        json!({ "turn_budget": { "max_turns": 1 } }),
        "the budget that stopped the run and its limit: {stopped:#}"
    );
    let usage = &stopped["usage"];
    assert_eq!(usage["turns"], 1, "{stopped:#}");
    assert_eq!(usage["tool_calls"], 1, "{stopped:#}");
    for field in ["cost_usd_micros", "wall_time_ms"] {
        assert!(
            usage[field].is_u64(),
            "usage.{field} is no integer: {stopped:#}"
        );
    }
    assert!(
        stopped["checkpoint_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "no checkpoint_id string: {stopped:#}"
    );
    // The run saved no history, so there is nothing to resume.
    assert_eq!(stopped["resumable"], false, "{stopped:#}");
    model.finish();
}

#[test]
fn turn_i_005_a_blocked_run_reports_the_blocker() {
    let env = TestEnv::new();
    let blocker = json!({
        "kind": "user_decision",
        "summary": "Two deploy tokens are configured and either could be the right one.",
        "question": "Which token?",
    });
    let report = blocker.to_string();
    let without_question = json!({
        "kind": "user_decision",
        "summary": "No deploy token is configured.",
    })
    .to_string();
    // One reply for each of the three runs.
    let model = ScriptedModel::start([
        calls(&[("b1", "report_blocker", &report)]),
        calls(&[("b1", "report_blocker", &report)]),
        calls(&[("b1", "report_blocker", &without_question)]),
    ]);

    let jsonl = env.exec(&model).prompt("Deploy the site.").run();
    let text = env
        .exec(&model)
        .text_output()
        .prompt("Deploy the site.")
        .run();
    let text_without_question = env
        .exec(&model)
        .text_output()
        .prompt("Deploy the site.")
        .run();

    jsonl.expect(5, "blocked");
    let completed = jsonl.completed();
    let terminal = &completed["terminal"]["blocked"]["blocker"];
    let blockers = completed["blockers"]
        .as_array()
        .unwrap_or_else(|| panic!("no blockers array: {completed:#}"));
    assert_eq!(blockers.len(), 1, "{blockers:#?}");
    for field in ["kind", "summary", "question"] {
        assert_eq!(
            terminal[field], blocker[field],
            "the {field} of terminal.blocked.blocker: {terminal:#}"
        );
        assert_eq!(
            blockers[0][field], blocker[field],
            "the {field} of the entry in blockers: {:#}",
            blockers[0]
        );
    }
    assert_eq!(blockers[0]["resolution"], "unresolved", "{:#}", blockers[0]);
    assert!(
        blockers[0]["task_id"].is_string(),
        "no task_id: {:#}",
        blockers[0]
    );
    for field in ["parent_task_id", "evidence"] {
        assert!(
            blockers[0]
                .as_object()
                .is_some_and(|entry| entry.contains_key(field)),
            "the entry in blockers has no {field}: {:#}",
            blockers[0]
        );
    }

    // The text run: the status, the reason, then the question.
    assert_eq!(
        text.code,
        Some(5),
        "stdout:\n{}\nstderr:\n{}",
        text.stdout,
        text.stderr
    );
    let lines: Vec<&str> = text.stdout.lines().collect();
    let line_of = |wanted: &str| {
        lines
            .iter()
            .position(|line| *line == wanted)
            .unwrap_or_else(|| panic!("no line {wanted:?} in stdout:\n{}", text.stdout))
    };
    line_of("status: blocked");
    let reason = line_of(&format!(
        "blocked: {} — {}",
        blocker["kind"].as_str().expect("the kind is text"),
        blocker["summary"].as_str().expect("the summary is text")
    ));
    let question = line_of(&format!(
        "Question: {}",
        blocker["question"].as_str().expect("the question is text")
    ));
    assert!(
        reason < question,
        "the question comes after the reason:\n{}",
        text.stdout
    );
    // Text mode saves the session, so the run says how to continue it, with a
    // place for the answer to the question.
    let hint = resume_hint(&text.stdout);
    let session_id = hint
        .strip_suffix(ANSWER_PLACE)
        .unwrap_or_else(|| panic!("the resume hint does not end with {ANSWER_PLACE:?}: {hint:?}"));
    assert!(
        is_session_id(session_id),
        "the resume hint names no session id before the answer: {hint:?}"
    );

    // Without a question there is nothing to answer, and the hint asks for no
    // answer.
    assert_eq!(
        text_without_question.code,
        Some(5),
        "stdout:\n{}\nstderr:\n{}",
        text_without_question.stdout,
        text_without_question.stderr
    );
    let hint = resume_hint(&text_without_question.stdout);
    assert!(
        !hint.contains("<your answer>"),
        "the resume hint of a blocker without a question asks for an answer: {hint:?}"
    );
    assert!(
        is_session_id(hint),
        "the resume hint of a blocker without a question does not end with the session id: \
         {hint:?}"
    );
    model.finish();
}

#[test]
fn turn_i_006_verifier_events_carry_command_result_and_output() {
    let env = TestEnv::new();
    // The shell builds `v-out`, so the text exists only in the verifier's
    // output: the command that is reported back cannot hold it.
    let verifier = platform_command("printf '%s-%s' v out", "Write-Output ('v' + '-out')");
    assert!(
        !verifier.contains("v-out"),
        "the verifier must not hold the text it is checked for: {verifier}"
    );
    let model = ScriptedModel::start([answer("done")]);

    let run = env
        .exec(&model)
        .arg("--verifier")
        .arg(&verifier)
        .prompt("Say done.")
        .run();

    run.expect(0, "success");
    let started = run.events_of("verification.started");
    assert_eq!(started.len(), 1, "{started:#?}");
    assert_eq!(
        started[0]["payload"],
        json!({ "command": verifier }),
        "verification.started carries the command and nothing else"
    );
    let finished = run.events_of("verification.completed");
    assert_eq!(finished.len(), 1, "{finished:#?}");
    let result = &finished[0]["payload"];
    assert_eq!(result["command"], verifier, "{result:#}");
    assert_eq!(result["success"], true, "{result:#}");
    assert_eq!(result["exit_code"], 0, "{result:#}");
    assert!(
        result["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("v-out")),
        "the verifier's output is not in stdout: {result:#}"
    );
    assert!(result["stderr"].is_string(), "no stderr string: {result:#}");
    // The completion keeps the verdict, with the very result that was
    // reported.
    let proof = &run.completed()["completion_proof"]["verification"];
    assert_eq!(proof["state"], "verified", "{proof:#}");
    assert_eq!(proof["result"], *result, "the result in the completion");
    model.finish();
}

#[test]
fn turn_i_007_models_route_to_flash_unless_pro_is_named() {
    let env = TestEnv::new();
    let model = ScriptedModel::start((0..5).map(|_| answer("done")));
    // (`--model`, the model asked for, the model used, the reason reported).
    // The retired names are normalized before the run reports them.
    let cases = [
        (None, "auto", "deepseek-flash", "default_flash"),
        (Some("auto"), "auto", "deepseek-flash", "default_flash"),
        (
            Some("deepseek-v4-flash"),
            "deepseek-flash",
            "deepseek-flash",
            "explicit",
        ),
        (
            Some("deepseek-v4-flash-vision-exp"),
            "deepseek-flash",
            "deepseek-flash",
            "explicit",
        ),
        (
            Some("deepseek-v4-pro"),
            "deepseek-v4-pro",
            "deepseek-v4-pro",
            "explicit",
        ),
    ];

    let runs: Vec<ExecRun> = cases
        .iter()
        .map(|(flag, ..)| {
            let exec = env.exec(&model);
            match *flag {
                Some(name) => exec.args(["--model", name]),
                None => exec,
            }
            .prompt("Say done.")
            .run()
        })
        .collect();

    let requests = model.finish();
    assert_eq!(requests.len(), cases.len(), "{requests:#?}");
    for ((run, request), (flag, asked, used, reason)) in runs.iter().zip(&requests).zip(cases) {
        let what = format!("the run with --model {flag:?}");
        run.expect(0, "success");
        let routed = run.events_of("model.routed");
        assert_eq!(routed.len(), 1, "{what}: {routed:#?}");
        let routed = &routed[0]["payload"];
        assert_eq!(routed["requested_model"], asked, "{what}: {routed:#}");
        assert_eq!(routed["actual_model"], used, "{what}: {routed:#}");
        assert_eq!(routed["reason"], reason, "{what}: {routed:#}");
        assert_eq!(
            request.json()["model"],
            used,
            "{what}: the model of the request"
        );
    }
}

#[test]
fn turn_i_008_settings_follow_the_documented_precedence() {
    let env = TestEnv::new();
    // Three scripted models, each reached by one route only:
    // - `model`, by `--base-url`, which five of the six runs pass;
    // - `configured`, by the `base_url` of the user's config, which the fourth
    //   run, without `--base-url`, takes (the flag outranks every config);
    // - `decoy`, by the `base_url` of the project's config. Nothing is
    //   scripted: a request would find no reply and fail the test.
    let model = ScriptedModel::start((0..5).map(|_| answer("done")));
    let configured = ScriptedModel::start([answer("done")]);
    let decoy = ScriptedModel::start([]);
    env.write_user_config(&format!(
        "model = \"m-user\"\napi_key = \"user-key\"\nbase_url = \"{}\"\n",
        configured.url()
    ));
    // A project may choose the model; where to send the requests, and with
    // which key, stay the user's.
    env.write(
        ".risso/config.toml",
        &format!(
            "model = \"m-project\"\nbase_url = \"{}\"\napi_key = \"project-key\"\n",
            decoy.url()
        ),
    );
    env.trust(&env.workspace());

    let flag = env
        .exec(&model)
        .env("RISSO_MODEL", "m-env")
        .args(["--model", "m-flag"])
        .prompt("Say done.")
        .run();
    let environment = env
        .exec(&model)
        .env("RISSO_MODEL", "m-env")
        .prompt("Say done.")
        .run();
    let project = env.exec(&model).prompt("Say done.").run();
    // No `--base-url` and no key in the environment: the address and the key
    // come from the config files, and the project's config is still in force.
    let from_config = env
        .exec(&model)
        .without_base_url()
        .env_remove("RISSO_API_KEY")
        .prompt("Say done.")
        .run();
    // Drop the layers one at a time: the project's config, then the user's.
    env.write(".risso/config.toml", "");
    let user = env.exec(&model).prompt("Say done.").run();
    env.write_user_config("");
    let default = env.exec(&model).prompt("Say done.").run();

    // First, so that a run sent to the project's address is blamed on it
    // rather than reported as a failed run.
    let sent_to_decoy = decoy.requests();
    assert!(
        sent_to_decoy.is_empty(),
        "the project's base_url was used: {sent_to_decoy:#?}"
    );
    decoy.finish();
    let sent_by_flag = model.requests();
    assert_eq!(
        sent_by_flag.len(),
        5,
        "the five runs with --base-url, and only they, send their request to its address: \
         {sent_by_flag:#?}"
    );
    for run in [&flag, &environment, &project, &from_config, &user, &default] {
        run.expect(0, "success");
    }
    let expected = [
        ("--model", "m-flag"),
        ("RISSO_MODEL", "m-env"),
        ("the trusted project's config", "m-project"),
        ("the user config", "m-user"),
        ("the default", "deepseek-flash"),
    ];
    for (request, (source, wanted)) in model.finish().iter().zip(expected) {
        assert_eq!(
            request.json()["model"],
            wanted,
            "the model of the run that takes it from {source}"
        );
    }
    // The run without --base-url: the user's address, the trusted project's
    // model (so its file was read in this run) and the user's key.
    let sent_to_config = configured.requests();
    assert_eq!(
        sent_to_config.len(),
        1,
        "the run without --base-url sends its one request to the user config's base_url: \
         {sent_to_config:#?}"
    );
    assert_eq!(
        sent_to_config[0].json()["model"],
        "m-project",
        "the run's model, which the project's config chooses"
    );
    assert_eq!(
        sent_to_config[0].header("authorization"),
        Some("Bearer user-key"),
        "the run's key: the user's, not the project's"
    );
    configured.finish();
}

#[test]
fn turn_i_009_the_model_is_reminded_as_budgets_run_low() {
    const MAX_TURNS: usize = 18;
    let env = TestEnv::new();

    // Run A, by turns. A reminder counts the turns left after the request it
    // is in: request 2 of 18 leaves 16, request 10 leaves 8, and so on. The
    // model calls a tool in each request but the last.
    let mut replies: Vec<Reply> = (1..MAX_TURNS)
        .map(|number| {
            let id = format!("c{number}");
            calls(&[(id.as_str(), "read_file", READ_README)])
        })
        .collect();
    replies.push(answer("done"));
    let model = ScriptedModel::start(replies);

    let by_turns = env
        .exec(&model)
        .arg("--max-turns")
        .arg(MAX_TURNS.to_string())
        .prompt("Read README.md again and again.")
        .run();

    by_turns.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), MAX_TURNS, "{requests:#?}");
    assert_reminders_added(
        &requests,
        &[
            (2, "turn", 16.0),
            (10, "turn", 8.0),
            (14, "turn", 4.0),
            (16, "turn", 2.0),
        ],
    );

    // Run B, by cost. A price of our own: 1000 output tokens cost one US
    // dollar, the whole budget, and the input is free.
    env.write_user_config(
        r#"[models."deepseek-flash".pricing]
input_cache_miss = 0.0
input_cache_hit = 0.0
output = 1000.0
"#,
    );
    // The spend after each reply: $0.50, $0.80 (20 % left), $0.93 (7 %
    // left), $0.97 (3 % left), and the answer's $0.01.
    let model = ScriptedModel::start([
        call_reporting("c1", 500),
        call_reporting("c2", 300),
        call_reporting("c3", 130),
        call_reporting("c4", 40),
        answer("done"),
    ]);

    let by_cost = env
        .exec(&model)
        .args(["--max-cost-usd", "1"])
        .prompt("Read README.md again and again.")
        .run();

    by_cost.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 5, "{requests:#?}");
    // A reminder is in the request after the reply that crossed its line.
    assert_reminders_added(
        &requests,
        &[(3, "cost", 0.20), (4, "cost", 0.07), (5, "cost", 0.03)],
    );
}

#[test]
fn turn_i_010_usage_events_match_what_the_model_reported() {
    let env = TestEnv::new();
    // A price of our own: DeepSeek's change with the hour.
    env.write_user_config(
        r#"[models."deepseek-flash".pricing]
input_cache_miss = 1.0
input_cache_hit = 0.1
output = 2.0
"#,
    );
    let model = ScriptedModel::start([Stream::new()
        .text("ok")
        .finish("stop")
        .usage(120, 30, 10)
        .done()
        .into()]);

    let run = env.exec(&model).prompt("Say ok.").run();

    run.expect(0, "success");
    let updates = run.events_of("usage.updated");
    assert_eq!(updates.len(), 1, "{updates:#?}");
    let usage = &updates[0]["payload"];
    assert_eq!(usage["input_tokens"], 120, "{usage:#}");
    assert_eq!(usage["output_tokens"], 30, "{usage:#}");
    assert_eq!(usage["cache_tokens"], 10, "{usage:#}");
    assert_eq!(usage["total_tokens"], 150, "{usage:#}");
    assert!(
        usage["estimated_cost_usd"]
            .as_f64()
            .is_some_and(|cost| cost > 0.0),
        "the cost is not above 0: {usage:#}"
    );
    model.finish();
}

#[test]
fn turn_i_011_the_completion_reports_workspace_changes_without_contents() {
    const CONTENT: &str = "secret-content";
    let env = TestEnv::new();
    // A file in every folder the observation skips, and one more to add
    // inside `target`; the shell command changes them all.
    env.write(".git/HEAD", "ref: refs/heads/main\n");
    let skipped = [
        ".git/inside.txt",
        "target/out.bin",
        "node_modules/dep.js",
        ".risso/note.txt",
        ".orca/note.txt",
    ];
    for path in skipped {
        env.write(path, "before");
    }
    let touched: Vec<&str> = skipped.into_iter().chain(["target/added.bin"]).collect();
    let unix: Vec<String> = touched
        .iter()
        .map(|path| format!("echo changed > {path}"))
        .collect();
    let windows: Vec<String> = touched
        .iter()
        .map(|path| format!("Set-Content -Path {path} -Value changed"))
        .collect();
    let shell =
        json!({ "command": platform_command(&unix.join("; "), &windows.join("; ")) }).to_string();
    let write = json!({ "path": "new.txt", "content": CONTENT }).to_string();
    let model = ScriptedModel::start([
        calls(&[("c1", "write_file", &write), ("c2", "bash", &shell)]),
        answer("done"),
    ]);

    let run = env
        .exec(&model)
        .prompt("Write new.txt and touch the build.")
        .run();

    run.expect(0, "success");
    // The file and the shell command's changes did happen, so an observation
    // that leaves them out describes a workspace that changed, not a quiet
    // one.
    assert_eq!(
        env.read("new.txt"),
        CONTENT,
        "the model's write did not land"
    );
    for path in &touched {
        assert_eq!(
            env.read(path).trim(),
            "changed",
            "the shell command did not change {path}"
        );
    }
    let observation = &run.completed()["workspace_observation"];
    // What holds on every target.
    assert_eq!(observation["attribution"], "unknown", "{observation:#}");
    let mut excluded: Vec<&str> = observation["excluded_directories"]
        .as_array()
        .unwrap_or_else(|| panic!("no excluded_directories array: {observation:#}"))
        .iter()
        .map(|directory| directory.as_str().unwrap_or("<not text>"))
        .collect();
    excluded.sort_unstable();
    assert_eq!(
        excluded,
        [".git", ".orca", ".risso", "node_modules", "target"],
        "{observation:#}"
    );
    // Hashes, never the contents.
    assert!(
        !observation.to_string().contains(CONTENT),
        "the observation holds the file's contents: {observation:#}"
    );
    if OBSERVES_FILES {
        assert_file_evidence(observation, CONTENT);
    } else {
        assert_no_file_evidence(observation);
    }
    model.finish();
}

/// Milliseconds since the Unix epoch, as the events' `timestamp_ms` counts
/// them.
fn unix_ms() -> u64 {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after 1970");
    u64::try_from(since_epoch.as_millis()).expect("the time fits 64 bits")
}

/// What follows `RESUME_HINT` on the one line of `stdout` that starts with
/// it. Panics when there is no such line, or more than one.
fn resume_hint(stdout: &str) -> &str {
    let hints: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix(RESUME_HINT))
        .collect();
    match hints.as_slice() {
        [hint] => hint,
        _ => panic!(
            "expected one line starting {RESUME_HINT:?}, found {}; stdout:\n{stdout}",
            hints.len()
        ),
    }
}

/// Whether `text` can be a session id: one word, not empty.
fn is_session_id(text: &str) -> bool {
    !text.is_empty() && !text.contains(char::is_whitespace)
}

/// The SHA-256 of `text` in lower-case hexadecimal.
fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Asserts the observation of a run that wrote `new.txt` with `content` and
/// changed nothing else outside the skipped folders: the net change, as
/// hashes.
fn assert_file_evidence(observation: &Value, content: &str) {
    // The scan has a 250 ms budget. On a machine too loaded to finish it the
    // observation is incomplete and its limitations hold `observation_budget`:
    // read that as load, not as a regression.
    assert_eq!(
        observation["complete"], true,
        "the observation is incomplete; the limitation `observation_budget` means the scan \
         outran the product's 250 ms budget: {observation:#}"
    );
    assert_eq!(observation["changed"], true, "{observation:#}");
    let changes = observation["changes"]
        .as_array()
        .unwrap_or_else(|| panic!("no changes array: {observation:#}"));
    let paths: Vec<&str> = changes
        .iter()
        .map(|change| change["path"].as_str().unwrap_or("<no path>"))
        .collect();
    assert_eq!(
        paths,
        ["new.txt"],
        "the changed files, with nothing from the skipped folders: {observation:#}"
    );
    assert_eq!(changes[0]["before_sha256"], Value::Null, "{observation:#}");
    assert_eq!(
        changes[0]["after_sha256"],
        sha256_hex(content),
        "{observation:#}"
    );
}

/// Asserts the observation of a target without file evidence: incomplete, so
/// that it claims neither a change nor none, with no changes listed and the
/// reason named.
fn assert_no_file_evidence(observation: &Value) {
    assert_eq!(observation["complete"], false, "{observation:#}");
    assert_eq!(observation["changed"], Value::Null, "{observation:#}");
    assert_eq!(observation["changes"], json!([]), "{observation:#}");
    assert!(
        observation["limitations"]
            .as_array()
            .is_some_and(|limitations| limitations
                .iter()
                .any(|limitation| limitation == "safe_directory_traversal_unavailable")),
        "the limitations do not name safe_directory_traversal_unavailable: {observation:#}"
    );
}

/// A reply that calls `read_file` and reports `completion` output tokens, so
/// that it costs a known amount at a known price.
fn call_reporting(id: &str, completion: u64) -> Reply {
    Stream::new()
        .reasoning("Calling tools.")
        .tool_call(id, "read_file", READ_README)
        .finish("tool_calls")
        .usage(100, completion, 0)
        .done()
        .into()
}

/// The budget reminders a request carries, oldest first: its `system`
/// messages that start with the marker.
fn budget_reminders(request: &Request) -> Vec<&str> {
    messages(request)
        .iter()
        .filter(|message| message["role"] == "system")
        .filter_map(|message| message["content"].as_str())
        .filter(|content| content.starts_with(REMINDER_MARKER))
        .collect()
}

/// The numbers a text names: its runs of digits and dots that read as one.
fn numbers(text: &str) -> Vec<f64> {
    text.split(|character: char| !(character.is_ascii_digit() || character == '.'))
        .filter_map(|run| run.trim_matches('.').parse().ok())
        .collect()
}

/// Asserts which reminders each request adds. The first request that carries
/// a reminder's text adds it. `expected` lists `(request number from 1, a
/// word the reminder holds, the amount it names as left)`: each of those
/// requests adds exactly one reminder, which holds the word, in any case, and
/// names the amount; no other request adds one. What a request keeps of the
/// reminders before it is not asserted, only that it sends none twice: the
/// model is reminded once.
fn assert_reminders_added(requests: &[Request], expected: &[(usize, &str, f64)]) {
    let mut seen: Vec<&str> = Vec::new();
    for (index, request) in requests.iter().enumerate() {
        let number = index + 1;
        let carried = budget_reminders(request);
        for (position, text) in carried.iter().enumerate() {
            assert!(
                !carried[..position].contains(text),
                "request {number} carries a reminder twice: {text:?}"
            );
        }
        let added: Vec<&str> = carried
            .iter()
            .copied()
            .filter(|text| !seen.contains(text))
            .collect();
        match expected.iter().find(|(at, ..)| *at == number) {
            Some((_, word, amount)) => assert!(
                added.len() == 1
                    && added[0].to_lowercase().contains(word)
                    && numbers(added[0])
                        .iter()
                        .any(|named| (named - amount).abs() < 1e-3),
                "request {number} must add one reminder that holds {word:?} and names {amount}; \
                 it adds {added:?}"
            ),
            None => assert!(
                added.is_empty(),
                "request {number} must add no reminder; it adds {added:?}"
            ),
        }
        seen.extend(added);
    }
}
