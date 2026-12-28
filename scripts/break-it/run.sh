#!/bin/bash
# Apply one breakage at a time in a dedicated scratch worktree.
set -eu

die() {
    echo "break-it: $*" >&2
    exit 1
}

[[ $# -ge 3 ]] || die "usage: run.sh <worktree> <patch-dir> <suites-file> [patch-id ...]"
unset CDPATH GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_PREFIX
patches=$(cd -P -- "$2" && pwd)
suites=$3
[[ $suites == /* ]] || suites=$PWD/$suites
source_root=$(cd -P -- "$(dirname "$0")/../.." && pwd)
cd -P -- "$1"
shift 3
[[ $(git rev-parse --show-toplevel) == "$PWD" ]] || die "expected a Git worktree root"
[[ $PWD != "$source_root" ]] || die "use a separate scratch worktree"
[[ ! -L target ]] || die "expected a worktree-local target directory"
export CARGO_TARGET_DIR="$PWD/target"

require_clean() {
    local changes
    changes=$(git status --porcelain --untracked-files=all --ignore-submodules=none)
    [[ -z $changes ]] || die "dirty worktree: $PWD"
}
require_clean

# A private index records additions (including renames and ignored files) while
# the worktree's own index stays clean for checkout. Lock only this worktree.
git_dir=$(git rev-parse --absolute-git-dir)
scratch=$git_dir/break-it.lock
mkdir "$scratch" || die "worktree already in use: $scratch"
restore_tree() {
    if [[ -f $scratch/index ]]; then
        GIT_INDEX_FILE="$scratch/index" git diff --cached --no-renames --diff-filter=A \
            --name-only -z > "$scratch/added"
        while IFS= read -r -d '' path; do
            rm -f -- "$path"
        done < "$scratch/added"
        git checkout -- .
        rm -f "$scratch/index"
    fi
}
cleanup() {
    restore_tree
    rm -rf -- "$scratch"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# Parse once before patching. Preserve quoted filter expressions without eval.
python3 -I - "$suites" > "$scratch/suites" <<'PY'
import re
import shlex
import sys

names = set()
with open(sys.argv[1], encoding="utf-8") as suites:
    for number, line in enumerate(suites, 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        name, tab, arguments = line.partition("\t")
        args = shlex.split(arguments)
        if not tab or not re.fullmatch(r"[a-zA-Z0-9_-]+", name) or name in names or "" in args:
            sys.exit(f"invalid or duplicate suite on line {number}")
        names.add(name)
        for field in [name, *args, ""]:
            print(field, end="\0")
if not names:
    sys.exit("empty suites file")
PY

out=$patches/results
mkdir -p "$out"
run_suites() {
    local id=$1 suite arg rc
    local -a nextest_args
    while IFS= read -r -d '' suite; do
        nextest_args=(env -u NODE_OPTIONS cargo nextest run --locked --profile ci --retries 0 --no-fail-fast)
        while IFS= read -r -d '' arg && [[ -n $arg ]]; do
            nextest_args+=("$arg")
        done
        rc=0
        "${nextest_args[@]}" </dev/null > "$out/$id.$suite.log" 2>&1 || rc=$?
        echo "$rc" > "$out/$id.$suite.rc"
    done < "$scratch/suites"
}

if [[ $# -eq 0 ]]; then
    for patch in "$patches"/*.patch; do
        [[ -f $patch ]] || continue
        id=${patch##*/}
        id=${id%.patch}
        [[ -f $out/$id.done ]] || set -- "$@" "$id"
    done
fi

for id in "$@"; do
    [[ $id =~ ^[a-zA-Z0-9_-]+$ ]] || die "invalid patch id: $id"
    require_clean
    # Explicit ids rerun even if the suites or the previous outcome changed.
    rm -f -- "$out/$id.done" "$out/$id.err" "$out/$id.secs" "$out/$id."*.{log,rc}
    start=$(date +%s)
    if [[ $id == baseline ]]; then
        run_suites "$id"
    else
        cp "$git_dir/index" "$scratch/index"
        if GIT_INDEX_FILE="$scratch/index" git apply --index "$patches/$id.patch" 2> "$scratch/apply"; then
            run_suites "$id"
        else
            cat "$scratch/apply" > "$out/$id.err"
            echo "$id: apply failed" >&2
        fi
        restore_tree
    fi
    require_clean
    elapsed=$(( $(date +%s) - start ))
    echo "$elapsed" > "$out/$id.secs"
    touch "$out/$id.done"
    echo "$id done in ${elapsed}s"
done
