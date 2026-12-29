#!/bin/bash
# Apply one breakage at a time in a dedicated scratch worktree.
set -eu

die() {
    echo "break-it: $*" >&2
    exit 1
}

unset CDPATH GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_PREFIX
restore_only=false
if [[ ${1-} == --restore ]]; then
    [[ $# -eq 2 ]] || die "usage: run.sh --restore <worktree>"
    restore_only=true
    worktree=$2
else
    [[ $# -ge 3 ]] || die "usage: run.sh <worktree> <patch-dir> <suites-file> [patch-id ...]"
    worktree=$1
    patches=$(cd -P -- "$2" && pwd)
    suites=$3
    [[ $suites == /* ]] || suites=$PWD/$suites
    shift 3
fi
source_root=$(cd -P -- "$(dirname "$0")/../.." && pwd)
cd -P -- "$worktree"
[[ $(git rev-parse --show-toplevel) == "$PWD" ]] || die "expected a Git worktree root"
[[ $PWD != "$source_root" ]] || die "use a separate scratch worktree"
[[ -z $(git symbolic-ref -q HEAD) ]] || die "use a detached worktree (git worktree add --detach)"
[[ ! -L target ]] || die "expected a worktree-local target directory"
export CARGO_TARGET_DIR="$PWD/target"

require_clean() {
    local changes
    changes=$(git status --porcelain --untracked-files=all --ignore-submodules=none)
    [[ -z $changes ]] || die "dirty worktree: $PWD"
}

# A private index records additions (including renames and ignored files) while
# the worktree's own index stays clean for checkout. Lock only this worktree.
git_dir=$(git rev-parse --absolute-git-dir)
scratch=$git_dir/break-it.lock
# Remember missing parents before applying. Existing empty directories belong
# to the caller. numstat -z preserves tabs and newlines in the file names.
record_directories() {
    local entry path
    while IFS= read -r -d '' entry; do
        path=${entry#*$'\t'*$'\t'}
        while [[ $path == */* ]]; do
            path=${path%/*}
            [[ ! -d $path ]] || break
            printf '%s\0' "$path"
        done
    done
}

restore_tree() {
    if [[ -f $scratch/index ]]; then
        GIT_INDEX_FILE="$scratch/index" git diff --cached --no-renames --diff-filter=A \
            --name-only -z > "$scratch/added"
        while IFS= read -r -d '' path; do
            rm -f -- "$path"
        done < "$scratch/added"
        if [[ -f $scratch/directories ]]; then
            while IFS= read -r -d '' path; do
                rmdir -- "$path" 2>/dev/null || true
            done < "$scratch/directories"
        fi
        git checkout -- .
        rm -f "$scratch/index"
    fi
}
cleanup() {
    restore_tree
    rm -rf -- "$scratch"
}
if $restore_only; then
    [[ -d $scratch && ! -L $scratch ]] || die "no break-it lock in this worktree"
    if [[ -f $scratch/pid ]] && kill -0 "$(cat "$scratch/pid")" 2>/dev/null; then
        die "break-it runner still active in this worktree"
    fi
    cleanup
    require_clean
    exit 0
fi

wait_for_group() {
    local pid=$1 deadline=$((SECONDS + $2))
    while kill -0 -- "-$pid" 2>/dev/null; do
        (( SECONDS < deadline )) || return 1
        sleep 0.05
    done
}

suite_pid=
terminate() {
    trap '' INT TERM HUP
    local signal=$1 status=$2 pid=$suite_pid
    # A trap can run between starting our only background job and saving $!.
    if [[ $pid == starting ]]; then
        pid=$(jobs -p)
    fi
    if [[ -n $pid ]]; then
        # Nextest stops tests in their own process groups. Give it longer
        # than its default 10-second grace period to finish that work.
        kill -s "$signal" -- "-$pid" 2>/dev/null || true
        if ! wait_for_group "$pid" 15; then
            kill -KILL -- "-$pid" 2>/dev/null || true
            if ! wait_for_group "$pid" 2; then
                trap - EXIT
                echo "break-it: suite group $pid still active after SIGKILL, keeping lock for --restore" >&2
                exit "$status"
            fi
        fi
        wait "$pid" 2>/dev/null || true
    fi
    exit "$status"
}

require_clean
mkdir "$scratch" || die "worktree already in use: $scratch"
echo "$$" > "$scratch/pid"
trap cleanup EXIT
trap 'terminate INT 130' INT
trap 'terminate TERM 143' TERM
trap 'terminate HUP 129' HUP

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
        try:
            args = shlex.split(arguments)
        except ValueError as error:
            sys.exit(f"invalid suite on line {number}: {error}")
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
        # Job control gives the suite its own process group and keeps SIGINT
        # enabled. Bash runs traps promptly while waiting on a background job.
        suite_pid=starting
        set -m
        "${nextest_args[@]}" </dev/null > "$out/$id.$suite.log" 2>&1 &
        suite_pid=$!
        set +m
        wait "$suite_pid" || rc=$?
        suite_pid=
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
        if git apply --numstat -z "$patches/$id.patch" > "$scratch/paths" 2> "$scratch/apply" &&
           record_directories < "$scratch/paths" > "$scratch/directories" &&
           GIT_INDEX_FILE="$scratch/index" git apply --index "$patches/$id.patch" 2> "$scratch/apply"; then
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
