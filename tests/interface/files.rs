//! Block 2, file tools: `docs/testing/cases/02-files.md`.

use std::fs;

use serde_json::json;

use crate::command_tools::{call, error, run};
use crate::risso::TestEnv;
use crate::scripted_model::{ScriptedModel, answer};

#[test]
fn file_i_004_malformed_patches_identify_the_bad_delimiters_or_operation_and_line() {
    let env = TestEnv::new();
    env.write_user_config("[tools]\napply_patch = true\n");
    let original = "context\r\nlast\r\n";
    env.write("README.md", original);

    // Missing delimiters and empty patches have no operation to identify.
    // Inside a patch, expect the operation number and the offending header.
    let markers = "expected *** Begin Patch and *** End Patch";
    for (input, reason) in [
        ("*** Add File: new.txt\n+new", markers),
        ("*** Add File: new.txt\n+new\n*** End Patch", markers),
        ("*** Begin Patch\n*** Add File: new.txt\n+new", markers),
        ("", "patch is empty"),
        (
            "*** Begin Patch\n*** End Patch",
            "patch has no file operations",
        ),
        (
            "*** Begin Patch\n*** Rename File: README.md\n*** End Patch",
            "operation 1 (*** Rename File: README.md): expected an Add File, Delete File or Update File header",
        ),
        (
            "*** Begin Patch\n*** Add File: first.txt\n+one\n\
             *** Update File: README.md\n@@\n context\n*** End Patch",
            "operation 2 (*** Update File: README.md): hunk has no additions or removals",
        ),
        (
            "*** Begin Patch\n*** Add File: first.txt\n+one\n*** Add File: second.txt\n+two\n\
             *** Update File: README.md\n*** End Patch",
            "operation 3 (*** Update File: README.md): expected at least one @@ hunk",
        ),
    ] {
        let requests = run(
            &env,
            [
                call("patch", "apply_patch", json!({"input": input})),
                answer("done"),
            ],
        );
        let failure = error(&requests[1]);
        assert!(
            failure.contains(reason),
            "{input:?}: expected {reason:?} in {failure}"
        );
        assert_eq!(
            fs::read_dir(env.workspace()).unwrap().count(),
            1,
            "{input:?}"
        );
        assert_eq!(env.read("README.md"), original, "{input:?}");
    }
}

#[test]
fn file_i_009_glob_applies_ignores_and_matches_only_named_or_reincluded_hidden_entries() {
    let env = TestEnv::new();
    env.git_repo(
        Some("ignored.rs\nbuild/\n!.keep.toml\n"),
        Some("skip.rs\n!.git/\n"),
    );
    for path in [
        "ignored.rs",
        "build/unique_artifact.rs",
        "skip.rs",
        ".env",
        ".github/ci.yml",
        ".keep.toml",
        ".git/private.rs",
        "src/artifact.rs",
    ] {
        env.write(path, "");
    }
    let requests = run(
        &env,
        [
            call("all", "glob", json!({"pattern": "**/*"})),
            call("rust", "glob", json!({"pattern": "*.rs"})),
            call("ci", "glob", json!({"pattern": ".github/**"})),
            call("env", "glob", json!({"pattern": "**/.env"})),
            call("git", "glob", json!({"pattern": ".git/**"})),
            call(
                "ignored",
                "glob",
                json!({"mode": "fuzzy", "query": "unique_artifact"}),
            ),
            call(
                "fuzzy",
                "glob",
                json!({"mode": "fuzzy", "query": "artifact"}),
            ),
            answer("done"),
        ],
    );
    assert_eq!(
        requests[1].last_tool_content(),
        Some(".keep.toml\nREADME.md\nsrc\nsrc/artifact.rs")
    );
    assert_eq!(requests[2].last_tool_content(), Some("src/artifact.rs"));
    assert_eq!(requests[3].last_tool_content(), Some(".github/ci.yml"));
    assert_eq!(requests[4].last_tool_content(), Some(".env"));
    assert_eq!(requests[5].last_tool_content(), Some("(no matches)"));
    assert_eq!(requests[6].last_tool_content(), Some("(no matches)"));
    assert_eq!(requests[7].last_tool_content(), Some("src/artifact.rs"));
}

