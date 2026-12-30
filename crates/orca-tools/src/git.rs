use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use orca_core::tool_types::{ToolRequest, ToolResult};

const GIT_STATUS_TIMEOUT: Duration = Duration::from_secs(120);
const MIN_GIT_STATUS_RETAINED_BYTES: usize = 8 * 1024;

pub fn cancelled_status(request: &ToolRequest) -> ToolResult {
    ToolResult::cancelled(request, "git_status was cancelled", None)
}

pub fn status(request: &ToolRequest, cwd: &Path, max_bytes: usize) -> ToolResult {
    status_or_cancel(request, cwd, max_bytes, || false)
}

/// Like [`status`], but skips or stops git when `should_cancel` says so. git
/// runs on the host here: the runtime runs `git_status` inside the session's
/// sandbox instead wherever the session's commands run in one.
pub fn status_or_cancel(
    request: &ToolRequest,
    cwd: &Path,
    max_bytes: usize,
    should_cancel: impl Fn() -> bool,
) -> ToolResult {
    run_status(
        request,
        cwd,
        Path::new("git"),
        STATUS_ARGS.iter().map(OsString::from).collect(),
        max_bytes,
        should_cancel,
    )
}

/// Runs git status with `arguments` in `cwd` on the host, as `program`.
fn run_status(
    request: &ToolRequest,
    cwd: &Path,
    program: &Path,
    arguments: Vec<OsString>,
    max_bytes: usize,
    should_cancel: impl Fn() -> bool,
) -> ToolResult {
    if should_cancel() {
        return cancelled_status(request);
    }
    let mut command = status_command(cwd, program, arguments);
    crate::process::prepare_non_interactive_command(&mut command);
    let output = crate::process::spawn_user_trusted(command, "tool:git-status", cwd)
        .map(|(child, process_job, _receipt)| (child, process_job))
        .and_then(|(child, process_job)| {
            crate::process::wait_for_child_output_with_timeout_or_cancel_and_limit(
                child,
                process_job,
                GIT_STATUS_TIMEOUT,
                &should_cancel,
                status_capture_limit(max_bytes),
            )
        });
    // The waiter can observe the exit before polling the cancellation.
    if should_cancel() {
        return cancelled_status(request);
    }
    match output {
        Ok(output) => status_result(
            request,
            StatusRun {
                success: output.status.success(),
                exit_code: output.status.code(),
                timed_out: output.timed_out,
                cancelled: output.interrupted
                    || output.termination == crate::process::CommandTermination::Cancelled,
                output_omitted: output.output_was_omitted(),
                stderr: output.stderr_text(),
                ..StatusRun::default()
            }
            .with_stdout(
                &output.stdout,
                output.stdout_head_bytes,
                output.stdout_omitted_bytes,
            ),
            max_bytes,
        ),
        Err(error) => {
            ToolResult::failed(request, format!("failed to run git status: {error}"), None)
        }
    }
}

/// How long `git status` may run before it is stopped.
pub const STATUS_TIMEOUT: Duration = GIT_STATUS_TIMEOUT;

/// Both launch paths keep the beginning and end until the final byte budget
/// is known, even for the worktree check with its unlimited display budget.
pub fn status_capture_limit(max_bytes: usize) -> usize {
    max_bytes.clamp(
        MIN_GIT_STATUS_RETAINED_BYTES,
        crate::process::DEFAULT_PROCESS_OUTPUT_RETAINED_BYTES_PER_STREAM,
    )
}

/// What one run of [`STATUS_ARGS`] produced, on the host or in a sandbox.
#[derive(Debug, Default)]
pub struct StatusRun {
    pub stdout: String,
    /// Original retained bytes, needed only when stdout was decoded lossily.
    pub stdout_source: Option<Vec<u8>>,
    /// Display offset of the collector's gap, if any.
    pub stdout_gap: Option<usize>,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub success: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    /// Bytes of standard output left out before Risso received the rest.
    pub stdout_omitted_bytes: usize,
    /// Whether any output was left out before Risso received the rest.
    pub output_omitted: bool,
}

