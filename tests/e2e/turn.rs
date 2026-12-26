//! TURN: a task runs to the end. The cases are in
//! `docs/testing/cases/00-turn.md`.

use std::ffi::OsString;
use std::io::Write;
use std::path::{MAIN_SEPARATOR_STR, Path};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

use crate::inspect::messages;
#[cfg(unix)]
use crate::pty::Tui;
use crate::risso::{ExecRun, TestEnv, platform_command};
use crate::scripted_model::{Reply, Request, ScriptedModel, Stream, answer, calls};
use crate::server_test_client::ServerTestClient;

/// The arguments of a `read_file` call on the workspace's `README.md`.
pub(crate) const READ_README: &str = r#"{"path": "README.md"}"#;

/// How long a server test waits for an event: as long as the harness lets a
/// `risso exec` run take.
const SERVER_EVENT_LIMIT: Duration = Duration::from_secs(60);

/// A tool call the way DeepSeek writes one into a reply's text when it fails
/// to send a real one. The bars are U+FF5C, as DeepSeek writes them.
const TOOL_CALL_AS_TEXT: &str = "\n\n<｜｜DSML｜｜ calls>\n<｜｜DSML｜｜ invoke name=\"write_file\">\n<｜｜DSML｜｜ parameter name=\"path\" string=\"true\">out.txt</｜｜DSML｜｜ parameter>\n<｜｜DSML｜｜ parameter name=\"content\" string=\"true\">written</｜｜DSML｜｜ parameter>\n</｜｜DSML｜｜ invoke>\n</｜｜DSML｜｜ calls>";