#[test]
fn file_i_010_unadvertised_list_files_lists_one_level_including_hidden_entries() {
    let env = TestEnv::new();
    for path in ["dir/z", "dir/.hidden", "dir/nested/deeper", "dir/a"] {
        env.write(path, "");
    }
    fs::create_dir(env.workspace().join("empty")).unwrap();
    let list = |path: &str| call(path, "list_files", json!({"path": path}));
    let model = ScriptedModel::start([list("dir"), list("empty"), list("missing"), answer("done")]);
    let result = env.exec(&model).prompt("List each folder.").run();
    result.expect(0, "success");
    let requests = model.finish();
    let tools = requests[0].json()["tools"]
        .as_array()
        .expect("tool definitions");
    assert!(tools.iter().any(|tool| tool["function"]["name"] == "glob"));
    assert!(
        tools
            .iter()
            .all(|tool| tool["function"]["name"] != "list_files")
    );
    assert_eq!(
        requests[1].last_tool_content(),
        Some(".hidden\na\nnested\nz")
    );
    let completions = result.events_of("tool.call.completed");
    for (index, id) in [(2, "empty"), (3, "missing")] {
        assert_eq!(requests[index].last_tool_content(), Some("(empty)"), "{id}");
        assert!(
            completions
                .iter()
                .any(|event| event["payload"]["id"] == id
                    && event["payload"]["status"] == "completed"),
            "{id}: {completions:?}"
        );
    }
}

#[test]
fn file_i_011_grep_zero_uses_the_default_page_and_large_limits_stop_at_1000() {
    let env = TestEnv::new();
    env.write_user_config("[tools]\noutput_truncation = { mode = \"bytes\", limit = 80000 }\n");
    env.write("hits", &"needle\n".repeat(1500));
    let requests = run(
        &env,
        [
            call("default", "grep", json!({"pattern": "needle"})),
            call(
                "zero",
                "grep",
                json!({"pattern": "needle", "head_limit": 0}),
            ),
            call(
                "ceiling",
                "grep",
                json!({"pattern": "needle", "head_limit": 1000}),
            ),
            call(
                "over",
                "grep",
                json!({"pattern": "needle", "head_limit": 1001}),
            ),
            answer("done"),
        ],
    );
    for (index, count) in [(1, 250), (2, 250), (3, 1000), (4, 1000)] {
        let page = requests[index].last_tool_content().expect("grep page");
        let (hits, notice) = page.rsplit_once('\n').expect("page and continuation");
        let expected = (1..=count)
            .map(|n| format!("hits:{n}:needle"))
            .collect::<Vec<_>>();
        assert_eq!(hits, expected.join("\n"), "request {index}");
        assert!(
            notice.contains(&format!("use offset={count} to continue")),
            "{notice}"
        );
    }
}

#[test]
fn file_i_012_grep_decodes_boms_and_crlf_and_supports_unicode_and_raw_byte_patterns() {
    let env = TestEnv::new();
    env.write("utf8", "\u{feff}needle\n");
    let utf16: Vec<u8> = "\u{feff}needle\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    env.write_bytes("utf16", &utf16);
    env.write("crlf", "needle\r\n");
    env.write_bytes("mixed", b"caf\xc3\xa9\n\nraw\xff\n");
    let grep = |id: &str, pattern: &str| call(id, "grep", json!({"pattern": pattern}));
    let requests = run(
        &env,
        [
            grep("anchored", "^needle$"),
            grep("unicode", "é"),
            grep("byte", r"(?-u:\xff)"),
            call("empty", "grep", json!({"pattern": "", "path": "mixed"})),
            grep("newline", "one\ntwo"),
            grep("nul", "a\0b"),
            answer("done"),
        ],
    );
    assert_eq!(
        requests[1].last_tool_content(),
        Some("crlf:1:needle\nutf16:1:needle\nutf8:1:needle")
    );
    assert_eq!(requests[2].last_tool_content(), Some("mixed:1:café"));
    assert_eq!(requests[3].last_tool_content(), Some("mixed:3:raw�"));
    assert_eq!(
        requests[4].last_tool_content(),
        Some("mixed:1:café\nmixed:2:\nmixed:3:raw�")
    );
    let newline = error(&requests[5]);
    assert!(
        newline.contains("line break") && newline.contains("does not support"),
        "{newline}"
    );
    let nul = error(&requests[6]);
    assert!(nul.contains("NUL"), "{nul}");
}