impl StatusRun {
    /// The collector retains raw bytes. Discard only partial characters at
    /// the gap before decoding, counting those bytes as part of the gap too.
    pub fn with_stdout(self, bytes: &[u8], head_bytes: usize, omitted: usize) -> Self {
        if omitted == 0 {
            return self.decode_stdout(bytes, &[], 0);
        }
        let (head, tail) = bytes.split_at(head_bytes);
        // An incomplete UTF-8 character has at most three bytes. Check only
        // that suffix so an invalid byte earlier in a path cannot hide it.
        let last_lead = (head.len().saturating_sub(3)..head.len())
            .rev()
            .find(|&i| head[i] & 0xc0 != 0x80);
        let mut end = head.len();
        if let Some(lead) = last_lead
            && std::str::from_utf8(&head[lead..]).is_err_and(|error| error.error_len().is_none())
        {
            end = lead;
        }
        let start = tail.iter().take_while(|byte| **byte & 0xc0 == 0x80).count();
        self.decode_stdout(
            &head[..end],
            &tail[start..],
            omitted + (head.len() - end) + start,
        )
    }

    fn decode_stdout(mut self, head: &[u8], tail: &[u8], omitted: usize) -> Self {
        let mut text = String::from_utf8_lossy(head).into_owned();
        self.stdout_gap = (omitted != 0).then_some(text.len());
        text.push_str(&String::from_utf8_lossy(tail));
        self.stdout_source = (text.len() != head.len() + tail.len()).then(|| [head, tail].concat());
        self.stdout = text;
        self.stdout_omitted_bytes = omitted;
        self
    }

    fn output(self, max_bytes: usize) -> (String, bool) {
        let mut text = self.stdout;
        if self.stdout_omitted_bytes == 0 && text.trim().is_empty() {
            text = "(no changes)".to_owned();
        }
        if self.stdout_omitted_bytes == 0 && text.len() <= max_bytes {
            return (text, self.output_omitted);
        }

        // Reserve the widest possible count before choosing either end.
        // As for read_file, a limit too small for a notice gets a prefix.
        let notice = |count| format!("\n[{count} bytes of output omitted]\n");
        let source_len = self.stdout_source.as_ref().map_or(text.len(), Vec::len);
        let reserve = notice(source_len + self.stdout_omitted_bytes).len();
        let budget = max_bytes.min(text.len());
        let head_end = self.stdout_gap.unwrap_or(text.len());
        let tail_start = self.stdout_gap.unwrap_or(0);
        if budget < reserve {
            text.truncate(text.floor_char_boundary(budget.min(head_end)));
            return (text, true);
        }
        let side = (budget - reserve) / 2;
        // Lossy decoding can expand just one end. Neither displayed end may
        // cross the gap already left by the collector.
        let head = &text[..text.floor_char_boundary(side.min(head_end))];
        let tail = &text[text.ceil_char_boundary((text.len() - side).max(tail_start))..];
        let cut = head.len()..text.len() - tail.len();
        let cut_bytes = self
            .stdout_source
            .as_deref()
            .map_or(cut.len(), |source| source_bytes_in_cut(source, cut));
        let marker = notice(self.stdout_omitted_bytes + cut_bytes);
        (format!("{head}{marker}{tail}"), true)
    }
}

// Only replacements inside the cut inflate its length. A literal U+FFFD
// belongs to the valid part of a chunk and needs no correction.
fn source_bytes_in_cut(source: &[u8], cut: std::ops::Range<usize>) -> usize {
    let replacement_len = char::REPLACEMENT_CHARACTER.len_utf8();
    let mut bytes = cut.len();
    let mut offset = 0;
    for chunk in source.utf8_chunks() {
        offset += chunk.valid().len();
        if offset >= cut.end {
            break;
        }
        if cut.contains(&offset) {
            bytes -= replacement_len - chunk.invalid().len();
        }
        offset += replacement_len;
    }
    bytes
}

