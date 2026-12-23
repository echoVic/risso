//! A deny rule refuses every call it covers, a read included, on each path
//! a call runs through, as it refuses a bash call: the call does not run,
//! the model is told why, and the turn ends.

use orca_core::approval_rules::PermissionRule;
use orca_core::approval_types::Decision;

use super::*;

/// What the file a rule denies holds; nothing of it may reach the model.
const SECRET: &str = "the launch code is 4242";

/// A conversation in `mode` in a workspace holding `secret.txt`, which the
/// rule `read_file secret*` denies, and `notes.txt` and `todo.txt`, which
/// no rule names, with `rules` added. Returns the workspace, the home in
/// it, which this thread uses until it is dropped, and the config.
fn a_workspace_with_a_secret(
    mode: ApprovalMode,
    rules: Vec<PermissionRule>,
) -> (
    tempfile::TempDir,
    crate::history::TestOrcaHomeGuard,
    RunConfig,
) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("secret.txt"), SECRET).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "plain notes").unwrap();
    std::fs::write(dir.path().join("todo.txt"), "plain todo").unwrap();
    let home = crate::history::redirect_test_orca_home(&dir.path().join("home"));
    let mut config = config(SubagentConfig::default());
    config.cwd = Some(dir.path().into());
    config.approval_mode = mode;
    config
        .permission_rules
        .rules
        .push(PermissionRule::new("read_file", "secret*", Decision::Deny));
    config.permission_rules.rules.extend(rules);
    (dir, home, config)
}

/// A model reply that calls each of `calls`, given as id, tool and
/// arguments.
fn reply_calling(calls: &[(&str, &str, serde_json::Value)]) -> serde_json::Value {
    let calls = calls
        .iter()
        .enumerate()
        .map(|(index, (id, name, arguments))| {
            serde_json::json!({"index": index, "id": id, "type": "function",
                "function": {"name": name, "arguments": arguments.to_string()}})
        })
        .collect::<Vec<_>>();
    serde_json::json!({"choices": [{
        "delta": {"reasoning_content": "Call the tools.", "tool_calls": calls},
        "finish_reason": "tool_calls"
    }]})
}

/// Runs one turn of `session`.
fn run(config: &RunConfig, session: &mut InteractiveSession) -> RunStatus {
    run_thread_turn_to_writer(
        config,
        session,
        &mut RuntimeSessionLifecycle::new("deny-rules"),
        "Look at the files",
        io::sink(),
        ControllerRunOptions::default(),
    )
    .unwrap()
}

/// The result the model was given in the request `body` for the call `id`.
fn result_of(body: &serde_json::Value, id: &str) -> String {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == id)
        .and_then(|message| message["content"].as_str())
        .unwrap_or_else(|| panic!("no result for {id}"))
        .to_string()
}

/// Nothing of the secret is in any request the model was sent.
fn the_secret_never_reached_the_model(requests: &[serde_json::Value]) {
    for request in requests {
        assert!(!request.to_string().contains(SECRET), "{request}");
    }
}

/// The rule holds for the path the tool resolves, whether the model writes
/// it as the rule does, from `./` or as an absolute path into the
/// workspace; the turn ends as on a denied bash call, and a read no rule
/// names still runs.
#[test]
fn a_deny_rule_refuses_a_read_however_its_path_is_written() {
    let (dir, _home, mut config) = a_workspace_with_a_secret(ApprovalMode::Suggest, Vec::new());
    // The workspace as the run knows it: on macOS the temporary directory is
    // behind a link, and the read tools refuse a path that goes through it.
    let workspace = dir.path().canonicalize().unwrap();
    let absolute = workspace.join("secret.txt").display().to_string();
    let mut paths = vec!["secret.txt", "./secret.txt", absolute.as_str()];
    // Where the file system ignores case, so does the rule: the path the
    // tool resolves has the case of the file's name.
    if workspace.join("SECRET.TXT").exists() {
        paths.push("SECRET.TXT");
    }
    let mut replies = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            reply_calling(&[(
                &format!("read-{index}"),
                "read_file",
                serde_json::json!({ "path": path }),
            )])
        })
        .collect::<Vec<_>>();
    replies.push(reply_calling(&[(
        "notes",
        "read_file",
        serde_json::json!({"path": "notes.txt"}),
    )]));
    replies.push(scripted_reply());
    let provider = serve_scripted_provider(&mut config, replies);
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    for path in &paths {
        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{path}"
        );
    }
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();

    the_secret_never_reached_the_model(&requests);
    let last = requests.last().unwrap();
    for (index, path) in paths.iter().enumerate() {
        let result = result_of(last, &format!("read-{index}"));
        assert!(
            result.contains("permission deny rule matches read_file secret.txt"),
            "{path}: {result}"
        );
    }
    assert!(result_of(last, "notes").contains("plain notes"));
}