#[cfg(unix)]
#[test]
fn file_i_013_grep_skips_binary_and_unreadable_files_unless_explicitly_requested() {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnv::new();
    env.write_bytes("data.bin", b"needle\n\0more\n");
    env.write(r"one\two", "needle\n");
    env.write("locked", "needle\n");
    let locked = env.workspace().join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let read_error = fs::File::open(&locked).unwrap_err().to_string();
    let requests = run(
        &env,
        [
            call("all", "grep", json!({"pattern": "needle"})),
            call(
                "binary",
                "grep",
                json!({"pattern": "needle", "path": "data.bin"}),
            ),
            call(
                "locked",
                "grep",
                json!({"pattern": "needle", "path": "locked"}),
            ),
            answer("done"),
        ],
    );
    assert_eq!(requests[1].last_tool_content(), Some(r"one\two:1:needle"));
    assert_eq!(
        requests[2].last_tool_content(),
        Some("data.bin: binary file matches")
    );
    let failure = error(&requests[3]);
    assert!(
        failure.contains("locked") && failure.contains(&read_error),
        "{failure}"
    );
}

#[test]
fn file_i_014_grep_searches_a_full_16_mib_line_and_reports_the_one_byte_longer_line() {
    const LIMIT: usize = 16 * 1024 * 1024;
    let env = TestEnv::new();
    let tail = b"needle\n";
    let mut lines = Vec::with_capacity(2 * LIMIT + 3);
    for length in [LIMIT, LIMIT + 1] {
        lines.resize(lines.len() + length + 1 - tail.len(), b'x');
        lines.extend_from_slice(tail);
    }
    env.write_bytes("long", &lines);
    let requests = run(
        &env,
        [
            call("long", "grep", json!({"pattern": "needle"})),
            answer("done"),
        ],
    );
    let result = requests[1].last_tool_content().expect("grep result");
    let (first, notes) = result
        .split_once('\n')
        .expect("shortened match and notices");
    let preview = first
        .strip_prefix("long:1:")
        .expect("the first line matched");
    assert!(!preview.is_empty() && preview.bytes().all(|b| b == b'x'));
    let omitted = LIMIT - preview.len();
    assert!(
        notes.starts_with(&format!("[{omitted} bytes of output omitted")),
        "{notes}"
    );
    assert!(!notes.contains("long:2:"), "{notes}");
    assert!(
        notes
            .strip_suffix("\n[output truncated]")
            .unwrap_or(notes)
            .ends_with("\n1 lines longer than 16 MiB were not searched"),
        "{notes}"
    );
}

#[test]
fn file_i_015_grep_reads_a_one_mib_gitignore_and_discards_a_larger_one_in_full() {
    let env = TestEnv::new();
    env.git_repo(None, None);
    env.write("ignored", "needle\n");
    env.write("visible", "needle\n");
    let mut rules = b"ignored\n#".to_vec();
    rules.resize(1024 * 1024, b'x');
    for expected in ["visible:1:needle", "ignored:1:needle\nvisible:1:needle"] {
        env.write_bytes(".gitignore", &rules);
        let requests = run(
            &env,
            [
                call("search", "grep", json!({"pattern": "needle"})),
                answer("done"),
            ],
        );
        assert_eq!(
            requests[1].last_tool_content(),
            Some(expected),
            "{} bytes",
            rules.len()
        );
        rules.push(b'x');
    }
}

#[cfg(windows)]
#[test]
fn file_i_016_windows_rejects_drive_relative_paths_and_uses_slashes_in_search_results() {
    let env = TestEnv::new();
    env.write("src/lib.rs", "needle\n");
    let requests = run(
        &env,
        [
            call("read", "read_file", json!({"path": "C:foo"})),
            call(
                "search",
                "grep",
                json!({"pattern": "needle", "path": "C:foo"}),
            ),
            call("find", "glob", json!({"pattern": "*.rs", "path": "C:foo"})),
            call("grep", "grep", json!({"pattern": "needle"})),
            call("glob", "glob", json!({"pattern": "**/*.rs"})),
            answer("done"),
        ],
    );
    for request in &requests[1..=3] {
        let failure = error(request);
        assert!(
            failure.contains("drive-relative paths are not supported"),
            "{failure}"
        );
    }
    assert_eq!(requests[4].last_tool_content(), Some("src/lib.rs:1:needle"));
    assert_eq!(requests[5].last_tool_content(), Some("src/lib.rs"));
}