/// The `git_status` result for `run`: the short status, or `(no changes)`,
/// cut to `max_bytes`; git's error when it failed.
pub fn status_result(request: &ToolRequest, run: StatusRun, max_bytes: usize) -> ToolResult {
    if run.cancelled {
        return cancelled_status(request);
    }
    if run.success && !run.timed_out {
        let (text, truncated) = run.output(max_bytes);
        return ToolResult::completed(request, text, truncated);
    }
    let stderr = run.stderr.trim().to_string();
    ToolResult::failed(
        request,
        if run.timed_out {
            if stderr.is_empty() {
                "git status timed out after 120s".to_string()
            } else {
                format!("git status timed out after 120s: {stderr}")
            }
        } else {
            stderr
        },
        run.exit_code,
    )
}

/// `git status --short` as Risso runs it, without starting a program the
/// repository's config names where it can avoid it: the file system monitor
/// hook (`core.fsmonitor`) is turned off, `--no-optional-locks` keeps git
/// from writing the index, which would run the `post-index-change` hook, and
/// `safe.bareRepository=explicit` keeps git from taking a folder that only
/// looks like a bare repository for the workspace's repository. All three
/// reach git's runs in submodules too, and none changes the output of an
/// ordinary repository.
pub const STATUS_ARGS: [&str; 7] = [
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "safe.bareRepository=explicit",
    "status",
    "--short",
];

/// [`STATUS_ARGS`] as one command line for a shell: `git` and the arguments,
/// none of which needs quoting.
pub fn status_command_line() -> String {
    std::iter::once("git")
        .chain(STATUS_ARGS)
        .collect::<Vec<_>>()
        .join(" ")
}

/// [`STATUS_ARGS`] naming the git folder and the work tree explicitly
/// (`--git-dir`, `--work-tree`), so git consults no `.git` in the work tree.
/// The paths go to git in the spelling it takes
/// ([`crate::git_guard::for_git`]).
pub fn status_args_naming(git_dir: &Path, work_tree: &Path) -> Vec<OsString> {
    let (options, subcommand) = STATUS_ARGS.split_at(STATUS_ARGS.len() - 2);
    let mut arguments: Vec<OsString> = options.iter().map(OsString::from).collect();
    let mut git_dir_argument = OsString::from("--git-dir=");
    git_dir_argument.push(crate::git_guard::for_git(git_dir));
    let mut work_tree_argument = OsString::from("--work-tree=");
    work_tree_argument.push(crate::git_guard::for_git(work_tree));
    arguments.push(git_dir_argument);
    arguments.push(work_tree_argument);
    arguments.extend(subcommand.iter().map(OsString::from));
    arguments
}

/// [`status_or_cancel`] for the repository named by `git_dir` and
/// `work_tree` ([`status_args_naming`]), run in `cwd` by `program`, the git
/// the repository was checked with, started by its path.
pub fn status_naming_or_cancel(
    request: &ToolRequest,
    cwd: &Path,
    program: &Path,
    git_dir: &Path,
    work_tree: &Path,
    max_bytes: usize,
    should_cancel: impl Fn() -> bool,
) -> ToolResult {
    run_status(
        request,
        cwd,
        program,
        status_args_naming(git_dir, work_tree),
        max_bytes,
        should_cancel,
    )
}

/// The git `program` with `arguments` in `cwd`; see [`STATUS_ARGS`]. git
/// finds the repository from `cwd` or the arguments: the variables that
/// would point it at another one ([`crate::git_guard::GIT_REPOSITORY_ENV`])
/// are cleared.
fn status_command(cwd: &Path, program: &Path, arguments: Vec<OsString>) -> Command {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in crate::git_guard::GIT_REPOSITORY_ENV {
        command.env_remove(name);
    }
    command
}

