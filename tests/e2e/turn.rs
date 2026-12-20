//! TURN: a task runs to the end. The cases are in
//! `docs/testing/cases/00-turn.md`.

use std::ffi::OsString;
use std::path::MAIN_SEPARATOR_STR;

use serde_json::{Value, json};

use crate::risso::{TestEnv, platform_command};
use crate::scripted_model::{Reply, Request, ScriptedModel, Stream, answer, calls};

/// The arguments of a `read_file` call on the workspace's `README.md`.
const READ_README: &str = r#"{"path": "README.md"}"#;

#[test]
fn turn_e_001_a_question_gets_a_streamed_answer() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([Stream::new()
        .text("Hel")
        .text("lo")
        .usage(100, 10, 0)
        .finish("stop")
        .done()
        .into()]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(0, "success");
    assert_eq!(run.message_text(), "Hello");
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn turn_e_002_the_model_reads_a_file_and_answers() {
    let env = TestEnv::new();
    env.write("README.md", "alpha-sentinel");
    let model = ScriptedModel::start([calls(&[("c1", "read_file", READ_README)]), answer("seen")]);

    let run = env.exec(&model).prompt("What does README.md say?").run();

    run.expect(0, "success");
    assert_eq!(run.message_text(), "seen");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
    let result = tool_result(&requests[1], "c1");
    assert!(
        result.contains("alpha-sentinel"),
        "the file's content did not reach the model: {result:?}"
    );
}

#[test]
fn turn_e_003_one_reply_writes_a_file_and_runs_a_command() {
    let env = TestEnv::new();
    let write = json!({ "path": "out.txt", "content": "written" }).to_string();
    // The shell builds `ran-ok`, so the text exists only in the command's
    // output: a refusal or an error that quotes the command cannot hold it.
    let command = json!({
        "command": platform_command("printf '%s-%s' ran ok", "Write-Output ('ran' + '-ok')")
    })
    .to_string();
    assert!(
        !command.contains("ran-ok"),
        "the command must not hold the text it is checked for: {command}"
    );
    let model = ScriptedModel::start([
        calls(&[("c1", "write_file", &write), ("c2", "bash", &command)]),
        answer("done"),
    ]);

    let run = env
        .exec(&model)
        .prompt("Write out.txt and run a command.")
        .run();

    run.expect(0, "success");
    assert_eq!(env.read("out.txt"), "written");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
    tool_result(&requests[1], "c1");
    let output = tool_result(&requests[1], "c2");
    assert!(
        output.contains("ran-ok"),
        "the command's output did not reach the model: {output:?}"
    );
}

#[test]
fn turn_e_004_a_task_of_128_tool_calls_finishes() {
    const CALLS: usize = 128;
    let env = TestEnv::new();
    let mut replies: Vec<Reply> = (1..=CALLS)
        .map(|number| {
            let id = format!("c{number}");
            calls(&[(id.as_str(), "read_file", READ_README)])
        })
        .collect();
    replies.push(answer("done"));
    let model = ScriptedModel::start(replies);

    let run = env
        .exec(&model)
        .prompt("Read README.md again and again.")
        .run();

    run.expect(0, "success");
    // Every call gets a turn, and the answer one more.
    assert_eq!(run.events_of("turn.started").len(), CALLS + 1);
    let completed = run.events_of("tool.call.completed");
    let ids: Vec<&str> = completed
        .iter()
        .map(|event| event["payload"]["id"].as_str().unwrap_or("<no id>"))
        .collect();
    let expected: Vec<String> = (1..=CALLS).map(|number| format!("c{number}")).collect();
    assert_eq!(ids, expected, "the completed calls, in order");
    let unfinished: Vec<&Value> = completed
        .iter()
        .copied()
        .filter(|event| event["payload"]["status"] != "completed")
        .collect();
    assert!(unfinished.is_empty(), "{unfinished:#?}");
    let requests = model.finish();
    assert_eq!(requests.len(), CALLS + 1);
}

#[test]
fn turn_e_005_text_output_prints_reasoning_and_answer() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([Stream::new()
        .reasoning("thinking-1")
        .text("answer-1")
        .finish("stop")
        .done()
        .into()]);

    let run = env.exec(&model).text_output().prompt("Say hello.").run();

    assert_eq!(
        run.code,
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        run.stdout,
        run.stderr
    );
    let position = |text: &str| {
        run.stdout
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} is not in stdout:\n{}", run.stdout))
    };
    assert!(
        position("thinking-1") < position("answer-1"),
        "the reasoning comes before the answer:\n{}",
        run.stdout
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn turn_e_006_a_piped_prompt_reaches_the_model_unchanged() {
    // An indented first line behind an empty one, and a line end at the end:
    // pasted text looks like this.
    const PROMPT: &str = "\n  indented line\nbody\n";
    let env = TestEnv::new();
    let model = ScriptedModel::start([answer("one"), answer("two")]);

    let omitted = env.exec(&model).stdin(PROMPT).run();
    let dash = env.exec(&model).prompt("-").stdin(PROMPT).run();

    omitted.expect(0, "success");
    dash.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
    assert_eq!(
        last_user_message(&requests[0]),
        PROMPT,
        "the run without a prompt argument"
    );
    assert_eq!(
        last_user_message(&requests[1]),
        PROMPT,
        "the run with the argument `-`"
    );
}

#[test]
fn turn_e_007_a_prompt_starting_with_a_dash_is_not_an_option() {
    const PROMPT: &str = "- fix it";
    let env = TestEnv::new();
    let model = ScriptedModel::start([answer("one"), answer("two")]);

    let after_separator = env.exec(&model).arg("--").prompt(PROMPT).run();
    let piped = env.exec(&model).stdin(PROMPT).run();

    after_separator.expect(0, "success");
    piped.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
    assert_eq!(
        last_user_message(&requests[0]),
        PROMPT,
        "the run with the argument after `--`"
    );
    assert_eq!(
        last_user_message(&requests[1]),
        PROMPT,
        "the run with the prompt on stdin"
    );
}

#[test]
fn turn_e_008_argument_and_piped_stdin_are_both_sent() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([answer("done")]);

    let run = env
        .exec(&model)
        .prompt("summarize")
        .stdin("data-line")
        .run();

    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
    let message = last_user_message(&requests[0]);
    assert!(
        message.starts_with("summarize"),
        "the argument comes first: {message:?}"
    );
    let position = |text: &str| {
        message
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} is not in the message {message:?}"))
    };
    assert!(
        position("<stdin>") < position("data-line"),
        "the piped text follows <stdin>: {message:?}"
    );
}

