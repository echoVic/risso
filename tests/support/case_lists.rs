#![allow(dead_code)]
//! Keeps the case lists and a binary's tests in step: the check behind
//! `harness_e2e_cases_match_the_tests` and
//! `harness_interface_cases_match_the_tests`.
//!
//! The lists are the tables in `docs/testing/cases/NN-*.md` (the
//! `*.break-it.md` files only name cases in their cells). Each E case has
//! exactly one test in the `e2e` binary and each I case exactly one in the
//! `interface` binary. A test belongs to the case whose ID its name starts
//! with, in lower-case snake form (`TURN-E-003` is `turn_e_003_...`); every
//! other test is a `harness_` self-test. It reports every problem at once, one
//! line each, when:
//! - a case has no test or several, or a test starts with neither the ID of a
//!   case of its layer nor `harness_`;
//! - a row's 入口 cell says `仅 Unix` or `仅 Windows` (the notes the check
//!   knows) and its test is missing or present against that, or says any
//!   other `仅` note;
//! - a row is `阻塞 #N` and its test is not `#[ignore = "blocked: #N"]`, or a
//!   test is ignored without such a row;
//! - a row is `待定` or has a status other than empty or `阻塞 #N`, an ID is
//!   listed twice, a table row starts with something that is not an ID, or a
//!   code fence is never closed.
//!
//! Where the tests come from: the binary lists itself (`--list --format
//! terse`, and again with `--ignored`), as nextest does. That is the list of
//! what cargo built for this platform, so `mod` declarations, `#[path]`,
//! inline modules, macros and every `#[cfg]` are the compiler's answer. Both
//! binaries include this file and run it for their own layer; the rules about
//! the lists run in both.
//!
//! What it does not see:
//! - why a test is ignored. The listing only says that it is, so the reason
//!   is read as text: the `#[ignore...]` lines directly above `fn name(`.
//! - a platform other than the one running. Linux and Windows run the suite
//!   in CI, macOS only where a macOS job or a local Mac run does. A test that
//!   loses its `#[cfg(unix)]` is still there on Unix, so only a Windows run
//!   notices.
//! - a skip made while the test runs (`if cfg!(windows) { return; }`). That
//!   is a review item.
//! - a file that no `mod` reaches. It is not built, so a case whose test is
//!   in it has no test, but a file holding only `harness_` tests goes
//!   unnoticed.
//! - a case row that does not start with `|`.

use std::fs;
use std::path::Path;
use std::process::Command;

/// Where the case lists live, from the repository root.
const CASE_LISTS_DIR: &str = "docs/testing/cases";

/// What a test of either binary may start with besides a case ID.
const SELF_TEST_PREFIX: &str = "harness_";

/// A row's status when the owner has not decided the behaviour yet.
const UNDECIDED: &str = "待定";

/// What a blocked row's status starts with; the issue number follows.
const BLOCKED: &str = "阻塞 #";

/// The notes a row's 入口 cell may carry after `仅`, each with whether it
/// holds on the platform this suite is built for.
const HOST: [(&str, bool); 2] = [("Unix", cfg!(unix)), ("Windows", cfg!(windows))];

