//! The case lists and the tests keep each other honest. Each E2E case in
//! `docs/testing/cases/NN-*.md` has exactly one test in the `tests/e2e`
//! binary, each interface case exactly one in the `tests/interface` binary,
//! and the test's name starts with the case's ID in lower-case snake form
//! (`TURN-E-003` is `turn_e_003_...`). The only other tests a binary may hold
//! are `harness_` self-tests.
//!
//! The check reads sources as text and never compiles them. A test is a `fn`
//! with a `#[test]` among the attributes in front of it, in any order;
//! comments and string literals are skipped, so text that only looks like a
//! test is not one.
//!
//! A binary is the set of files cargo builds into it, found the way cargo
//! finds them: from `<dir>/main.rs`, along every `mod name;` declaration. A
//! `#[path = "..."]` names a file relative to the folder of the declaring
//! file. Without one the file is `name.rs` or `name/mod.rs` in the folder the
//! declaring file owns: `main.rs`, `mod.rs` and any file loaded through a
//! `#[path]` own the folder they stand in, any other `x.rs` owns `x/`. So the
//! files under `tests/support` that a binary pulls in with `#[path]` are part
//! of it, and a test in one of them is a `harness_` test or a case's.
//!
//! A platform gate does not hide a test: a `#[cfg(unix)]` test counts on
//! every platform, so a Unix-only case is not reported missing on Windows. But
//! the case list has to say so. A row whose 入口 cell says `仅 Unix` has a test
//! gated by exactly `#[cfg(unix)]`, and one that says `仅 Windows` by exactly
//! `#[cfg(windows)]`; a row that says neither has a test with no `#[cfg]`. A
//! gate on the `mod` declarations that lead to the test's file, or an inner
//! `#![cfg(...)]` in it, counts as the test's own. `cfg(test)` is always true
//! in a test binary and counts as no gate.
//!
//! It reports every problem at once, one line each, when:
//! - an E case has no test or several in `tests/e2e`, or an I case has none or
//!   several in `tests/interface`;
//! - a test in either binary starts with neither the ID of a case of its own
//!   layer nor `harness_`;
//! - a row is `待定` (undecided), or an E or I row has a status other than
//!   empty, `待定` or `阻塞 #N`;
//! - a row is `阻塞 #N` and its test lacks exactly `#[ignore = "blocked: #N"]`,
//!   or a test is ignored without such a row;
//! - a test's gates differ from the platform its row states;
//! - an ID is listed twice, a table row starts with something that is not an
//!   ID, `ID` or a separator, or a code fence is never closed;
//! - a file in `tests/e2e` or `tests/interface` holds tests but no chain of
//!   `mod` declarations from `main.rs` reaches it, so cargo never builds
//!   them, or a `mod name;` has no file.
//!
//! Only `NN-*.md` files that do not end in `.break-it.md` are case lists: a
//! break-it table names cases in its cells. Unit and live rows are checked for
//! duplicates and `待定` only; nothing maps them to tests.
//!
//! What it does not catch takes a deliberate disguise:
//! - a test made by `#[cfg_attr(..., test)]` is not seen;
//! - a case row that does not start with `|` is not a row;
//! - a `#[test]` in a `macro_rules!` body that nothing invokes counts as a
//!   test;
//! - two functions of one case under opposite `#[cfg]`s count as two tests;
//! - a `#[cfg]` on an inline `mod x { ... }` gates the tests inside it
//!   without the check seeing it, and a `mod y;` inside one is looked up as
//!   if it stood at file level;
//! - a file that only an `include!` pulls in is not followed.

use std::fs;
use std::path::{Path, PathBuf};

/// Where the case lists live, from the repository root.
const CASE_LISTS_DIR: &str = "docs/testing/cases";
const E2E_DIR: &str = "tests/e2e";
const INTERFACE_DIR: &str = "tests/interface";
/// Shared files that the two binaries pull in with `#[path]`.
const SUPPORT_DIR: &str = "tests/support";

/// What a test of either binary may start with besides a case ID.
const SELF_TEST_PREFIX: &str = "harness_";

/// A row's status when the owner has not decided the behaviour yet.
const UNDECIDED: &str = "待定";
/// What a blocked row's status starts with; the issue number follows.
const BLOCKED: &str = "阻塞 #";
/// What an 入口 cell may say about a platform, and the one `#[cfg]` that stands
/// for it on a test. Listed in the order the gates sort in, so a row's gates
/// compare with a test's sorted ones.
const PLATFORM_NOTES: [(&str, &str); 2] =
    [("仅 Unix", "cfg(unix)"), ("仅 Windows", "cfg(windows)")];

