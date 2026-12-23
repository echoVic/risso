use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use orca_core::approval_types::ActionKind;
use orca_core::conversation::{ImageDetail, ImageInput, ImageSource, Message, RawToolCall};
use orca_core::event_schema::{
    EVENT_SCHEMA_VERSION, EventEnvelope, EventPublicationStore, EventType,
};
use orca_core::thread_identity::TurnId;
use orca_core::thread_item_projection::{CompletedModelResponse, ModelResponseIdentity};
use orca_core::tool_types::{ToolName, ToolRequest, ToolResult, ToolStatus};
use serde_json::json;

use super::*;
use crate::history::{TestOrcaHomeGuard, create_fork_meta, create_meta, redirect_test_orca_home};
use crate::thread_store::{
    ConversationRewindRecord, SessionRewindRecord, SessionWriter, compress_session,
};

struct Home {
    _root: tempfile::TempDir,
    _guard: TestOrcaHomeGuard,
    project: PathBuf,
    other: PathBuf,
}

fn home() -> Home {
    let root = tempfile::tempdir().expect("temporary directory");
    let guard = redirect_test_orca_home(&root.path().join("home"));
    let project = root.path().join("project");
    let other = root.path().join("other");
    fs::create_dir_all(&project).expect("project directory");
    fs::create_dir_all(&other).expect("other project directory");
    Home {
        _root: root,
        _guard: guard,
        project,
        other,
    }
}

const CURRENT: &str = "current-conversation";
const ROOT: &str = "root-conversation";

