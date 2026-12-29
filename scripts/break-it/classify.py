"""Turn nextest logs into one break-it row per patch."""

import argparse
from collections import Counter
from pathlib import Path
import re


CASE_ROW = re.compile(r"^\s*\|\s*([A-Z][A-Z0-9]*-[EIUL]-[0-9]{3})\s*\|")
ANSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
FAILURE = re.compile(
    r"^\s*(?:FAIL|TIMEOUT|SIG[A-Z]+|ABORT|LEAK-FAIL)\s+\[[^]]*\]\s*"
    r"(?:\(\s*\d+\s*/\s*\d+\)\s*)?(?:(\S+)\s+)?(\S+)"
)
BUILD_ERROR = re.compile(r"^error(?:\[E\d+\]|: could not compile)")
CASE_PREFIX = re.compile(r"^([a-z][a-z0-9]*_[eiul]_[0-9]{3})(?:_|$)")
OUTCOMES = (
    "caught by E/I cases",
    "caught only by unit subjects",
    "uncaught",
    "build failed",
    "apply failed",
    "pending",
    "unexpected result",
)


def read_cases(paths):
    cases = {}
    for path in paths:
        for line in path.read_text(encoding="utf-8").splitlines():
            match = CASE_ROW.match(line)
            if match:
                case_id = match[1]
                cases[case_id.lower().replace("-", "_")] = case_id
    return cases


def read_fates(path, cases):
    fates = {}
    lines = {}
    units = {case for case in cases.values() if "-U-" in case}
    if path:
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            name, _, fate = line.partition("\t")
            if name in lines:
                raise SystemExit(f"{path}: duplicate test {name} on lines {lines[name]} and {number}")
            if fate.startswith("keep:") and fate[5:] not in units:
                raise SystemExit(f"{path}:{number}: {fate[5:]} is not a listed U row")
            if not name or not re.fullmatch(r"keep:\S+|delete|other:\S+", fate):
                raise SystemExit(f"{path}:{number}: invalid test fate")
            lines[name] = number
            fates[name] = fate
    return fates


def descriptions(path):
    result = {}
    if path.exists():
        for line in path.read_text(encoding="utf-8").splitlines():
            cells = re.split(r"(?<!\\)\|", line.strip().strip("|"))
            if len(cells) >= 3:
                key = cells[0].strip().strip("`")
                result[re.sub(r"\.patch$", "", key)] = cells[2].strip()
    return result


def failures(log):
    tests = set()
    rc_file = log.with_suffix(".rc")
    rc = rc_file.read_text().strip() if rc_file.exists() else None
    build_failed = rc == "101"
    with log.open(encoding="utf-8", errors="replace") as lines:
        for line in lines:
            line = ANSI.sub("", line)
            if rc is None and BUILD_ERROR.match(line):
                build_failed = True
            match = FAILURE.match(line)
            if match:
                tests.add(match.groups(default=""))
    issue = ""
    if rc == "100" and not tests:
        issue = "exit 100 without a parsed failure"
    elif rc not in (None, "0", "100", "101"):
        issue = f"unexpected exit {rc or 'empty'}"
    return tests, build_failed, issue


def read_suites(logs):
    tests = set()
    builds = []
    issues = []
    for log in sorted(logs):
        suite = log.stem.split(".", 1)[1]
        failed, build_error, issue = failures(log)
        tests.update(failed)
        if build_error:
            builds.append(suite)
        if issue:
            issues.append(f"{suite} {issue}")
    return tests, builds, issues


def classify(tests, cases, fates, builds, issues):
    caught, units, deleted = set(), set(), set()
    others, harnesses, unknown = set(), set(), set()
    for _, test in tests:
        name = test.split("::")[-1]
        prefix = CASE_PREFIX.match(name)
        case_id = cases.get(prefix[1]) if prefix else None
        fate = fates.get(test, fates.get(name, "unknown"))
        if case_id and "-U-" in case_id:
            units.add(case_id)
        elif case_id:
            caught.add(case_id)
        elif name.startswith("harness_"):
            harnesses.add(name)
        elif fate.startswith("keep:"):
            units.add(f"{fate[5:]}:{name}")
        elif fate == "delete":
            deleted.add(name)
        elif fate.startswith("other:"):
            others.add(f"{fate[6:]}:{name}")
        else:
            unknown.add(name)

    # Show failures from every suite, but count the patch exactly once.
    if builds:
        outcome = "build failed"
    elif issues:
        outcome = "unexpected result"
    elif any("-E-" in case or "-I-" in case for case in caught):
        outcome = "caught by E/I cases"
    elif units:
        outcome = "caught only by unit subjects"
    else:
        outcome = "uncaught"
    return outcome, (caught, units, deleted, others, harnesses, unknown)


def test_names(tests):
    return ", ".join(f"{binary} {name}".strip() for binary, name in sorted(tests))


def patch_result(out, patch, cases, fates, baseline):
    if not (out / f"{patch}.done").exists():
        return "pending", (), [], []
    if (out / f"{patch}.err").exists():
        return "apply failed", (), [], []
    logs = list(out.glob(f"{patch}.*.log"))
    if not logs:
        return "pending", (), [], []
    tests, builds, issues = read_suites(logs)
    notes = []
    if tests & baseline:
        notes.append("also failed in baseline: " + test_names(tests & baseline))
    if builds:
        notes.append("build failed in " + ", ".join(builds))
    outcome, groups = classify(tests - baseline, cases, fates, builds, issues)
    return outcome, groups, notes, issues


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("patch_dir", type=Path)
    parser.add_argument("--lists", type=Path, nargs="+", required=True)
    parser.add_argument("--fates", type=Path)
    args = parser.parse_args()
    cases = read_cases(args.lists)
    fates = read_fates(args.fates, cases)
    index = descriptions(args.patch_dir / "index.md")
    out = args.patch_dir / "results"
    out.mkdir(exist_ok=True)
    totals = Counter()
    baseline, builds, issues = read_suites(out.glob("baseline.*.log"))
    unexpected = [f"baseline.{issue}" for issue in issues]
    rows = [
        "| patch | what it breaks | cases that caught it | unit subjects | old tests to delete | "
        "other old tests | harness tests | unknown tests | outcome | note |",
        "|---|---|---|---|---|---|---|---|---|---|",
    ]
    if baseline or builds or issues:
        details = [test_names(baseline)] if baseline else []
        if builds:
            details.append("build failed in " + ", ".join(builds))
        rows[:0] = ["Baseline failures: " + "; ".join(details + issues), ""]
    for path in sorted(args.patch_dir.glob("*.patch")):
        patch = path.stem
        outcome, groups, notes, issues = patch_result(out, patch, cases, fates, baseline)
        unexpected.extend(f"{patch}.{issue}" for issue in issues)
        totals[outcome] += 1
        cells = [", ".join(sorted(group)) or "—" for group in groups] or ["—"] * 6
        row = [patch, index.get(patch, ""), *cells, outcome, "; ".join(notes + issues)]
        rows.append("| " + " | ".join(row) + " |")
    (out / "summary.md").write_text("\n".join(rows) + "\n", encoding="utf-8")
    print("; ".join(f"{name} {totals[name]}" for name in OUTCOMES))
    print(f"baseline failures {len(baseline)}; unexpected suites {len(unexpected)}")
    for issue in unexpected:
        print(issue)


if __name__ == "__main__":
    main()