#[test]
fn harness_case_lists_match_the_tests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lists = read_files(root, CASE_LISTS_DIR, false, is_case_list);
    let files: Vec<Doc> = [E2E_DIR, INTERFACE_DIR, SUPPORT_DIR]
        .into_iter()
        .flat_map(|dir| read_files(root, dir, true, is_rust_source))
        .collect();

    let problems = find_problems(&lists, &files);
    assert!(
        problems.is_empty(),
        "the case lists and the tests disagree, {} problem{}:\n{}",
        problems.len(),
        if problems.len() == 1 { "" } else { "s" },
        problems
            .iter()
            .map(|problem| format!("  {problem}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn harness_case_list_check_accepts_matching_lists_and_tests() {
    let lists = [doc("docs/testing/cases/90-demo.md", MATCHING_LIST)];
    let files = tree(&[
        ("tests/e2e/main.rs", MATCHING_E2E_MAIN),
        ("tests/e2e/demo.rs", MATCHING_E2E),
        // A module declared in a file that is not `main.rs` or `mod.rs` lives
        // in a folder named after that file.
        (
            "tests/e2e/demo/inner.rs",
            "#[test]\nfn harness_in_a_file_module() {}\n",
        ),
        ("tests/e2e/gated.rs", MATCHING_GATED),
        // `#[path = "other_name.rs"] mod renamed;`: the module's name is not
        // the file's.
        (
            "tests/e2e/other_name.rs",
            "#[test]\nfn harness_path_renamed() {}\n",
        ),
        (
            "tests/e2e/nested/mod.rs",
            "mod leaf;\n#[test]\nfn harness_in_a_mod_rs() {}\n",
        ),
        (
            "tests/e2e/nested/leaf.rs",
            "#[test]\nfn harness_nested() {}\n",
        ),
        // A support file that a binary includes is part of that binary, and so
        // is what it declares: a file loaded through `#[path]` owns its
        // folder, so `helper.rs` stands beside it, not in `inspect/`.
        (
            "tests/support/inspect.rs",
            "mod helper;\n#[test]\nfn harness_in_a_support_file() {}\n",
        ),
        (
            "tests/support/helper.rs",
            "#[test]\nfn harness_in_a_support_helper() {}\n",
        ),
        // One that nobody includes belongs to another binary.
        (
            "tests/support/unused.rs",
            "#[test]\nfn nobody_includes_this_file() {}\n",
        ),
        ("tests/interface/main.rs", "mod demo;\n"),
        ("tests/interface/demo.rs", MATCHING_INTERFACE),
    ]);

    assert_eq!(find_problems(&lists, &files), Vec::<String>::new());
}

#[test]
fn harness_case_list_check_reports_every_kind_of_drift_at_once() {
    let lists = [doc("docs/testing/cases/91-drift.md", DRIFTED_LIST)];
    let files = tree(&[
        ("tests/e2e/main.rs", "mod drift;\n"),
        ("tests/e2e/drift.rs", DRIFTED_E2E),
        (
            "tests/e2e/forgotten.rs",
            "#[test]\nfn harness_forgotten() {}\n",
        ),
        ("tests/interface/main.rs", "mod drift;\n"),
        ("tests/interface/drift.rs", DRIFTED_INTERFACE),
    ]);

    let problems = find_problems(&lists, &files);
    let report = problems.join("\n");

    // One line per problem, each naming where it is and the case or test.
    let expected = [
        "91-drift.md:5: the first cell \"DEMO-X-001\" is not a case ID",
        "91-drift.md:6: DEMO-E-001 has no test in tests/e2e",
        "91-drift.md:7: DEMO-E-002 has 2 tests in tests/e2e, not one: \
         demo_e_002_one (tests/e2e/drift.rs:2), demo_e_002_two (tests/e2e/drift.rs:5)",
        "91-drift.md:8: DEMO-E-003 is 待定",
        "91-drift.md:9: DEMO-E-004 is 阻塞 #9, but demo_e_004_unmarked (tests/e2e/drift.rs:11) \
         has no #[ignore] instead of exactly #[ignore = \"blocked: #9\"]",
        "tests/e2e/drift.rs:15: demo_e_005_ignored has #[ignore = \"blocked: #5\"], \
         but DEMO-E-005 (docs/testing/cases/91-drift.md:10) is not 阻塞 #N",
        "91-drift.md:11: DEMO-E-006 has the status \"阻塞\"",
        "91-drift.md:13: DEMO-E-007 is listed twice (first at docs/testing/cases/91-drift.md:12)",
        "91-drift.md:14: DEMO-E-009 is 阻塞 #9, but demo_e_009_other_reason (tests/e2e/drift.rs:28) \
         has #[ignore = \"blocked: #10\"] instead of exactly #[ignore = \"blocked: #9\"]",
        "91-drift.md:15: DEMO-U-001 is 待定",
        "91-drift.md:18: the code fence opened here is never closed",
        "tests/e2e/drift.rs:31: demo_e_099_unlisted starts with no listed E case ID",
        "tests/e2e/drift.rs:35: harness_skipped has an #[ignore] that is not #[ignore = \"reason\"]",
        "tests/e2e/drift.rs:37: a test attribute is not followed by `fn name`",
        "tests/e2e/forgotten.rs: holds tests, but no `mod` declaration pulls the file into the \
         binary, so they never run",
        "tests/interface/drift.rs:5: demo_e_008_in_the_wrong_binary starts with the ID of \
         DEMO-E-008 (layer E); tests/interface holds I cases and harness_ tests only",
    ];
    for needle in expected {
        assert!(report.contains(needle), "missing {needle:?} in:\n{report}");
    }
    assert_eq!(problems.len(), expected.len(), "{report}");
}

#[test]
fn harness_case_list_check_follows_mod_declarations() {
    let lists = [doc("docs/testing/cases/92-walk.md", WALK_LIST)];
    let files = tree(&[
        ("tests/e2e/main.rs", WALK_E2E_MAIN),
        (
            "tests/e2e/listed.rs",
            "#[test]\nfn demo_e_002_listed() {}\n",
        ),
        // A test in a support file the binary includes escapes no rule.
        (
            "tests/support/inspect.rs",
            "#[test]\nfn sneaky_support_test() {}\n",
        ),
        // One level down: the folder's `mod.rs` declares `keys`, but nothing
        // declares the folder, so none of it is built.
        ("tests/e2e/tui/mod.rs", "mod keys;\n"),
        (
            "tests/e2e/tui/keys.rs",
            "#[test]\nfn demo_e_001_in_a_forgotten_folder() {}\n",
        ),
        // The name of an included support module, but not its file.
        (
            "tests/e2e/inspect.rs",
            "#[test]\nfn harness_shares_a_name_with_a_support_module() {}\n",
        ),
        ("tests/interface/main.rs", ""),
    ]);

    let problems = find_problems(&lists, &files);
    let report = problems.join("\n");

    let expected = [
        "tests/e2e/main.rs:4: `mod missing;` has no file: looked for tests/e2e/missing.rs or \
         tests/e2e/missing/mod.rs",
        "tests/support/inspect.rs:2: sneaky_support_test starts with no listed E case ID",
        "92-walk.md:3: DEMO-E-001 has no test in tests/e2e",
        "tests/e2e/tui/keys.rs: holds tests, but no `mod` declaration pulls the file into the \
         binary, so they never run",
        "tests/e2e/inspect.rs: holds tests, but no `mod` declaration pulls the file into the \
         binary, so they never run",
    ];
    for needle in expected {
        assert!(report.contains(needle), "missing {needle:?} in:\n{report}");
    }
    assert_eq!(problems.len(), expected.len(), "{report}");
}

#[test]
fn harness_case_list_check_ties_platform_gates_to_the_list() {
    let lists = [doc("docs/testing/cases/93-gates.md", GATES_LIST)];
    let files = tree(&[
        (
            "tests/e2e/main.rs",
            "mod gates;\n#[cfg(unix)]\nmod unix_only;\n",
        ),
        ("tests/e2e/gates.rs", GATES_E2E),
        (
            "tests/e2e/unix_only.rs",
            "#[test]\nfn demo_e_004_in_a_gated_module() {}\n",
        ),
        ("tests/interface/main.rs", ""),
    ]);

    let problems = find_problems(&lists, &files);
    let report = problems.join("\n");

    // E-006 passes: `cfg(test)` is no gate. The rest differ from their rows.
    let expected = [
        "93-gates.md:3: DEMO-E-001 states no platform, so its test needs no #[cfg], but \
         demo_e_001_gated_but_not_stated (tests/e2e/gates.rs:3) has #[cfg(windows)]",
        "93-gates.md:4: DEMO-E-002 says 仅 Unix, so its test needs exactly #[cfg(unix)], but \
         demo_e_002_stated_but_not_gated (tests/e2e/gates.rs:6) has no #[cfg]",
        "93-gates.md:5: DEMO-E-003 says 仅 Windows, so its test needs exactly #[cfg(windows)], \
         but demo_e_003_the_wrong_gate (tests/e2e/gates.rs:10) has #[cfg(unix)]",
        "93-gates.md:6: DEMO-E-004 states no platform, so its test needs no #[cfg], but \
         demo_e_004_in_a_gated_module (tests/e2e/unix_only.rs:2) has #[cfg(unix)]",
        "93-gates.md:7: DEMO-E-005 says 仅 Unix, so its test needs exactly #[cfg(unix)], but \
         demo_e_005_gated_by_more (tests/e2e/gates.rs:14) has \
         #[cfg(all(unix,not(target_os=\"macos\")))]",
    ];
    for needle in expected {
        assert!(report.contains(needle), "missing {needle:?} in:\n{report}");
    }
    assert_eq!(problems.len(), expected.len(), "{report}");
}

#[test]
fn harness_case_list_check_reads_code_not_comments_or_strings() {
    let scanned = scan(&doc("tests/e2e/look_alikes.rs", LOOK_ALIKES));
    let names: Vec<_> = scanned
        .tests
        .iter()
        .map(|test| test.name.as_str())
        .collect();

    assert_eq!(
        names,
        [
            "demo_e_005_after_a_lifetime",
            "demo_e_006_after_a_raw_string_ending_in_a_backslash",
            "demo_e_007_after_character_literals",
            "demo_e_008_after_an_escaped_quote",
        ]
    );
    assert_eq!(scanned.strays, Vec::<usize>::new());
    // Lines are those of the `fn`, as an editor would jump to them.
    assert_eq!(
        scanned
            .tests
            .iter()
            .map(|test| test.at.as_str())
            .collect::<Vec<_>>(),
        [
            "tests/e2e/look_alikes.rs:11",
            "tests/e2e/look_alikes.rs:15",
            "tests/e2e/look_alikes.rs:19",
            "tests/e2e/look_alikes.rs:23",
        ]
    );

    // Only `mod name;` declares a file; the `#[path]` and the gates that stand
    // in front of it belong to it, and an inner `#![cfg]` belongs to the file.
    assert_eq!(
        scanned
            .modules
            .iter()
            .map(|module| module.name.as_str())
            .collect::<Vec<_>>(),
        ["renamed", "gated", "public"]
    );
    assert_eq!(scanned.modules[0].path.as_deref(), Some("real_name.rs"));
    assert_eq!(scanned.modules[0].gates, Vec::<String>::new());
    assert_eq!(scanned.modules[1].path, None);
    assert_eq!(scanned.modules[1].gates, ["cfg(unix)"]);
    assert_eq!(scanned.inner_gates, ["cfg(unix)"]);
}

/// A case list and its two binaries that agree, with every order of
/// attributes and every spelling of a function header the check must accept.
const MATCHING_LIST: &str = "\
# Demo

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| DEMO-E-001 | plain | e | exec | 约定 | |
| DEMO-E-002 | unix only | e | exec（仅 Unix） | 约定 | |
| DEMO-E-003 | blocked, ignore first | e | exec | #7 | 阻塞 #7 |
| DEMO-E-004 | blocked, ignore last | e | exec | #8 | 阻塞 #8 |
| DEMO-E-005 | one line | e | exec | 约定 | |
| DEMO-E-006 | a path with arguments | e | exec | 约定 | |
| DEMO-E-007 | unix only through its module | e | TUI（仅 Unix） | 约定 | |
| DEMO-E-008 | windows only | e | exec（仅 Windows） | 约定 | |

```
| NOT-A-ROW | rows inside a fence are not read |
```

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| DEMO-I-001 | contract | e | exec | 约定 | |

| ID | 主题 | 覆盖什么 | 在哪 | 为什么留在单测 |
|---|---|---|---|---|
| DEMO-U-001 | logic | c | `a.rs` | 纯逻辑 |

| ID | 场景 | 期望 | 由什么覆盖 |
|---|---|---|---|
| DEMO-L-001 | real model | e | `script.mjs` |
";

const MATCHING_E2E_MAIN: &str = r##"#[cfg(unix)]
#[path = "../support/inspect.rs"]
mod inspect;
#[path = "other_name.rs"]
mod renamed;
#[cfg(unix)]
mod gated;
mod demo;
mod nested;
"##;

const MATCHING_E2E: &str = r##"mod inner;

#[test]
fn demo_e_001_plain() {}

#[cfg(unix)]
#[test]
fn demo_e_002_unix_only() {}

#[ignore = "blocked: #7"]
#[test]
fn demo_e_003_ignore_first() {}

#[test] // the marker's line ends here
/// A doc comment between the attributes.
#[ignore = "blocked: #8"]
pub(crate) async fn demo_e_004_ignore_last() {}

#[test] fn demo_e_005_one_line() {}

#[tokio::test(flavor = "multi_thread")]
async fn demo_e_006_path_with_arguments() {}

#[test]
#[cfg(windows)]
fn demo_e_008_windows_only() {}

#[test]
fn harness_self_test() {}
"##;

/// A module gated where it is declared (`#[cfg(unix)] mod gated;`) and inside
/// (`#![cfg(unix)]`): its tests are Unix-only without a gate of their own.
const MATCHING_GATED: &str = r##"#![cfg(unix)]
#[test]
fn demo_e_007_gated_by_its_module() {}
"##;

const MATCHING_INTERFACE: &str = r##"#[test]
fn demo_i_001_contract() {}

#[test]
fn harness_self_test() {}
"##;

/// A case list with one of everything wrong. The expected report in the test
/// above names the rows by their lines.
const DRIFTED_LIST: &str = "\
| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| ID | header twice is fine | e | exec | 约定 | |
|---|---|---|---|---|---|
| DEMO-X-001 | not an ID | e | exec | 约定 | |
| DEMO-E-001 | no test | e | exec | 约定 | |
| DEMO-E-002 | two tests | e | exec | 约定 | |
| DEMO-E-003 | undecided | e | exec | 约定 | 待定 |
| DEMO-E-004 | blocked, test not ignored | e | exec | #9 | 阻塞 #9 |
| DEMO-E-005 | test ignored, row not blocked | e | exec | 约定 | |
| DEMO-E-006 | status without a number | e | exec | 约定 | 阻塞 |
| DEMO-E-007 | listed | e | exec | 约定 | |
| DEMO-E-007 | listed again | e | exec | 约定 | |
| DEMO-E-009 | blocked, other reason | e | exec | #9 | 阻塞 #9 |
| DEMO-U-001 | undecided unit subject | c | `a.rs` | 待定 |
| DEMO-E-008 | its test is in the wrong binary | e | exec | 约定 | |
| DEMO-I-001 | fine | e | exec | 约定 | |
```
| DEMO-E-098 | hidden by a fence that is never closed | e | exec | 约定 | |
";

const DRIFTED_E2E: &str = r##"#[test]
fn demo_e_002_one() {}

#[test]
fn demo_e_002_two() {}

#[test]
fn demo_e_003_undecided() {}

#[test]
fn demo_e_004_unmarked() {}

#[test]
#[ignore = "blocked: #5"]
fn demo_e_005_ignored() {}

#[test]
fn demo_e_006_status() {}

#[test]
fn demo_e_007_listed() {}

#[test]
fn demo_e_008_right_binary() {}

#[test]
#[ignore = "blocked: #10"]
fn demo_e_009_other_reason() {}

#[test]
fn demo_e_099_unlisted() {}

#[test]
#[ignore]
fn harness_skipped() {}

#[test]
struct NotAFunction;
"##;

const DRIFTED_INTERFACE: &str = r##"#[test]
fn demo_i_001_fine() {}

#[test]
fn demo_e_008_in_the_wrong_binary() {}
"##;

/// Rows for the module walk: E-001's test sits in a folder nobody declares.
const WALK_LIST: &str = "\
| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| DEMO-E-001 | in a forgotten folder | e | exec | 约定 | |
| DEMO-E-002 | listed | e | exec | 约定 | |
";

/// Declares a listed module, a support file, and a module with no file; it
/// does not declare `tui`.
const WALK_E2E_MAIN: &str = r##"mod listed;
#[path = "../support/inspect.rs"]
mod inspect;
mod missing;
"##;

/// Rows for the gates: each row's note against its test's `#[cfg]`.
const GATES_LIST: &str = "\
| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| DEMO-E-001 | gated, the list says nothing | e | exec | 约定 | |
| DEMO-E-002 | the list says Unix only, the test is not gated | e | exec（仅 Unix） | 约定 | |
| DEMO-E-003 | the list says Windows only, the test is gated for Unix | e | exec（仅 Windows） | 约定 | |
| DEMO-E-004 | the module is gated, the list says nothing | e | exec | 约定 | |
| DEMO-E-005 | gated by more than the list says | e | exec（仅 Unix） | 约定 | |
| DEMO-E-006 | cfg(test) is no gate | e | exec（仅 Unix） | 约定 | |
";

const GATES_E2E: &str = r##"#[test]
#[cfg(windows)]
fn demo_e_001_gated_but_not_stated() {}

#[test]
fn demo_e_002_stated_but_not_gated() {}

#[cfg(unix)]
#[test]
fn demo_e_003_the_wrong_gate() {}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn demo_e_005_gated_by_more() {}

#[cfg(test)]
#[cfg(unix)]
#[test]
fn demo_e_006_cfg_test_gates_nothing() {}
"##;

/// Text that looks like a test or a module and is not, around ones that are.
const LOOK_ALIKES: &str = r##"#![allow(dead_code)]
#![cfg(unix)]
// #[test]
// fn demo_e_001_in_a_line_comment() {}
/* /* nested */ #[test] fn demo_e_002_in_a_block_comment() {} */
const PLAIN: &str = "#[test] fn demo_e_003_in_a_string() {}";
const RAW: &str = r#"has "quotes" and #[test] fn demo_e_004_in_a_raw_string() {}"#;

fn keep<'a>(text: &'a str) -> &'a str { text }
#[test]
fn demo_e_005_after_a_lifetime() {}

const WINDOWS: &str = r"C:\";
#[test]
fn demo_e_006_after_a_raw_string_ending_in_a_backslash() {}

const QUOTES: [char; 2] = ['"', '\''];
#[test]
fn demo_e_007_after_character_literals() {}

const ESCAPED: &str = "an escaped \" quote, then #[test] fn demo_e_099_hidden() {}";
#[test]
fn demo_e_008_after_an_escaped_quote() {}

// mod commented_out;
const MODS: &str = "mod in_a_string;";
#[path = "real_name.rs"]
mod renamed;
#[cfg(unix)]
mod gated;
mod inline {}
pub(crate) mod public;
"##;

/// A file read for the check: its path from the repository root, with `/`.
struct Doc {
    path: String,
    text: String,
}

/// One row of a case list.
struct Case {
    id: String,
    /// `E`, `I`, `U` or `L`.
    layer: char,
    /// Where the row is: `docs/testing/cases/00-turn.md:20`.
    at: String,
    /// What its test's name starts with: `turn_e_003_`.
    test_prefix: String,
    /// The issue number of a `阻塞 #N` row.
    blocked_by: Option<String>,
    /// What the row's 入口 cell says about a platform, as `PLATFORM_NOTES`
    /// pairs: `仅 Unix` and the gate `cfg(unix)` that stands for it.
    platform: Vec<(&'static str, &'static str)>,
}

/// A test function found in a source file.
struct TestFn {
    name: String,
    /// Where its `fn` is: `tests/e2e/turn.rs:31`.
    at: String,
    ignores: Vec<Ignore>,
    /// The `#[cfg(...)]`s that gate it, as text (`cfg(unix)`), sorted: its
    /// own, and those that lead to its file.
    gates: Vec<String>,
}

#[derive(Debug, PartialEq)]
enum Ignore {
    /// `#[ignore = "reason"]`.
    Reason(String),
    /// Any other attribute that mentions `ignore`: a bare `#[ignore]`, or
    /// `#[cfg_attr(windows, ignore)]`.
    Other,
}

/// Every difference between the case lists and the tests, one line each.
/// Empty when they agree. `files` holds every source file the check can
/// read: the two binaries' folders and `tests/support`.
fn find_problems(lists: &[Doc], files: &[Doc]) -> Vec<String> {
    let mut problems = Vec::new();
    if lists.is_empty() {
        problems.push(format!("{CASE_LISTS_DIR}: no case list (NN-*.md) found"));
    }

    // A repeated ID keeps its first row: the repeat is reported and dropped,
    // so one mistake is one line.
    let mut cases: Vec<Case> = Vec::new();
    for list in lists {
        for case in parse_case_list(list, &mut problems) {
            match cases.iter().find(|earlier| earlier.id == case.id) {
                Some(first) => problems.push(format!(
                    "{}: {} is listed twice (first at {})",
                    case.at, case.id, first.at
                )),
                None => cases.push(case),
            }
        }
    }

    for (layer, dir) in [('E', E2E_DIR), ('I', INTERFACE_DIR)] {
        let reached = walk(dir, files, &mut problems);

        // A file in the binary's folder that no chain of `mod` declarations
        // reaches is not built, so a test in it never runs.
        let folder = format!("{dir}/");
        for file in files.iter().filter(|file| {
            file.path.starts_with(&folder) && !reached.iter().any(|seen| seen.path == file.path)
        }) {
            let scanned = scan(file);
            if !scanned.tests.is_empty() || !scanned.strays.is_empty() {
                problems.push(format!(
                    "{}: holds tests, but no `mod` declaration pulls the file into the \
                     binary, so they never run",
                    file.path
                ));
            }
        }

        let mut tests = Vec::new();
        for file in reached {
            for line in &file.scanned.strays {
                problems.push(format!(
                    "{}:{line}: a test attribute is not followed by `fn name`; the check \
                     reads tests as text and cannot see this one",
                    file.path
                ));
            }
            for mut test in file.scanned.tests {
                test.gates = merged(&file.gates, &test.gates);
                tests.push(test);
            }
        }
        check_binary(layer, dir, &cases, &tests, &mut problems);
    }
    problems
}

/// A source file that a binary builds, with what it holds and the gates that
/// lead to it.
struct Reached {
    path: String,
    scanned: Scanned,
    /// The `#[cfg]`s on the `mod` declarations on the way here, and the file's
    /// own inner ones; sorted.
    gates: Vec<String>,
}

/// The files a binary builds: `<dir>/main.rs` and, from there, the file of
/// every `mod name;` declaration, in path order. A `mod` with no file is
/// reported where it is declared.
fn walk(dir: &str, files: &[Doc], problems: &mut Vec<String>) -> Vec<Reached> {
    let main = format!("{dir}/main.rs");
    let exists = |path: &str| files.iter().any(|file| file.path == path);
    let mut reached: Vec<Reached> = Vec::new();
    if !exists(&main) {
        problems.push(format!(
            "{main}: not found, so the modules of the binary cannot be followed"
        ));
        return reached;
    }

    // (file, gates that lead to it, whether it was loaded through `#[path]`)
    let mut pending = vec![(main, Vec::new(), false)];
    while let Some((path, inherited, via_path)) = pending.pop() {
        let Some(file) = files.iter().find(|file| file.path == path) else {
            continue;
        };
        if reached.iter().any(|seen| seen.path == path) {
            continue;
        }
        let scanned = scan(file);
        let gates = merged(&inherited, &scanned.inner_gates);
        let owns_folder = via_path || matches!(file_name(&path), "main.rs" | "mod.rs");
        for module in &scanned.modules {
            let candidates = module_files(&path, owns_folder, module);
            match candidates.iter().find(|candidate| exists(candidate)) {
                Some(found) => pending.push((
                    found.clone(),
                    merged(&gates, &module.gates),
                    module.path.is_some(),
                )),
                None => problems.push(format!(
                    "{path}:{}: `mod {};` has no file: looked for {}",
                    module.line,
                    module.name,
                    candidates.join(" or ")
                )),
            }
        }
        reached.push(Reached {
            path,
            scanned,
            gates,
        });
    }
    reached.sort_by(|a, b| a.path.cmp(&b.path));
    reached
}

/// Where the file of a `mod name;` declared in `parent` can be, from the
/// repository root: the `#[path]` against the folder of `parent`, or
/// `name.rs` and `name/mod.rs` in the folder `parent` owns (its own, or
/// `<stem>/` for a file that does not own its folder).
fn module_files(parent: &str, owns_folder: bool, module: &Module) -> Vec<String> {
    let folder = parent.rsplit_once('/').map_or("", |(folder, _)| folder);
    if let Some(path) = &module.path {
        return vec![join_path(folder, path)];
    }
    let base = if owns_folder {
        folder.to_string()
    } else {
        let name = file_name(parent);
        format!("{folder}/{}", name.strip_suffix(".rs").unwrap_or(name))
    };
    vec![
        format!("{base}/{}.rs", module.name),
        format!("{base}/{}/mod.rs", module.name),
    ]
}

/// `folder` and a relative `path` joined, with `.` and `..` resolved.
fn join_path(folder: &str, path: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Two lists of gates as one, sorted, each once.
fn merged(first: &[String], second: &[String]) -> Vec<String> {
    let mut all: Vec<String> = first.iter().chain(second).cloned().collect();
    all.sort();
    all.dedup();
    all
}

/// Match one binary's tests with the cases of its layer, both ways.
fn check_binary(
    layer: char,
    dir: &str,
    cases: &[Case],
    tests: &[TestFn],
    problems: &mut Vec<String>,
) {
    for case in cases.iter().filter(|case| case.layer == layer) {
        let own: Vec<&TestFn> = tests
            .iter()
            .filter(|test| test.name.starts_with(&case.test_prefix))
            .collect();
        match own.as_slice() {
            [] => problems.push(format!(
                "{}: {} has no test in {dir} (its name starts with {})",
                case.at, case.id, case.test_prefix
            )),
            [_] => {}
            _ => problems.push(format!(
                "{}: {} has {} tests in {dir}, not one: {}",
                case.at,
                case.id,
                own.len(),
                own.iter()
                    .map(|test| format!("{} ({})", test.name, test.at))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }

        // A platform skip is written in the list: the test is gated by what
        // the row's 入口 cell says, and by nothing else.
        let notes: Vec<&str> = case.platform.iter().map(|(note, _)| *note).collect();
        let stated: Vec<String> = case
            .platform
            .iter()
            .map(|(_, gate)| gate.to_string())
            .collect();
        let says = if notes.is_empty() {
            "states no platform".to_string()
        } else {
            format!("says {}", notes.join(" and "))
        };
        let needs = if stated.is_empty() {
            describe_gates(&stated)
        } else {
            format!("exactly {}", describe_gates(&stated))
        };
        for test in own.iter().filter(|test| test.gates != stated) {
            problems.push(format!(
                "{}: {} {says}, so its test needs {needs}, but {} ({}) has {}",
                case.at,
                case.id,
                test.name,
                test.at,
                describe_gates(&test.gates)
            ));
        }

        if let Some(issue) = &case.blocked_by {
            let wanted = [Ignore::Reason(format!("blocked: #{issue}"))];
            for test in own.iter().filter(|test| test.ignores != wanted) {
                problems.push(format!(
                    "{}: {} is 阻塞 #{issue}, but {} ({}) has {} instead of exactly \
                     #[ignore = \"blocked: #{issue}\"]",
                    case.at,
                    case.id,
                    test.name,
                    test.at,
                    describe(&test.ignores)
                ));
            }
        }
    }

    for test in tests {
        if test.name.starts_with(SELF_TEST_PREFIX) {
            if !test.ignores.is_empty() {
                problems.push(format!(
                    "{}: {} has {}; only a test whose case is 阻塞 #N may be ignored",
                    test.at,
                    test.name,
                    describe(&test.ignores)
                ));
            }
            continue;
        }
        // The prefixes are all `<block>_<layer>_<nnn>_`, so no test name
        // starts with the prefix of two cases.
        match cases
            .iter()
            .find(|case| test.name.starts_with(&case.test_prefix))
        {
            Some(case) if case.layer == layer => {
                if !test.ignores.is_empty() && case.blocked_by.is_none() {
                    problems.push(format!(
                        "{}: {} has {}, but {} ({}) is not 阻塞 #N; an ignored test needs a \
                         blocked row",
                        test.at,
                        test.name,
                        describe(&test.ignores),
                        case.id,
                        case.at
                    ));
                }
            }
            Some(case) => problems.push(format!(
                "{}: {} starts with the ID of {} (layer {}); {dir} holds {layer} cases and \
                 {SELF_TEST_PREFIX} tests only",
                test.at, test.name, case.id, case.layer
            )),
            None => problems.push(format!(
                "{}: {} starts with no listed {layer} case ID; {dir} holds {layer} cases and \
                 {SELF_TEST_PREFIX} tests only",
                test.at, test.name
            )),
        }
    }
}

/// What a test's ignore attributes say, for a message.
fn describe(ignores: &[Ignore]) -> String {
    if ignores.is_empty() {
        return "no #[ignore]".to_string();
    }
    ignores
        .iter()
        .map(|ignore| match ignore {
            Ignore::Reason(reason) => format!("#[ignore = \"{reason}\"]"),
            Ignore::Other => "an #[ignore] that is not #[ignore = \"reason\"]".to_string(),
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

/// What a test's gates are, for a message.
fn describe_gates(gates: &[String]) -> String {
    if gates.is_empty() {
        return "no #[cfg]".to_string();
    }
    gates
        .iter()
        .map(|gate| format!("#[{gate}]"))
        .collect::<Vec<_>>()
        .join(" and ")
}

// ---------------------------------------------------------------------------
// Reading the case lists
// ---------------------------------------------------------------------------

/// The rows of one case list. A table row's first cell is a case ID, the
/// header's `ID`, or a separator; anything else is reported, so a row that is
/// not read cannot hide a case. Rows inside a code fence are examples, not
/// cases, and a fence that never closes would hide every row after it, so it
/// is reported.
fn parse_case_list(list: &Doc, problems: &mut Vec<String>) -> Vec<Case> {
    let mut cases = Vec::new();
    // The character and the line of the code fence the loop is inside, if any.
    let mut fence: Option<(char, usize)> = None;
    // Which cell of the current table is the 入口 cell.
    let mut entry_column = None;
    for (index, line) in list.text.lines().enumerate() {
        let line = line.trim();
        if let Some(marker) = fence_marker(line) {
            match fence {
                None => fence = Some((marker, index + 1)),
                Some((open, _)) if open == marker => fence = None,
                Some(_) => {}
            }
            continue;
        }
        if fence.is_some() || !line.starts_with('|') {
            continue;
        }
        let at = format!("{}:{}", list.path, index + 1);
        let cells = split_row(line);
        let first = cells[0].as_str();
        if first == "ID" {
            entry_column = cells.iter().position(|cell| cell == "入口");
            continue;
        }
        if is_separator(first) {
            continue;
        }
        let Some((block, layer, number)) = parse_id(first) else {
            problems.push(format!(
                "{at}: the first cell \"{first:.40}\" is not a case ID \
                 (<PREFIX>-<E|I|U|L>-<NNN>), \"ID\" or a table separator"
            ));
            continue;
        };
        let id = first.to_string();

        // The last cell is the status of an E2E or interface row; a unit or
        // live row has no status, and only `待定` means anything there.
        let mut blocked_by = None;
        match (layer, cells.last().filter(|_| cells.len() > 1)) {
            (_, None) => problems.push(format!("{at}: {id} has no cell after its ID")),
            (_, Some(status)) if status == UNDECIDED => problems.push(format!(
                "{at}: {id} is {UNDECIDED} (undecided); decide it before the case counts"
            )),
            ('E' | 'I', Some(status)) if status.is_empty() => {}
            ('E' | 'I', Some(status)) => match blocked_issue(status) {
                Some(issue) => blocked_by = Some(issue.to_string()),
                None => problems.push(format!(
                    "{at}: {id} has the status \"{status:.40}\"; the last cell must be empty \
                     or {BLOCKED}N"
                )),
            },
            _ => {}
        }

        // The 入口 cell may say that the case runs on one platform only.
        let entry = entry_column
            .and_then(|column| cells.get(column))
            .map_or("", String::as_str);
        let platform = PLATFORM_NOTES
            .iter()
            .copied()
            .filter(|(note, _)| entry.contains(note))
            .collect();

        cases.push(Case {
            test_prefix: format!(
                "{}_{}_{number}_",
                block.to_lowercase(),
                layer.to_ascii_lowercase()
            ),
            id,
            layer,
            at,
            blocked_by,
            platform,
        });
    }
    if let Some((_, opened)) = fence {
        problems.push(format!(
            "{}:{opened}: the code fence opened here is never closed, so the rows after it \
             are not read",
            list.path
        ));
    }
    cases
}

/// The character a code fence line is made of: a line of ``` or of ~~~.
fn fence_marker(line: &str) -> Option<char> {
    ["```", "~~~"]
        .into_iter()
        .find(|marker| line.starts_with(marker))
        .and_then(|marker| marker.chars().next())
}

/// The cells of a table row, trimmed: `| a | b |` gives `a` and `b`. A `\|`
/// stays inside its cell.
fn split_row(row: &str) -> Vec<String> {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = match row.strip_suffix('|') {
        Some(rest) if !rest.ends_with('\\') => rest,
        _ => row,
    };
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = row.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    cells.push(cell);
    cells.iter().map(|cell| cell.trim().to_string()).collect()
}

/// A table's separator cell: `---`, `:---`, `---:` or `:---:`.
fn is_separator(cell: &str) -> bool {
    cell.contains('-') && cell.chars().all(|c| c == '-' || c == ':')
}

/// `TURN-E-003` split into its block (`TURN`), layer (`E`) and number
/// (`003`); `None` for anything that is not an ID.
fn parse_id(cell: &str) -> Option<(&str, char, &str)> {
    let mut parts = cell.split('-');
    let (block, layer, number) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let mut block_chars = block.chars();
    let block_ok = block_chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && block_chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let layer = match layer {
        "E" => 'E',
        "I" => 'I',
        "U" => 'U',
        "L" => 'L',
        _ => return None,
    };
    let number_ok = number.len() == 3 && number.bytes().all(|b| b.is_ascii_digit());
    (block_ok && number_ok).then_some((block, layer, number))
}

/// The issue number in a `阻塞 #N` status.
fn blocked_issue(status: &str) -> Option<&str> {
    status
        .strip_prefix(BLOCKED)
        .filter(|issue| !issue.is_empty() && issue.bytes().all(|b| b.is_ascii_digit()))
}

// ---------------------------------------------------------------------------
// Reading the tests
// ---------------------------------------------------------------------------

/// What one source file holds, read as text.
#[derive(Default)]
struct Scanned {
    /// Its functions marked as tests.
    tests: Vec<TestFn>,
    /// Its `mod name;` declarations.
    modules: Vec<Module>,
    /// Its inner `#![cfg(...)]` attributes, as text.
    inner_gates: Vec<String>,
    /// Lines of a test attribute that is not followed by `fn name` (a macro's
    /// `fn $name`): the check cannot see such a test, and a test it cannot see
    /// would escape the naming rule.
    strays: Vec<usize>,
}

/// A `mod name;` declaration: the file it names is read next.
struct Module {
    name: String,
    line: usize,
    /// The `#[path = "..."]` in front of it.
    path: Option<String>,
    /// The `#[cfg(...)]`s in front of it, as text.
    gates: Vec<String>,
}

/// An item the check cares about, with the line of its keyword.
enum Item {
    Function(String, usize),
    Module(String, usize),
}

/// The tests, the module declarations and the gates of one source file.
fn scan(source: &Doc) -> Scanned {
    let tokens = lex(&source.text);
    let is = |at: usize, tok: Tok| tokens.get(at).is_some_and(|token| token.tok == tok);
    let mut scanned = Scanned::default();
    let mut at = 0;
    while at < tokens.len() {
        // An inner attribute, `#![...]`, belongs to the file.
        if is(at, Tok::Punct('#')) && is(at + 1, Tok::Punct('!')) && is(at + 2, Tok::Punct('[')) {
            let close = closing_bracket(&tokens, at + 2);
            scanned.inner_gates.extend(gate(&tokens[at + 3..close]));
            at = close + 1;
            continue;
        }

        // Outer attributes, in any order, then the item they belong to.
        let first = at;
        let mut attributes = Vec::new();
        while is(at, Tok::Punct('#')) && is(at + 1, Tok::Punct('[')) {
            let close = closing_bracket(&tokens, at + 1);
            attributes.push(&tokens[at + 2..close]);
            at = close + 1;
        }
        let is_test = attributes
            .iter()
            .any(|attribute| attribute_name(attribute) == Some("test"));
        let gates = || -> Vec<String> {
            attributes
                .iter()
                .filter_map(|attribute| gate(attribute))
                .collect()
        };

        match item_at(&tokens, at) {
            Some((Item::Function(name, line), next)) => {
                if is_test {
                    scanned.tests.push(TestFn {
                        name,
                        at: format!("{}:{line}", source.path),
                        ignores: attributes
                            .iter()
                            .filter_map(|attribute| ignore(attribute))
                            .collect(),
                        gates: gates(),
                    });
                }
                at = next;
            }
            Some((Item::Module(name, line), next)) => {
                scanned.modules.push(Module {
                    name,
                    line,
                    path: attributes
                        .iter()
                        .find_map(|attribute| path_attribute(attribute)),
                    gates: gates(),
                });
                at = next;
            }
            None => {
                if is_test {
                    scanned.strays.push(tokens[first].line);
                }
                // With attributes the position has moved on; without, step.
                if attributes.is_empty() {
                    at += 1;
                }
            }
        }
    }
    scanned
}

/// The item that starts at `at`, after any qualifiers (`pub`, `pub(crate)`,
/// `async`, `unsafe`, `const`), with the index of the token after its header:
/// `fn name`, or `mod name;`. An inline `mod name { ... }` declares no file.
fn item_at(tokens: &[Token], mut at: usize) -> Option<(Item, usize)> {
    loop {
        let Tok::Ident(word) = &tokens.get(at)?.tok else {
            return None;
        };
        at += 1;
        match word.as_str() {
            "fn" | "mod" => {
                let Tok::Ident(name) = &tokens.get(at)?.tok else {
                    return None;
                };
                let line = tokens[at - 1].line;
                return if word.as_str() == "fn" {
                    Some((Item::Function(name.clone(), line), at + 1))
                } else {
                    (tokens.get(at + 1)?.tok == Tok::Punct(';'))
                        .then(|| (Item::Module(name.clone(), line), at + 2))
                };
            }
            "pub" => {
                if tokens.get(at).is_some_and(|t| t.tok == Tok::Punct('(')) {
                    at += tokens[at..].iter().position(|t| t.tok == Tok::Punct(')'))? + 1;
                }
            }
            "async" | "unsafe" | "const" => {}
            _ => return None,
        }
    }
}

/// An attribute's path without its arguments: `test` for `test`, `tokio::test`
/// for `tokio::test(flavor = "x")`, `ignore` for `ignore = "x"`; only the last
/// segment is returned.
fn attribute_name(attribute: &[Token]) -> Option<&str> {
    attribute
        .iter()
        .take_while(|token| !matches!(token.tok, Tok::Punct('(' | '=')))
        .filter_map(|token| match &token.tok {
            Tok::Ident(name) => Some(name.as_str()),
            _ => None,
        })
        .last()
}

/// `(name, value)` of an attribute written `name = "value"`.
fn name_value(attribute: &[Token]) -> Option<(&str, &str)> {
    match attribute {
        [
            Token {
                tok: Tok::Ident(name),
                ..
            },
            Token {
                tok: Tok::Punct('='),
                ..
            },
            Token {
                tok: Tok::Str(value),
                ..
            },
        ] => Some((name.as_str(), value.as_str())),
        _ => None,
    }
}

/// The file a `#[path = "..."]` names.
fn path_attribute(attribute: &[Token]) -> Option<String> {
    match name_value(attribute) {
        Some(("path", path)) => Some(path.to_string()),
        _ => None,
    }
}

/// What an attribute says about ignoring the test, or `None` when it does not
/// mention `ignore`. Only `#[ignore = "reason"]` has a reason to read; the
/// other forms never match a blocked row.
fn ignore(attribute: &[Token]) -> Option<Ignore> {
    let mentions = attribute
        .iter()
        .any(|token| matches!(&token.tok, Tok::Ident(word) if word == "ignore"));
    if !mentions {
        return None;
    }
    Some(match name_value(attribute) {
        Some(("ignore", reason)) => Ignore::Reason(reason.to_string()),
        _ => Ignore::Other,
    })
}

/// An attribute's text when it is a `cfg` gate: `cfg(unix)`. `cfg(test)` is
/// always true in a test binary, so it gates nothing.
fn gate(attribute: &[Token]) -> Option<String> {
    if attribute_name(attribute) != Some("cfg") {
        return None;
    }
    let text = attribute_text(attribute);
    (text != "cfg(test)").then_some(text)
}

/// An attribute's tokens written out without spaces: `cfg(unix)`.
fn attribute_text(attribute: &[Token]) -> String {
    attribute
        .iter()
        .map(|token| match &token.tok {
            Tok::Ident(word) => word.clone(),
            Tok::Str(text) => format!("{text:?}"),
            Tok::Punct(c) => c.to_string(),
            Tok::Other => "_".to_string(),
        })
        .collect()
}

/// The index of the `]` that closes the `[` at `open`, or the token count
/// when it never closes.
fn closing_bracket(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0;
    for (at, token) in tokens.iter().enumerate().skip(open) {
        match token.tok {
            Tok::Punct('[') => depth += 1,
            Tok::Punct(']') => {
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

// ---------------------------------------------------------------------------
// Reading Rust text
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Tok {
    Ident(String),
    /// A string literal: what lies between the quotes, escapes as written.
    Str(String),
    Punct(char),
    /// A number, a character or a lifetime: nothing the check looks at.
    Other,
}

struct Token {
    tok: Tok,
    line: usize,
}

/// Rust text as tokens. Comments are dropped and each literal is one token,
/// so text that merely looks like code (`"#[test]"`) is never read as code.
/// This is a reader for the check, not a Rust lexer: it only has to keep
/// strings, comments and characters from hiding or inventing an attribute.
fn lex(text: &str) -> Vec<Token> {
    let mut lexer = Lexer {
        chars: text.chars().collect(),
        pos: 0,
        line: 1,
    };
    let mut found = Vec::new();
    while let Some(c) = lexer.peek(0) {
        let line = lexer.line;
        let tok = if c.is_whitespace() {
            lexer.bump();
            continue;
        } else if c == '/' && lexer.peek(1) == Some('/') {
            lexer.skip_line_comment();
            continue;
        } else if c == '/' && lexer.peek(1) == Some('*') {
            lexer.skip_block_comment();
            continue;
        } else if c == '"' {
            Tok::Str(lexer.string())
        } else if c == '\'' {
            lexer.character_or_lifetime();
            Tok::Other
        } else if c.is_ascii_digit() {
            lexer.word_chars();
            Tok::Other
        } else if c.is_alphabetic() || c == '_' {
            lexer.word()
        } else {
            lexer.bump();
            Tok::Punct(c)
        };
        found.push(Token { tok, line });
    }
    found
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

impl Lexer {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos + ahead).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek(0)?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn skip_line_comment(&mut self) {
        while self.peek(0).is_some_and(|c| c != '\n') {
            self.bump();
        }
    }

    /// `/* ... */`, which nests.
    fn skip_block_comment(&mut self) {
        self.bump();
        self.bump();
        let mut depth = 1;
        while depth > 0 {
            match (self.bump(), self.peek(0)) {
                (Some('/'), Some('*')) => {
                    self.bump();
                    depth += 1;
                }
                (Some('*'), Some('/')) => {
                    self.bump();
                    depth -= 1;
                }
                (None, _) => break,
                _ => {}
            }
        }
    }

    /// A `"..."` literal, from its opening quote.
    fn string(&mut self) -> String {
        self.bump();
        let mut text = String::new();
        while let Some(c) = self.bump() {
            match c {
                '"' => break,
                '\\' => {
                    text.push(c);
                    text.extend(self.bump());
                }
                _ => text.push(c),
            }
        }
        text
    }

    /// What a raw string holds, after its opening `"`: up to a `"` followed
    /// by `hashes` hashes.
    fn raw_string(&mut self, hashes: usize) -> String {
        let mut text = String::new();
        while let Some(c) = self.bump() {
            if c == '"' && (0..hashes).all(|n| self.peek(n) == Some('#')) {
                for _ in 0..hashes {
                    self.bump();
                }
                break;
            }
            text.push(c);
        }
        text
    }

    /// A `'` starts a character (`'x'`, `'\n'`, `'"'`) or a lifetime (`'a`).
    /// A lone `"` in a character must not open a string.
    fn character_or_lifetime(&mut self) {
        self.bump();
        match self.peek(0) {
            Some('\\') => {
                self.bump();
                self.bump();
                while self.bump().is_some_and(|c| c != '\'') {}
            }
            Some(_) if self.peek(1) == Some('\'') => {
                self.bump();
                self.bump();
            }
            _ => {
                self.word_chars();
            }
        }
    }

    /// The characters an identifier or a number continues with.
    fn word_chars(&mut self) -> String {
        let mut word = String::new();
        while let Some(c) = self.peek(0).filter(|c| c.is_alphanumeric() || *c == '_') {
            word.push(c);
            self.bump();
        }
        word
    }

    /// An identifier, or a raw string (`r#"..."#`) when an `r`, `br` or `cr`
    /// stands right in front of the hashes and the quote.
    fn word(&mut self) -> Tok {
        let word = self.word_chars();
        if matches!(word.as_str(), "r" | "br" | "cr") {
            let mut hashes = 0;
            while self.peek(hashes) == Some('#') {
                hashes += 1;
            }
            if self.peek(hashes) == Some('"') {
                for _ in 0..=hashes {
                    self.bump();
                }
                return Tok::Str(self.raw_string(hashes));
            }
        }
        Tok::Ident(word)
    }
}

// ---------------------------------------------------------------------------
// Reading the files
// ---------------------------------------------------------------------------

fn doc(path: &str, text: &str) -> Doc {
    Doc {
        path: path.to_string(),
        text: text.to_string(),
    }
}

/// Fixture source files, each as `(path, text)`.
fn tree(files: &[(&str, &str)]) -> Vec<Doc> {
    files.iter().map(|(path, text)| doc(path, text)).collect()
}

/// `NN-name.md`, but not `NN-name.break-it.md`.
fn is_case_list(name: &str) -> bool {
    let numbered = match name.as_bytes().get(..3) {
        Some([tens, ones, b'-']) => tens.is_ascii_digit() && ones.is_ascii_digit(),
        _ => false,
    };
    numbered && name.ends_with(".md") && !name.ends_with(".break-it.md")
}

fn is_rust_source(name: &str) -> bool {
    name.ends_with(".rs")
}

/// The files under `root/dir` that `keep` accepts by name (those below it
/// too when `deep`), read, in path order. A directory that cannot be read
/// fails the test: nothing may pass for lack of input.
fn read_files(root: &Path, dir: &str, deep: bool, keep: fn(&str) -> bool) -> Vec<Doc> {
    list_files(&root.join(dir), deep, keep)
        .iter()
        .map(|file| {
            let text = fs::read_to_string(file)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", file.display()));
            let path = file.strip_prefix(root).unwrap_or(file);
            Doc {
                path: path.to_string_lossy().replace('\\', "/"),
                text,
            }
        })
        .collect()
}

fn list_files(dir: &Path, deep: bool, keep: fn(&str) -> bool) -> Vec<PathBuf> {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|error| panic!("cannot list {}: {error}", dir.display()));
    let mut found = Vec::new();
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("cannot list {}: {error}", dir.display()))
            .path();
        if path.is_dir() {
            if deep {
                found.extend(list_files(&path, deep, keep));
            }
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(keep)
        {
            found.push(path);
        }
    }
    found.sort();
    found
}
