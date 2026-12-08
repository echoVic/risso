//! Test harness startup only. Reject a caller's home before any fixture or host can write to it.

pub const FIXTURE_HOME: &str = "RISSO_TEST_FIXTURE_HOME";

// Rust's built-in test harness has no per-binary setup callback. Register this
// initializer with the loaders used by our Linux, macOS and Windows test jobs.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[used]
#[cfg_attr(target_os = "linux", unsafe(link_section = ".init_array"))]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
#[cfg_attr(windows, unsafe(link_section = ".CRT$XCU"))]
static CHECK_TEST_HOME: extern "C" fn() = {
    extern "C" fn check() {
        let risso = std::env::var_os("RISSO_HOME");
        let orca = std::env::var_os("ORCA_HOME");
        let fixture = std::env::var_os(FIXTURE_HOME);
        let allowed = |home: &Option<std::ffi::OsString>| home.is_none() || home == &fixture;
        if allowed(&risso) && allowed(&orca) {
            return;
        }
        eprintln!(
            "Runtime tests require RISSO_HOME and ORCA_HOME to be unset. Unset both and rerun."
        );
        std::process::exit(2);
    }
    check
};

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests {
    use super::*;

    #[test]
    fn fixture_home_allows_either_explicit_name() {
        if std::env::var_os(FIXTURE_HOME).is_some() {
            assert_eq!(
                orca_core::home::orca_home().unwrap(),
                std::path::PathBuf::from(std::env::var_os(FIXTURE_HOME).unwrap())
            );
            return;
        }
        let fixture = tempfile::tempdir().unwrap();
        for name in ["RISSO_HOME", "ORCA_HOME"] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    concat!(
                        "test_home_guard::tests::",
                        "fixture_home_allows_either_explicit_name"
                    ),
                ])
                .env_remove("RISSO_HOME")
                .env_remove("ORCA_HOME")
                .env(name, fixture.path())
                .env(FIXTURE_HOME, fixture.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
    }
}
