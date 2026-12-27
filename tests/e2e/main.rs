#[path = "../support/case_lists.rs"]
mod case_lists;
#[path = "../support/command_tools.rs"]
mod command_tools;
#[path = "../support/inspect.rs"]
mod inspect;
#[cfg(unix)]
#[path = "../support/pty.rs"]
mod pty;
#[path = "../support/risso.rs"]
mod risso;
#[path = "../support/scripted_model.rs"]
mod scripted_model;
#[path = "../support/server_test_client.rs"]
#[allow(dead_code)]
mod server_test_client;

mod commands;
mod files;
mod model;
mod turn;

/// Each E case in `docs/testing/cases` has exactly one test in this binary,
/// and each test has its case.
#[test]
fn harness_e2e_cases_match_the_tests() {
    case_lists::check('E');
}