#[cfg(test)]
mod tests {
    use orca_core::approval_types::ActionKind;
    use orca_core::tool_types::{ToolName, ToolStatus};

    use super::*;

    #[test]
    fn a_status_told_to_stop_is_cancelled() {
        let repo = tempfile::tempdir().expect("repo");
        let request = ToolRequest {
            id: "git-status-cancel".to_string(),
            name: ToolName::GitStatus,
            action: ActionKind::Read,
            target: None,
            raw_arguments: None,
        };

        // A cancelled request should never reach process setup.
        let result = status_or_cancel(&request, &repo.path().join("missing"), 4 * 1024, || true);

        assert_eq!(result.status, ToolStatus::Cancelled);
        assert_eq!(result.error.as_deref(), Some("git_status was cancelled"));
    }

    /// A status run that names its repository passes the git folder and the
    /// work tree before the subcommand, so no `.git` in the work tree is
    /// consulted.
    #[test]
    fn a_status_run_can_name_its_repository() {
        let arguments: Vec<_> = status_args_naming(
            Path::new("/repo/.git/worktrees/w"),
            Path::new("/repo/.risso/worktrees/w"),
        )
        .into_iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();

        assert_eq!(
            arguments,
            [
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "safe.bareRepository=explicit",
                "--git-dir=/repo/.git/worktrees/w",
                "--work-tree=/repo/.risso/worktrees/w",
                "status",
                "--short"
            ]
        );
    }

    /// A status run that names its repository starts the git program it is
    /// given, by that path, and no other git found on the search path.
    #[test]
    fn a_named_status_starts_the_git_it_is_given() {
        let repo = tempfile::tempdir().expect("repo");
        let init = Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo.path())
            .status()
            .expect("git init");
        assert!(init.success());
        let request = ToolRequest {
            id: "git-status-program".to_string(),
            name: ToolName::GitStatus,
            action: ActionKind::Read,
            target: None,
            raw_arguments: None,
        };
        let missing = repo.path().join("no such git");

        let result = status_naming_or_cancel(
            &request,
            repo.path(),
            &missing,
            &repo.path().join(".git"),
            repo.path(),
            4 * 1024,
            || false,
        );

        assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
    }

    /// git runs outside the sandbox here, so a program the repository's own
    /// config names must not start: the file system monitor hook, and the
    /// hooks a write of the index runs. The output stays the same.
    #[test]
    fn git_status_turns_off_the_programs_a_repository_can_name() {
        let command = status_command(
            Path::new("."),
            Path::new("git"),
            STATUS_ARGS.iter().map(OsString::from).collect(),
        );

        let arguments: Vec<_> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            arguments,
            [
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "safe.bareRepository=explicit",
                "status",
                "--short"
            ]
        );
        assert_eq!(
            status_command_line(),
            "git --no-optional-locks -c core.fsmonitor=false -c safe.bareRepository=explicit status --short"
        );
    }

    /// A folder at the workspace root that only looks like a bare
    /// repository is not taken for the workspace's repository.
    #[test]
    fn git_status_does_not_take_a_bare_looking_folder_for_the_repository() {
        let workspace = tempfile::tempdir().expect("workspace");
        let init = Command::new("git")
            .args(["init", "--bare", "-q", "."])
            .current_dir(workspace.path())
            .status()
            .expect("git init --bare");
        assert!(init.success());
        let request = ToolRequest {
            id: "git-status-bare".to_string(),
            name: ToolName::GitStatus,
            action: ActionKind::Read,
            target: None,
            raw_arguments: None,
        };

        let result = status(&request, workspace.path(), 4 * 1024);

        assert_eq!(result.status, ToolStatus::Failed, "{result:?}");
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("safe.bareRepository")),
            "{result:?}"
        );
    }

    #[test]
    fn git_status_capture_counts_both_partial_characters_at_the_gap() {
        // The gap removes the last byte of 乙 and the first byte of 丙.
        let full = "甲乙丙丁".as_bytes();
        let retained = [&full[..5], &full[7..]].concat();
        let run = StatusRun::default().with_stdout(&retained, 5, 2);

        assert_eq!(run.stdout, "甲丁");
        assert_eq!(run.stdout_omitted_bytes, "乙丙".len());
    }

    #[test]
    fn git_status_capture_trims_a_split_character_after_an_invalid_byte() {
        // The head ends three bytes into a four-byte character. An earlier
        // invalid byte in a path is decoded lossily and stays in the head.
        let head = b"bad\xffname\xf0\x9f\x98";
        let retained = [head.as_slice(), b"tail"].concat();
        let run = StatusRun::default().with_stdout(&retained, head.len(), 10);

        assert_eq!(run.stdout_omitted_bytes, 13);
        assert_eq!(run.stdout, "bad\u{fffd}nametail");
    }

    #[test]
    fn git_status_counts_source_bytes_but_limits_decoded_text() {
        // With core.quotePath=false the middle path contains one invalid byte.
        let mut bytes = format!("?? {}\n?? middle-", "a".repeat(70)).into_bytes();
        bytes.extend_from_slice(b"\xff\n");
        bytes.extend_from_slice(format!("?? {}\n", "z".repeat(70)).as_bytes());
        let run = StatusRun::default().with_stdout(&bytes, bytes.len(), 0);
        let (text, truncated) = run.output(100);
        assert!(truncated);
        assert_eq!(
            text,
            format!(
                "?? {}\n[92 bytes of output omitted]\n{}\n",
                "a".repeat(31),
                "z".repeat(33)
            )
        );

        // Invalid bytes kept at either end take three display bytes apiece.
        // A real U+FFFD in the gap still counts as three source bytes.
        bytes[4] = 0xff;
        bytes[156] = 0xff;
        bytes[78..81].copy_from_slice("\u{fffd}".as_bytes());
        for removed in [0, 8] {
            let retained = [&bytes[..76], &bytes[76 + removed..]].concat();
            let run = StatusRun::default().with_stdout(&retained, 76, removed);
            let (text, truncated) = run.output(100);
            assert!(truncated && text.len() <= 100);
            assert_eq!(
                text,
                format!(
                    "?? a\u{fffd}{}\n[96 bytes of output omitted]\n{}\u{fffd}zz\n",
                    "a".repeat(27),
                    "z".repeat(28)
                )
            );
        }
    }

    #[test]
    fn git_status_counts_the_bytes_missing_between_complete_characters() {
        let request = ToolRequest {
            id: "git-status-cut".into(),
            name: ToolName::GitStatus,
            action: ActionKind::Read,
            target: None,
            raw_arguments: None,
        };
        let full = format!("?? {}{}\n", "文件".repeat(2000), "目录".repeat(2000));
        for limit in [0, 1, 5, 128, 2000, 8192, full.len() - 1, full.len()] {
            let run = StatusRun {
                stdout: full.clone(),
                success: true,
                ..StatusRun::default()
            };
            let result = status_result(&request, run, limit);
            assert_eq!(result.truncated, limit < full.len());
            let text = result.output.as_deref().unwrap();
            assert!(text.len() <= limit);
            if limit <= 5 {
                assert_eq!(text, &full[..full.floor_char_boundary(limit)]);
                continue;
            }
            if limit == full.len() {
                assert_eq!(text, full);
                continue;
            }
            let (head, rest) = text.split_once("\n[").expect("omission after the head");
            let (count, tail) = rest.split_once(" bytes of output omitted]\n").unwrap();
            assert!(!head.is_empty() && full.starts_with(head));
            assert!(!tail.is_empty() && full.ends_with(tail));
            assert_eq!(
                count.parse::<usize>().unwrap(),
                full.len() - head.len() - tail.len()
            );
        }
    }
}