/// In a batch of three reads where a rule denies the second, the first
/// runs, the second is denied and ends the turn, and the third does not
/// start, as when the second is a bash call a rule denies.
#[test]
fn a_deny_rule_refuses_one_read_of_a_batch_as_it_refuses_a_bash_call() {
    let (_dir, _home, mut config) = a_workspace_with_a_secret(ApprovalMode::Suggest, Vec::new());
    let provider = serve_scripted_provider(
        &mut config,
        [
            reply_calling(&[
                (
                    "notes",
                    "read_file",
                    serde_json::json!({"path": "notes.txt"}),
                ),
                (
                    "secret",
                    "read_file",
                    serde_json::json!({"path": "./secret.txt"}),
                ),
                ("todo", "read_file", serde_json::json!({"path": "todo.txt"})),
            ]),
            scripted_reply(),
        ],
    );
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    assert_eq!(run(&config, &mut session), RunStatus::ApprovalRequired);
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();

    the_secret_never_reached_the_model(&requests);
    assert!(result_of(&requests[1], "notes").contains("plain notes"));
    let denied = result_of(&requests[1], "secret");
    assert!(
        denied.contains("permission deny rule matches read_file secret.txt"),
        "{denied}"
    );
    let after = result_of(&requests[1], "todo");
    assert!(!after.contains("plain todo"), "{after}");
}

/// A script's own read of a file a rule denies is refused: the script is
/// told why, and nothing of the file reaches the model.
#[test]
fn a_deny_rule_refuses_a_read_a_script_makes() {
    let (_dir, _home, mut config) = a_workspace_with_a_secret(ApprovalMode::Suggest, Vec::new());
    config.tools.script.enabled = true;
    let script = r#"try {
        return await tools.read_file({ path: "./secret.txt" });
    } catch (error) {
        return "refused: " + (error.message || error);
    }"#;
    let provider = serve_scripted_provider(
        &mut config,
        [
            reply_calling(&[(
                "script",
                "run_script",
                serde_json::json!({ "script": script }),
            )]),
            scripted_reply(),
        ],
    );
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    run(&config, &mut session);
    let requests = provider.join().unwrap();

    the_secret_never_reached_the_model(&requests);
    let result = result_of(&requests[1], "script");
    assert!(
        result.contains("refused: permission deny rule matches read_file secret.txt"),
        "{result}"
    );
}

/// A read-only MCP tool a server rule denies does not run: the turn ends
/// as on a denied bash call, and the turn has read nothing from outside.
#[test]
fn a_deny_rule_refuses_a_read_only_mcp_tool() {
    let (dir, _home, mut config) = a_workspace_with_a_secret(
        ApprovalMode::FullAuto,
        vec![PermissionRule::whole_tool("mcp__docs__*", Decision::Deny)],
    );
    let registry = McpRegistry::from_changed_tools_for_test(
        vec![orca_core::mcp_types::McpTool {
            server: "docs".to_string(),
            name: "search".to_string(),
            schema_name: "mcp__docs__search".to_string(),
            description: Some("Search the docs.".to_string()),
            input_schema: serde_json::json!({"type": "object"}),
            read_only: true,
        }],
        &[],
        dir.path().join("mcp-credentials.json"),
    );
    let provider = serve_scripted_provider(
        &mut config,
        [
            reply_calling(&[("search", "mcp__docs__search", serde_json::json!({}))]),
            scripted_reply(),
        ],
    );
    let mut session =
        InteractiveSession::new_with_preloaded_and_mcp_registry(&config, "deny", None, registry)
            .unwrap();

    assert_eq!(run(&config, &mut session), RunStatus::ApprovalRequired);
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();

    let result = result_of(&requests[1], "search");
    assert!(
        result.contains("permission deny rule matches mcp__docs__search"),
        "{result}"
    );
    assert!(session.conversation().external_reads().is_empty());
}

