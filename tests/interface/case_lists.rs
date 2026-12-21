//! The case lists and the tests keep each other honest. Each E2E case in
//! `docs/testing/cases/NN-*.md` has exactly one test in `tests/e2e`, each
//! interface case exactly one in `tests/interface`, and the test's name starts
//! with the case's ID in lower-case snake form (`TURN-E-003` is
//! `turn_e_003_...`). The only other tests the two binaries may hold are
//! `harness_` self-tests.
//!
//! The check reads the sources as text and never compiles them, so a
//! `#[cfg(unix)]` test counts on every platform and a Unix-only case is not
//! reported missing on Windows. A test is a `fn` with a `#[test]` among the
//! attributes in front of it, in any order. Comments and string literals are
//! skipped, so text that only looks like a test is not one.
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
//! - an ID is listed twice, or a table row starts with something that is not
//!   an ID, `ID` or a separator;
//! - a file holds tests but no `mod name;` declares it, so cargo never builds
//!   them and a case would count a test that does not run.
//!
//! Only `NN-*.md` files that do not end in `.break-it.md` are case lists: a
//! break-it table names cases in its cells. Unit and live rows are checked for
//! duplicates and `待定` only; nothing maps them to tests.

use std::fs;
use std::path::{Path, PathBuf};

/// Where the case lists live, from the repository root.
const CASE_LISTS_DIR: &str = "docs/testing/cases";
const E2E_DIR: &str = "tests/e2e";
const INTERFACE_DIR: &str = "tests/interface";

/// What a test of either binary may start with besides a case ID.
const SELF_TEST_PREFIX: &str = "harness_";

/// A row's status when the owner has not decided the behaviour yet.
const UNDECIDED: &str = "待定";
/// What a blocked row's status starts with; the issue number follows.
const BLOCKED: &str = "阻塞 #";

#[test]
fn harness_case_lists_match_the_tests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lists = read_files(root, CASE_LISTS_DIR, false, is_case_list);
    let e2e = read_files(root, E2E_DIR, true, is_rust_source);
    let interface = read_files(root, INTERFACE_DIR, true, is_rust_source);

    let problems = find_problems(&lists, &e2e, &interface);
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
    let e2e = [
        doc("tests/e2e/main.rs", MATCHING_E2E_MAIN),
        doc("tests/e2e/demo.rs", MATCHING_E2E),
        doc(
            "tests/e2e/nested/mod.rs",
            "mod leaf;\n#[test]\nfn harness_in_a_mod_rs() {}\n",
        ),
        doc(
            "tests/e2e/nested/leaf.rs",
            "#[test]\nfn harness_nested() {}\n",
        ),
    ];
    let interface = [
        doc("tests/interface/main.rs", "mod demo;\n"),
        doc("tests/interface/demo.rs", MATCHING_INTERFACE),
    ];

    assert_eq!(
        find_problems(&lists, &e2e, &interface),
        Vec::<String>::new()
    );
}