/// Checks the case lists against the tests of the running binary: the E cases
/// for `'E'` (the `e2e` binary), the I cases for `'I'` (`interface`).
pub(crate) fn check(layer: char) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lists = read_files(root, CASE_LISTS_DIR, false, is_case_list);
    let sources = read_files(root, folder(layer), true, |name| name.ends_with(".rs"));
    let listing = Listing::of_this_binary();

    let problems = find_problems(layer, &HOST, &lists, &listing, &sources);
    assert!(
        problems.is_empty(),
        "the case lists and the {} tests disagree, {} problem{}:\n{}",
        folder(layer),
        problems.len(),
        if problems.len() == 1 { "" } else { "s" },
        problems
            .iter()
            .map(|problem| format!("  {problem}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The folder of the binary that holds the cases of a layer.
fn folder(layer: char) -> &'static str {
    match layer {
        'E' => "tests/e2e",
        'I' => "tests/interface",
        other => panic!("no binary holds {other} cases; the layers are E and I"),
    }
}

/// The tests of a binary, by full name (`module::name`), and which of them are
/// ignored.
struct Listing {
    all: Vec<String>,
    ignored: Vec<String>,
}

impl Listing {
    /// Asks the running test binary for its own list.
    fn of_this_binary() -> Listing {
        let exe = std::env::current_exe().expect("cannot find the running test binary");
        let list = |extra: &[&str]| {
            let output = Command::new(&exe)
                .args(["--list", "--format", "terse"])
                .args(extra)
                .output()
                .unwrap_or_else(|error| {
                    panic!("cannot run {} to list its tests: {error}", exe.display())
                });
            assert!(
                output.status.success(),
                "{} --list failed: {}",
                exe.display(),
                String::from_utf8_lossy(&output.stderr)
            );
            parse_listing(&String::from_utf8_lossy(&output.stdout))
        };
        Listing {
            all: list(&[]),
            ignored: list(&["--ignored"]),
        }
    }
}

/// The names in a libtest listing: one `module::name: test` line per test.
fn parse_listing(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
        .map(str::to_string)
        .collect()
}

/// A listed test's own name, without its module path.
fn last(full: &str) -> &str {
    full.rsplit("::").next().unwrap_or(full)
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
    /// The words after `仅` in its 入口 cell: `Unix` for `exec（仅 Unix）`.
    notes: Vec<String>,
}

/// A file read for the check: its path from the repository root, with `/`.
struct Doc {
    path: String,
    text: String,
}

/// Every difference between the case lists and the tests of one binary, one
/// line each. Empty when they agree. `host` says which platform notes hold.
fn find_problems(
    layer: char,
    host: &[(&str, bool)],
    lists: &[Doc],
    listing: &Listing,
    sources: &[Doc],
) -> Vec<String> {
    let dir = folder(layer);
    let mut problems = Vec::new();
    if lists.is_empty() {
        problems.push(format!("{CASE_LISTS_DIR}: no case list (NN-*.md) found"));
    }

    // A repeated ID keeps its first row: the repeat is reported and dropped.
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

    let known = host
        .iter()
        .map(|(note, _)| format!("仅 {note}"))
        .collect::<Vec<_>>()
        .join(" and ");
    for case in cases.iter().filter(|case| case.layer == layer) {
        // The test is there on a platform where every note of the row holds.
        let mut here = true;
        for note in &case.notes {
            match host.iter().find(|(word, _)| word == note) {
                Some((_, holds)) => here &= holds,
                None => problems.push(format!(
                    "{}: {} has the platform note \"仅 {note}\", which the check does not \
                     know; it knows {known}",
                    case.at, case.id
                )),
            }
        }

        let own: Vec<&str> = listing
            .all
            .iter()
            .map(String::as_str)
            .filter(|full| last(full).starts_with(&case.test_prefix))
            .collect();
        let located = || {
            let names: Vec<String> = own.iter().map(|full| located(sources, full)).collect();
            names.join(", ")
        };
        match (here, own.as_slice()) {
            // One test where the case runs, none where its note excludes it.
            (true, [_]) | (false, []) => {}
            (true, []) => problems.push(format!(
                "{}: {} has no test in {dir} on this platform (its name starts with {})",
                case.at, case.id, case.test_prefix
            )),
            (true, _) => problems.push(format!(
                "{}: {} has {} tests in {dir}, not one: {}",
                case.at,
                case.id,
                own.len(),
                located()
            )),
            (false, _) => problems.push(format!(
                "{}: {} says {}, so it has no test on this platform, but {} is listed",
                case.at,
                case.id,
                case.notes
                    .iter()
                    .map(|note| format!("仅 {note}"))
                    .collect::<Vec<_>>()
                    .join(" and "),
                located()
            )),
        }

        // A blocked case's test is ignored with exactly its issue as the reason.
        if let (true, [test], Some(issue)) = (here, own.as_slice(), &case.blocked_by) {
            let wanted = format!("#[ignore = \"blocked: #{issue}\"]");
            let row = format!(
                "{}: {} is 阻塞 #{issue}, but {}",
                case.at,
                case.id,
                located()
            );
            if !listing.ignored.iter().any(|ignored| ignored == test) {
                problems.push(format!("{row} is not ignored; it needs {wanted}"));
            } else {
                match find_fn(sources, last(test)) {
                    Ok(found) if found.ignores == [wanted.clone()] => {}
                    Ok(found) if found.ignores.is_empty() => problems.push(format!(
                        "{row} has no #[ignore] above it instead of exactly {wanted}"
                    )),
                    Ok(found) => problems.push(format!(
                        "{row} has {} instead of exactly {wanted}",
                        found.ignores.join(" and ")
                    )),
                    Err(count) => problems.push(format!(
                        "{row} is ignored, but `fn {}(` is written {count} times in {dir}, \
                         so its #[ignore] cannot be read",
                        last(test)
                    )),
                }
            }
        }
    }

    for full in &listing.all {
        let name = last(full);
        let ignored = listing.ignored.contains(full);
        if name.starts_with(SELF_TEST_PREFIX) {
            if ignored {
                problems.push(format!(
                    "{} is ignored; only the test of a 阻塞 #N row may be ignored",
                    located(sources, full)
                ));
            }
            continue;
        }
        // The prefixes are all `<block>_<layer>_<nnn>_`, so no test name
        // starts with the prefix of two cases.
        match cases
            .iter()
            .find(|case| name.starts_with(&case.test_prefix))
        {
            Some(case) if case.layer == layer => {
                if ignored && case.blocked_by.is_none() {
                    problems.push(format!(
                        "{} is ignored, but {} ({}) is not 阻塞 #N; an ignored test needs a \
                         blocked row",
                        located(sources, full),
                        case.id,
                        case.at
                    ));
                }
            }
            Some(case) => problems.push(format!(
                "{} starts with the ID of {} (layer {}); {dir} holds {layer} cases and \
                 {SELF_TEST_PREFIX} tests only",
                located(sources, full),
                case.id,
                case.layer
            )),
            None => problems.push(format!(
                "{} starts with no listed {layer} case ID; {dir} holds {layer} cases and \
                 {SELF_TEST_PREFIX} tests only",
                located(sources, full)
            )),
        }
    }
    problems
}

/// A test for a message: its full name, and where it is written when the
/// sources say.
fn located(sources: &[Doc], full: &str) -> String {
    match find_fn(sources, last(full)) {
        Ok(found) => format!("{full} ({})", found.at),
        Err(_) => full.to_string(),
    }
}

/// Where a function is written, and the `#[ignore...]` lines directly above it.
struct Found {
    /// `tests/e2e/turn.rs:31`.
    at: String,
    ignores: Vec<String>,
}

/// Finds `fn name(` in the sources. Only text is read: the attributes are the
/// lines of `#[...]` and comments directly above it. `Err` is the number of
/// definitions found when that is not exactly one.
fn find_fn(sources: &[Doc], name: &str) -> Result<Found, usize> {
    let header = format!("fn {name}(");
    let mut found = Vec::new();
    for source in sources {
        let lines: Vec<&str> = source.text.lines().map(str::trim).collect();
        for (index, line) in lines.iter().enumerate() {
            if line.starts_with("//") || !line.contains(&header) {
                continue;
            }
            let mut ignores: Vec<String> = lines[..index]
                .iter()
                .rev()
                .take_while(|above| above.starts_with("#[") || above.starts_with("//"))
                .filter(|above| above.starts_with("#[ignore"))
                .map(|above| above.to_string())
                .collect();
            ignores.reverse();
            found.push(Found {
                at: format!("{}:{}", source.path, index + 1),
                ignores,
            });
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        count => Err(count),
    }
}

/// The rows of one case list. A table row's first cell is a case ID, the
/// header's `ID`, or a separator; anything else is reported, so a row that is
/// not read cannot hide a case. Rows inside a code fence are examples, and a
/// fence that never closes would hide every row after it, so it is reported.
fn parse_case_list(list: &Doc, problems: &mut Vec<String>) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut fence = None;
    let mut entry_column = None;
    for (index, line) in list.text.lines().enumerate() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fence = fence.xor(Some(index + 1));
            continue;
        }
        if fence.is_some() || !line.starts_with('|') {
            continue;
        }
        let at = format!("{}:{}", list.path, index + 1);
        let cells = split_row(line);
        let first = cells[0];
        if first == "ID" {
            entry_column = cells.iter().position(|cell| *cell == "入口");
            continue;
        }
        if first.contains('-') && first.chars().all(|c| c == '-' || c == ':') {
            continue; // the separator under a header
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
        let status = cells.last().copied().filter(|_| cells.len() > 1);
        let mut blocked_by = None;
        match (layer, status) {
            (_, None) => problems.push(format!("{at}: {id} has no cell after its ID")),
            (_, Some(UNDECIDED)) => problems.push(format!(
                "{at}: {id} is {UNDECIDED} (undecided); decide it before the case counts"
            )),
            ('E' | 'I', Some("")) => {}
            ('E' | 'I', Some(status)) => match blocked_issue(status) {
                Some(issue) => blocked_by = Some(issue.to_string()),
                None => problems.push(format!(
                    "{at}: {id} has the status \"{status:.40}\"; the last cell must be empty \
                     or {BLOCKED}N"
                )),
            },
            _ => {}
        }

        let entry = entry_column
            .and_then(|column| cells.get(column))
            .copied()
            .unwrap_or("");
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
            notes: entry
                .split('仅')
                .skip(1)
                .map(|rest| {
                    let word = rest.trim_start().chars();
                    word.take_while(char::is_ascii_alphanumeric).collect()
                })
                .collect(),
        });
    }
    if let Some(opened) = fence {
        problems.push(format!(
            "{}:{opened}: the code fence opened here is never closed, so the rows after it \
             are not read",
            list.path
        ));
    }
    cases
}