/// `request_permissions` under a deny rule is denied in full-auto, which
/// would grant it, and in plan, which would ask: the gate denies it before
/// either.
#[test]
fn a_deny_rule_refuses_request_permissions_in_full_auto_and_in_plan() {
    for mode in [ApprovalMode::FullAuto, ApprovalMode::Plan] {
        let (dir, _home, mut config) = a_workspace_with_a_secret(
            mode,
            vec![PermissionRule::whole_tool(
                "request_permissions",
                Decision::Deny,
            )],
        );
        let elsewhere = dir.path().join("elsewhere").display().to_string();
        let provider = serve_scripted_provider(
            &mut config,
            [
                reply_calling(&[(
                    "widen",
                    "request_permissions",
                    serde_json::json!({
                        "reason": "write elsewhere",
                        "permissions": {"fileSystem": {"write": [elsewhere]}}
                    }),
                )]),
                scripted_reply(),
            ],
        );
        let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{mode:?}"
        );
        assert_eq!(run(&config, &mut session), RunStatus::Success, "{mode:?}");
        let requests = provider.join().unwrap();

        let result = result_of(&requests[1], "widen");
        assert!(
            result.contains("permission deny rule matches request_permissions"),
            "{mode:?}: {result}"
        );
    }
}

/// `schedule` and `memory_write` meet deny rules themselves, against what
/// they would save: a rule refuses such a call as a failed call and the
/// turn goes on. So the gate leaves them to it, and a surface that lets a
/// parked call go on does not say such a call does not run; a read the
/// rule names it does.
#[test]
fn a_tool_that_meets_deny_rules_itself_is_left_to_them() {
    let (dir, _home, config) = a_workspace_with_a_secret(
        ApprovalMode::Suggest,
        vec![
            PermissionRule::whole_tool("schedule", Decision::Deny),
            PermissionRule::whole_tool("memory_write", Decision::Deny),
        ],
    );
    let policy = crate::tool_execution::policy_for_tool_execution(&config);
    let parked = |name: &str, target: Option<&str>, arguments: serde_json::Value| {
        orca_core::task_types::PendingToolCallSummary {
            id: format!("{name}-call"),
            name: name.into(),
            action: ActionKind::Read,
            target: target.map(str::to_owned),
            arguments: arguments.to_string(),
            mcp_definition_changed: false,
            mcp_definition_change: None,
            mcp_definition_digest: None,
        }
    };

    for call in [
        parked(
            "schedule",
            None,
            serde_json::json!({"action": "create", "name": "Nightly", "prompt": "Check", "rule": {"every": "1d"}}),
        ),
        parked(
            "memory_write",
            None,
            serde_json::json!({"action": "create", "name": "deploys", "body": "Deploy on Fridays."}),
        ),
    ] {
        assert_eq!(
            crate::parked_call_gate_denial(&policy, &config, dir.path(), &call),
            None,
            "{}",
            call.name
        );
    }
    let read = parked(
        "read_file",
        Some("secret.txt"),
        serde_json::json!({"path": "secret.txt"}),
    );
    assert!(
        crate::parked_call_gate_denial(&policy, &config, dir.path(), &read)
            .is_some_and(|why| why.contains("permission deny rule matches read_file")),
    );
}

/// One call per reply: `writes` as tool and arguments, called `write-0`,
/// `write-1` and so on, then a reply with no call.
fn replies_calling_each(writes: &[(&str, serde_json::Value)]) -> Vec<serde_json::Value> {
    let mut replies = writes
        .iter()
        .enumerate()
        .map(|(index, (tool, arguments))| {
            reply_calling(&[(&format!("write-{index}"), tool, arguments.clone())])
        })
        .collect::<Vec<_>>();
    replies.push(scripted_reply());
    replies
}