#[test]
fn harness_case_list_check_reports_every_kind_of_drift_at_once() {
    let lists = [doc("docs/testing/cases/91-drift.md", DRIFTED_LIST)];
    let e2e = [
        doc("tests/e2e/main.rs", "mod drift;\n"),
        doc("tests/e2e/drift.rs", DRIFTED_E2E),
        doc(
            "tests/e2e/forgotten.rs",
            "#[test]\nfn harness_forgotten() {}\n",
        ),
    ];
    let interface = [
        doc("tests/interface/main.rs", "mod drift;\n"),
        doc("tests/interface/drift.rs", DRIFTED_INTERFACE),
    ];

    let problems = find_problems(&lists, &e2e, &interface);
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
fn harness_case_list_check_reads_code_not_comments_or_strings() {
    let mut problems = Vec::new();
    let tests = scan(&doc("tests/e2e/look_alikes.rs", LOOK_ALIKES), &mut problems);
    let names: Vec<_> = tests.iter().map(|test| test.name.as_str()).collect();

    assert_eq!(
        names,
        [
            "demo_e_005_after_a_lifetime",
            "demo_e_006_after_a_raw_string_ending_in_a_backslash",
            "demo_e_007_after_character_literals",
            "demo_e_008_after_an_escaped_quote",
        ]
    );
    assert_eq!(problems, Vec::<String>::new());
    // Lines are those of the `fn`, as an editor would jump to them.
    assert_eq!(
        tests
            .iter()
            .map(|test| test.at.as_str())
            .collect::<Vec<_>>(),
        [
            "tests/e2e/look_alikes.rs:9",
            "tests/e2e/look_alikes.rs:13",
            "tests/e2e/look_alikes.rs:17",
            "tests/e2e/look_alikes.rs:21",
        ]
    );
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
mod demo;
mod nested;
"##;

const MATCHING_E2E: &str = r##"#[test]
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
fn harness_self_test() {}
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

/// Text that looks like a test and is not, around tests that are.
const LOOK_ALIKES: &str = r##"// #[test]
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
}

/// A test function found in a source file.
struct TestFn {
    name: String,
    /// Where its `fn` is: `tests/e2e/turn.rs:31`.
    at: String,
    ignores: Vec<Ignore>,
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
/// Empty when they agree.
fn find_problems(lists: &[Doc], e2e: &[Doc], interface: &[Doc]) -> Vec<String> {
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

    for (layer, dir, sources) in [('E', E2E_DIR, e2e), ('I', INTERFACE_DIR, interface)] {
        let declared: Vec<String> = sources
            .iter()
            .flat_map(|source| declared_modules(&source.text))
            .collect();
        let mut tests = Vec::new();
        for source in sources {
            let found = scan(source, &mut problems);
            if !found.is_empty() && !is_declared(&source.path, dir, &declared) {
                problems.push(format!(
                    "{}: holds tests, but no `mod` declaration pulls the file into the \
                     binary, so they never run",
                    source.path
                ));
            }
            tests.extend(found);
        }
        check_binary(layer, dir, &cases, &tests, &mut problems);
    }
    problems
}

/// The names of the `mod name;` declarations in a source file.
fn declared_modules(text: &str) -> Vec<String> {
    lex(text)
        .windows(3)
        .filter_map(
            |window| match (&window[0].tok, &window[1].tok, &window[2].tok) {
                (Tok::Ident(keyword), Tok::Ident(name), Tok::Punct(';')) if keyword == "mod" => {
                    Some(name.clone())
                }
                _ => None,
            },
        )
        .collect()
}

/// Whether a `mod` declaration pulls the file into its binary: `turn.rs` is
/// module `turn`, and so is `turn/mod.rs`. The binary's own `main.rs` needs
/// none. The declaration is looked up by name in the whole binary, not in the
/// parent module, which is enough to catch a file nobody declared.
fn is_declared(path: &str, dir: &str, declared: &[String]) -> bool {
    let relative = path
        .strip_prefix(dir)
        .unwrap_or(path)
        .trim_start_matches('/');
    if relative == "main.rs" {
        return true;
    }
    let mut parts = relative.rsplit('/');
    let file = parts.next().unwrap_or(relative);
    let stem = file.strip_suffix(".rs").unwrap_or(file);
    let module = if stem == "mod" {
        parts.next().unwrap_or(stem)
    } else {
        stem
    };
    declared.iter().any(|name| name == module)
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

// ---------------------------------------------------------------------------
// Reading the case lists
// ---------------------------------------------------------------------------

/// The rows of one case list. A table row's first cell is a case ID, the
/// header's `ID`, or a separator; anything else is reported, so a row that is
/// not read cannot hide a case.
fn parse_case_list(list: &Doc, problems: &mut Vec<String>) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut in_fence = false;
    for (index, line) in list.text.lines().enumerate() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || !line.starts_with('|') {
            continue;
        }
        let at = format!("{}:{}", list.path, index + 1);
        let cells = split_row(line);
        let first = cells[0].as_str();
        if first == "ID" || is_separator(first) {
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
        });
    }
    cases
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

/// The test functions of one source file. A `#[test]` that is not followed by
/// `fn name` (a macro's `fn $name`) is reported: the check cannot see it, and
/// a test it cannot see would escape the naming rule.
fn scan(source: &Doc, problems: &mut Vec<String>) -> Vec<TestFn> {
    let tokens = lex(&source.text);
    let starts_attribute = |at: usize| {
        tokens.get(at).is_some_and(|t| t.tok == Tok::Punct('#'))
            && tokens.get(at + 1).is_some_and(|t| t.tok == Tok::Punct('['))
    };

    let mut tests = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        if !starts_attribute(at) {
            at += 1;
            continue;
        }
        // A run of attributes, in any order, then the item they belong to.
        let line = tokens[at].line;
        let mut attributes = Vec::new();
        while starts_attribute(at) {
            let close = closing_bracket(&tokens, at + 1);
            attributes.push(&tokens[at + 2..close]);
            at = close + 1;
        }
        if !attributes
            .iter()
            .any(|attribute| attribute_name(attribute) == Some("test"))
        {
            continue;
        }
        match function_at(&tokens, at) {
            Some((name, fn_line)) => tests.push(TestFn {
                name,
                at: format!("{}:{fn_line}", source.path),
                ignores: attributes
                    .iter()
                    .filter_map(|attribute| ignore(attribute))
                    .collect(),
            }),
            None => problems.push(format!(
                "{}:{line}: a test attribute is not followed by `fn name`; the check reads \
                 tests as text and cannot see this one",
                source.path
            )),
        }
    }
    tests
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
    Some(match attribute {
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
                tok: Tok::Str(reason),
                ..
            },
        ] if name == "ignore" => Ignore::Reason(reason.clone()),
        _ => Ignore::Other,
    })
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

/// The name and line of the function whose item starts at `at`, after any
/// qualifiers (`pub`, `pub(crate)`, `async`, `unsafe`, `const`). `None` when
/// what follows is not `fn name`.
fn function_at(tokens: &[Token], mut at: usize) -> Option<(String, usize)> {
    loop {
        let Tok::Ident(word) = &tokens.get(at)?.tok else {
            return None;
        };
        at += 1;
        match word.as_str() {
            "fn" => {
                return match &tokens.get(at)?.tok {
                    Tok::Ident(name) => Some((name.clone(), tokens[at - 1].line)),
                    _ => None,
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