/// The cells of a table row, trimmed: `| a | b |` gives `a` and `b`.
fn split_row(row: &str) -> Vec<&str> {
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row.strip_suffix('|').unwrap_or(row);
    row.split('|').map(str::trim).collect()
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

/// `NN-name.md`, but not `NN-name.break-it.md`.
fn is_case_list(name: &str) -> bool {
    let numbered = match name.as_bytes().get(..3) {
        Some([tens, ones, b'-']) => tens.is_ascii_digit() && ones.is_ascii_digit(),
        _ => false,
    };
    numbered && name.ends_with(".md") && !name.ends_with(".break-it.md")
}

/// The files under `root/dir` that `keep` accepts by name (those below it too
/// when `deep`), read, in path order. A folder that cannot be read fails the
/// test: nothing may pass for lack of input.
fn read_files(root: &Path, dir: &str, deep: bool, keep: fn(&str) -> bool) -> Vec<Doc> {
    let mut docs = Vec::new();
    let mut pending = vec![root.join(dir)];
    while let Some(folder) = pending.pop() {
        let entries = fs::read_dir(&folder)
            .unwrap_or_else(|error| panic!("cannot list {}: {error}", folder.display()));
        for entry in entries {
            let path = entry
                .unwrap_or_else(|error| panic!("cannot list {}: {error}", folder.display()))
                .path();
            if path.is_dir() {
                if deep {
                    pending.push(path);
                }
            } else if path.file_name().and_then(|n| n.to_str()).is_some_and(keep) {
                let text = fs::read_to_string(&path)
                    .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
                let relative = path.strip_prefix(root).unwrap_or(&path);
                docs.push(Doc {
                    path: relative.to_string_lossy().replace('\\', "/"),
                    text,
                });
            }
        }
    }
    docs.sort_by(|a, b| a.path.cmp(&b.path));
    docs
}

fn doc(path: &str, text: &str) -> Doc {
    Doc {
        path: path.to_string(),
        text: text.to_string(),
    }
}

const LIST: &str = "docs/testing/cases/90-demo.md";
const UNIX: [(&str, bool); 2] = [("Unix", true), ("Windows", false)];
const WINDOWS: [(&str, bool); 2] = [("Unix", false), ("Windows", true)];

/// Runs the check over one case list, the test names a binary lists (and
/// those of them that are ignored), both as words, and one source file.
fn run(
    layer: char,
    host: &[(&str, bool)],
    list: &str,
    (all, ignored): (&str, &str),
    source: &str,
) -> Vec<String> {
    let words = |text: &str| text.split_whitespace().map(str::to_string).collect();
    let listing = Listing {
        all: words(all),
        ignored: words(ignored),
    };
    let sources = [doc("tests/e2e/turn.rs", source)];
    find_problems(layer, host, &[doc(LIST, list)], &listing, &sources)
}

#[test]
fn harness_case_list_check_accepts_lists_and_tests_that_agree() {
    let list = "\
| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| DEMO-E-001 | plain | e | exec | 约定 | |
| DEMO-E-002 | unix only | e | exec（仅 Unix） | 约定 | |
| DEMO-E-003 | windows only | e | TUI（仅 Windows） | 约定 | |
| DEMO-E-004 | blocked | e | exec | #7 | 阻塞 #7 |
| DEMO-I-001 | contract | e | exec | 约定 | |

```
| NOT-A-ROW | rows inside a fence are not read |
```

| ID | 主题 | 覆盖什么 | 在哪 | 为什么留在单测 |
|---|---|---|---|---|
| DEMO-U-001 | logic | c | `a.rs` | 纯逻辑 |
";
    let source = "#[test]\n// a comment between attributes\n#[ignore = \"blocked: #7\"]\nasync fn demo_e_004_x() {}\n";
    let any =
        "harness_e2e_cases_match_the_tests a::harness_self_test a::demo_e_001_x b::demo_e_004_x";
    let none = Vec::<String>::new();

    // Each platform has the tests its notes allow, a blocked test is ignored
    // with its reason, and the other layer's cases are not asked for.
    let on_unix = (format!("{any} a::demo_e_002_x"), "b::demo_e_004_x");
    let on_windows = (format!("{any} a::demo_e_003_x"), "b::demo_e_004_x");
    assert_eq!(run('E', &UNIX, list, (&on_unix.0, on_unix.1), source), none);
    assert_eq!(
        run('E', &WINDOWS, list, (&on_windows.0, on_windows.1), source),
        none
    );
    assert_eq!(
        run(
            'I',
            &UNIX,
            list,
            ("demo_i_001_x harness_interface_cases_match_the_tests", ""),
            ""
        ),
        none
    );
}

#[test]
fn harness_case_list_check_reports_what_is_wrong_in_the_lists() {
    let list = "\
| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| DEMO-X-001 | not an ID | e | exec | 约定 | |
| DEMO-E-001 | undecided | e | exec | 约定 | 待定 |
| DEMO-E-002 | a status word | e | exec | 约定 | 阻塞 |
| DEMO-E-003 | listed | e | exec | 约定 | |
| DEMO-E-003 | listed again | e | exec | 约定 | |
| DEMO-E-004 | a note it does not know | e | exec（仅 macOS） | 约定 | |
| DEMO-U-001 | undecided unit subject | c | `a.rs` | 待定 |
```
| DEMO-E-005 | hidden by a fence that is never closed | e | exec | 约定 | |
";
    let names = "a::demo_e_001_x a::demo_e_002_x a::demo_e_003_x a::demo_e_004_x";

    assert_eq!(
        run('E', &UNIX, list, (names, ""), ""),
        [
            format!(
                "{LIST}:3: the first cell \"DEMO-X-001\" is not a case ID (<PREFIX>-<E|I|U|L>-<NNN>), \"ID\" or a table separator"
            ),
            format!("{LIST}:4: DEMO-E-001 is 待定 (undecided); decide it before the case counts"),
            format!(
                "{LIST}:5: DEMO-E-002 has the status \"阻塞\"; the last cell must be empty or 阻塞 #N"
            ),
            format!("{LIST}:9: DEMO-U-001 is 待定 (undecided); decide it before the case counts"),
            format!(
                "{LIST}:10: the code fence opened here is never closed, so the rows after it are not read"
            ),
            format!("{LIST}:7: DEMO-E-003 is listed twice (first at {LIST}:6)"),
            format!(
                "{LIST}:8: DEMO-E-004 has the platform note \"仅 macOS\", which the check does not know; it knows 仅 Unix and 仅 Windows"
            ),
        ]
    );
}

#[test]
fn harness_case_list_check_matches_each_case_with_its_tests() {
    let list = "\
| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| DEMO-E-001 | no test | e | exec | 约定 | |
| DEMO-E-002 | two tests | e | exec | 约定 | |
| DEMO-E-003 | blocked, not ignored | e | exec | #7 | 阻塞 #7 |
| DEMO-E-004 | blocked, another reason | e | exec | #8 | 阻塞 #8 |
| DEMO-E-005 | blocked, ignored another way | e | exec | #9 | 阻塞 #9 |
| DEMO-E-006 | ignored, not blocked | e | exec | 约定 | |
| DEMO-E-007 | fine | e | exec | 约定 | |
| DEMO-I-001 | the other binary's | e | exec | 约定 | |
";
    let source = "\
#[test]
#[ignore = \"blocked: #10\"]
fn demo_e_004_x() {}

#[test]
#[cfg_attr(unix, ignore)]
fn demo_e_005_x() {}

#[test]
#[ignore]
fn harness_skipped() {}
";
    let all = "a::demo_e_002_one a::demo_e_002_two a::demo_e_003_x a::demo_e_004_x a::demo_e_005_x \
               a::demo_e_006_x a::demo_e_007_x a::demo_e_099_unlisted a::demo_i_001_x harness_skipped";
    let ignored = "a::demo_e_004_x a::demo_e_005_x a::demo_e_006_x harness_skipped";

    assert_eq!(
        run('E', &UNIX, list, (all, ignored), source),
        [
            format!("{LIST}:3: DEMO-E-001 has no test in tests/e2e on this platform (its name starts with demo_e_001_)"),
            format!("{LIST}:4: DEMO-E-002 has 2 tests in tests/e2e, not one: a::demo_e_002_one, a::demo_e_002_two"),
            format!("{LIST}:5: DEMO-E-003 is 阻塞 #7, but a::demo_e_003_x is not ignored; it needs #[ignore = \"blocked: #7\"]"),
            format!("{LIST}:6: DEMO-E-004 is 阻塞 #8, but a::demo_e_004_x (tests/e2e/turn.rs:3) has #[ignore = \"blocked: #10\"] instead of exactly #[ignore = \"blocked: #8\"]"),
            format!("{LIST}:7: DEMO-E-005 is 阻塞 #9, but a::demo_e_005_x (tests/e2e/turn.rs:7) has no #[ignore] above it instead of exactly #[ignore = \"blocked: #9\"]"),
            format!("a::demo_e_006_x is ignored, but DEMO-E-006 ({LIST}:8) is not 阻塞 #N; an ignored test needs a blocked row"),
            "a::demo_e_099_unlisted starts with no listed E case ID; tests/e2e holds E cases and harness_ tests only".to_string(),
            "a::demo_i_001_x starts with the ID of DEMO-I-001 (layer I); tests/e2e holds E cases and harness_ tests only".to_string(),
            "harness_skipped (tests/e2e/turn.rs:11) is ignored; only the test of a 阻塞 #N row may be ignored".to_string(),
        ]
    );
}

#[test]
fn harness_case_list_check_follows_the_platform_notes() {
    let list = "\
| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| DEMO-E-001 | unix only | e | exec（仅 Unix） | 约定 | |
";
    let (here, absent) = (("a::demo_e_001_x", ""), ("", ""));

    // The test is there where the note holds, and only there.
    assert_eq!(run('E', &UNIX, list, here, ""), Vec::<String>::new());
    assert_eq!(run('E', &WINDOWS, list, absent, ""), Vec::<String>::new());
    assert_eq!(
        run('E', &UNIX, list, absent, ""),
        [format!(
            "{LIST}:3: DEMO-E-001 has no test in tests/e2e on this platform (its name starts with demo_e_001_)"
        )]
    );
    assert_eq!(
        run('E', &WINDOWS, list, here, ""),
        [format!(
            "{LIST}:3: DEMO-E-001 says 仅 Unix, so it has no test on this platform, but a::demo_e_001_x is listed"
        )]
    );
}

#[test]
fn harness_case_list_check_reads_a_libtest_listing() {
    let output =
        "tests::a::demo_e_001_x: test\nroot_level: test\nsome bench: benchmark\n\n2 tests\n";

    assert_eq!(
        parse_listing(output),
        ["tests::a::demo_e_001_x", "root_level"]
    );
    assert_eq!(last("tests::a::demo_e_001_x"), "demo_e_001_x");
    assert_eq!(last("root_level"), "root_level");
}