#[test]
fn turn_e_009_an_empty_or_blank_prompt_is_refused() {
    let env = TestEnv::new();
    // Nothing is scripted: a request would find no reply and fail the test.
    let model = ScriptedModel::start([]);

    let runs = [
        (
            "no prompt and an empty stdin",
            env.exec(&model).stdin("").run(),
        ),
        ("a prompt of spaces", env.exec(&model).prompt("   ").run()),
        (
            "no prompt and a blank stdin",
            env.exec(&model).stdin("  \n").run(),
        ),
    ];

    for (what, run) in &runs {
        assert_eq!(
            run.code,
            Some(1),
            "{what}: stdout:\n{}\nstderr:\n{}",
            run.stdout,
            run.stderr
        );
        assert!(
            run.stderr.contains("No prompt provided"),
            "{what}: stderr:\n{}",
            run.stderr
        );
    }
    let requests = model.finish();
    assert!(requests.is_empty(), "{requests:#?}");
}

#[cfg(unix)]
#[test]
fn turn_e_010_a_piped_prompt_is_not_in_any_command_line() {
    // Unique to this run: a fixed text would also be in the case list and the
    // plan, so any other process on the machine that carries those documents
    // in its command line would fail the test and blame the product. It is
    // built from the process id and the time, not the port: the run's own
    // `--base-url` has the port, and a secret with it would match that line.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after 1970")
        .as_nanos();
    let prompt = format!("piped-prompt-{}-{nanos}", std::process::id());
    let env = TestEnv::new();
    // `-ww` keeps `ps` from cutting a line at the width of a terminal, which
    // an exported COLUMNS would set.
    let list = json!({ "command": "ps -ww -eo args > procs.txt" }).to_string();
    let model = ScriptedModel::start([calls(&[("c1", "bash", &list)]), answer("done")]);
    // How `ps` shows the run's own process: the harness starts it with this.
    let own_command_line = format!("--base-url {}", model.url());

    let run = env.exec(&model).stdin(prompt.as_str()).run();

    run.expect(0, "success");
    // Bytes, not `TestEnv::read`: another process on the machine may have
    // arguments that are not UTF-8.
    let listing = std::fs::read(env.workspace().join("procs.txt")).unwrap_or_else(|error| {
        panic!(
            "read procs.txt: {error}\nthe shell's result for c1: {}",
            shell_result(&model)
        )
    });
    let listing = String::from_utf8_lossy(&listing);
    // The listing must hold the command line of the run's own process, whose
    // arguments are the ones a prompt could leak into; a short or cut listing
    // would pass the next check for nothing.
    assert!(
        listing.contains(&own_command_line),
        "ps did not list the run's own command line ({own_command_line}); it wrote {} lines\n\
         the shell's result for c1: {}",
        listing.lines().count(),
        shell_result(&model)
    );
    let leaked: Vec<String> = listing
        .lines()
        .filter(|line| line.contains(&prompt))
        .map(shorten)
        .collect();
    assert!(
        leaked.is_empty(),
        "the piped prompt is in the command line of {} process(es):\n{}",
        leaked.len(),
        leaked.join("\n")
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
    assert_eq!(
        last_user_message(&requests[0]),
        prompt,
        "the model got the piped prompt"
    );
}

#[test]
fn turn_e_011_cwd_accepts_relative_dotdot_and_trailing_separator_paths() {
    let env = TestEnv::new();
    let workspace = env.workspace();
    let name = workspace
        .file_name()
        .expect("the workspace has a name")
        .to_string_lossy()
        .into_owned();
    let separator = MAIN_SEPARATOR_STR;
    let mut with_separator = workspace.into_os_string();
    with_separator.push(separator);
    // Run n writes `marker-n.txt`.
    let spellings: [(&str, OsString); 3] = [
        ("relative", OsString::from(&name)),
        (
            "with ..",
            OsString::from(format!("{name}{separator}..{separator}{name}")),
        ),
        ("absolute with a trailing separator", with_separator),
    ];
    let mut replies = Vec::new();
    for number in 1..=spellings.len() {
        let write = json!({ "path": format!("marker-{number}.txt"), "content": "x" }).to_string();
        replies.push(calls(&[("c1", "write_file", &write)]));
        replies.push(answer("done"));
    }
    let model = ScriptedModel::start(replies);

    for (index, (what, cwd)) in spellings.iter().enumerate() {
        let marker = format!("marker-{}.txt", index + 1);
        let run = env
            .exec(&model)
            .current_dir(&env.root())
            .arg("--cwd")
            .arg(cwd)
            .prompt("Write the marker file.")
            .run();

        run.expect(0, "success");
        assert!(
            env.exists(&marker),
            "{what}: {marker} is not in the workspace after --cwd {cwd:?}"
        );
    }
    let requests = model.finish();
    assert_eq!(requests.len(), 2 * spellings.len(), "{requests:#?}");
}

/// The content of the `tool` message that answers call `id`, if the request
/// has one.
fn find_tool_result<'a>(request: &'a Request, id: &str) -> Option<&'a str> {
    messages(request)
        .iter()
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == id)
        .and_then(|message| message["content"].as_str())
}

