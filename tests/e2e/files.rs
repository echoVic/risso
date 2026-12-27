//! Block 2, file tools: `docs/testing/cases/02-files.md`.

use std::fs;

use serde_json::json;

use crate::inspect::messages;
use crate::risso::TestEnv;
use crate::scripted_model::{ScriptedModel, answer, calls};

/// What the tool sent back to the model for call `id`, in the request after
/// the call.
fn tool_result(request: &crate::scripted_model::Request, id: &str) -> String {
    messages(request)
        .iter()
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == id)
        .map(|message| message["content"].to_string())
        .unwrap_or_else(|| panic!("no tool result for {id}: {:#?}", messages(request)))
}

#[cfg(unix)]
#[test]
fn file_e_001_write_file_does_not_follow_a_link_out_of_the_workspace() {
    use std::os::unix::fs::symlink;

    let env = TestEnv::new();
    // A folder next to the workspace, which links reach as `../outside`.
    let outside = env.root().join("outside");
    fs::create_dir(&outside).unwrap();
    let victim = outside.join("victim.txt");
    fs::write(&victim, "keep").unwrap();
    let workspace = env.workspace();
    // Links a cloned repository can bring: to a file outside, to a file
    // outside that does not exist yet, to a folder outside, and to a folder
    // outside that does not exist yet.
    symlink("../outside/victim.txt", workspace.join("link.txt")).unwrap();
    symlink(outside.join("planted.txt"), workspace.join("dangling.txt")).unwrap();
    symlink(&outside, workspace.join("linked")).unwrap();
    symlink("../outside/missing", workspace.join("dangling-folder")).unwrap();
    // A link that stays inside the workspace.
    env.write("real.txt", "before");
    symlink("real.txt", workspace.join("alias.txt")).unwrap();

    let writes = [
        ("link.txt", "overwritten"),
        ("dangling.txt", "planted"),
        ("linked/new.txt", "planted"),
        ("linked/a/b/c.txt", "planted"),
        ("dangling-folder/new.txt", "planted"),
    ];
    let mut replies = Vec::new();
    for (path, content) in writes {
        let args = json!({ "path": path, "content": content }).to_string();
        replies.push(calls(&[("w1", "write_file", &args)]));
        replies.push(answer("done"));
    }
    let inside = json!({ "path": "alias.txt", "content": "after" }).to_string();
    replies.push(calls(&[("w1", "write_file", &inside)]));
    replies.push(answer("done"));
    let model = ScriptedModel::start(replies);

    for (path, _) in writes {
        let run = env.exec(&model).prompt(&format!("Write {path}.")).run();
        run.expect(0, "success");
        assert_eq!(
            run.completed()["writes_applied"],
            false,
            "the write to {path} counted as applied: {:#}",
            run.completed()
        );
    }
    let through_inside_link = env.exec(&model).prompt("Write alias.txt.").run();
    through_inside_link.expect(0, "success");

    let requests = model.finish();
    for (index, (path, _)) in writes.iter().enumerate() {
        let result = tool_result(&requests[index * 2 + 1], "w1");
        assert!(
            result.contains("escapes workspace"),
            "the model was not told {path} leaves the workspace: {result}"
        );
    }
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    let mut left_outside: Vec<String> = fs::read_dir(&outside)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left_outside.sort();
    assert_eq!(
        left_outside,
        ["victim.txt"],
        "the writes created something outside"
    );
    assert_eq!(env.read("real.txt"), "after");
    assert_eq!(through_inside_link.completed()["writes_applied"], true);
}

#[test]
fn file_e_028_write_tools_keep_repository_and_agent_settings_read_only() {
    let env = TestEnv::new();
    // What the shell sandbox keeps read-only: repository metadata, including
    // a nested repository's, and agent configuration.
    let protected = [
        ".git/config",
        ".git/hooks/pre-commit",
        ".agents/x",
        ".codex/x",
        "sub/.git/config",
    ];
    for file in protected {
        env.write(file, "original\n");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(".git/config", env.workspace().join("link.txt")).unwrap();
    let mut refused: Vec<(String, &str, String)> = protected
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let args = json!({ "path": file, "content": "planted\n" }).to_string();
            (format!("w{index}"), "write_file", args)
        })
        .collect();
    let edit = json!({ "path": ".git/config", "old_text": "original", "new_text": "planted" });
    refused.push(("e1".into(), "edit", edit.to_string()));
    #[cfg(unix)]
    refused.push((
        "l1".into(),
        "write_file",
        json!({ "path": "link.txt", "content": "planted\n" }).to_string(),
    ));
    // Names that only look like them.
    let ordinary = [".gitignore", ".github/workflows/ci.yml", "docs/.gitkeep"];
    let written: Vec<(String, &str, String)> = ordinary
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let args = json!({ "path": file, "content": "written\n" }).to_string();
            (format!("o{index}"), "write_file", args)
        })
        .collect();
    let as_calls = |calls: &[(String, &str, String)]| {
        let calls: Vec<(&str, &str, &str)> = calls
            .iter()
            .map(|(id, name, args)| (id.as_str(), *name, args.as_str()))
            .collect();
        crate::scripted_model::calls(&calls)
    };
    let model = ScriptedModel::start([
        as_calls(&refused),
        answer("done"),
        as_calls(&written),
        answer("done"),
    ]);

    // The default mode, where commands run in the sandbox.
    let protected_run = env
        .exec(&model)
        .without_full_auto()
        .prompt("Change the repository settings.")
        .run();
    let ordinary_run = env
        .exec(&model)
        .without_full_auto()
        .prompt("Write the project files.")
        .run();

    protected_run.expect(0, "success");
    ordinary_run.expect(0, "success");
    let requests = model.finish();
    for (id, _, args) in &refused {
        let result = tool_result(&requests[1], id);
        assert!(
            result.contains("path is inside protected folder"),
            "the model was not told {args} is in a protected folder: {result}"
        );
    }
    for file in protected {
        assert_eq!(env.read(file), "original\n", "{file} changed");
    }
    assert_eq!(protected_run.completed()["writes_applied"], false);
    for file in ordinary {
        assert_eq!(env.read(file), "written\n", "{file} was not written");
    }
    assert_eq!(ordinary_run.completed()["writes_applied"], true);
}
