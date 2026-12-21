# Unreleased

Shell commands that cannot be undone now ask in every approval mode, are denied where nobody can confirm them, and files a command deletes inside the workspace are kept for rewind.

## Changes

- **Irreversible shell commands ask in every mode.** In auto-edit and full-auto, a `bash` command that cannot be undone now asks first, with the same confirmation suggest shows. The approval shows one line per such command, for example "Irreversible: git push --force rewrites the remote branch." The list covers deleting files outside the workspace or on paths Risso cannot check, `find -delete` and `xargs rm`, `shred`, `git reset --hard` and other commands that discard uncommitted changes, `git clean -f`, `git stash drop` and `clear`, force, mirror and delete pushes, `dd of=`, disk formatting, `gh repo delete`, `gh release delete`, `kubectl delete`, `terraform destroy`, `aws s3 rm` and `aws s3 rb`. It looks inside `&&`, `;`, pipes, `sh -c`, `sudo` and similar wrappers, and knows the PowerShell and cmd forms of the deletions. Permission rules still decide first: an allow rule runs the command and a deny rule denies it.
- **Where nobody can confirm, the command is denied.** In `risso exec`, a scheduled run, a background or detached agent, and an ACP session whose client cannot answer, that one command is denied and the model reads why, for example "Denied: git push --force rewrites the remote branch, and nobody is here to confirm it. Do not retry it; push without --force, or tell the person what needs a force push." The run goes on.
- **Rewind keeps what a command deletes.** Before a `bash` command deletes files inside the workspace, Risso copies them into the turn's checkpoint, file by file, so rewind restores them. Such a deletion does not ask. When Risso cannot keep a copy (a file over 16 MiB, more than 1,000 files and folders or 64 MiB in all, a link, a mount point, an unreadable file, or files in `.git`, `.risso` or `.orca`), the command asks like an irreversible one. Files in `target` and `node_modules` are not copied. With rewind turned off, nothing is copied and nothing more is asked.
- **Rewind recreates missing folders.** Restoring a file whose folder was deleted now creates the folder first.
- **Background turns.** A parked irreversible command in a background turn waits for you in auto-edit and full-auto, unless a permission rule or a tool allowed for this session covers it.

## Compatibility

Auto-edit and full-auto now ask before an irreversible shell command that no permission rule covers. Add an allow rule for a command you want to run without asking.

`risso exec`, scheduled runs and background or detached agents now deny such a command instead of running it. The denial is a tool result, not a failure: the exit code and the run status do not change by themselves.

A `bash` command that deletes files inside the workspace now asks when Risso cannot keep a copy of them, also in auto-edit and full-auto.

## Verification

Tests written first and seen failing: the classifier table for bash, PowerShell and cmd; the approval policy check; approvals in auto-edit and full-auto (ask, allow rule, deny rule, in-workspace `rm`); the suggest preview; the denial where nobody can confirm, for the fallback handler, a subagent and a scheduled run; the rewind copy of an `rm -rf dir`, restored with its content; a restore into a deleted folder; and a parked background command in the TUI. A `risso exec --mode full-auto` contract test runs against a scripted endpoint in a throwaway repository with a bare remote: the model asks for `git push --force origin main`, the call is denied with the reason, the next request carries the denial as the tool result, the session ends `success`, and the remote is unchanged. Before the change the same test saw the push go through as a forced update. The failures left in the orca-runtime, orca-tui and TUI PTY suites on the Linux build machine also fail on the base commit there. They come from the machine: the temporary folder is inside a git checkout, and bubblewrap cannot create `~/.ssh`. Not yet run on Windows or macOS.