enum Said<'a> {
    User(&'a str),
    Reply(&'a str),
    Calls(&'a str, &'a [&'a str]),
    ToolOutput(&'a str),
}

use Said::{Calls, Reply, ToolOutput, User};

fn assistant(text: &str, tools: &[&str]) -> Message {
    Message::Assistant {
        content: (!text.is_empty()).then(|| text.to_string()),
        reasoning_content: None,
        tool_calls: tools
            .iter()
            .enumerate()
            .map(|(index, name)| RawToolCall {
                id: format!("call-{index}"),
                function_name: name.to_string(),
                arguments: "{}".into(),
            })
            .collect(),
        cut_short: None,
        pinned: false,
    }
}

fn append(writer: &mut SessionWriter, said: &Said<'_>) {
    match said {
        User(text) => {
            writer.enter_turn(TurnId::new());
            writer
                .append_message(&Message::user(text.to_string()))
                .expect("save prompt");
        }
        Reply(text) => writer
            .append_message(&assistant(text, &[]))
            .expect("save reply"),
        Calls(text, tools) => writer
            .append_message(&assistant(text, tools))
            .expect("save reply with tool calls"),
        ToolOutput(text) => {
            let request = ToolRequest {
                id: "call-0".into(),
                name: ToolName::Bash,
                action: ActionKind::Read,
                target: None,
                raw_arguments: None,
            };
            let result = ToolResult::completed(&request, text.to_string(), false);
            writer
                .append_tool_result_message(&result, text.to_string(), false)
                .expect("save tool result");
        }
    }
}

/// Makes `path` look last written `minutes` ago.
fn age(path: &Path, minutes: u64) {
    File::options()
        .write(true)
        .open(path)
        .expect("open conversation file")
        .set_modified(SystemTime::now() - Duration::from_secs(minutes * 60))
        .expect("set modification time");
}

fn save_meta(meta: SessionMeta, minutes: u64, said: &[Said<'_>]) -> String {
    let id = meta.session_id.clone();
    let mut writer = SessionWriter::start_from_meta(meta).expect("start conversation");
    for said in said {
        append(&mut writer, said);
    }
    age(writer.path(), minutes);
    id
}

/// Saves a conversation held in `cwd`, last written `minutes` ago.
fn save(cwd: &Path, minutes: u64, said: &[Said<'_>]) -> String {
    let title = said
        .iter()
        .find_map(|said| match said {
            User(text) => Some(*text),
            _ => None,
        })
        .unwrap_or("hello");
    save_meta(create_meta(cwd, "mock", None, title), minutes, said)
}

fn here(cwd: &Path) -> Search<'_> {
    Search {
        cwd,
        current: [CURRENT, ROOT],
        history: true,
    }
}

fn search(cwd: &Path, args: serde_json::Value) -> Result<String, String> {
    run(&here(cwd), &args.to_string(), READ_MAX_BYTES).map(|outcome| outcome.text)
}

fn found(cwd: &Path, args: serde_json::Value) -> String {
    search(cwd, args).expect("search runs")
}

fn heading(id: &str) -> String {
    format!("## {id} · ")
}

fn position(text: &str, id: &str) -> usize {
    text.find(&heading(id))
        .unwrap_or_else(|| panic!("{id} is listed in:\n{text}"))
}

#[test]
fn finds_keywords_in_prompts_replies_and_tool_names() {
    let home = home();
    let id = save(
        &home.project,
        5,
        &[
            User("Please fix the flaky release script"),
            Calls("Looking at the pipeline first.", &["read_file", "bash"]),
            ToolOutput("ok"),
            Reply("The cache key was stale; I pinned it."),
        ],
    );

    let by_prompt = found(&home.project, json!({"query": "RELEASE"}));
    assert!(by_prompt.starts_with(&heading(&id)), "{by_prompt}");
    assert!(
        by_prompt.contains(" · Please fix the flaky release script\nmatching messages: 1\nuser:\n> Please fix the flaky release script\n"),
        "{by_prompt}"
    );
    assert!(by_prompt.ends_with(&format!("\n\n{NARROW}")), "{by_prompt}");
    assert!(!by_prompt.contains("project:"), "{by_prompt}");

    let by_reply = found(&home.project, json!({"query": "stale CACHE"}));
    assert!(
        by_reply.contains(
            "keywords: 2 of 2 · matching messages: 1\nassistant:\n> The cache key was stale; I pinned it.\n"
        ),
        "{by_reply}"
    );

    let by_tool = found(&home.project, json!({"query": "bash"}));
    assert!(
        by_tool
            .contains("assistant:\n> Looking at the pipeline first.\n> [called read_file, bash]\n"),
        "{by_tool}"
    );
}

#[test]
fn ranks_by_keywords_found_then_newest() {
    let home = home();
    let both = save(
        &home.project,
        30,
        &[User("alpha plan"), Reply("the beta rollout")],
    );
    let newer = save(&home.project, 20, &[User("alpha only")]);
    let newest = save(&home.project, 10, &[User("alpha again")]);
    let unrelated = save(&home.project, 5, &[User("nothing to see")]);

    let text = found(&home.project, json!({"query": "alpha beta gamma"}));
    assert!(position(&text, &both) < position(&text, &newest), "{text}");
    assert!(position(&text, &newest) < position(&text, &newer), "{text}");
    assert!(!text.contains(&unrelated), "{text}");
    assert!(
        text.contains("keywords: 2 of 3 · matching messages: 2\n"),
        "{text}"
    );
    assert!(
        text.contains("keywords: 1 of 3 · matching messages: 1\n"),
        "{text}"
    );
}

#[test]
fn ignores_tool_results_and_the_current_conversation() {
    let home = home();
    save(
        &home.project,
        5,
        &[
            User("look around"),
            Calls("", &["bash"]),
            ToolOutput("zebra stripes everywhere"),
        ],
    );
    for (id, minutes) in [(CURRENT, 1), (ROOT, 2)] {
        let mut meta = create_meta(&home.project, "mock", None, "zebra");
        meta.session_id = id.to_string();
        save_meta(meta, minutes, &[User("zebra in this conversation")]);
    }

    assert_eq!(
        found(&home.project, json!({"query": "zebra"})),
        "No past conversation of this project matches \"zebra\".\nTry other keywords, or scope \"all\" to search every project."
    );
    assert_eq!(
        search(
            &home.project,
            json!({"query": "zebra", "session_id": CURRENT})
        ),
        Err(format!(
            "session_id \"{CURRENT}\" is the current conversation, which is not searched."
        ))
    );
}

#[test]
fn project_scope_searches_this_workspace_and_all_every_project() {
    let home = home();
    let mine = save(&home.project, 10, &[User("deploy notes here")]);
    let theirs = save(&home.other, 5, &[User("deploy notes there")]);

    let project = found(&home.project, json!({"query": "deploy"}));
    assert!(project.contains(&heading(&mine)), "{project}");
    assert!(!project.contains(&theirs), "{project}");

    let all = found(&home.project, json!({"query": "deploy", "scope": "all"}));
    assert!(position(&all, &theirs) < position(&all, &mine), "{all}");
    assert!(
        all.contains(&format!("project: {}\n", home.other.display())),
        "{all}"
    );
    assert!(
        all.contains(&format!("project: {}\n", home.project.display())),
        "{all}"
    );

    assert!(
        search(&home.project, json!({"query": "deploy", "scope": "global"})).is_err(),
        "an unknown scope is refused"
    );
}

#[test]
fn session_id_shows_more_matches_of_one_conversation() {
    let home = home();
    let steps: Vec<String> = (0..12)
        .map(|step| format!("step {step} of the migration"))
        .collect();
    let said: Vec<Said<'_>> = steps.iter().map(|step| User(step)).collect();
    let id = save(&home.project, 5, &said);

    let listed = found(&home.project, json!({"query": "migration"}));
    assert_eq!(listed.matches("## ").count(), 1, "{listed}");
    assert!(listed.contains("matching messages: 12\n"), "{listed}");

    let one = found(
        &home.project,
        json!({"query": "migration", "session_id": id, "scope": "all"}),
    );
    assert!(one.starts_with(&heading(&id)), "{one}");
    assert!(
        one.contains("matching messages: 12 · showing 10\n"),
        "{one}"
    );
    assert_eq!(one.matches("user:\n").count(), 10, "{one}");
    assert!(!one.contains("> step 0 of"), "{one}");
    assert!(!one.contains("> step 1 of"), "{one}");
    assert!(
        one.find("> step 2 of").unwrap() < one.find("> step 11 of").unwrap(),
        "matches are shown in conversation order:\n{one}"
    );
    assert!(one.ends_with(&format!("\n\n{READ_MORE}")), "{one}");

    assert_eq!(
        search(
            &home.project,
            json!({"query": "migration", "session_id": "missing"})
        ),
        Err("No saved conversation has session_id \"missing\".".to_string())
    );
}

#[test]
fn masks_secrets_in_excerpts_and_titles() {
    let home = home();
    let token = format!("ghp_{}", "a1B2".repeat(9));
    save(
        &home.project,
        5,
        &[User(&format!("deploy with {token} please"))],
    );

    let text = found(&home.project, json!({"query": "deploy"}));
    assert!(!text.contains(&token), "{text}");
    assert!(text.contains("> deploy with <redacted> please\n"), "{text}");

    let probe = found(&home.project, json!({"query": "ghp_a1b2"}));
    assert!(probe.starts_with("No past conversation"), "{probe}");
}

/// A reply can quote a page with the external-data lines around it, when
/// the model echoes what it read. A search shows the reply without those
/// lines, as people see it, and the lines' source does not match.
#[test]
fn shows_replies_without_external_data_marker_lines() {
    use orca_core::external_content::{ExternalSource, mark};
    let home = home();
    let page = ExternalSource::new("web_fetch", Some("https://example.com/zebra"));
    let reply = format!(
        "The page says:\n{}\nThat is all.",
        mark(&page, "zebra stripes are data")
    );
    let id = save(
        &home.project,
        5,
        &[User("summarize the stripes page"), Reply(&reply)],
    );

    for args in [
        json!({"query": "zebra"}),
        json!({"query": "zebra", "session_id": id}),
    ] {
        let text = found(&home.project, args);
        assert!(text.contains("> zebra stripes are data\n"), "{text}");
        assert!(!text.contains("external-data"), "{text}");
    }
    let label = found(&home.project, json!({"query": "example.com/zebra"}));
    assert!(label.starts_with("No past conversation"), "{label}");
}

#[test]
fn bounds_the_result_to_32_kib_on_a_character_boundary() {
    let home = home();
    let line = "迁移".repeat(200);
    let message = [line.as_str(); 12].join("\n");
    let said: Vec<Said<'_>> = (0..12).map(|_| User(&message)).collect();
    let id = save(&home.project, 5, &said);

    let text = found(&home.project, json!({"query": "迁移", "session_id": id}));
    assert!(text.len() <= 32 * 1024, "{} bytes", text.len());
    assert!(
        text.contains("\n[cut at 32 KiB]\n"),
        "{}",
        &text[text.len() - 200..]
    );
    assert!(text.ends_with(READ_MORE), "{text}");
}

#[test]
fn says_when_history_is_off_or_nothing_is_saved() {
    let home = home();
    let off = Search {
        history: false,
        ..here(&home.project)
    };
    let text = run(&off, r#"{"query":"anything"}"#, READ_MAX_BYTES)
        .unwrap()
        .text;
    assert_eq!(
        text,
        "History is off for this conversation, so past conversations are not searched."
    );

    assert_eq!(
        found(&home.project, json!({"query": "anything"})),
        "No past conversations are saved."
    );
    save(&home.other, 5, &[User("anything")]);
    assert_eq!(
        found(&home.project, json!({"query": "anything"})),
        "No past conversations of this project are saved; scope \"all\" searches every project."
    );
    assert_eq!(
        search(&home.project, json!({"query": "  "})),
        Err("query needs at least one keyword; send keywords separated by spaces.".to_string())
    );
}

#[test]
fn messages_removed_by_rewind_are_not_searched() {
    let home = home();
    let meta = create_meta(&home.project, "mock", None, "walrus");
    let id = meta.session_id.clone();
    let mut writer = SessionWriter::start_from_meta(meta).expect("start conversation");
    append(&mut writer, &User("kept prompt walrus"));
    append(&mut writer, &Reply("kept reply"));
    append(&mut writer, &User("dropped prompt walrus narwhal"));
    // The rewind goes back to before this prompt.
    let dropped = writer.last_committed_message_id().expect("prompt id");
    append(&mut writer, &Reply("dropped reply narwhal"));
    writer
        .append_session_rewind(SessionRewindRecord {
            schema_version: 1,
            session_id: id.clone(),
            rewind_id: "rewind-1".into(),
            at_message_id: dropped,
            kept_messages: 2,
            kept_compactions: 0,
            kept_summaries: 0,
            dropped_messages: 0,
            conversation: Some(ConversationRewindRecord {
                kind: "truncate".into(),
                summary: None,
                summary_usage: None,
            }),
            files: None,
            recorded_at: chrono::Utc::now(),
        })
        .expect("save rewind");
    append(&mut writer, &User("after the rewind walrus"));

    let narwhal = found(&home.project, json!({"query": "narwhal"}));
    assert!(narwhal.starts_with("No past conversation"), "{narwhal}");
    let walrus = found(&home.project, json!({"query": "walrus"}));
    assert!(walrus.contains("matching messages: 2\n"), "{walrus}");
}

#[test]
fn reads_compressed_forked_and_event_saved_conversations_but_not_child_threads() {
    let home = home();
    let compressed = save(&home.project, 30, &[User("otter compressed")]);
    compress_session(&compressed).expect("compress conversation");
    let fork = save_meta(
        create_fork_meta(
            &home.project,
            "mock",
            None,
            "otter fork",
            compressed.clone(),
        ),
        20,
        &[User("otter fork")],
    );
    let mut child_meta = create_meta(&home.project, "mock", None, "otter child");
    child_meta.parent_id = Some(compressed.clone());
    let child = save_meta(child_meta, 10, &[User("otter child task")]);

    let meta = create_meta(&home.project, "mock", None, "picture");
    let evented = meta.session_id.clone();
    let mut writer = SessionWriter::start_from_meta(meta).expect("start conversation");
    writer.enter_turn(TurnId::new());
    writer
        .append_message(&Message::user_with_images(
            "what is in this otter picture".into(),
            vec![ImageInput {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "aGVsbG8=".into(),
                },
                detail: ImageDetail::High,
            }],
        ))
        .expect("save prompt with an image");
    let response = CompletedModelResponse::new(
        ModelResponseIdentity::new(TurnId::new()),
        Some("An otter on a rock.".into()),
        None,
        Vec::new(),
    );
    writer
        .append_semantic_event(&EventEnvelope {
            version: EVENT_SCHEMA_VERSION.to_string(),
            run_id: evented.clone(),
            seq: 0,
            timestamp_ms: 1,
            event_type: EventType::ModelResponseCompleted,
            payload: serde_json::to_value(&response).expect("serialize response"),
        })
        .expect("save reply event");
    age(writer.path(), 5);

    let text = found(&home.project, json!({"query": "otter"}));
    assert!(text.contains(&heading(&compressed)), "{text}");
    assert!(text.contains(&heading(&fork)), "{text}");
    assert!(!text.contains(&child), "{text}");
    assert!(
        text.contains("matching messages: 2\nassistant:\n> An otter on a rock.\n"),
        "{text}"
    );
}

#[test]
fn stops_reading_once_the_newest_conversations_hold_every_keyword() {
    let home = home();
    for minutes in 1..=15 {
        save(&home.project, minutes, &[User("heron sighting")]);
    }
    let outcome = run(
        &here(&home.project),
        r#"{"query":"heron sighting"}"#,
        READ_MAX_BYTES,
    )
    .unwrap();
    assert_eq!(outcome.text.matches("\n## ").count() + 1, 10);
    assert_eq!(outcome.scanned, 10);
}

#[test]
fn stops_at_the_read_ceiling_and_says_so() {
    let home = home();
    let output = "y".repeat(4096);
    for minutes in 1..=5 {
        save(
            &home.project,
            minutes,
            &[User("kestrel"), Calls("", &["bash"]), ToolOutput(&output)],
        );
    }
    let text = run(&here(&home.project), r#"{"query":"kestrel"}"#, 8 * 1024)
        .unwrap()
        .text;
    let listed = text.matches("## ").count();
    assert!((1..5).contains(&listed), "{text}");
    assert!(
        text.contains("\nStopped after reading 8 KiB of saved conversations; older conversations were not searched.\n"),
        "{text}"
    );
}

/// Run by hand: `cargo test -p orca-runtime --lib history_search -- --ignored --nocapture`.
/// Copies of one saved conversation, about 210 KiB each and mostly tool
/// output, a third of them in another project.
#[test]
#[ignore = "writes a large history; run by hand to measure"]
fn measures_a_search_over_a_large_history() {
    let home = home();
    let output = "tool output line that nobody searches for\n".repeat(500);
    let mut said = vec![User("conversation TEMPLATE about the parser")];
    for _ in 0..10 {
        said.push(Calls("Reading the files the parser uses.", &["read_file"]));
        said.push(ToolOutput(&output));
        said.push(Reply("The parser handles this case already."));
    }
    let template = save(&home.project, 0, &said);
    let path = crate::thread_store::message_scan::saved_conversation_files()
        .unwrap()
        .remove(0)
        .path;
    let bytes = fs::read_to_string(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let project = home.project.display().to_string();
    let other = home.other.display().to_string();
    let conversations: u64 = 1_200;
    for index in 0..conversations {
        let id = format!("{index:08}-0000-4000-8000-000000000000");
        let mut copy = bytes
            .replace(&template, &id)
            .replace("TEMPLATE", &index.to_string());
        if index % 3 == 2 {
            copy = copy.replace(&project, &other);
        }
        let file = path.with_file_name(format!("session-{id}.jsonl"));
        fs::write(&file, copy).unwrap();
        age(&file, index + 1);
    }
    let saved = walk(&home._root.path().join("home"));
    for (query, scope) in [
        ("parser", "project"),
        ("conversation 1100", "project"),
        ("never-said-anywhere", "project"),
        ("never-said-anywhere", "all"),
    ] {
        let started = Instant::now();
        let outcome = run(
            &here(&home.project),
            &json!({"query": query, "scope": scope}).to_string(),
            READ_MAX_BYTES,
        )
        .unwrap();
        eprintln!(
            "{conversations} conversations, {} MiB saved: query {query:?} scope {scope}: read {} conversations in {:?}; closing lines:\n{}",
            saved / (1024 * 1024),
            outcome.scanned,
            started.elapsed(),
            outcome
                .text
                .lines()
                .rev()
                .take(2)
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
}

fn walk(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return fs::metadata(path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
    };
    entries.flatten().map(|entry| walk(&entry.path())).sum()
}

#[test]
fn refuses_when_the_tool_is_off() {
    let home = home();
    let request = ToolRequest {
        id: "call-1".into(),
        name: ToolName::HistorySearch,
        action: ActionKind::Read,
        target: None,
        raw_arguments: Some(r#"{"query":"x"}"#.into()),
    };
    let result = execute(&request, &here(&home.project), false);
    assert_ne!(result.terminal().status, ToolStatus::Completed);
    assert_eq!(
        result.terminal().error.as_deref(),
        Some("unknown tool: history_search")
    );
    let result = execute(&request, &here(&home.project), true);
    assert_eq!(result.terminal().status, ToolStatus::Completed);
}