/// The content of the `tool` message that answers call `id`. Panics when the
/// request has none.
fn tool_result<'a>(request: &'a Request, id: &str) -> &'a str {
    find_tool_result(request, id).unwrap_or_else(|| {
        let answered: Vec<&str> = messages(request)
            .iter()
            .filter(|message| message["role"] == "tool")
            .filter_map(|message| message["tool_call_id"].as_str())
            .collect();
        panic!("no tool message for call {id:?}; the request answers {answered:?}")
    })
}

/// What the model's second request says the shell returned for call `c1`, for
/// a failure message: where an error of the shell shows. Says so when the
/// model got no second request or it has no such message.
#[cfg(unix)]
fn shell_result(model: &ScriptedModel) -> String {
    let requests = model.requests();
    match requests.get(1) {
        None => format!("(no second request; the model got {})", requests.len()),
        Some(request) => find_tool_result(request, "c1")
            .map_or_else(|| "(the second request has none)".to_owned(), str::to_owned),
    }
}

/// A line cut to a readable length, for a failure message.
#[cfg(unix)]
fn shorten(line: &str) -> String {
    const LIMIT: usize = 400;
    match line.char_indices().nth(LIMIT) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_owned(),
    }
}

/// The text of the last `user` message. Panics when the request has none.
fn last_user_message(request: &Request) -> &str {
    let messages = messages(request);
    messages
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .and_then(|message| message["content"].as_str())
        .unwrap_or_else(|| {
            let roles: Vec<&str> = messages
                .iter()
                .map(|message| message["role"].as_str().unwrap_or("<no role>"))
                .collect();
            panic!("no user message with text content; the roles are {roles:?}")
        })
}

fn messages(request: &Request) -> &[Value] {
    request.json()["messages"]
        .as_array()
        .unwrap_or_else(|| panic!("the request body has no messages array: {request:#?}"))
}
