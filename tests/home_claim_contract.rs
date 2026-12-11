// Windows gets the account directory from the system profile API, so changing
// HOME on a spawned Windows process cannot isolate its default account home.
#![cfg(unix)]

use std::fs;
use std::path::Path;
use std::process::Command;

fn risso(account: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_risso"));
    command
        .current_dir(account)
        .env("HOME", account)
        .env_remove("CARGO_MANIFEST_DIR")
        .env_remove("RISSO_HOME")
        .env_remove("ORCA_HOME")
        .env_remove("RISSO_INVOKED_AS")
        .env_remove("RISSO_NPM_BRIDGE");
    command
}

#[test]
fn startup_claim_uses_the_resolved_default_home() {
    let account = tempfile::tempdir().unwrap();
    let current = account.path().join(".risso");
    for args in [
        &["--version"][..],
        &["--help"],
        &["doctor"],
        &["migrate", "--dry-run"],
    ] {
        let output = risso(account.path()).args(args).output().unwrap();
        assert!(!current.exists(), "{args:?}: {output:?}");
    }
    let run_trust = |command: &mut Command| {
        let output = command.args(["trust", "show"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    let marker = current.join(orca_core::home::HOME_MARKER_FILE);
    fs::create_dir(&current).unwrap();
    fs::write(current.join("config.toml"), b"# stray").unwrap();
    let legacy = account.path().join(".orca");
    fs::create_dir(&legacy).unwrap();
    run_trust(&mut risso(account.path()));
    assert!(!marker.exists());
    fs::remove_dir(legacy).unwrap();
    run_trust(risso(account.path()).env("RISSO_HOME", account.path().join("explicit")));
    assert!(!marker.exists());
    run_trust(&mut risso(account.path()));
    assert!(marker.is_file());
}

#[test]
fn startup_claim_failure_warns_and_continues_with_a_read_only_command() {
    let account = tempfile::tempdir().unwrap();
    let marker = account.path().join(".risso/.risso-home");
    fs::create_dir_all(&marker).unwrap();

    let output = risso(account.path())
        .args(["mcp", "list"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("warning: could not claim the default home"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