/// A deny rule for `write_file` or `edit` holds for the file the call
/// writes, however its path is written: from `./`, as an absolute path into
/// the workspace, through `..`, through a link to the file or to a folder,
/// and for a file or a folder that does not exist yet. The turn ends as on
/// a denied bash call, nothing is written, and a write no rule names runs.
#[test]
fn a_deny_rule_refuses_a_write_however_its_path_is_written() {
    use serde_json::json;
    let (dir, _home, mut config) = a_workspace_with_a_secret(
        ApprovalMode::FullAuto,
        vec![
            PermissionRule::new("write_file", "secret*", Decision::Deny),
            PermissionRule::new("edit", "secret*", Decision::Deny),
            PermissionRule::new("write_file", "vault/**", Decision::Deny),
            PermissionRule::new("write_file", "**/id_rsa", Decision::Deny),
        ],
    );
    let workspace = dir.path().canonicalize().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let key = elsewhere.path().join("id_rsa");
    std::fs::write(&key, SECRET).unwrap();
    std::fs::create_dir(workspace.join("vault")).unwrap();
    std::fs::create_dir(workspace.join("sub")).unwrap();
    let absolute = workspace.join("secret.txt").display().to_string();
    let write = |path: &str| {
        (
            "write_file",
            json!({"path": path, "content": "overwritten"}),
        )
    };
    let edit = |path: &str| {
        (
            "edit",
            json!({"path": path, "old_text": "launch", "new_text": "lunch"}),
        )
    };
    let mut writes = vec![
        write("./secret.txt"),
        write(&absolute),
        write("sub/../secret.txt"),
        // A file, and a folder, that do not exist yet.
        write("./secret-new.txt"),
        write("./vault/new/key.txt"),
        edit("./secret.txt"),
        edit(&absolute),
    ];
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink("secret.txt", workspace.join("link.txt")).unwrap();
        symlink("vault", workspace.join("vault-link")).unwrap();
        symlink("secret-later.txt", workspace.join("later-link.txt")).unwrap();
        symlink(&key, workspace.join("key-link")).unwrap();
        writes.extend([
            // A link that leads out of the workspace.
            write("key-link"),
            write("link.txt"),
            write("vault-link/key.txt"),
            // A link to a file that does not exist yet.
            write("later-link.txt"),
            edit("link.txt"),
        ]);
    }
    if workspace.join("SECRET.TXT").exists() {
        writes.push(write("SECRET.TXT"));
    }
    let mut replies = replies_calling_each(&writes);
    replies.insert(
        writes.len(),
        reply_calling(&[(
            "notes",
            "write_file",
            json!({"path": "./notes.txt", "content": "new notes"}),
        )]),
    );
    let provider = serve_scripted_provider(&mut config, replies);
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    for (tool, arguments) in &writes {
        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{tool} {arguments}"
        );
    }
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();

    let last = requests.last().unwrap();
    for (index, (tool, arguments)) in writes.iter().enumerate() {
        let result = result_of(last, &format!("write-{index}"));
        assert!(
            result.contains(&format!("permission deny rule matches {tool} ")),
            "{tool} {arguments}: {result}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(workspace.join("secret.txt")).unwrap(),
        SECRET
    );
    assert_eq!(std::fs::read_to_string(&key).unwrap(), SECRET);
    for missing in [
        "secret-new.txt",
        "secret-later.txt",
        "vault/new",
        "vault/key.txt",
    ] {
        assert!(!workspace.join(missing).exists(), "{missing}");
    }
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "new notes"
    );
}

/// A prompt rule for a write asks however its path is written, in
/// full-auto too, since the strictest rule wins. An allow rule is no
/// broader than it was: it still has to name the path as the call wrote
/// it, so `./notes.txt` asks under an allow rule for `notes.txt`, as it did,
/// and `notes.txt` does not.
#[test]
fn a_prompt_rule_asks_for_a_write_however_its_path_is_written_and_an_allow_rule_is_no_broader() {
    use serde_json::json;
    for (mode, rule, path, asks) in [
        (ApprovalMode::FullAuto, Decision::Prompt, "./todo.txt", true),
        (ApprovalMode::FullAuto, Decision::Prompt, "todo.txt", true),
        (ApprovalMode::Suggest, Decision::Allow, "./todo.txt", true),
        (ApprovalMode::Suggest, Decision::Allow, "todo.txt", false),
    ] {
        let (dir, _home, mut config) = a_workspace_with_a_secret(
            mode,
            vec![PermissionRule::new("write_file", "todo.txt", rule)],
        );
        // Nobody answers here: a call that asks is refused as unanswered.
        config.output_format = OutputFormat::Jsonl;
        let writes = [("write_file", json!({"path": path, "content": "new todo"}))];
        let provider = serve_scripted_provider(&mut config, replies_calling_each(&writes));
        let mut session = InteractiveSession::new_with_preloaded(&config, "rules", None).unwrap();

        let status = run(&config, &mut session);
        let case = format!("{mode:?} {rule:?} {path}");
        let todo = std::fs::read_to_string(dir.path().join("todo.txt")).unwrap();
        if asks {
            assert_eq!(status, RunStatus::ApprovalRequired, "{case}");
            assert_eq!(todo, "plain todo", "{case}");
            assert_eq!(run(&config, &mut session), RunStatus::Success, "{case}");
        } else {
            assert_eq!(status, RunStatus::Success, "{case}");
            assert_eq!(todo, "new todo", "{case}");
        }
        let requests = provider.join().unwrap();
        let result = result_of(requests.last().unwrap(), "write-0");
        assert_eq!(
            result.contains("interactive confirmation unavailable"),
            asks,
            "{case}: {result}"
        );
    }
}

