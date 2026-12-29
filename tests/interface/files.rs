//! Block 2, file tools: `docs/testing/cases/02-files.md`.

use std::fs;

use crate::risso::TestEnv;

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
    assert_eq!(env.git(&["status", "--short"]).trim_end(), "?? 新文件");
    env.write("sub/tracked", "second");
    env.write("search-only", "Git can see this");
    env.git_commit("second commit");
    assert_eq!(env.git(&["show", "HEAD^:sub/tracked"]), "first");
    assert_eq!(env.git(&["show", "HEAD:sub/tracked"]), "second");
    assert_eq!(env.git(&["show", "HEAD:search-only"]), "Git can see this");
    assert_eq!(env.git(&["status", "--short"]), "");
}