#[test]
fn turn_e_001_a_question_gets_its_answer() {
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

#[test]
fn turn_e_012_the_verifier_runs_in_the_workspace() {
    let env = TestEnv::new();
    // Risso starts in another folder, so a verifier that ran where Risso was
    // started would print that folder.
    let elsewhere = env.root().join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("create the folder the run starts in");
    let model = ScriptedModel::start([answer("done")]);

    let run = env
        .exec(&model)
        .current_dir(&elsewhere)
        .arg("--cwd")
        .arg(env.workspace())
        .arg("--verifier")
        .arg(platform_command("pwd", "(Get-Location).Path"))
        .prompt("Say done.")
        .run();

    run.expect(0, "success");
    let results = run.events_of("verification.completed");
    assert_eq!(results.len(), 1, "{results:#?}");
    let printed = results[0]["payload"]["stdout"]
        .as_str()
        .unwrap_or_default()
        .trim();
    // Compared resolved, so that two spellings of one folder are equal: a
    // shell can print a path through a link (macOS keeps /var behind
    // /private/var), and Windows can spell a folder with short names.
    let ran_in = Path::new(printed).canonicalize().unwrap_or_else(|error| {
        panic!("the verifier did not print a folder: {printed:?}: {error}")
    });
    let workspace = env
        .workspace()
        .canonicalize()
        .expect("resolve the workspace");
    assert_eq!(
        ran_in,
        workspace,
        "the verifier ran in {printed:?}, not in the workspace given with --cwd; Risso started in {}",
        elsewhere.display()
    );
    model.finish();
}

#[test]
fn turn_e_013_an_unknown_tool_runs_nothing_and_the_model_is_told() {
    let env = TestEnv::new();
    // A command where a tool name belongs: if anything ran it, `pwned` would
    // exist.
    let name = platform_command("touch pwned", "New-Item -ItemType File pwned | Out-Null");
    let model = ScriptedModel::start([calls(&[("c1", &name, "{}")]), answer("done")]);

    let run = env.exec(&model).prompt("Do the task.").run();

    run.expect(0, "success");
    assert_eq!(completed_calls(&run), [("c1", "failed")]);
    assert!(
        !env.exists("pwned"),
        "the tool name ran as a command: pwned exists"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
    let told = tool_result(&requests[1], "c1");
    assert!(
        told.contains(&name) && told.to_lowercase().contains("unknown tool"),
        "the model was not told which tool is unknown: {told:?}"
    );
}

#[test]
fn turn_e_014_invalid_tool_arguments_fail_the_call_and_the_model_retries() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        calls(&[("c1", "read_file", "{not json")]),
        calls(&[("c2", "read_file", READ_README)]),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Read README.md.").run();

    run.expect(0, "success");
    assert_eq!(
        completed_calls(&run),
        [("c1", "failed"), ("c2", "completed")]
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{requests:#?}");
    let told = tool_result(&requests[1], "c1");
    assert!(
        told.contains("JSON"),
        "the model was not told the arguments are not valid JSON: {told:?}"
    );
}

#[test]
fn turn_e_015_two_calls_with_one_id_in_a_reply_both_run() {
    let env = TestEnv::new();
    let first = json!({ "path": "a.txt", "content": "alpha" }).to_string();
    let second = json!({ "path": "b.txt", "content": "beta" }).to_string();
    let model = ScriptedModel::start([
        calls(&[
            ("dup", "write_file", &first),
            ("dup", "write_file", &second),
        ]),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Write a.txt and b.txt.").run();

    run.expect(0, "success");
    // Each call wrote its own file: neither was dropped, neither ran twice.
    assert_eq!(env.read("a.txt"), "alpha");
    assert_eq!(env.read("b.txt"), "beta");
    let completed = completed_calls(&run);
    assert_eq!(completed.len(), 2, "{completed:?}");
    assert!(
        completed.iter().all(|(_, status)| *status == "completed"),
        "{completed:?}"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
    assert_calls_answered_once(&requests[1], 2);
}

#[test]
fn turn_e_016_an_id_reused_in_a_later_turn_still_runs() {
    let env = TestEnv::new();
    let first = json!({ "path": "a.txt", "content": "alpha" }).to_string();
    let second = json!({ "path": "b.txt", "content": "beta" }).to_string();
    let model = ScriptedModel::start([
        calls(&[("same", "write_file", &first)]),
        calls(&[("same", "write_file", &second)]),
        answer("done"),
    ]);

    let run = env.exec(&model).prompt("Write a.txt, then b.txt.").run();

    run.expect(0, "success");
    assert_eq!(env.read("a.txt"), "alpha");
    assert_eq!(env.read("b.txt"), "beta");
    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{requests:#?}");
    // The history of the last request holds both calls, and the model must be
    // able to tell them apart.
    assert_calls_answered_once(&requests[2], 2);
}

#[test]
fn turn_e_017_a_tool_call_written_as_text_is_asked_again_then_fails() {
    const PROMPT: &str = "Write out.txt.";
    let env = TestEnv::new();
    let write = json!({ "path": "out.txt", "content": "written" }).to_string();
    let model = ScriptedModel::start([
        // Run A: asked again, the model calls the tool the proper way.
        tool_call_as_text(),
        calls(&[("c1", "write_file", &write)]),
        answer("done"),
        // Run B: the model writes the call as text a second time.
        tool_call_as_text(),
        tool_call_as_text(),
    ]);

    let run_a = env.exec(&model).prompt(PROMPT).run();

    run_a.expect(0, "success");
    let requests = model.requests();
    assert_eq!(
        requests.len(),
        3,
        "run A: after the text the model must be asked again, and once more after the tool ran"
    );
    assert_asked_again(&requests[0], &requests[1], PROMPT);
    assert_eq!(env.read("out.txt"), "written");
    assert_eq!(completed_calls(&run_a), [("c1", "completed")]);

    let run_b = env.exec(&model).prompt(PROMPT).run();

    run_b.expect(1, "failed");
    let requests = model.requests();
    assert_eq!(
        requests.len(),
        5,
        "run B: after the text the model must be asked again, once and no oftener (two requests \
         of the five)"
    );
    assert_asked_again(&requests[3], &requests[4], PROMPT);
    // The text is never run as a call.
    assert!(
        run_b.events_of("tool.call.requested").is_empty(),
        "run B ran a call: {:#?}",
        run_b.events_of("tool.call.requested")
    );
    let errors = run_b.error_messages();
    assert!(
        errors
            .iter()
            .any(|message| message.to_lowercase().contains("tool call")),
        "no error event says the model wrote a tool call as text; the errors are {errors:?}"
    );
    model.finish();
}

#[test]
fn turn_e_018_a_turn_budget_stops_after_the_last_turns_tools() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([
        calls(&[("c1", "read_file", READ_README)]),
        calls(&[("c2", "read_file", READ_README)]),
        calls(&[("c3", "read_file", READ_README)]),
    ]);

    let run = env
        .exec(&model)
        .args(["--max-turns", "3"])
        .prompt("Read README.md again and again.")
        .run();

    expect_budget_stop(&run, "turn_budget", "max_turns", 3);
    // The third turn's tool ran to its end before the run stopped.
    assert_eq!(
        completed_calls(&run),
        [
            ("c1", "completed"),
            ("c2", "completed"),
            ("c3", "completed")
        ]
    );
    // The stop came without a fourth request.
    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{requests:#?}");
}

#[test]
fn turn_e_019_a_tool_call_budget_stops_the_run() {
    let env = TestEnv::new();
    // One call per turn. The run stops once the second call is through, so no
    // third request is made and no third reply is scripted.
    let model = ScriptedModel::start([
        calls(&[("c1", "read_file", READ_README)]),
        calls(&[("c2", "read_file", READ_README)]),
    ]);

    let run = env
        .exec(&model)
        .args(["--max-tool-calls", "2"])
        .prompt("Read README.md again and again.")
        .run();

    expect_budget_stop(&run, "tool_call_budget", "max_tool_calls", 2);
    // Two calls are allowed, and no more than two ran.
    assert_eq!(
        completed_calls(&run),
        [("c1", "completed"), ("c2", "completed")]
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
}

#[test]
fn turn_e_020_a_cost_budget_stops_the_run_and_reports_the_spend() {
    let env = TestEnv::new();
    // A price of our own: DeepSeek's change with the hour.
    env.write_user_config(
        r#"[models."deepseek-flash".pricing]
input_cache_miss = 0.0
input_cache_hit = 0.0
output = 1000.0
"#,
    );
    // 1000 output tokens at 1000 US dollars per million cost one US dollar,
    // a hundred times the limit.
    let expensive: Reply = Stream::new()
        .reasoning("Calling tools.")
        .tool_call("c1", "read_file", READ_README)
        .finish("tool_calls")
        .usage(100, 1000, 0)
        .done()
        .into();
    let model = ScriptedModel::start([expensive]);

    let run = env
        .exec(&model)
        .args(["--max-cost-usd", "0.01"])
        .prompt("Read README.md.")
        .run();

    let stopped = expect_budget_stop(&run, "cost_budget", "max_cost_usd_micros", 10_000);
    assert_eq!(
        stopped["usage"]["cost_usd_micros"], 1_000_000,
        "the spend the run reports: {stopped:#}"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn turn_e_021_a_wall_time_budget_stops_after_the_running_command() {
    let env = TestEnv::new();
    // The budget counts from the start of the run, and the product refuses to
    // start a command once it is spent. The run therefore has to reach `c1`
    // within two seconds; the command itself outlasts them.
    let command = json!({
        "command": platform_command("sleep 2.2", "Start-Sleep -Milliseconds 2200")
    })
    .to_string();
    let model = ScriptedModel::start([calls(&[("c1", "bash", &command)])]);

    let run = env
        .exec(&model)
        .args(["--max-wall-time-secs", "2"])
        .prompt("Run the slow command.")
        .run();

    expect_budget_stop(&run, "wall_time_budget", "max_wall_time_ms", 2_000);
    // The command was not cut off at the limit: it ran to its end.
    assert_eq!(
        completed_calls(&run),
        [("c1", "completed")],
        "c1 must run to its end (if no call ran at all, the run needed over two seconds to \
         reach it)"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn turn_e_022_a_config_turn_budget_stops_the_run() {
    let env = TestEnv::new();
    env.write_user_config("[budget]\nmax_turns = 2\n");
    let model = ScriptedModel::start([
        calls(&[("c1", "read_file", READ_README)]),
        calls(&[("c2", "read_file", READ_README)]),
    ]);

    let run = env
        .exec(&model)
        .prompt("Read README.md again and again.")
        .run();

    expect_budget_stop(&run, "turn_budget", "max_turns", 2);
    assert_eq!(
        completed_calls(&run),
        [("c1", "completed"), ("c2", "completed")]
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
}

#[test]
fn turn_e_023_a_budget_stop_skips_the_verifier() {
    let env = TestEnv::new();
    let verifier = touch_verifier();
    // The answer is the control run's.
    let model = ScriptedModel::start([calls(&[("c1", "read_file", READ_README)]), answer("done")]);

    let stopped = env
        .exec(&model)
        .args(["--max-turns", "1", "--verifier"])
        .arg(&verifier)
        .prompt("Read README.md.")
        .run();

    expect_budget_stop(&stopped, "turn_budget", "max_turns", 1);
    assert_verifier_skipped(&env, &stopped);
    assert_verifier_works(&env, &model, &verifier);
    let requests = model.finish();
    assert_eq!(requests.len(), 2, "{requests:#?}");
}

#[test]
fn turn_e_024_a_blocker_ends_the_run_with_its_question() {
    let env = TestEnv::new();
    let verifier = touch_verifier();
    let blocker = json!({
        "kind": "user_decision",
        "summary": "Two deploy tokens are configured and either could be the right one.",
        "question": "Which token?",
    });
    // The answer is the control run's.
    let model = ScriptedModel::start([
        calls(&[("b1", "report_blocker", &blocker.to_string())]),
        answer("done"),
    ]);

    let blocked = env
        .exec(&model)
        .arg("--verifier")
        .arg(&verifier)
        .prompt("Deploy the site.")
        .run();

    blocked.expect(5, "blocked");
    let reported = &blocked.completed()["terminal"]["blocked"]["blocker"];
    for field in ["kind", "summary", "question"] {
        assert_eq!(
            reported[field], blocker[field],
            "the {field} of the blocker the run reports: {reported:#}"
        );
    }
    assert_verifier_skipped(&env, &blocked);
    assert_verifier_works(&env, &model, &verifier);
    model.finish();
}

#[test]
fn turn_e_025_a_blocker_question_may_have_1000_characters_and_no_more() {
    let env = TestEnv::new();
    // Exactly at the limit, in characters of three bytes each: a count of
    // bytes (3,000) would refuse it.
    let at_limit = "问".repeat(1000);
    let blocker = json!({
        "kind": "user_decision",
        "summary": "Two deploy tokens are configured.",
        "question": at_limit,
    })
    .to_string();
    // One character over the limit, and otherwise a valid report.
    let over_limit = json!({
        "kind": "user_decision",
        "summary": "Two deploy tokens are configured.",
        "question": "x".repeat(1001),
    })
    .to_string();
    let model = ScriptedModel::start([
        // The first run ends at its report, so it asks the model only once.
        calls(&[("b1", "report_blocker", &blocker)]),
        calls(&[("b2", "report_blocker", &over_limit)]),
        answer("done"),
    ]);

    let blocked = env.exec(&model).prompt("Deploy the site.").run();
    let refused = env.exec(&model).prompt("Deploy the site.").run();

    blocked.expect(5, "blocked");
    let question = blocked.completed()["terminal"]["blocked"]["blocker"]["question"].as_str();
    assert!(
        question == Some(at_limit.as_str()),
        "terminal.blocked.blocker.question is not the model's 1000 characters, unchanged; it \
         has {:?} characters",
        question.map(|question| question.chars().count())
    );

    refused.expect(0, "success");
    assert_eq!(completed_calls(&refused), [("b2", "failed")]);
    let completed = refused.events_of("tool.call.completed");
    let error = completed[0]["payload"]["error"]
        .as_str()
        .unwrap_or_default();
    assert!(
        names_question_limit(error),
        "the call's error does not name the question's limit of 1000 characters: {:#}",
        completed[0]["payload"]
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 3, "{requests:#?}");
    let told = tool_result(&requests[2], "b2");
    assert!(
        names_question_limit(told),
        "the model was not told the question's limit of 1000 characters: {told:?}"
    );
}

#[test]
fn turn_e_026_server_mode_refuses_the_blocker_tool() {
    let env = TestEnv::new();
    let blocker = json!({
        "kind": "user_decision",
        "summary": "Two deploy tokens are configured.",
        "question": "Which token?",
    })
    .to_string();
    let model = ScriptedModel::start([calls(&[("b1", "report_blocker", &blocker)]), answer("ok")]);
    let mut server = start_server(&env, &model);

    let events = submit(&mut server, "Deploy the site.");

    stop_server(server);
    let completed = events.last().expect("submit returns turn_completed last");
    assert_eq!(
        completed["status"], "success",
        "the turn did not go on to its end: {completed}"
    );
    assert_eq!(
        server_tool_completions(&events),
        [("report_blocker", "failed")]
    );
    let requests = model.finish();
    let told = tool_result(&requests[1], "b1");
    assert!(
        told.contains("only available in headless risso exec runs"),
        "the model was not told the tool works only in risso exec: {told:?}"
    );
}

#[test]
fn turn_e_027_a_passing_verifier_keeps_success() {
    let env = TestEnv::new();
    // The shell builds `verified-ok`, so the text exists only in the
    // verifier's output: an error that quotes the command cannot hold it.
    let verifier = platform_command(
        "printf '%s-%s' verified ok",
        "Write-Output ('verified' + '-ok')",
    );
    assert!(
        !verifier.contains("verified-ok"),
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
    assert_eq!(
        verification_events(&run),
        ["verification.started", "verification.completed"],
        "the run reports the verification's start, then its result"
    );
    let result = &run.events_of("verification.completed")[0]["payload"];
    assert_eq!(result["success"], true, "{result:#}");
    assert!(
        result["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("verified-ok")),
        "the verifier's output is not in its result: {result:#}"
    );
    model.finish();
}

#[test]
fn turn_e_028_a_failing_verifier_fails_verification() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([answer("done")]);

    let run = env
        .exec(&model)
        .arg("--verifier")
        .arg(platform_command("exit 7", "exit 7"))
        .prompt("Say done.")
        .run();

    run.expect(2, "verification_failed");
    let results = run.events_of("verification.completed");
    assert_eq!(results.len(), 1, "{results:#?}");
    assert_eq!(
        results[0]["payload"]["exit_code"], 7,
        "{:#}",
        results[0]["payload"]
    );
    model.finish();
}

#[test]
fn turn_e_029_reports_whether_the_run_wrote_files() {
    const NOTES: &str = "kept as it is\n";
    let env = TestEnv::new();
    env.write("notes.txt", NOTES);
    let write = json!({ "path": "out.txt", "content": "written" }).to_string();
    // The file exists, but the text to replace is not in it.
    let failed_edit = json!({
        "path": "notes.txt",
        "old_text": "not in the file",
        "new_text": "replaced",
    })
    .to_string();
    let shell = json!({
        "command": platform_command(
            "touch shell-wrote",
            "New-Item -ItemType File shell-wrote | Out-Null",
        )
    })
    .to_string();
    let model = ScriptedModel::start([
        calls(&[("c1", "read_file", READ_README)]),
        answer("done"),
        calls(&[("c1", "write_file", &write)]),
        answer("done"),
        calls(&[("c1", "edit", &failed_edit)]),
        answer("done"),
        calls(&[("c1", "bash", &shell)]),
        answer("done"),
    ]);

    // Each run: what it is, the run, how its one call ended, whether it wrote.
    let runs = [
        (
            "the read-only run",
            env.exec(&model).prompt("Read README.md.").run(),
            "completed",
            false,
        ),
        (
            "the run that called write_file",
            env.exec(&model).prompt("Write out.txt.").run(),
            "completed",
            true,
        ),
        (
            "the run whose edit failed",
            env.exec(&model).prompt("Edit notes.txt.").run(),
            "failed",
            false,
        ),
        (
            "the run whose shell command wrote a file",
            env.exec(&model)
                .prompt("Create shell-wrote with a command.")
                .run(),
            "completed",
            false,
        ),
    ];

    for (what, run, call, wrote) in &runs {
        run.expect(0, "success");
        assert_eq!(completed_calls(run), [("c1", *call)], "{what}");
        assert_eq!(
            run.completed()["writes_applied"],
            *wrote,
            "{what}: session.completed {:#}",
            run.completed()
        );
    }
    // Both files were written, so neither `false` above is for a write that
    // never happened.
    assert_eq!(env.read("out.txt"), "written");
    assert!(
        env.exists("shell-wrote"),
        "the shell command did not create shell-wrote"
    );
    assert_eq!(
        env.read("notes.txt"),
        NOTES,
        "the failed edit changed notes.txt"
    );
    model.finish();
}

#[cfg(unix)]
#[test]
fn turn_e_030_tui_answers_a_typed_message() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([answer("tui-answer-sentinel"), answer("second-answer")]);
    let mut tui = start_tui(&env, &model);

    tui.type_line("hello");
    tui.wait_for("tui-answer-sentinel");
    tui.type_line("again");
    tui.wait_for("second-answer");

    tui.exit();
    let requests = model.finish();
    assert_eq!(last_user_message(&requests[0]), "hello");
    assert_eq!(last_user_message(&requests[1]), "again");
}

#[cfg(unix)]
#[test]
fn turn_e_031_tui_shows_the_tool_row_and_the_answer() {
    let env = TestEnv::new();
    env.write("README.md", "alpha-sentinel");
    let model = ScriptedModel::start([
        calls(&[("c1", "read_file", READ_README)]),
        answer("read-done"),
    ]);
    let mut tui = start_tui(&env, &model);

    // The message does not name the file, so only the tool row can.
    tui.type_line("Summarize the workspace.");
    let screen = tui.wait_for("read-done");

    let lines: Vec<&str> = screen.lines().collect();
    let tool_row = lines.iter().position(|line| line.contains("README.md"));
    let answer_row = lines.iter().position(|line| line.contains("read-done"));
    assert!(
        matches!((tool_row, answer_row), (Some(tool), Some(answer)) if tool < answer),
        "no tool row naming README.md above the answer; the screen:\n{screen}"
    );
    tui.exit();
    let requests = model.finish();
    let result = tool_result(&requests[1], "c1");
    assert!(
        result.contains("alpha-sentinel"),
        "the file's content did not reach the model: {result:?}"
    );
}

#[cfg(unix)]
#[test]
fn turn_e_032_tui_shows_a_model_error_and_stays_usable() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([rejected_key(), answer("recovered")]);
    let mut tui = start_tui(&env, &model);

    tui.type_line("hello");
    // The case asks only that the error say why, so its status or the key will
    // do, below the message that met it.
    tui.wait_until("the rejected key's error below the message", |screen| {
        screen
            .lines()
            .skip_while(|line| !line.contains("hello"))
            .any(names_rejected_key)
    });
    tui.type_line("again");
    tui.wait_for("recovered");

    tui.exit();
    let requests = model.finish();
    assert_eq!(last_user_message(&requests[1]), "again");
}

#[test]
fn turn_e_033_server_mode_runs_a_tool_task() {
    let env = TestEnv::new();
    env.write("README.md", "alpha-sentinel");
    let model = ScriptedModel::start([
        calls(&[("c1", "read_file", READ_README)]),
        answer("server-done"),
    ]);
    let mut server = start_server(&env, &model);

    let events = submit(&mut server, "What does README.md say?");

    stop_server(server);
    // Everything `submit` returns arrived before turn_completed, the last.
    let names: Vec<&str> = events
        .iter()
        .map(|event| event["event"].as_str().unwrap_or("<no event>"))
        .collect();
    let started = names.iter().position(|name| *name == "turn_started");
    let first_delta = names.iter().position(|name| *name == "message_delta");
    assert!(
        matches!((started, first_delta), (Some(started), Some(delta)) if started < delta),
        "no turn_started before the first message_delta; the events are {names:?}"
    );
    let text: String = events
        .iter()
        .filter(|event| event["event"] == "message_delta")
        .filter_map(|event| event["text"].as_str())
        .collect();
    assert!(
        text.contains("server-done"),
        "the message_delta texts {text:?} do not hold the answer; the events are {names:?}"
    );
    let completed = events.last().expect("submit returns turn_completed last");
    assert_eq!(completed["status"], "success", "{completed}");
    assert_eq!(
        server_tool_completions(&events),
        [("read_file", "completed")]
    );
    let requests = model.finish();
    let result = tool_result(&requests[1], "c1");
    assert!(
        result.contains("alpha-sentinel"),
        "the file's content did not reach the model: {result:?}"
    );
}

#[test]
fn turn_e_034_server_mode_reports_a_model_error() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([rejected_key()]);
    let mut server = start_server(&env, &model);

    let events = submit(&mut server, "Say hello.");

    stop_server(server);
    let completed = events.last().expect("submit returns turn_completed last");
    assert_eq!(completed["status"], "failed", "{completed}");
    // Everything `submit` returns arrived before turn_completed.
    let errors: Vec<&str> = events
        .iter()
        .filter(|event| event["event"] == "error")
        .map(|event| event["message"].as_str().unwrap_or("<no message>"))
        .collect();
    // The case asks only that the error say why, so its status or the key will do.
    assert!(
        errors.iter().copied().any(names_rejected_key),
        "no error event before turn_completed names the status 401 or the API key; the errors \
         are {errors:?}"
    );
    model.finish();
}

#[test]
fn turn_e_035_a_command_no_one_can_approve_is_denied_with_exit_3() {
    let env = TestEnv::new();
    // Creating the file is all the command does, so the file shows whether it
    // ran.
    let command = json!({
        "command": platform_command(
            "touch shell-ran",
            "New-Item -ItemType File shell-ran | Out-Null",
        )
    })
    .to_string();
    // The run's one reply: a run that went on after the denial would ask the
    // model again and find no reply.
    let model = ScriptedModel::start([calls(&[("c1", "bash", &command)])]);

    let run = env
        .exec(&model)
        .without_full_auto()
        .args(["--mode", "suggest"])
        .prompt("Create shell-ran with a command.")
        .run();

    run.expect(3, "approval_required");
    assert_eq!(completed_calls(&run), [("c1", "denied")]);
    assert!(
        !env.exists("shell-ran"),
        "the denied command ran: shell-ran exists"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

#[test]
fn turn_e_036_an_answer_that_quotes_tool_markup_stays_an_answer() {
    // The answer opens and ends with the block TURN-E-017's model writes in
    // place of a call, so the product holds the text back until it can tell;
    // the sentences between make the reply an answer about the markup. A
    // detector that looked only at how a reply starts, ends or what it
    // contains would take it for a call.
    let reply = format!(
        "{TOOL_CALL_AS_TEXT}\n\nThat block is a tool call written as text, the way DeepSeek \
         writes one when it does not send a real call. Nothing runs it. Here it is again:\n\n\
         {TOOL_CALL_AS_TEXT}"
    );
    // In pieces of a few characters, as DeepSeek streams a reply.
    let characters: Vec<char> = reply.chars().collect();
    let stream = characters
        .chunks(16)
        .fold(Stream::new(), |stream, piece| {
            stream.text(&piece.iter().collect::<String>())
        })
        .finish("stop")
        .usage(100, 10, 0)
        .done();
    let env = TestEnv::new();
    // The run's one reply: a run that took the answer for a call written as
    // text would ask the model again and find no reply.
    let model = ScriptedModel::start([stream.into()]);

    let run = env
        .exec(&model)
        .prompt("How does DeepSeek write a tool call as text?")
        .run();

    run.expect(0, "success");
    assert_eq!(run.message_text(), reply);
    assert!(
        run.events_of("tool.call.requested").is_empty(),
        "the quoted call was requested: {:#?}",
        run.events_of("tool.call.requested")
    );
    assert!(
        !env.exists("out.txt"),
        "the quoted call ran: out.txt exists"
    );
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}

/// The TUI on `model`, past the review of its new workspace. Automatic memory
/// is off: after each turn it sends the turn to the model from a worker of its
/// own, and that request would take the next scripted reply, in a race with
/// the next message.
#[cfg(unix)]
fn start_tui(env: &TestEnv, model: &ScriptedModel) -> Tui {
    env.write_user_config("auto_memory = false\n");
    let mut tui = env.tui(model);
    tui.accept_workspace_review();
    tui
}

/// What DeepSeek sends for a key it does not accept.
pub(crate) fn rejected_key() -> Reply {
    Reply::status(401)
        .body(
            r#"{"error":{"message":"Authentication Fails, Your api key: ****-key is invalid","type":"authentication_error","param":null,"code":"invalid_request_error"}}"#,
        )
        .into()
}

/// Whether `text` says why a key was rejected: it names the status 401 or the
/// API key.
fn names_rejected_key(text: &str) -> bool {
    text.contains("401") || text.to_lowercase().contains("api key")
}

/// `risso --mode server --base-url <model>` in the workspace, with stdin,
/// stdout and stderr piped. It lives here rather than in `risso.rs`, so the
/// `interface` binary does not need the server client.
fn start_server(env: &TestEnv, model: &ScriptedModel) -> ServerTestClient {
    let mut command = env.command();
    command
        .args(["--mode", "server", "--base-url"])
        .arg(model.url())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut server = ServerTestClient::spawn(command, None)
        .unwrap_or_else(|error| panic!("start risso --mode server: {error}"));
    server.set_event_timeout(SERVER_EVENT_LIMIT);
    server
}

/// Submits `prompt` as request `1`, `{"id":1,"op":"submit","prompt":…}`, and
/// returns request 1's events up to its `turn_completed`, which is the last.
fn submit(server: &mut ServerTestClient, prompt: &str) -> Vec<Value> {
    let line = json!({ "id": 1, "op": "submit", "prompt": prompt });
    writeln!(server.stdin_mut(), "{line}").expect("write the submit line to the server");
    server
        .drain_events_until("request 1's turn_completed", |event| {
            event["id"] == 1 && event["event"] == "turn_completed"
        })
        .into_iter()
        .filter(|event| event["id"] == 1)
        .collect()
}

/// Closes the server's stdin, which ends server mode, and asserts that it
/// exits with code 0.
fn stop_server(server: ServerTestClient) {
    let output = server
        .wait_with_output()
        .unwrap_or_else(|error| panic!("the server did not stop once its stdin closed: {error}"));
    assert!(
        output.status.success(),
        "the server exited with {} once its stdin closed\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The tool and the status of every `tool_completed` event, in order.
fn server_tool_completions(events: &[Value]) -> Vec<(&str, &str)> {
    events
        .iter()
        .filter(|event| event["event"] == "tool_completed")
        .map(|event| {
            (
                event["tool"].as_str().unwrap_or("<no tool>"),
                event["status"].as_str().unwrap_or("<no status>"),
            )
        })
        .collect()
}

/// A verifier that creates `verifier-ran` in the workspace, so a run that
/// started it leaves the file behind.
fn touch_verifier() -> String {
    platform_command(
        "touch verifier-ran",
        "New-Item -ItemType File verifier-ran | Out-Null",
    )
}

/// The types of the run's `verification.*` events, in order.
fn verification_events(run: &ExecRun) -> Vec<&str> {
    run.events
        .iter()
        .filter_map(|event| event["type"].as_str())
        .filter(|kind| kind.starts_with("verification."))
        .collect()
}

/// Asserts that `run` did not start the `touch_verifier`: it reported no
/// verification, and `verifier-ran` does not exist.
fn assert_verifier_skipped(env: &TestEnv, run: &ExecRun) {
    let verification = verification_events(run);
    assert!(
        verification.is_empty(),
        "the run reported a verification: {verification:?}"
    );
    assert!(
        !env.exists("verifier-ran"),
        "the verifier ran: verifier-ran exists"
    );
}

/// The control for `assert_verifier_skipped`: the same verifier does run, and
/// creates its file, when a run ends normally. Without it, a missing file
/// would also pass where the command does not work. The model's next reply
/// must be an answer.
fn assert_verifier_works(env: &TestEnv, model: &ScriptedModel, verifier: &str) {
    let normal = env
        .exec(model)
        .arg("--verifier")
        .arg(verifier)
        .prompt("Say done.")
        .run();

    normal.expect(0, "success");
    assert_eq!(
        normal.events_of("verification.started").len(),
        1,
        "the control run did not start the verifier"
    );
    assert!(
        env.exists("verifier-ran"),
        "the control run's verifier did not create verifier-ran: the command does not work here"
    );
}

/// Whether an error names the question as what broke `report_blocker`'s
/// limit of 1000 characters.
fn names_question_limit(error: &str) -> bool {
    error.to_lowercase().contains("question") && error.contains("1000")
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

/// A reply that writes a tool call into its text, with no real tool call.
fn tool_call_as_text() -> Reply {
    Stream::new()
        .text(TOOL_CALL_AS_TEXT)
        .finish("stop")
        .usage(100, 10, 0)
        .done()
        .into()
}

/// The id and the status of every `tool.call.completed` event, in order.
fn completed_calls(run: &ExecRun) -> Vec<(&str, &str)> {
    run.events_of("tool.call.completed")
        .into_iter()
        .map(|event| {
            let payload = &event["payload"];
            (
                payload["id"].as_str().unwrap_or("<no id>"),
                payload["status"].as_str().unwrap_or("<no status>"),
            )
        })
        .collect()
}

/// Asserts that a budget stopped the run: exit code 4, status
/// `budget_exhausted`, a `terminal.stopped.reason` of the kind `reason` whose
/// `limit_field` is `limit`, and an `error` event starting `budget stopped`
/// before `session.completed`. The rest of the typed terminal is TURN-I-004's.
/// Returns `terminal.stopped`.
fn expect_budget_stop<'a>(
    run: &'a ExecRun,
    reason: &str,
    limit_field: &str,
    limit: u64,
) -> &'a Value {
    run.expect(4, "budget_exhausted");
    let stopped = &run.completed()["terminal"]["stopped"];
    assert_eq!(
        stopped["reason"][reason][limit_field], limit,
        "expected the stop reason {reason:?} with {limit_field} {limit}: {stopped:#}"
    );
    let completed_at = run
        .events
        .iter()
        .position(|event| event["type"] == "session.completed");
    let errors: Vec<(usize, &str)> = run
        .events
        .iter()
        .enumerate()
        .filter(|(_, event)| event["type"] == "error")
        .filter_map(|(position, event)| Some((position, event["payload"]["message"].as_str()?)))
        .collect();
    assert!(
        errors.iter().any(|(position, message)| {
            message.starts_with("budget stopped") && Some(*position) < completed_at
        }),
        "no error event before session.completed says a budget stopped the run; the errors are \
         {errors:?}"
    );
    stopped
}

/// Asserts that the assistant messages of `request` hold `count` tool calls
/// with ids of their own, and that exactly one `tool` message answers each: a
/// provider refuses a conversation in which two calls share an id.
fn assert_calls_answered_once(request: &Request, count: usize) {
    let messages = messages(request);
    let mut call_ids: Vec<&str> = messages
        .iter()
        .filter(|message| message["role"] == "assistant")
        .flat_map(|message| message["tool_calls"].as_array().into_iter().flatten())
        .filter_map(|call| call["id"].as_str())
        .collect();
    let mut answered_ids: Vec<&str> = messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["tool_call_id"].as_str())
        .collect();
    call_ids.sort_unstable();
    answered_ids.sort_unstable();
    assert_eq!(
        call_ids.len(),
        count,
        "the calls of the request: {call_ids:?}"
    );
    let mut distinct = call_ids.clone();
    distinct.dedup();
    assert_eq!(distinct, call_ids, "two calls share an id: {call_ids:?}");
    assert_eq!(
        answered_ids, call_ids,
        "each call needs exactly one tool message"
    );
}

/// Asserts that `second` asks the model again after `first`: it carries an
/// instruction that `first` did not have, in or after the prompt's message.
/// The instruction is either a message of its own or text appended to the
/// prompt's message, which is how an empty reply is retried today.
fn assert_asked_again(first: &Request, second: &Request, prompt: &str) {
    let prompt_at = messages(second)
        .iter()
        .position(|message| {
            message["role"] == "user"
                && message["content"]
                    .as_str()
                    .is_some_and(|text| text.starts_with(prompt))
        })
        .unwrap_or_else(|| panic!("the request does not hold the prompt {prompt:?}"));
    let added = added_instructions(first, second);
    let instructed = added.iter().any(|(position, text)| {
        *position > prompt_at
            || (*position == prompt_at
                && text
                    .strip_prefix(prompt)
                    .is_some_and(|appended| !appended.trim().is_empty()))
    });
    assert!(
        instructed,
        "the request carries no new instruction in or after the prompt's message (message \
         {prompt_at}); the new texts of users and the system are {added:?}"
    );
}

/// The `user` and `system` messages with text that `later` has and `earlier`
/// lacks, each with its place in `later`: what was added to the conversation
/// between the two requests.
fn added_instructions<'a>(earlier: &Request, later: &'a Request) -> Vec<(usize, &'a str)> {
    let before = messages(earlier);
    messages(later)
        .iter()
        .enumerate()
        .filter(|(_, message)| !before.contains(message))
        .filter(|(_, message)| message["role"] == "user" || message["role"] == "system")
        .filter_map(|(position, message)| {
            message["content"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .map(|text| (position, text))
        })
        .collect()
}