/// A rule written as an absolute path into the workspace holds for the
/// file the tool reads or writes, however the call names it: the rule is
/// matched against the absolute path the tool resolves, so a relative
/// call is covered too, as well as against the relative ones.
#[test]
fn a_rule_written_as_an_absolute_path_holds_inside_the_workspace() {
    use serde_json::json;
    let (dir, _home, mut config) = a_workspace_with_a_secret(ApprovalMode::FullAuto, Vec::new());
    let workspace = dir.path().canonicalize().unwrap();
    std::fs::create_dir(workspace.join("vault")).unwrap();
    std::fs::write(workspace.join("vault/key.txt"), SECRET).unwrap();
    let absolute = |path: &str| workspace.join(path).display().to_string();
    config.permission_rules.rules = vec![
        PermissionRule::new("read_file", absolute("secret.txt"), Decision::Deny),
        PermissionRule::new("read_file", absolute("vault/**"), Decision::Deny),
        PermissionRule::new("write_file", absolute("secret.txt"), Decision::Deny),
    ];
    let secret = absolute("secret.txt");
    let calls = [
        ("read_file", json!({"path": "secret.txt"})),
        ("read_file", json!({"path": secret})),
        ("read_file", json!({"path": "vault/key.txt"})),
        ("read_file", json!({"path": "./vault/key.txt"})),
        (
            "write_file",
            json!({"path": "./secret.txt", "content": "overwritten"}),
        ),
    ];
    let mut replies = replies_calling_each(&calls);
    replies.insert(
        calls.len(),
        reply_calling(&[("notes", "read_file", json!({"path": "notes.txt"}))]),
    );
    let provider = serve_scripted_provider(&mut config, replies);
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    for (tool, arguments) in &calls {
        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{tool} {arguments}"
        );
    }
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();

    the_secret_never_reached_the_model(&requests);
    let last = requests.last().unwrap();
    for (index, (tool, arguments)) in calls.iter().enumerate() {
        let result = result_of(last, &format!("write-{index}"));
        assert!(
            result.contains(&format!("permission deny rule matches {tool} ")),
            "{tool} {arguments}: {result}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(workspace.join("secret.txt")).unwrap(),
        SECRET
    );
    assert!(result_of(last, "notes").contains("plain notes"));
}

/// A rule for `grep` matches the file or folder the search names in
/// `path`, resolved as a read's path is, as well as the search pattern: a
/// search of a file a rule denies does not run, from the model or from a
/// script, and nothing of the file reaches the model. A search no rule
/// names still runs. A search of the whole workspace is not one the rule
/// names; what keeps the file out of it is an ignore file, as the docs say.
#[test]
fn a_deny_rule_for_grep_holds_for_the_path_it_searches() {
    use serde_json::json;
    let (dir, _home, mut config) = a_workspace_with_a_secret(
        ApprovalMode::Suggest,
        vec![PermissionRule::new("grep", "secret*", Decision::Deny)],
    );
    config.tools.script.enabled = true;
    std::fs::write(dir.path().join(".ignore"), "secret.txt\n").unwrap();
    let script = r#"try {
        return await tools.grep({ pattern: "launch", path: "./secret.txt" });
    } catch (error) {
        return "refused: " + (error.message || error);
    }"#;
    let calls = [
        ("grep", json!({"pattern": "launch", "path": "secret.txt"})),
        ("grep", json!({"pattern": "launch", "path": "./secret.txt"})),
    ];
    let mut replies = replies_calling_each(&calls);
    replies.insert(
        calls.len(),
        reply_calling(&[
            ("script", "run_script", json!({ "script": script })),
            (
                "notes",
                "grep",
                json!({"pattern": "plain", "path": "notes.txt"}),
            ),
            ("everywhere", "grep", json!({"pattern": "launch|plain"})),
        ]),
    );
    let provider = serve_scripted_provider(&mut config, replies);
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    for (tool, arguments) in &calls {
        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{tool} {arguments}"
        );
    }
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();

    the_secret_never_reached_the_model(&requests);
    let last = requests.last().unwrap();
    for (index, (tool, arguments)) in calls.iter().enumerate() {
        let result = result_of(last, &format!("write-{index}"));
        assert!(
            result.contains("permission deny rule matches grep secret.txt"),
            "{tool} {arguments}: {result}"
        );
    }
    let script = result_of(last, "script");
    assert!(
        script.contains("refused: permission deny rule matches grep secret.txt"),
        "{script}"
    );
    assert!(result_of(last, "notes").contains("plain notes"));
    let everywhere = result_of(last, "everywhere");
    assert!(everywhere.contains("plain notes"), "{everywhere}");
}