#[test]
fn harness_link_reaches_the_target_folder() {
    let env = TestEnv::new();
    env.write("real folder/file", "original");
    env.link("real folder", "alias");
    assert_eq!(env.read("alias/file"), "original");
    env.write("real folder/file", "changed");
    assert_eq!(env.read("alias/file"), "changed");

    #[cfg(unix)]
    {
        env.link("../missing", "real folder/dangling");
        let target = fs::read_link(env.workspace().join("real folder/dangling")).unwrap();
        assert_eq!(target, std::path::Path::new("../missing"));
        env.write("missing", "created later");
        assert_eq!(env.read("real folder/dangling"), "created later");
    }
}

#[test]
fn harness_hard_link_shares_writes_and_survives_removing_the_original() {
    let env = TestEnv::new();
    env.hard_link("README.md", "alias");
    env.write("README.md", "changed");
    fs::remove_file(env.workspace().join("README.md")).unwrap();
    assert_eq!(env.read("alias"), "changed");
}

#[test]
fn harness_write_bytes_preserves_binary_content_and_line_endings() {
    let env = TestEnv::new();
    let bytes = b"\xff\xfe\0a\r\n\n";
    env.write_bytes("nested/bytes", bytes);
    assert_eq!(
        fs::read(env.workspace().join("nested/bytes")).unwrap(),
        bytes
    );
}

#[cfg(unix)]
#[test]
fn harness_read_only_dir_restores_permissions_before_cleanup() {
    let env = TestEnv::new();
    env.write("locked/file", "original");
    let folder = env.workspace().join("locked");
    let original = folder.metadata().unwrap().permissions();
    let guard = env.read_only_dir("locked");
    assert!(folder.metadata().unwrap().permissions().readonly());
    assert_eq!(env.read("locked/file"), "original");
    drop(guard);
    assert_eq!(folder.metadata().unwrap().permissions(), original);
    env.write("locked/another", "after");
    drop(env);
    assert!(!folder.exists());
}

#[test]
fn harness_git_repo_commits_the_workspace_with_local_identity_and_ignore_rules() {
    use std::ffi::OsStr;

    let env = TestEnv::new();
    // Check the overrides even on runners with no global or system config.
    let git = env.git_command();
    let sets = |name: &str, value: &OsStr| {
        git.get_envs()
            .any(|(key, setting)| key == name && setting == Some(value))
    };
    assert!(sets("HOME", env.account().as_os_str()));
    assert!(sets("GIT_CONFIG_NOSYSTEM", OsStr::new("1")));

    env.write("sub/tracked", "first");
    env.git_repo(Some("sub/ignored\n"), Some("search-only\n"));
    let config = env.git(&["config", "--list", "--show-scope"]);
    assert!(!config.is_empty());
    for entry in config.lines() {
        assert_eq!(entry.split_whitespace().next(), Some("local"));
    }
    assert_eq!(env.read(".gitignore"), "sub/ignored\n");
    assert_eq!(env.read(".ignore"), "search-only\n");
    assert_eq!(
        env.git(&["config", "--local", "user.name"]).trim(),
        "Fixture"
    );
    assert_eq!(
        env.git(&["log", "-1", "--format=%ae"]).trim(),
        "fixture@example.org"
    );
    env.write("sub/ignored", "untracked");
    assert_eq!(env.git(&["status", "--short"]), "");
    env.write("新文件", "untracked");
    assert_eq!(env.git(&["status", "--short", "-z"]), "?? 新文件\0");
    env.write("sub/tracked", "second");
    env.write("search-only", "Git can see this");
    env.git_commit("second commit");
    assert_eq!(env.git(&["show", "HEAD^:sub/tracked"]), "first");
    assert_eq!(env.git(&["show", "HEAD:sub/tracked"]), "second");
    assert_eq!(env.git(&["show", "HEAD:search-only"]), "Git can see this");
    assert_eq!(env.git(&["status", "--short"]), "");
}
