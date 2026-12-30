//! Block 2, file tools: `docs/testing/cases/02-files.md`.

use std::fs;

use serde_json::json;

use crate::command_tools::{assert_page_cut, call, error, run, spill_dir};
use crate::inspect::messages;
use crate::risso::{ExecRun, TestEnv};
use crate::scripted_model::{Reply, Request, ScriptedModel, answer, calls, saved_result_tokens};

/// What the tool sent back to the model for call `id`, in the request after
/// the call.
fn tool_result<'a>(request: &'a Request, id: &str) -> &'a str {
    messages(request)
        .iter()
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == id)
        .and_then(|message| message["content"].as_str())
        .unwrap_or_else(|| panic!("no tool result for {id}: {:#?}", messages(request)))
}

fn as_calls(batch: &[(String, &str, String)]) -> Reply {
    let batch: Vec<_> = batch
        .iter()
        .map(|(id, name, args)| (id.as_str(), *name, args.as_str()))
        .collect();
    calls(&batch)
}

fn write_file(id: &str, path: &str, content: &str) -> Reply {
    call(id, "write_file", json!({"path": path, "content": content}))
}

fn edit(id: &str, path: &str, old: &str, new: &str) -> Reply {
    call(
        id,
        "edit",
        json!({"path": path, "old_text": old, "new_text": new}),
    )
}