/// A rule for what a folder holds covers a `grep` of that folder, or of a
/// folder in it, which reads the files the rule is about.
#[test]
fn a_rule_for_a_folder_covers_a_search_of_it() {
    use serde_json::json;
    let (dir, _home, mut config) = a_workspace_with_a_secret(
        ApprovalMode::Suggest,
        vec![PermissionRule::new("grep", "vault/**", Decision::Deny)],
    );
    std::fs::create_dir_all(dir.path().join("vault/inner")).unwrap();
    std::fs::write(dir.path().join("vault/key.txt"), SECRET).unwrap();
    std::fs::write(dir.path().join("vault/inner/deep.txt"), SECRET).unwrap();
    let calls = [
        ("grep", json!({"pattern": "launch", "path": "vault"})),
        (
            "grep",
            json!({"pattern": "launch", "path": "./vault/inner/"}),
        ),
    ];
    let mut replies = replies_calling_each(&calls);
    replies.insert(
        calls.len(),
        reply_calling(&[(
            "notes",
            "grep",
            json!({"pattern": "plain", "path": "notes.txt"}),
        )]),
    );
    let provider = serve_scripted_provider(&mut config, replies);
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    for (tool, arguments) in &calls {
        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{tool} {arguments}"
        );
    }
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();
    the_secret_never_reached_the_model(&requests);
    let last = requests.last().unwrap();
    for (index, folder) in ["vault/", "vault/inner"].into_iter().enumerate() {
        assert_eq!(
            result_of(last, &format!("write-{index}")),
            format!("ERROR: permission deny rule matches grep {folder}")
        );
    }
    assert!(result_of(last, "notes").contains("plain notes"));
}

/// `read_document` reaches out, so the mode is asked about it, but it reads
/// a file as well: a deny rule holds, and a prompt rule asks, however the
/// path is written.
#[test]
fn a_rule_for_read_document_holds_however_its_path_is_written() {
    use serde_json::json;
    for (decision, refusal) in [
        (
            Decision::Deny,
            "permission deny rule matches read_document secret.pdf",
        ),
        (Decision::Prompt, "interactive confirmation unavailable"),
    ] {
        let (dir, _home, mut config) = a_workspace_with_a_secret(
            ApprovalMode::FullAuto,
            vec![PermissionRule::new("read_document", "secret*", decision)],
        );
        // Nobody answers here: a call that asks is refused as unanswered.
        config.output_format = OutputFormat::Jsonl;
        let workspace = dir.path().canonicalize().unwrap();
        std::fs::write(workspace.join("secret.pdf"), SECRET).unwrap();
        let absolute = workspace.join("secret.pdf").display().to_string();
        let calls = [
            ("read_document", json!({"path": "secret.pdf"})),
            ("read_document", json!({"path": "./secret.pdf"})),
            ("read_document", json!({"path": absolute})),
        ];
        let provider = serve_scripted_provider(&mut config, replies_calling_each(&calls));
        let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

        for (tool, arguments) in &calls {
            assert_eq!(
                run(&config, &mut session),
                RunStatus::ApprovalRequired,
                "{decision:?} {tool} {arguments}"
            );
        }
        assert_eq!(run(&config, &mut session), RunStatus::Success);
        let requests = provider.join().unwrap();
        for index in 0..calls.len() {
            let result = result_of(requests.last().unwrap(), &format!("write-{index}"));
            assert!(result.contains(refusal), "{decision:?}: {result}");
        }
    }
}

