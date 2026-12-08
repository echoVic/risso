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
        if risso.is_none() && (orca.is_none() || (fixture.is_some() && orca == fixture)) {
            return;
        }
        eprintln!(
            "Runtime tests require RISSO_HOME and ORCA_HOME to be unset. Unset both and rerun."
        );
        std::process::exit(2);
    }
    check
};