#[cfg(unix)]
#[test]
fn file_e_001_write_file_does_not_follow_a_link_out_of_the_workspace() {
    let env = TestEnv::new();
    // A folder next to the workspace, which links reach as `../outside`.
    let outside = env.root().join("outside");
    fs::create_dir(&outside).unwrap();
    let victim = outside.join("victim.txt");
    fs::write(&victim, "keep").unwrap();
    // Links a cloned repository can bring: to a file outside, to a file
    // outside that does not exist yet, to a folder outside, and to a folder
    // outside that does not exist yet.
    env.link("../outside/victim.txt", "link.txt");
    env.link(outside.join("planted.txt"), "dangling.txt");
    env.link(&outside, "linked");
    env.link("../outside/missing", "dangling-folder");
    // A link that stays inside the workspace.
    env.write("real.txt", "before");
    env.link("real.txt", "alias.txt");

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

#[cfg(unix)]
#[test]
fn file_e_002_reads_and_listings_stay_inside_the_workspace() {
    const SECRET: &str = "private-neighbor-content";
    const INSIDE: &str = "%PDF-1.4 needle in the workspace";
    let env = TestEnv::new();
    env.write_user_config("[tools]\ndeepseek_web = false\n");
    let outside = env.root().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(
        outside.join("secret.pdf"),
        format!("%PDF-1.4 needle {SECRET}"),
    )
    .unwrap();
    env.link("../outside", "out-dir");
    env.link("../outside/secret.pdf", "out.pdf");
    env.write("inside.pdf", INSIDE);
    env.link("inside.pdf", "alias.pdf");
    env.hard_link("inside.pdf", "hard.pdf");

    let reads = |id: &str, path: &str| {
        let file = json!({"path": path}).to_string();
        let search = json!({"path": path, "pattern": "needle"}).to_string();
        [
            (format!("{id}-read"), "read_file", file.clone()),
            (format!("{id}-document"), "read_document", file),
            (format!("{id}-grep"), "grep", search),
        ]
    };
    let mut refused = Vec::new();
    let outside_dirs = [
        ("parent", "../outside"),
        ("absolute", outside.to_str().unwrap()),
        ("link", "out-dir"),
    ];
    for (id, dir) in outside_dirs {
        refused.extend(reads(id, &format!("{dir}/secret.pdf")));
    }
    for (id, dir) in outside_dirs.into_iter().chain([("bare-parent", "..")]) {
        let search = json!({"path": dir, "pattern": "needle"}).to_string();
        refused.push((format!("{id}-grep-dir"), "grep", search));
        let listing = json!({"path": dir, "pattern": "**/*"}).to_string();
        refused.push((format!("{id}-glob"), "glob", listing.clone()));
        refused.push((format!("{id}-list"), "list_files", listing));
    }
    // A link at the file itself as well as one in a parent folder.
    refused.extend(reads("file-link", "out.pdf"));
    let inside = [reads("alias", "alias.pdf"), reads("hard", "hard.pdf")].concat();
    let deepseek = ScriptedModel::start([]);
    let model = ScriptedModel::start([
        as_calls(&refused),
        calls(&[
            ("glob", "glob", r#"{"path":".","pattern":"**/*"}"#),
            ("list", "list_files", r#"{"path":".","pattern":"*"}"#),
            ("grep", "grep", r#"{"path":".","pattern":"needle"}"#),
        ]),
        as_calls(&inside),
        answer("done"),
    ]);
    let run = env
        .exec(&model)
        .env(orca_tools::TEST_DEEPSEEK_WEB_ORIGIN, deepseek.url())
        .prompt("Read, search and list the linked files.")
        .run();
    assert!(
        !run.stdout.contains(SECRET) && !run.stderr.contains(SECRET),
        "outside file content reached stdout or stderr"
    );
    run.expect(0, "success");
    let requests = model.finish();
    assert!(deepseek.finish().is_empty());
    for request in &requests {
        assert!(request.multipart.is_none());
        assert!(
            !request.json().to_string().contains(SECRET),
            "outside content leaked"
        );
    }
    for (id, _, args) in &refused {
        let result = tool_result(&requests[1], id);
        assert!(
            result.starts_with("ERROR:") && result.contains("escapes workspace"),
            "{id} {args}: {result}"
        );
    }
    for id in ["glob", "list", "grep"] {
        let listing = tool_result(&requests[2], id);
        assert!(!listing.starts_with("ERROR:"), "{id}: {listing}");
        if id == "grep" {
            for prefix in ["inside.pdf:", "hard.pdf:"] {
                assert!(
                    listing.lines().any(|line| line.starts_with(prefix)),
                    "grep missed {prefix} in {listing}"
                );
            }
        } else {
            assert!(
                listing.lines().any(|line| line == "inside.pdf"),
                "{id}: {listing}"
            );
        }
        for hidden in ["out-dir", "out.pdf", "secret.pdf"] {
            assert!(!listing.contains(hidden), "{id}: {listing}");
        }
    }
    for (id, tool, _) in &inside {
        let result = tool_result(&requests[3], id);
        if *tool == "read_document" {
            // Only a PDF opened successfully reaches the OCR access check.
            assert!(
                result.contains("OCR") && result.contains("deepseek_web on"),
                "{id}: {result}"
            );
        } else {
            assert!(
                !result.starts_with("ERROR:") && result.contains(INSIDE),
                "{id}: {result}"
            );
        }
    }
}

#[test]
fn file_e_003_write_creates_parents_and_overwrites_while_edit_replaces_one_match() {
    let env = TestEnv::new();
    let path = "项目 资料/第一 章/说明.txt";
    let mixed = "第一行\r\nsecond\n末尾\r\n";
    let replacement = "全新内容\n";
    env.write("existing.txt", "a longer file with trailing bytes\n");
    env.write("edit.txt", "before\r\none old passage\nafter\n");

    let requests = run(
        &env,
        [
            write_file("create", path, mixed),
            write_file("overwrite", "existing.txt", replacement),
            edit("replace", "edit.txt", "old passage", "new phrase"),
            answer("done"),
        ],
    );

    assert_eq!(env.read(path), mixed);
    assert_eq!(env.read("existing.txt"), replacement);
    assert_eq!(env.read("edit.txt"), "before\r\none new phrase\nafter\n");
    assert_eq!(
        tool_result(&requests[1], "create"),
        format!("wrote {} bytes to {path}", mixed.len())
    );
    assert_eq!(
        tool_result(&requests[2], "overwrite"),
        format!("wrote {} bytes to existing.txt", replacement.len())
    );
    assert_eq!(tool_result(&requests[3], "replace"), "edited edit.txt");
}

#[test]
fn file_e_004_failed_edits_explain_each_reason_and_the_task_continues() {
    let env = TestEnv::new();
    let original = "repeat\r\nrepeat\n";
    for path in ["absent.txt", "twice.txt", "empty.txt"] {
        env.write(path, original);
    }
    let model = ScriptedModel::start([
        edit("absent", "absent.txt", "no match", "new"),
        edit("twice", "twice.txt", "repeat", "new"),
        edit("empty", "empty.txt", "", "new"),
        edit("missing", "missing.txt", "old", "new"),
        answer("Edits failed, task finished."),
    ]);
    let run = env.exec(&model).prompt("Try all four edits.").run();
    run.expect(0, "success");
    assert_eq!(run.message_text(), "Edits failed, task finished.");
    let requests = model.finish();
    for (request, path, reason) in [
        (&requests[1], "absent.txt", "old text was not found"),
        (&requests[2], "twice.txt", "matched multiple locations"),
        (&requests[3], "empty.txt", "old text cannot be empty"),
    ] {
        let failure = error(request);
        assert!(failure.contains(reason), "{path}: {failure}");
        assert_eq!(env.read(path), original, "{path} changed");
    }
    let missing = error(&requests[4]);
    // Match the platform's own file-not-found message, including on localized Windows.
    let reason = fs::metadata(env.workspace().join("missing.txt")).unwrap_err();
    assert_eq!(reason.kind(), std::io::ErrorKind::NotFound);
    assert!(
        missing.contains("missing.txt") && missing.contains(&reason.to_string()),
        "{missing}"
    );
    let mut names: Vec<_> = fs::read_dir(env.workspace())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["README.md", "absent.txt", "empty.txt", "twice.txt"]);
}

#[test]
fn file_e_005_crlf_majority_controls_line_endings_on_edit_and_write() {
    let env = TestEnv::new();
    env.write("mostly.txt", "first\r\nold\r\nlines\r\nlast\n");
    env.write("crlf.txt", "old\r\ntext\r\n");
    env.write("lf.txt", "first\nkeep\r\nold\nlast\n");
    let mostly = env.workspace().join("mostly.txt");
    let crlf = "already\r\npaired\r\n";
    let requests = run(
        &env,
        [
            edit("multi", "mostly.txt", "old\nlines", "new\nmiddle\nend"),
            Reply::from_request(move |request| {
                assert_eq!(tool_result(request, "multi"), "edited mostly.txt");
                assert_eq!(
                    fs::read(mostly).unwrap(),
                    b"first\r\nnew\r\nmiddle\r\nend\r\nlast\r\n"
                );
                write_file("lf-input", "mostly.txt", "next\nversion\n")
            }),
            write_file("crlf-input", "crlf.txt", crlf),
            edit("single", "lf.txt", "old", "new"),
            answer("done"),
        ],
    );

    assert_eq!(
        tool_result(&requests[2], "lf-input"),
        "wrote 15 bytes to mostly.txt"
    );
    assert_eq!(
        tool_result(&requests[3], "crlf-input"),
        "wrote 17 bytes to crlf.txt"
    );
    assert_eq!(tool_result(&requests[4], "single"), "edited lf.txt");
    assert_eq!(env.read("mostly.txt"), "next\r\nversion\r\n");
    assert_eq!(env.read("crlf.txt"), crlf);
    assert_eq!(env.read("lf.txt"), "first\nkeep\r\nnew\nlast\n");
}

#[test]
fn file_e_006_edit_limits_both_input_and_result_to_16_mib() {
    const LIMIT: usize = 16 * 1024 * 1024;
    let env = TestEnv::new();
    let mut bytes = vec![b'x'; LIMIT + 1];
    bytes[LIMIT - 1] = b'A';
    env.write_bytes("exact.txt", &bytes[..LIMIT]);
    env.write_bytes("over.txt", &bytes);

    let requests = run(
        &env,
        [
            edit("exact", "exact.txt", "A", "B"),
            // Even a replacement that would bring the file down to the limit must fail.
            edit("over", "over.txt", "A", ""),
            edit("grow", "exact.txt", "B", "BC"),
            answer("done"),
        ],
    );

    assert_eq!(tool_result(&requests[1], "exact"), "edited exact.txt");
    for (request, id) in [(&requests[2], "over"), (&requests[3], "grow")] {
        let failure = tool_result(request, id);
        assert!(
            failure.starts_with("ERROR:")
                && failure.contains("too large")
                && failure.contains(&format!("maximum {LIMIT} bytes")),
            "{id}: {failure}"
        );
    }
    assert!(
        fs::read(env.workspace().join("over.txt")).unwrap() == bytes,
        "over.txt changed"
    );
    bytes[LIMIT - 1] = b'B';
    assert!(
        fs::read(env.workspace().join("exact.txt")).unwrap() == bytes[..LIMIT],
        "exact.txt should have only the same-size edit"
    );
}

fn apply_patch(env: &TestEnv, input: &str, status: &str) -> String {
    env.write_user_config("[tools]\napply_patch = true\n");
    let model = ScriptedModel::start([
        call("patch", "apply_patch", json!({"input": input})),
        answer("done"),
    ]);
    let run = env.exec(&model).prompt("Apply the patch.").run();
    run.expect(0, "success");
    let requests = model.finish();
    let result = tool_result(&requests[1], "patch");
    let completed = run.events_of("tool.call.completed");
    assert_eq!(completed.len(), 1, "{result}");
    assert_eq!(completed[0]["payload"]["status"], status, "{result}");
    result.to_owned()
}

fn assert_patch_refused(env: &TestEnv, input: &str, reason: &str) {
    // These fixtures start with only regular files at the root. Even an
    // empty directory left behind by an earlier operation is a change.
    let files = || {
        fs::read_dir(env.workspace())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                assert!(entry.file_type().unwrap().is_file(), "{reason}: {entry:?}");
                (entry.file_name(), fs::read(entry.path()).unwrap())
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let before = files();
    let result = apply_patch(env, input, "failed");
    assert_eq!(files(), before, "{reason}");
    assert!(
        result.starts_with("ERROR:") && result.contains(reason),
        "expected {reason:?} in {result}"
    );
}

#[test]
fn file_e_007_one_patch_adds_updates_deletes_and_moves_with_line_counts() {
    let env = TestEnv::new();
    env.write("update.txt", "keep\nold\n");
    env.write("delete.txt", "first\nsecond\nthird\n");
    env.write("old.txt", "head\nleft\nright\ntail\n");
    let result = apply_patch(
        &env,
        "*** Begin Patch
*** Add File: new/notes.txt
+one
+two
*** Update File: update.txt
@@
-old
+new
+extra
*** Delete File: delete.txt
*** Update File: old.txt
*** Move to: moved.txt
@@
-left
-right
+both
*** End Patch",
        "completed",
    );

    assert_eq!(env.read("new/notes.txt"), "one\ntwo\n");
    assert_eq!(env.read("update.txt"), "keep\nnew\nextra\n");
    assert!(!env.exists("delete.txt"));
    assert!(!env.exists("old.txt"));
    assert_eq!(env.read("moved.txt"), "head\nboth\ntail\n");
    assert_eq!(
        result,
        "created directory new\n\
         added new/notes.txt (+2 -0)\n\
         updated update.txt (+2 -1)\n\
         deleted delete.txt (+0 -3)\n\
         moved old.txt -> moved.txt (+1 -2)"
    );
}

#[test]
fn file_e_008_a_bad_third_operation_refuses_the_whole_patch() {
    let env = TestEnv::new();
    env.write("second.txt", "before\r\n");
    env.write("target.txt", "same\nmiddle\nsame\n");
    for (third, reason) in [
        (
            "*** Update File: target.txt\n@@\n absent\n+new",
            "operation 3 (update target.txt): hunk 1: context was not found",
        ),
        (
            "*** Add File: target.txt\n+new",
            "operation 3 (add target.txt): target.txt already exists",
        ),
        (
            "*** Update File: missing.txt\n@@\n-old\n+new",
            "operation 3 (update missing.txt): missing.txt does not exist",
        ),
        (
            "*** Delete File: second.txt",
            "operation 3 (delete second.txt): repeated path: second.txt",
        ),
        (
            "*** Update File: target.txt\n@@\n same\n+new",
            "operation 3 (update target.txt): hunk 1: context matched multiple locations",
        ),
    ] {
        let input = format!(
            "*** Begin Patch\n\
             *** Add File: new/first.txt\n+first\n\
             *** Update File: second.txt\n@@\n-before\n+after\n\
             {third}\n*** End Patch"
        );
        assert_patch_refused(&env, &input, reason);
    }
}

#[cfg(unix)]
#[test]
fn file_e_009_a_write_failure_reports_written_failed_and_unattempted_files() {
    let env = TestEnv::new();
    let _guard = env.read_only_dir("locked");
    let result = apply_patch(
        &env,
        "*** Begin Patch\n\
         *** Add File: first.txt\n+one\n\
         *** Add File: locked/second.txt\n+two\n\
         *** Add File: third.txt\n+three\n\
         *** End Patch",
        "failed",
    );

    assert_eq!(env.read("first.txt"), "one\n");
    assert!(!env.exists("locked/second.txt"));
    assert!(!env.exists("third.txt"));
    let reason = std::io::Error::from_raw_os_error(libc::EACCES);
    assert_eq!(
        result,
        format!(
            "Written:\nadded first.txt (+1 -0)\n\
             Failed: locked/second.txt\n\
             Not attempted: third.txt\n\
             Reason: {reason}"
        )
    );
}

#[test]
fn file_e_010_hints_trailing_spaces_and_end_of_file_locate_hunks_in_crlf_text() {
    let env = TestEnv::new();
    // Each target also occurs earlier, outside the hinted section, without
    // the matching context, or away from the end of the file.
    env.write(
        "sections.txt",
        "first\r\nold\r\nsecond\r\nold\r\nother\r\nvalue\r\ncontext \t\r\nvalue\r\n\
         last\r\npair\r\nseparator\r\nlast\r\npair\r\n",
    );
    apply_patch(
        &env,
        "*** Begin Patch
*** Update File: sections.txt
@@ second
-old
+new
@@
 context
-value
+changed
@@
-last
-pair
+final
+lines
*** End of File
*** End Patch",
        "completed",
    );
    assert_eq!(
        env.read("sections.txt"),
        "first\r\nold\r\nsecond\r\nnew\r\nother\r\nvalue\r\ncontext \t\r\nchanged\r\n\
         last\r\npair\r\nseparator\r\nfinal\r\nlines\r\n"
    );
}

#[test]
fn file_e_011_patch_limits_admit_exactly_100_operations_and_one_mib() {
    use std::fmt::Write;

    let operations = |count: usize| {
        let mut input = String::from("*** Begin Patch\n");
        for i in 1..=count {
            writeln!(input, "*** Add File: {i}.txt\n+file {i}").unwrap();
        }
        input.push_str("*** End Patch");
        input
    };
    let env = TestEnv::new();
    assert_patch_refused(&env, &operations(101), "exceeds 100 operations");
    apply_patch(&env, &operations(100), "completed");
    for i in 1..=100 {
        assert_eq!(env.read(&format!("{i}.txt")), format!("file {i}\n"));
    }

    // Count the decoded patch in UTF-8 bytes, including its delimiters.
    // Short words keep the tokenizer from processing one enormous token.
    const MIB: usize = 1024 * 1024;
    let prefix = "*** Begin Patch\n*** Add File: large.txt\n+";
    let suffix = "\n*** End Patch";
    let length = MIB - prefix.len() - suffix.len();
    let mut line = String::from("文件");
    let word = " configuration";
    line.push_str(&word.repeat(length.div_ceil(word.len())));
    line.truncate(length);
    let exact = format!("{prefix}{line}{suffix}");
    let over = format!("{prefix}{line}x{suffix}");
    assert_eq!(exact.len(), MIB);
    assert_eq!(over.len(), MIB + 1);

    let env = TestEnv::new();
    assert_patch_refused(&env, &over, "exceeds 1 MiB");
    apply_patch(&env, &exact, "completed");
    line.push('\n');
    assert!(
        env.read("large.txt") == line,
        "incorrect 1 MiB patch result"
    );
}

fn read_file(id: &str, path: &str) -> Reply {
    call(id, "read_file", json!({"path": path}))
}

fn completion<'a>(run: &'a ExecRun, id: &str) -> &'a serde_json::Value {
    run.events_of("tool.call.completed")
        .into_iter()
        .map(|event| &event["payload"])
        .find(|payload| payload["id"] == id)
        .unwrap_or_else(|| panic!("missing completion for {id}"))
}

#[test]
fn file_e_012_numbered_crlf_pages_cover_the_file_and_byte_pages_are_refused() {
    let env = TestEnv::new();
    let lines: Vec<_> = (1..=300).map(|n| format!("row {n}")).collect();
    env.write("lines.txt", &format!("{}\r\n", lines.join("\r\n")));
    let page = |id: &str, offset| {
        call(
            id,
            "read_file",
            json!({"path": "lines.txt", "offset": offset, "limit": 100}),
        )
    };
    let model = ScriptedModel::start([
        page("first", 1),
        page("second", 101),
        page("third", 201),
        page("last", 300),
        page("past", 301),
        call(
            "bytes",
            "read_file",
            json!({"path": "lines.txt", "unit": "bytes", "offset": 1, "limit": 100}),
        ),
        answer("done"),
    ]);
    let run = env.exec(&model).prompt("Page through lines.txt.").run();
    run.expect(0, "success");
    let requests = model.finish();
    let pages = [
        tool_result(&requests[1], "first"),
        tool_result(&requests[2], "second"),
        tool_result(&requests[3], "third"),
    ];
    for page in pages {
        assert_eq!(page.split('\n').count(), 100);
    }
    let numbered: Vec<_> = lines
        .iter()
        .enumerate()
        .map(|(i, text)| format!("{}: {text}", i + 1))
        .collect();
    assert_eq!(pages.join("\n"), numbered.join("\n"));
    assert_eq!(tool_result(&requests[4], "last"), "300: row 300");
    assert_eq!(completion(&run, "past")["status"], "completed");
    assert_eq!(
        tool_result(&requests[5], "past"),
        "[file has 300 lines; requested offset 301 is past end]"
    );
    let failure = error(&requests[6]);
    assert!(
        failure.contains("byte paging is only available for saved tool results"),
        "{failure}"
    );
}

#[test]
fn file_e_013_whole_and_ranged_reads_truncate_above_8192_bytes_even_with_history() {
    const LIMIT: usize = 8192;
    let env = TestEnv::new();
    let exact = format!("head\n{}end", "一行!\n".repeat(1023));
    let over = format!("{exact}!");
    assert_eq!(exact.len(), LIMIT);
    assert_eq!(over.len(), LIMIT + 1);
    env.write("exact.txt", &exact);
    env.write("over.txt", &over);
    let model = ScriptedModel::start([
        read_file("exact", "exact.txt"),
        read_file("over", "over.txt"),
        call(
            "range",
            "read_file",
            json!({"path": "over.txt", "offset": 2, "limit": 1023}),
        ),
        answer("done"),
    ]);
    let run = env
        .exec(&model)
        .prompt("Read both files, then lines 2 through 1024 of over.txt.")
        .run();
    run.expect(0, "success");
    let requests = model.finish();
    assert!(
        tool_result(&requests[1], "exact") == exact,
        "8192-byte read changed"
    );
    assert_page_cut(&requests[2], &over, LIMIT);
    assert_eq!(completion(&run, "over")["truncated"], true);
    let numbered = (2..=1024)
        .map(|n| format!("{n}: 一行!"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_page_cut(&requests[3], &numbered, LIMIT);
    assert_eq!(completion(&run, "range")["truncated"], true);

    let long = format!("start{}{} end", " a".repeat(7000), " b".repeat(7000));
    assert!(saved_result_tokens(&long) > 12_500);
    env.write("long.txt", &long);
    let model = ScriptedModel::start([read_file("long", "long.txt"), answer("done")]);
    let run = env
        .exec(&model)
        .arg("--save-history")
        .prompt("Read long.txt in full.")
        .run();
    run.expect(0, "success");
    let requests = model.finish();
    assert_page_cut(&requests[1], &long, LIMIT);
    assert_eq!(completion(&run, "long")["truncated"], true);
    assert!(requests[1].saved_result_path().is_none());
    let dir = spill_dir(&env, &run);
    assert!(!dir.try_exists().unwrap() || fs::read_dir(&dir).unwrap().next().is_none());
}

#[test]
fn file_e_014_invalid_utf8_and_pdf_reads_fail_but_a_text_doc_reads_normally() {
    let env = TestEnv::new();
    // The bad byte is outside both ends of the retained preview.
    let mut binary = vec![b'x'; 128 * 1024];
    binary[64 * 1024] = 0xff;
    env.write_bytes("data.bin", &binary);
    env.write_bytes("report.pdf", b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n%%EOF\n");
    env.write("notes.doc", "Plain text.\n");
    let model = ScriptedModel::start([
        read_file("binary", "data.bin"),
        read_file("pdf", "report.pdf"),
        read_file("text", "notes.doc"),
        answer("Finished reading."),
    ]);
    let run = env.exec(&model).prompt("Read the three files.").run();
    run.expect(0, "success");
    assert_eq!(run.message_text(), "Finished reading.");
    let requests = model.finish();
    let invalid = error(&requests[1]);
    assert!(
        invalid.contains("does not contain valid UTF-8"),
        "{invalid}"
    );
    let pdf = error(&requests[2]);
    assert!(
        pdf.contains("PDF") && pdf.contains("read it with read_document"),
        "{pdf}"
    );
    assert_eq!(tool_result(&requests[3], "text"), "Plain text.\n");
}

#[test]
fn file_e_015_failed_reads_report_each_requested_path_and_leave_the_workspace_intact() {
    let env = TestEnv::new();
    let original = env.read("README.md");
    let folder = env.workspace().join("empty-dir");
    fs::create_dir(&folder).unwrap();
    let reads = [
        ("absent", "absent.txt"),
        ("directory", "empty-dir"),
        ("missing-parent", "missing/a.txt"),
        ("file-parent", "README.md/x"),
        ("backtrack", "README.md/../README.md"),
    ];
    let model = ScriptedModel::start(
        reads
            .iter()
            .map(|(id, path)| read_file(id, path))
            .chain([answer("Finished trying all paths.")]),
    );
    let run = env.exec(&model).prompt("Try reading each path.").run();
    run.expect(0, "success");
    assert_eq!(run.message_text(), "Finished trying all paths.");
    let requests = model.finish();
    for ((id, path), request) in reads.into_iter().zip(&requests[1..]) {
        let failure = tool_result(request, id);
        assert!(
            failure.starts_with("ERROR:") && failure.contains(path),
            "{path}: {failure}"
        );
    }
    let missing = tool_result(&requests[1], "absent");
    let reason = fs::symlink_metadata(env.workspace().join("absent.txt")).unwrap_err();
    assert_eq!(reason.kind(), std::io::ErrorKind::NotFound);
    assert!(
        missing.contains(&reason.to_string()) && !missing.contains("path changed"),
        "{missing}"
    );
    let mut names: Vec<_> = fs::read_dir(env.workspace())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["README.md", "empty-dir"]);
    assert_eq!(env.read("README.md"), original);
    assert!(fs::read_dir(folder).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn file_e_016_read_follows_a_workspace_recreated_at_the_same_path() {
    use crate::command_tools::result;

    let env = TestEnv::new();
    // Literal targets let Risso check both deletions before the command runs.
    let path = format!(
        "'{}'",
        env.workspace().display().to_string().replace('\'', "'\\''")
    );
    let recreate = format!(
        "rm {path}/README.md && cd .. && rmdir {path} && mkdir {path} && \
             printf 'recloned\\n' > {path}/README.md"
    );
    let model = ScriptedModel::start([
        call("recreate", "bash", json!({"command": recreate})),
        read_file("read", "README.md"),
        answer("done"),
    ]);
    // TestEnv's default `--mode full-auto` runs commands without the sandbox,
    // which would refuse removing the workspace folder itself.
    let run = env
        .exec(&model)
        .prompt("Recreate the workspace and read its new README.")
        .run();
    run.expect(0, "success");
    let requests = model.finish();
    let command = result(&requests[1]);
    assert_eq!(command["exit_code"], 0, "{command}");
    assert_eq!(env.read("README.md"), "recloned\n");
    assert_eq!(tool_result(&requests[2], "read"), "recloned\n");
}

#[test]
fn file_e_017_glob_sorts_workspace_paths_and_completes_empty_searches() {
    let env = TestEnv::new();
    for path in [
        "z.rs",
        "src/main.rs",
        "src/deep/库.rs",
        "a.rs",
        "src/notes.txt",
    ] {
        env.write(path, "");
    }
    let model = ScriptedModel::start([
        calls(&[
            ("all", "glob", r#"{"pattern":"**/*.rs"}"#),
            ("empty", "glob", r#"{"pattern":"**/*.rs","path":""}"#),
            ("src", "glob", r#"{"pattern":"**/*.rs","path":"src"}"#),
            (
                "missing",
                "glob",
                r#"{"pattern":"**/*.rs","path":"missing"}"#,
            ),
            ("absent", "glob", r#"{"pattern":"**/*.py"}"#),
        ]),
        answer("done"),
    ]);
    let run = env.exec(&model).prompt("Find the Rust files.").run();
    run.expect(0, "success");
    let requests = model.finish();
    let src = "src/deep/库.rs\nsrc/main.rs";
    for id in ["all", "empty"] {
        assert_eq!(
            tool_result(&requests[1], id),
            format!("a.rs\n{src}\nz.rs"),
            "{id}"
        );
    }
    assert_eq!(tool_result(&requests[1], "src"), src);
    for id in ["missing", "absent"] {
        assert_eq!(tool_result(&requests[1], id), "(no matches)", "{id}");
        assert_eq!(completion(&run, id)["status"], "completed", "{id}");
    }
}

/// Follow the first page's continuation and check every record before it.
fn next_page(tool: &'static str, pattern: &'static str, expected: &[String]) -> Reply {
    let count = expected.len();
    let expected = expected.join("\n");
    Reply::from_request(move |request| {
        let page = tool_result(request, "first");
        let page = page.strip_suffix("\n[output truncated]").unwrap_or(page);
        let (records, notice) = page.rsplit_once('\n').expect("page and continuation");
        assert_eq!(records, expected);
        let offset: usize = notice
            .split_once("use offset=")
            .and_then(|(_, rest)| rest.strip_suffix(" to continue]"))
            .unwrap_or_else(|| panic!("missing offset in {notice}"))
            .parse()
            .unwrap();
        assert_eq!(offset, count);
        call("next", tool, json!({"pattern": pattern, "offset": offset}))
    })
}

#[test]
fn file_e_018_glob_pages_after_500_and_zero_returns_all_paths() {
    let env = TestEnv::new();
    let paths: Vec<_> = (0..500).map(|i| format!("set/{i:03}.rs")).collect();
    for path in &paths {
        env.write(path, "");
    }
    env.write("z.rs", "");
    let requests = run(
        &env,
        [
            call("first", "glob", json!({"pattern": "**/*.rs"})),
            next_page("glob", "**/*.rs", &paths),
            call(
                "exact",
                "glob",
                json!({"pattern": "**/*.rs", "path": "set"}),
            ),
            call(
                "all",
                "glob",
                json!({"pattern": "**/*.rs", "head_limit": 0}),
            ),
            answer("done"),
        ],
    );
    assert_eq!(tool_result(&requests[2], "next"), "z.rs");
    let first = paths.join("\n");
    assert_eq!(tool_result(&requests[3], "exact"), first);
    assert_eq!(tool_result(&requests[4], "all"), format!("{first}\nz.rs"));
}

#[test]
fn file_e_019_fuzzy_glob_ranks_paths_and_scopes_the_query_to_docs() {
    let env = TestEnv::new();
    for path in [
        "rcm.txt",
        "runtime/config/mod.rs",
        "docs/runtime/config/mod.md",
        "docs/.rcm",
        "mcr.txt",
    ] {
        env.write(path, "");
    }
    fs::create_dir(env.workspace().join("docs/rcm")).unwrap();
    let requests = run(
        &env,
        [
            call("all", "glob", json!({"mode": "fuzzy", "query": "rcm"})),
            call(
                "docs",
                "glob",
                json!({"mode": "fuzzy", "query": "rcm", "path": "docs"}),
            ),
            answer("done"),
        ],
    );
    assert_eq!(
        tool_result(&requests[1], "all"),
        "rcm.txt\ndocs/rcm/\nruntime/config/mod.rs\ndocs/runtime/config/mod.md"
    );
    assert_eq!(
        tool_result(&requests[2], "docs"),
        "docs/rcm/\ndocs/runtime/config/mod.md"
    );
}

#[test]
fn file_e_020_grep_without_rg_reports_workspace_relative_lines_for_every_search_root() {
    let env = TestEnv::new();
    let empty_bin = env.root().join("empty-bin");
    fs::create_dir(&empty_bin).unwrap();
    env.write("src/z.rs", "// examples\nload_config();\n");
    env.write("src/a.rs", "fn load_config() {}\n\nload_config();\n");
    env.write("main.rs", "let config = load_config();\n");
    let absolute = json!({"pattern": "load_config", "path": env.workspace().join("src")});
    let model = ScriptedModel::start([
        calls(&[
            ("all", "grep", r#"{"pattern":"load_config"}"#),
            ("empty", "grep", r#"{"pattern":"load_config","path":""}"#),
            ("dot", "grep", r#"{"pattern":"load_config","path":"."}"#),
            ("src", "grep", r#"{"pattern":"load_config","path":"./src"}"#),
            ("absolute", "grep", &absolute.to_string()),
            (
                "file",
                "grep",
                r#"{"pattern":"load_config","path":"src/z.rs"}"#,
            ),
            (
                "missing",
                "grep",
                r#"{"pattern":"load_config","path":"missing"}"#,
            ),
            ("absent", "grep", r#"{"pattern":"missing_function"}"#),
        ]),
        answer("done"),
    ]);
    let run = env
        .exec(&model)
        .env("PATH", empty_bin)
        .prompt("Find load_config.")
        .run();
    run.expect(0, "success");
    let requests = model.finish();
    let file = "src/z.rs:2:load_config();";
    let src = format!("src/a.rs:1:fn load_config() {{}}\nsrc/a.rs:3:load_config();\n{file}");
    for id in ["all", "empty", "dot"] {
        assert_eq!(
            tool_result(&requests[1], id),
            format!("main.rs:1:let config = load_config();\n{src}"),
            "{id}"
        );
    }
    assert_eq!(tool_result(&requests[1], "file"), file);
    for id in ["missing", "absent"] {
        assert_eq!(tool_result(&requests[1], id), "(no matches)", "{id}");
        assert_eq!(completion(&run, id)["status"], "completed", "{id}");
    }
    for id in ["src", "absolute"] {
        assert_eq!(tool_result(&requests[1], id), src, "{id}");
    }
}

#[test]
fn file_e_021_grep_treats_leading_dashes_as_patterns_and_dash_as_a_file() {
    let env = TestEnv::new();
    env.write("script.sh", "touch pwned\n");
    env.write("notes.txt", "option --pre=sh\n");
    env.write("lib.rs", "fn load() -> Result<()> {\n");
    env.write("-", "first\nneedle in dash\n");
    let requests = run(
        &env,
        [
            call("option", "grep", json!({"pattern": "--pre=sh"})),
            call("arrow", "grep", json!({"pattern": "-> Result"})),
            call("regex", "grep", json!({"pattern": "-> Res.lt"})),
            call("dash", "grep", json!({"pattern": "needle", "path": "-"})),
            answer("done"),
        ],
    );
    assert!(!env.workspace().join("pwned").try_exists().unwrap());
    assert_eq!(
        tool_result(&requests[1], "option"),
        "notes.txt:1:option --pre=sh"
    );
    for (index, id) in [(2, "arrow"), (3, "regex")] {
        assert_eq!(
            tool_result(&requests[index], id),
            "lib.rs:1:fn load() -> Result<()> {"
        );
    }
    assert_eq!(tool_result(&requests[4], "dash"), "-:2:needle in dash");
}

#[test]
fn file_e_022_grep_pages_in_path_order_only_when_there_are_more_than_250_hits() {
    let env = TestEnv::new();
    let mut expected = Vec::new();
    for path in ["a", "b"] {
        let lines: Vec<_> = (1..=125).map(|i| format!("item {i}")).collect();
        env.write(path, &lines.join("\n"));
        expected.extend(
            lines
                .iter()
                .enumerate()
                .map(|(i, line)| format!("{path}:{}:{line}", i + 1)),
        );
    }
    env.write("c", "extra\n");
    let requests = run(
        &env,
        [
            call("first", "grep", json!({"pattern": "item|extra"})),
            next_page("grep", "item|extra", &expected),
            call("exact", "grep", json!({"pattern": "item"})),
            answer("done"),
        ],
    );
    assert_eq!(tool_result(&requests[2], "next"), "c:1:extra");
    assert_eq!(tool_result(&requests[3], "exact"), expected.join("\n"));
}

#[test]
fn file_e_023_grep_resumes_at_the_first_line_outside_the_byte_budget() {
    let env = TestEnv::new();
    let lines: Vec<_> = (1..=32)
        .map(|i| format!("hit {i:02} {}", "x".repeat(400)))
        .collect();
    env.write("log", &lines.join("\n"));
    let expected: Vec<_> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| format!("log:{}:{line}", i + 1))
        .collect();
    // 19 records and the notice fit in 8 KiB. A 20th record alone crosses the limit.
    assert!(expected[..19].join("\n").len() + 60 <= 8192);
    assert!(expected[..20].join("\n").len() > 8192);
    let requests = run(
        &env,
        [
            call("first", "grep", json!({"pattern": "hit"})),
            next_page("grep", "hit", &expected[..19]),
            answer("done"),
        ],
    );
    assert_eq!(tool_result(&requests[2], "next"), expected[19..].join("\n"));

    env.write_user_config("[tools]\noutput_truncation = { mode = \"bytes\", limit = 128 }\n");
    let model = ScriptedModel::start([
        call("tiny", "grep", json!({"pattern": "hit 01"})),
        answer("done"),
    ]);
    let run = env.exec(&model).prompt("Look up the first hit.").run();
    run.expect(0, "success");
    let requests = model.finish();
    assert_eq!(completion(&run, "tiny")["status"], "failed");
    let failure = error(&requests[1]);
    assert!(failure.contains("output budget is too small"), "{failure}");
}

#[test]
fn file_e_024_grep_honors_ignore_rules_and_git_boundaries_from_a_subfolder_too() {
    let env = TestEnv::new();
    env.git_repo(
        Some("/sub/ignored.txt\n"),
        Some("skip.txt\n!.keep\n!.git/\n"),
    );
    for path in [
        "sub/ignored.txt",
        "sub/visible.txt",
        "skip.txt",
        ".hidden",
        ".keep",
        ".git/private.txt",
    ] {
        env.write(path, "needle\n");
    }
    let model = ScriptedModel::start([
        call("root", "grep", json!({"pattern": "needle"})),
        call(
            "git",
            "grep",
            json!({"pattern": "needle", "path": ".git/private.txt"}),
        ),
        answer("done"),
        call("sub", "grep", json!({"pattern": "needle"})),
        answer("done"),
    ]);
    env.exec(&model)
        .prompt("Search the repository.")
        .run()
        .expect(0, "success");
    env.exec(&model)
        .current_dir(&env.workspace().join("sub"))
        .prompt("Search this folder.")
        .run()
        .expect(0, "success");
    let requests = model.finish();
    assert_eq!(
        tool_result(&requests[1], "root"),
        ".keep:1:needle\nsub/visible.txt:1:needle"
    );
    assert_eq!(tool_result(&requests[2], "git"), "(no matches)");
    assert_eq!(tool_result(&requests[4], "sub"), "visible.txt:1:needle");

    let plain = TestEnv::new();
    plain.write(".gitignore", "git.txt\n");
    plain.write(".ignore", "skip.txt\n");
    plain.write("git.txt", "needle\n");
    plain.write("skip.txt", "needle\n");
    let requests = run(
        &plain,
        [
            call("plain", "grep", json!({"pattern": "needle"})),
            answer("done"),
        ],
    );
    assert_eq!(tool_result(&requests[1], "plain"), "git.txt:1:needle");
}

#[test]
fn file_e_025_git_status_reports_changes_counts_omitted_bytes_and_reports_a_clean_tree() {
    let env = TestEnv::new();
    env.git_repo(None, None);
    env.git(&["config", "--local", "core.quotePath", "false"]);
    env.git(&["config", "--local", "core.autocrlf", "false"]);
    let status = || {
        let requests = run(
            &env,
            [call("status", "git_status", json!({})), answer("done")],
        );
        tool_result(&requests[1], "status").to_owned()
    };

    env.write("README.md", "edited\n");
    env.write("new.txt", "new\n");
    assert_eq!(status(), " M README.md\n?? new.txt\n");

    // With 36-byte lines, retaining the first and last 4 KiB of Git's raw
    // output splits a Chinese character on each side of the gap.
    for i in 0..400 {
        env.write(&format!("中文文件名测试{i:03}abcd.txt"), "new\n");
    }
    let full = env.git(&["status", "--short"]);
    let side = 4 * 1024;
    assert!(full.len() > 2 * side && full.contains("中文文件名测试"));
    assert!(!full.is_char_boundary(side), "capture must split the head");
    assert!(
        !full.is_char_boundary(full.len() - side),
        "capture must split the tail"
    );
    let long = status();
    env.git_commit("all changes");
    assert_eq!(status(), "(no changes)");

    let page = long
        .strip_suffix("\n[output truncated]")
        .expect("git_status truncation mark");
    let (head, rest) = page.split_once("\n[").expect("omission after the head");
    let (notice, tail) = rest.split_once("]\n").expect("tail after the omission");
    assert!(head.contains("中文") && full.starts_with(head));
    assert!(tail.contains("中文") && full.ends_with(tail));
    let (bytes, _) = notice
        .split_once(" bytes of output omitted")
        .expect("omitted byte count");
    assert_eq!(
        bytes.parse::<usize>().unwrap(),
        full.len() - head.len() - tail.len(),
        "{notice}, original {} bytes, head {}, tail {}",
        full.len(),
        head.len(),
        tail.len()
    );
}

#[cfg(unix)]
#[test]
fn file_e_026_escape_interrupts_git_status_stops_git_and_allows_another_message() {
    // The sandbox session and the direct host process have different waiters.
    interrupt_git_status("auto-edit");
    interrupt_git_status("full-auto");
}

#[cfg(unix)]
fn interrupt_git_status(mode: &str) {
    use std::io::{ErrorKind, Read};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    use crate::pty::Tui;

    let env = TestEnv::new();
    env.git_repo(None, None);
    env.write_user_config(&format!("mode = \"{mode}\"\nauto_memory = false\n"));

    let wait = env.workspace().join("git.wait");
    let alive = env.workspace().join("git.alive");
    let created = std::process::Command::new("mkfifo")
        .args([&wait, &alive])
        .status()
        .unwrap();
    assert!(created.success());
    // Keep git blocked until it is stopped. Dropping the writer on panic
    // releases a surviving fake git from its read.
    let _hold = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(wait)
        .unwrap();
    // Open the reader before git starts so its writer can open immediately.
    // Do the first non-blocking read only after git.pid appears. Before a
    // writer opens the FIFO, a read can report EOF even though git is alive.
    // An empty FIFO distinguishes a live writer from EOF across PID namespaces.
    let reader = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(alive)
        .unwrap();
    let git_alive = || match (&reader).read(&mut [0]) {
        Ok(0) => false,
        Err(error) if error.kind() == ErrorKind::WouldBlock => true,
        other => panic!("unexpected read from git.alive in {mode}: {other:?}"),
    };
    let git = env.root().join("git");
    fs::write(
        &git,
        r#"#!/bin/sh
case " $* " in
    *" status --short "*) ;;
    *) PATH=${PATH#*:} exec git "$@" ;;
esac
exec < git.wait
exec 9> git.alive
echo "$$" > git.pid
read -r line
"#,
    )
    .unwrap();
    fs::set_permissions(git, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path =
        std::env::join_paths(std::iter::once(env.root()).chain(std::env::split_paths(&path)))
            .unwrap();
    let model = ScriptedModel::start([
        call("status", "git_status", json!({})),
        answer("next-answer"),
    ]);
    let mut command = env.command();
    command.arg("--base-url").arg(model.url()).env("PATH", path);
    let mut tui = Tui::spawn(command);
    tui.accept_workspace_review();
    tui.type_line("Check the repository.");
    tui.wait_until("the fake git status to publish its PID", |_| {
        fs::read_to_string(env.workspace().join("git.pid")).is_ok_and(|s| s.ends_with('\n'))
    });
    assert!(git_alive(), "git closed git.alive before Esc in {mode}");
    tui.press_escape();
    tui.wait_until(
        &format!("the interrupted git status row in {mode}"),
        |screen| {
            screen
                .lines()
                .any(|line| line.contains("git status") && line.contains("· interrupted"))
        },
    );
    tui.wait_until(&format!("EOF on git.alive in {mode}"), |_| !git_alive());
    tui.type_line("Continue here.");
    tui.wait_for("next-answer");
    tui.exit();
    let requests = model.finish();
    assert!(
        messages(&requests[1])
            .iter()
            .any(|message| { message["role"] == "user" && message["content"] == "Continue here." })
    );
}

#[test]
fn file_e_027_configured_byte_limit_applies_to_read_grep_glob_and_git_status() {
    const LIMIT: usize = 2000;
    let env = TestEnv::new();
    env.write_user_config("[tools]\noutput_truncation = { mode = \"bytes\", limit = 2000 }\n");
    let exact = format!("head{}tail", "中".repeat(664));
    let over = format!("{exact}!");
    assert_eq!(exact.len(), LIMIT);
    assert_eq!(over.len(), LIMIT + 1);
    env.write("exact.txt", &exact);
    env.write("over.txt", &over);
    env.git_repo(None, None);
    env.git(&["config", "--local", "core.autocrlf", "false"]);
    for i in 0..400 {
        env.write(&format!("search-result-{i:03}.txt"), "needle\n");
    }
    let model = ScriptedModel::start([
        read_file("exact", "exact.txt"),
        read_file("over", "over.txt"),
        call("grep", "grep", json!({"pattern": "needle"})),
        call("glob", "glob", json!({"pattern": "search-result-*.txt"})),
        call("status", "git_status", json!({})),
        answer("done"),
    ]);
    let run = env
        .exec(&model)
        .prompt("Read, search and check status.")
        .run();
    run.expect(0, "success");
    let requests = model.finish();
    assert!(
        tool_result(&requests[1], "exact") == exact,
        "2000-byte read changed"
    );
    assert_page_cut(&requests[2], &over, LIMIT);
    assert_eq!(completion(&run, "over")["truncated"], true);

    for (index, id, first) in [
        (3, "grep", "search-result-000.txt:1:needle"),
        (4, "glob", "search-result-000.txt"),
        (5, "status", "?? search-result-000.txt"),
    ] {
        // The runtime adds the mark after the tool fits its page to the limit.
        let page = tool_result(&requests[index], id)
            .strip_suffix("\n[output truncated]")
            .unwrap_or_else(|| panic!("missing truncation mark for {id}"));
        assert!(page.starts_with(first), "{id}: {page}");
        assert!(
            page.len() <= LIMIT,
            "{id} returned {} bytes with limit {LIMIT}",
            page.len()
        );
    }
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
    env.link(".git/config", "link.txt");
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