/// A rule written relative to the workspace is about what the workspace
/// holds, not about the folders the workspace itself is in: `**/vault/**`
/// covers `vault/key.txt` of a workspace in a folder called `vault`, and
/// none of its other files, for a read and for a write.
#[test]
fn a_relative_rule_is_not_about_the_folders_the_workspace_is_in() {
    use serde_json::json;
    let (dir, _home, mut config) = a_workspace_with_a_secret(
        ApprovalMode::FullAuto,
        vec![
            PermissionRule::new("read_file", "**/vault/**", Decision::Deny),
            PermissionRule::new("glob", "**/vault/**", Decision::Deny),
            PermissionRule::new("write_file", "**/vault/**", Decision::Deny),
        ],
    );
    let workspace = dir.path().join("vault/project");
    std::fs::create_dir_all(workspace.join("vault")).unwrap();
    let workspace = workspace.canonicalize().unwrap();
    std::fs::write(workspace.join("vault/key.txt"), SECRET).unwrap();
    std::fs::write(workspace.join("notes.txt"), "plain notes").unwrap();
    config.cwd = Some(workspace.clone());
    let absolute = workspace.join("notes.txt").display().to_string();
    let folder = workspace.display().to_string();
    let denied = [
        ("read_file", json!({"path": "vault/key.txt"})),
        (
            "glob",
            json!({"path": workspace.join("vault"), "pattern": "*"}),
        ),
        (
            "write_file",
            json!({"path": "./vault/key.txt", "content": "overwritten"}),
        ),
    ];
    let mut replies = replies_calling_each(&denied);
    replies.insert(
        denied.len(),
        reply_calling(&[
            ("read", "read_file", json!({"path": "notes.txt"})),
            ("absolute", "read_file", json!({"path": absolute})),
            ("glob", "glob", json!({"path": folder, "pattern": "*.txt"})),
            (
                "list",
                "list_files",
                json!({"path": folder, "pattern": "*"}),
            ),
            (
                "write",
                "write_file",
                json!({"path": "new.txt", "content": "new"}),
            ),
        ]),
    );
    let provider = serve_scripted_provider(&mut config, replies);
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    for (tool, arguments) in &denied {
        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{tool} {arguments}"
        );
    }
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();
    the_secret_never_reached_the_model(&requests);
    let last = requests.last().unwrap();
    for read in ["read", "absolute"] {
        assert!(result_of(last, read).contains("plain notes"), "{read}");
    }
    for listing in ["glob", "list"] {
        assert!(result_of(last, listing).contains("notes.txt"), "{listing}");
    }
    assert_eq!(
        std::fs::read_to_string(workspace.join("new.txt")).unwrap(),
        "new"
    );
}

/// A rule written with the path the session was started in holds, also
/// when that path goes through a link.
#[cfg(unix)]
#[test]
fn an_absolute_rule_holds_by_the_path_the_session_has() {
    use serde_json::json;
    let (dir, _home, mut config) = a_workspace_with_a_secret(ApprovalMode::FullAuto, Vec::new());
    let link = dir.path().join("link");
    std::fs::create_dir(dir.path().join("project")).unwrap();
    std::fs::write(dir.path().join("project/key.txt"), SECRET).unwrap();
    std::os::unix::fs::symlink("project", &link).unwrap();
    config.cwd = Some(link.clone());
    let rule = link.join("key.txt").display().to_string();
    config.permission_rules.rules = ["read_file", "write_file"]
        .map(|tool| PermissionRule::new(tool, rule.clone(), Decision::Deny))
        .into();
    let calls = [
        ("read_file", json!({"path": "key.txt"})),
        (
            "write_file",
            json!({"path": "key.txt", "content": "overwritten"}),
        ),
    ];
    let provider = serve_scripted_provider(&mut config, replies_calling_each(&calls));
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();
    for (tool, arguments) in &calls {
        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{tool} {arguments}"
        );
    }
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    the_secret_never_reached_the_model(&provider.join().unwrap());
}

