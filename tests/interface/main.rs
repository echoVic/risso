#[path = "../support/case_lists.rs"]
mod case_lists;
#[path = "../support/command_tools.rs"]
mod command_tools;
#[path = "../support/inspect.rs"]
mod inspect;
#[path = "../support/risso.rs"]
mod risso;
#[path = "../support/scripted_model.rs"]
mod scripted_model;

mod commands;
mod files;
mod harness;
mod model;
mod turn;

/// Each I case in `docs/testing/cases` has exactly one test in this binary,
/// and each test has its case.
#[test]
fn harness_interface_cases_match_the_tests() {
    case_lists::check('I');
}