/// A rule for what a folder holds, such as `vault/**`, covers a `glob` or
/// `list_files` call that lists that folder. For `glob` that is the call's
/// `path` or the part of the glob pattern before its first wildcard; for
/// `list_files`, which reads no pattern, it is `path`, whatever the pattern
/// says. A listing of another folder still runs.
#[test]
fn a_rule_for_a_folder_covers_a_listing_of_it() {
    use serde_json::json;
    let (dir, _home, mut config) = a_workspace_with_a_secret(
        ApprovalMode::Suggest,
        vec![
            PermissionRule::new("glob", "vault/**", Decision::Deny),
            PermissionRule::new("list_files", "vault/**", Decision::Deny),
        ],
    );
    std::fs::create_dir_all(dir.path().join("vault/inner")).unwrap();
    std::fs::write(dir.path().join("vault/key.txt"), SECRET).unwrap();
    std::fs::write(dir.path().join("vault/inner/deep.txt"), SECRET).unwrap();
    let calls = [
        ("glob", json!({"pattern": "vault/*"})),
        ("glob", json!({"path": "vault", "pattern": "*"})),
        ("glob", json!({"path": ".", "pattern": "vault/**/*.txt"})),
        ("glob", json!({"path": "./vault", "pattern": "inner/*"})),
        ("list_files", json!({"path": "vault", "pattern": "*"})),
        (
            "list_files",
            json!({"path": "./vault/inner", "pattern": "*.txt"}),
        ),
        ("list_files", json!({"path": "vault", "pattern": "../*"})),
        ("list_files", json!({"path": "vault", "pattern": "inner/*"})),
    ];
    let mut replies = replies_calling_each(&calls);
    replies.insert(
        calls.len(),
        reply_calling(&[
            ("notes", "glob", json!({"pattern": "notes*"})),
            // This lists the workspace, not `vault`.
            ("workspace", "list_files", json!({"pattern": "vault/*"})),
        ]),
    );
    let provider = serve_scripted_provider(&mut config, replies);
    let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

    for (tool, arguments) in &calls {
        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "{tool} {arguments}"
        );
    }
    assert_eq!(run(&config, &mut session), RunStatus::Success);
    let requests = provider.join().unwrap();

    for request in &requests {
        let request = request.to_string();
        assert!(!request.contains("key.txt"), "{request}");
        assert!(!request.contains("deep.txt"), "{request}");
    }
    let last = requests.last().unwrap();
    for (index, (tool, arguments)) in calls.iter().enumerate() {
        let result = result_of(last, &format!("write-{index}"));
        assert!(
            result.contains(&format!("permission deny rule matches {tool} vault/")),
            "{tool} {arguments}: {result}"
        );
    }
    for listing in ["notes", "workspace"] {
        assert!(result_of(last, listing).contains("notes.txt"), "{listing}");
    }
}

/// `list_files` is an alias of `glob`, one tool: a deny rule for either
/// name refuses a call by the other.
#[test]
fn a_deny_rule_for_glob_or_list_files_holds_for_the_other_name() {
    use serde_json::json;
    for (rule, call) in [("glob", "list_files"), ("list_files", "glob")] {
        let (_dir, _home, mut config) = a_workspace_with_a_secret(
            ApprovalMode::Suggest,
            vec![PermissionRule::whole_tool(rule, Decision::Deny)],
        );
        let calls = [(call, json!({"path": ".", "pattern": "*.txt"}))];
        let replies = replies_calling_each(&calls);
        let provider = serve_scripted_provider(&mut config, replies);
        let mut session = InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

        assert_eq!(
            run(&config, &mut session),
            RunStatus::ApprovalRequired,
            "a {rule} rule, a {call} call"
        );
        // The next turn tells the model why.
        assert_eq!(run(&config, &mut session), RunStatus::Success);
        let requests = provider.join().unwrap();
        let result = result_of(requests.last().unwrap(), "write-0");
        assert!(
            result.contains(&format!("permission deny rule matches {call}")),
            "a {rule} rule, a {call} call: {result}"
        );
        assert!(!result.contains("notes.txt"), "{result}");
    }
}

/// A `subagent` call a deny rule covers is denied in every mode, whether
/// it asks to wait for its child (`"mode": "sync"`) or not: the child never
/// starts, so the model is asked nothing more than the turns' own requests.
#[test]
fn a_deny_rule_refuses_a_subagent_call_however_it_asks_to_run() {
    use serde_json::json;
    for mode in [
        ApprovalMode::Suggest,
        ApprovalMode::Plan,
        ApprovalMode::FullAuto,
    ] {
        for run in ["sync", "async"] {
            let (_dir, _home, mut config) = a_workspace_with_a_secret(
                mode,
                vec![PermissionRule::whole_tool("subagent", Decision::Deny)],
            );
            let calls = [(
                "subagent",
                json!({"description": "inspect", "prompt": "Inspect the files", "mode": run}),
            )];
            let provider = serve_scripted_provider(&mut config, replies_calling_each(&calls));
            let mut session =
                InteractiveSession::new_with_preloaded(&config, "deny", None).unwrap();

            assert_eq!(
                self::run(&config, &mut session),
                RunStatus::ApprovalRequired,
                "{mode:?} {run}"
            );
            assert_eq!(self::run(&config, &mut session), RunStatus::Success);
            let requests = provider.join().unwrap();

            assert_eq!(
                requests.len(),
                2,
                "{mode:?} {run}: the child asked the model"
            );
            let result = result_of(requests.last().unwrap(), "write-0");
            let reason = if mode == ApprovalMode::Plan {
                "plan denies agent"
            } else {
                "permission deny rule matches subagent"
            };
            assert!(result.contains(reason), "{mode:?} {run}: {result}");
        }
    }
}
