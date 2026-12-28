//! Recognizes shell commands whose effect Risso cannot undo.
//!
//! A command recognized here needs a person's confirmation even in
//! auto-edit and full-auto, and is denied where nobody can confirm. Deleting
//! files that all lie inside the workspace is not irreversible: Risso keeps a
//! copy of them for rewind first (`crate::rewind::plan_deletion_copy`), and only
//! asks when it cannot.

use std::path::{Path, PathBuf};

use orca_approval::ApprovalPolicy;
use orca_core::config::RunConfig;
use orca_core::tool_types::{ToolName, ToolRequest};

use crate::shell_words::{ShellDialect, ShellWord};

/// What Risso checks in a bash call before it asks for it or runs it.
#[derive(Debug, Default)]
pub(crate) struct ShellCallCheck {
    /// The parts a person must confirm, one line each.
    pub(crate) irreversible: Vec<Irreversible>,
    /// The files to copy for rewind right before the command runs.
    pub(crate) deletion_copy: Option<crate::rewind::DeletionCopy>,
}

/// Checks a bash call run from `workspace`: what in it cannot be undone, and
/// what it deletes inside the workspace. A deletion is copied only while
/// rewind records the turn, in the checkpoint folder `rewind_root`; without
/// it nothing is copied and nothing more is asked, as before. `None` for
/// other tools.
pub(crate) fn check_shell_call(
    config: &RunConfig,
    workspace: &Path,
    request: &ToolRequest,
    rewind_root: Option<&Path>,
) -> Option<ShellCallCheck> {
    if request.name != ToolName::Bash {
        return None;
    }
    let arguments: serde_json::Value =
        serde_json::from_str(request.raw_arguments.as_deref()?).ok()?;
    let command = arguments.get("command")?.as_str()?;
    let workdir = arguments
        .get("workdir")
        .and_then(serde_json::Value::as_str)
        .map(Path::new);
    let pinned = config.tools.workspace_read_root.as_deref();
    let base = match pinned {
        Some(_) => match orca_tools::workspace_write_root(workspace, pinned) {
            Ok(root) => root,
            // The workspace path leads to another folder than the one Risso
            // accepted: nothing in the command can be checked against the
            // workspace, and the path may lead back before the command
            // runs, so it is held for a person as anything Risso cannot undo
            // is.
            Err(_) => {
                return Some(ShellCallCheck {
                    irreversible: vec![Irreversible {
                        kind: IrreversibleKind::WorkspaceMoved,
                        command: command.to_string(),
                        written: command.to_string(),
                    }],
                    deletion_copy: None,
                });
            }
        },
        None => workspace.to_path_buf(),
    };
    let cwd = crate::runtime_normal_tool::resolve_workdir(&base, None, workdir).ok()?;
    // The shell the bash tool runs the command with.
    let dialect = orca_platform::shell::ShellResolver::for_current_host()
        .resolve_from_environment()
        .map(|shell| ShellDialect::from_kind(shell.kind()))
        .unwrap_or(ShellDialect::Posix);
    let mut roots = vec![workspace.to_path_buf()];
    roots.extend(
        config
            .additional_working_directories
            .iter()
            .map(|directory| directory.path.clone()),
    );
    roots.extend(config.runtime_workspace_roots.iter().flatten().cloned());
    let home = dirs::home_dir();
    let assessment = assess(
        command,
        dialect,
        &CommandScope {
            cwd: &cwd,
            roots: &roots,
            home: home.as_deref(),
        },
    );
    let mut check = ShellCallCheck {
        irreversible: assessment.irreversible,
        deletion_copy: None,
    };
    if let Some(root) = rewind_root
        && !assessment.deletions.is_empty()
    {
        // The files it can copy are kept whenever the call goes ahead, also
        // when another part of it asks.
        let (copy, refused) = crate::rewind::plan_deletion_copy(root, &assessment.deletions);
        if let Some((deletion, why)) = refused {
            check.irreversible.push(Irreversible {
                kind: IrreversibleKind::DeleteUncopied(why),
                command: deletion.command.clone(),
                written: deletion.written.clone(),
            });
        }
        check.deletion_copy = Some(copy);
    }
    Some(check)
}

/// Whether a bash call parked by a background turn must wait for a person
/// although `policy` would run it: it does something that cannot be undone,
/// and no allow rule names each part that does. `arguments` is the call's
/// JSON; `workspace` is where it runs.
pub fn background_shell_call_needs_person(
    policy: &ApprovalPolicy,
    config: &RunConfig,
    workspace: &Path,
    tool: &str,
    arguments: &str,
) -> bool {
    let request = ToolRequest {
        id: String::new(),
        name: ToolName::plain(tool),
        action: orca_core::approval_types::ActionKind::Shell,
        target: None,
        raw_arguments: Some(arguments.to_string()),
    };
    let rewind_root = crate::rewind::checkpoint_root(config, workspace);
    check_shell_call(config, workspace, &request, rewind_root.as_deref())
        .is_some_and(|check| needs_confirmation(policy, tool, &check.irreversible))
}

/// Whether the irreversible parts of a `tool` call need a person: unless an
/// allow rule names each of them, as written or as shown, they do. A rule
/// that only matches the whole line does not count, since its `*` also
/// covers what is chained after the command it names.
pub(crate) fn needs_confirmation(
    policy: &ApprovalPolicy,
    tool: &str,
    irreversible: &[Irreversible],
) -> bool {
    let texts = irreversible
        .iter()
        .map(|part| [part.written.as_str(), part.command.as_str()])
        .collect::<Vec<_>>();
    let parts = texts.iter().map(|texts| &texts[..]).collect::<Vec<_>>();
    policy.requires_irreversible_confirmation(tool, &parts)
}

/// The lines a person reads in the confirmation, without repeats.
pub(crate) fn confirmation_lines(irreversible: &[Irreversible]) -> String {
    unique_lines(irreversible.iter().map(Irreversible::confirmation))
}

/// What the model reads when nobody can confirm, without repeats.
pub(crate) fn denial_lines(irreversible: &[Irreversible]) -> String {
    unique_lines(irreversible.iter().map(Irreversible::denial))
}

fn unique_lines(lines: impl Iterator<Item = String>) -> String {
    let mut unique: Vec<String> = Vec::new();
    for line in lines {
        if !unique.contains(&line) {
            unique.push(line);
        }
    }
    unique.join("\n")
}

/// Where a command runs and which folders count as the workspace.
pub(crate) struct CommandScope<'a> {
    /// The command's working directory.
    pub(crate) cwd: &'a Path,
    /// The workspace roots.
    pub(crate) roots: &'a [PathBuf],
    /// What `~` stands for.
    pub(crate) home: Option<&'a Path>,
}

/// What a command does that matters before it runs.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct CommandAssessment {
    /// Each part of the command that cannot be undone.
    pub(crate) irreversible: Vec<Irreversible>,
    /// What the command deletes inside the workspace.
    pub(crate) deletions: Vec<Deletion>,
}

/// One part of a command that cannot be undone.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Irreversible {
    pub(crate) kind: IrreversibleKind,
    /// The command as the person and the model see it, e.g. `git push --force`.
    pub(crate) command: String,
    /// The simple command it is part of, as written: the whole line when
    /// the line is that one command, else its words joined with spaces. An
    /// allow rule lets the part run when it names this text or `command`.
    pub(crate) written: String,
}

/// A deletion inside the workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Deletion {
    /// The command that deletes, as shown to the person.
    pub(crate) command: String,
    /// The command as written; see [`Irreversible::written`].
    pub(crate) written: String,
    pub(crate) target: DeletionTarget,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DeletionTarget {
    /// The entry this path names, with links in its folders resolved.
    Path(PathBuf),
    /// The entries a wildcard pattern matches below `base`: `/`-separated
    /// components; a trailing `/` matches folders only. See
    /// [`expand_pattern`].
    Pattern { base: PathBuf, pattern: String },
}

/// Why the matches of a wildcard could not be listed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PatternWalkError {
    /// It passes through a link to a folder, or may reach `..`: what it
    /// matches may lie anywhere.
    LeavesBase,
    /// A folder or a name could not be read, or there are too many entries
    /// to look at.
    Unreadable,
}

/// Most entries a wildcard walk looks at before it gives up.
const MAX_PATTERN_ENTRIES: usize = 100_000;

/// The entries `pattern` matches below `base`, found the way bash expands
/// it: one folder level per component; a name starting with `.` only
/// matches a component that starts with `.`; a component followed by
/// another (or by a trailing `/`) only matches folders, and fails with
/// [`PatternWalkError::LeavesBase`] when one it would pass through is a
/// link, because what lies behind the link may be anywhere.
pub(crate) fn expand_pattern(base: &Path, pattern: &str) -> Result<Vec<PathBuf>, PatternWalkError> {
    use PatternWalkError::{LeavesBase, Unreadable};
    let trailing = pattern.ends_with('/');
    let components = pattern
        .split('/')
        .filter(|component| !component.is_empty() && *component != ".")
        .collect::<Vec<_>>();
    let mut current = vec![base.to_path_buf()];
    let mut visited = 0;
    for (index, component) in components.iter().enumerate() {
        if *component == ".." {
            return Err(LeavesBase);
        }
        let through = index + 1 < components.len() || trailing;
        let matcher = if component.contains(['*', '?', '[']) {
            Some(component_matcher(component).ok_or(Unreadable)?)
        } else {
            None
        };
        // `.*` matches `..` in dash and in bash before 5.2.
        if through
            && component.starts_with('.')
            && matcher
                .as_ref()
                .is_some_and(|matcher| matcher.is_match(".."))
        {
            return Err(LeavesBase);
        }
        let mut next = Vec::new();
        for folder in &current {
            let mut found = Vec::new();
            if let Some(matcher) = &matcher {
                let entries = match std::fs::read_dir(folder) {
                    Ok(entries) => entries,
                    Err(error) if is_missing(&error) => continue,
                    Err(_) => return Err(Unreadable),
                };
                for entry in entries {
                    let entry = entry.map_err(|_| Unreadable)?;
                    visited += 1;
                    if visited > MAX_PATTERN_ENTRIES {
                        return Err(Unreadable);
                    }
                    let name = entry.file_name();
                    let name = name.to_str().ok_or(Unreadable)?;
                    if (name.starts_with('.') && !component.starts_with('.'))
                        || !matcher.is_match(name)
                    {
                        continue;
                    }
                    found.push((entry.path(), entry.file_type().map_err(|_| Unreadable)?));
                }
            } else {
                let path = folder.join(component);
                match std::fs::symlink_metadata(&path) {
                    Ok(metadata) => found.push((path, metadata.file_type())),
                    Err(error) if is_missing(&error) => continue,
                    Err(_) => return Err(Unreadable),
                }
            }
            for (path, file_type) in found {
                if !through {
                    next.push(path);
                } else if file_type.is_symlink() {
                    // Passing through a link to a file fails in the shell too.
                    if path.is_dir() {
                        return Err(LeavesBase);
                    }
                } else if file_type.is_dir() {
                    next.push(path);
                }
            }
        }
        current = next;
    }
    current.sort();
    Ok(current)
}

/// A matcher for one component of a wildcard: `*`, `?` and `[…]` as in
/// bash; braces are plain characters.
fn component_matcher(component: &str) -> Option<globset::GlobMatcher> {
    let escaped = component.replace('{', "[{]").replace('}', "[}]");
    globset::GlobBuilder::new(&escaped)
        .literal_separator(true)
        .backslash_escape(false)
        .case_insensitive(CASE_INSENSITIVE_HOST)
        .build()
        .ok()
        .map(|glob| glob.compile_matcher())
}

fn is_missing(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// Why a command cannot be undone. Each kind names the commands it covers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum IrreversibleKind {
    /// `rm`, `rmdir`, `unlink`; PowerShell `Remove-Item` and its aliases; cmd
    /// `del`, `erase`, `rd /s`, `rmdir /s` — on a target outside the workspace.
    DeleteOutside,
    /// The same deletions on a target Risso cannot resolve before the command
    /// runs: a variable, a command substitution, `~user`, a brace list, a
    /// wildcard that reaches outside the workspace, or what a pipeline sends
    /// PowerShell's `Remove-Item`.
    DeleteUnresolved,
    /// The same deletions inside the workspace, when Risso cannot keep a copy
    /// of what they delete. Holds why.
    DeleteUncopied(String),
    /// `find … -delete`, `find … -exec rm`, `xargs rm`.
    HiddenDelete,
    /// `shred`.
    Shred,
    /// `git reset --hard`, `git checkout -- <paths>`, `git checkout .`,
    /// `git checkout <path>`, `git checkout -f`, `git switch -f` or
    /// `--discard-changes`, `git restore` without `--staged`.
    DiscardChanges,
    /// `git clean -f`.
    CleanUntracked,
    /// `git stash drop`, `git stash clear`.
    DropStash,
    /// `git push --force`, `-f`, `--force-with-lease`, or a `+` refspec.
    ForcePush,
    /// `git push --mirror`.
    MirrorPush,
    /// `git push --delete`, `-d`, or a `:` refspec.
    DeleteRemoteRef,
    /// `dd` with `of=`.
    RawWrite,
    /// `mkfs*`, `diskutil erase*`, Windows `format`, PowerShell `Format-Volume`.
    EraseDisk,
    /// `gh repo delete`.
    DeleteRepository,
    /// `gh release delete`.
    DeleteRelease,
    /// `kubectl delete`.
    DeleteKubernetes,
    /// `terraform destroy`, `terraform apply -destroy` (or `--destroy`).
    DestroyInfrastructure,
    /// `aws s3 rm`.
    DeleteS3Objects,
    /// `aws s3 rb`.
    DeleteS3Bucket,
    /// Any command, while the workspace path leads to another folder than
    /// the one Risso accepted.
    WorkspaceMoved,
}

impl IrreversibleKind {
    /// What the command does, and what to do instead where nobody can
    /// confirm it.
    fn text(&self) -> (String, &'static str) {
        const TELL: &str = "tell the person what to delete.";
        match self {
            Self::DeleteOutside => (
                "deletes files outside the workspace".into(),
                "delete only files inside the workspace, or tell the person what to delete.",
            ),
            Self::DeleteUnresolved => (
                "deletes paths Risso cannot check before it runs".into(),
                "name the files inside the workspace as plain paths, or tell the person what to delete.",
            ),
            Self::DeleteUncopied(why) => (
                format!("deletes files Risso cannot keep a copy of ({why})"),
                TELL,
            ),
            Self::HiddenDelete => (
                "deletes files Risso cannot see before it runs".into(),
                "list the files first and delete them by name with rm, or tell the person what to delete.",
            ),
            Self::Shred => (
                "overwrites files so they cannot be recovered".into(),
                "delete them with rm, or tell the person what to shred.",
            ),
            Self::DiscardChanges => (
                "discards uncommitted changes".into(),
                "commit or stash the changes first, or tell the person what to discard.",
            ),
            Self::CleanUntracked => (
                "deletes untracked files".into(),
                "list them with git clean -n, or tell the person what to remove.",
            ),
            Self::DropStash => (
                "deletes stashed changes".into(),
                "keep the stash, or tell the person which stash to drop.",
            ),
            Self::ForcePush => (
                "rewrites the remote branch".into(),
                "push without --force, or tell the person what needs a force push.",
            ),
            Self::MirrorPush => (
                "overwrites and deletes branches on the remote".into(),
                "push the branches you need by name, or tell the person what needs a mirror push.",
            ),
            Self::DeleteRemoteRef => (
                "deletes a branch or tag on the remote".into(),
                "tell the person which remote branch or tag to delete.",
            ),
            Self::RawWrite => (
                "writes raw data over a file or disk".into(),
                "write files with normal commands, or tell the person what dd should write.",
            ),
            Self::EraseDisk => (
                "erases a disk".into(),
                "tell the person which disk to erase.",
            ),
            Self::DeleteRepository => ("deletes a GitHub repository".into(), TELL),
            Self::DeleteRelease => ("deletes a GitHub release".into(), TELL),
            Self::DeleteKubernetes => ("deletes Kubernetes resources".into(), TELL),
            Self::DestroyInfrastructure => (
                "destroys infrastructure".into(),
                "tell the person what to destroy.",
            ),
            Self::DeleteS3Objects => ("deletes objects from S3".into(), TELL),
            Self::DeleteS3Bucket => ("deletes an S3 bucket".into(), TELL),
            Self::WorkspaceMoved => (
                "cannot be checked: the workspace path changed while Risso was running".into(),
                "tell the person the workspace path changed.",
            ),
        }
    }
}

impl Irreversible {
    /// The line the confirmation shows.
    pub(crate) fn confirmation(&self) -> String {
        let (effect, _) = self.kind.text();
        format!("Irreversible: {} {effect}.", self.command)
    }

    /// What the model reads when nobody can confirm.
    pub(crate) fn denial(&self) -> String {
        let (effect, instead) = self.kind.text();
        format!(
            "Denied: {} {effect}, and nobody is here to confirm it. Do not retry it; {instead}",
            self.command
        )
    }
}

/// Reads `command`, written for `dialect`, run in `scope`.
pub(crate) fn assess(
    command: &str,
    dialect: ShellDialect,
    scope: &CommandScope<'_>,
) -> CommandAssessment {
    let roots = scope
        .roots
        .iter()
        .map(|root| root.canonicalize().unwrap_or_else(|_| root.clone()))
        .collect::<Vec<_>>();
    // Physical paths are compared with the canonical roots.
    let cwd = scope
        .cwd
        .canonicalize()
        .unwrap_or_else(|_| scope.cwd.to_path_buf());
    let mut reader = Reader {
        roots: &roots,
        home: scope.home,
        assessment: CommandAssessment::default(),
        placeholders: Vec::new(),
        whole_line: None,
        written: String::new(),
    };
    reader.script(command, dialect, Some(cwd), 0);
    reader.assessment
}

/// How deep a nested command (`sh -c '…'`, `$(…)`) is still read.
const MAX_NESTING: usize = 1;
/// The longest command shown in a confirmation or a denial.
const MAX_SHOWN_CHARS: usize = 60;

struct Reader<'a> {
    roots: &'a [PathBuf],
    home: Option<&'a Path>,
    assessment: CommandAssessment,
    /// Text that `find -exec` or `xargs` replaces with what it found, in the
    /// script they run: a target holding it cannot be resolved.
    placeholders: Vec<String>,
    /// The line, when it is one simple command and nothing else.
    whole_line: Option<String>,
    /// The simple command being read, as written.
    written: String,
}

/// What a deletion target resolves to.
enum Resolved {
    Inside(DeletionTarget),
    Outside,
    Unresolved,
}

impl Reader<'_> {
    /// Reads every simple command of `command`. `cwd` is `None` once a `cd`
    /// went somewhere Risso cannot follow.
    fn script(
        &mut self,
        command: &str,
        dialect: ShellDialect,
        mut cwd: Option<PathBuf>,
        depth: usize,
    ) {
        let script = crate::shell_words::parse(command, dialect);
        if depth == 0
            && script.commands.len() == 1
            && script.substitutions.is_empty()
            && script.heredocs.is_empty()
        {
            self.whole_line = Some(command.trim().to_string());
        }
        for (index, words) in script.commands.iter().enumerate() {
            // What the command reads on its input, from a heredoc or a
            // here-string; the last one wins.
            let input = script
                .heredocs
                .iter()
                .rev()
                .find(|(command, _)| *command == index)
                .map(|(_, body)| body.as_str());
            self.simple(words, input, dialect, &mut cwd, depth);
        }
        if depth < MAX_NESTING {
            for substitution in &script.substitutions {
                self.script(substitution, dialect, cwd.clone(), depth + 1);
            }
        }
    }

    fn found(&mut self, kind: IrreversibleKind, command: String) {
        self.assessment.irreversible.push(Irreversible {
            kind,
            command,
            written: self.written.clone(),
        });
    }

    /// Reads one simple command, which reads `input` from a heredoc or a
    /// here-string. Every program Risso recognizes as irreversible is
    /// matched here; see [`IrreversibleKind`] for the list.
    fn simple(
        &mut self,
        words: &[ShellWord],
        input: Option<&str>,
        dialect: ShellDialect,
        cwd: &mut Option<PathBuf>,
        depth: usize,
    ) {
        let words = crate::shell_words::strip_word_redirections(words);
        let written = self.whole_line.take().unwrap_or_else(|| joined(&words));
        // A nested script read below has its own; this one is restored for
        // what is found after it.
        let outer = std::mem::replace(&mut self.written, written);
        self.simple_command(words, input, dialect, cwd, depth);
        self.written = outer;
    }

    fn simple_command(
        &mut self,
        mut words: Vec<ShellWord>,
        input: Option<&str>,
        dialect: ShellDialect,
        cwd: &mut Option<PathBuf>,
        depth: usize,
    ) {
        // `env -S '…'` splits its string into the program and its first
        // arguments: read them in its place, then skip the prefixes again.
        // Each pass takes out an option word, so this ends.
        let (start, directories) = loop {
            let prefixes = skip_prefixes(&words, dialect);
            match prefixes.split_string {
                Some((range, string)) => {
                    let split = crate::shell_words::parse(&string.text, ShellDialect::Posix)
                        .commands
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>();
                    words.splice(range, split);
                }
                None => break (prefixes.program, prefixes.directories),
            }
        };
        if dialect == ShellDialect::Cmd {
            split_cmd_switches(&mut words, start);
        }
        let Some(program_word) = words.get(start) else {
            return;
        };
        if program_word.expands {
            return;
        }
        // `env -C dir` and `sudo -D dir` run the program in another folder.
        let mut wrapped_cwd;
        let cwd = if directories.is_empty() {
            cwd
        } else {
            wrapped_cwd = cwd.clone();
            for directory in &directories {
                wrapped_cwd = self.changed_directory(
                    std::slice::from_ref(directory),
                    dialect,
                    wrapped_cwd.as_deref(),
                );
            }
            &mut wrapped_cwd
        };
        let program = program_name(&program_word.text, dialect);
        let arguments = &words[start + 1..];
        let shown = || shown_command(&program, arguments);
        let windows = dialect != ShellDialect::Posix;
        match program.as_str() {
            // Directory changes move where later relative paths point.
            "cd" | "pushd" | "chdir" | "set-location" | "sl" | "push-location" => {
                *cwd = self.changed_directory(arguments, dialect, cwd.as_deref());
            }
            "popd" | "pop-location" => *cwd = None,
            // Deletions.
            "rm" | "rmdir" | "unlink" if dialect == ShellDialect::Posix => {
                let targets = posix_delete_targets(arguments);
                self.deletion(&targets, dialect, cwd.as_deref(), shown());
            }
            "remove-item" | "rm" | "del" | "rd" | "rmdir" | "erase" | "ri"
                if dialect == ShellDialect::PowerShell =>
            {
                match powershell_delete_targets(arguments) {
                    // Without a path it deletes what a pipeline sends it.
                    Some(targets) if targets.is_empty() => {
                        self.found(IrreversibleKind::DeleteUnresolved, shown())
                    }
                    Some(targets) => self.deletion(&targets, dialect, cwd.as_deref(), shown()),
                    None => {}
                }
            }
            "del" | "erase" if dialect == ShellDialect::Cmd => {
                let targets = cmd_targets(arguments);
                self.deletion(&targets, dialect, cwd.as_deref(), shown());
            }
            "rd" | "rmdir" if dialect == ShellDialect::Cmd && has_cmd_switch(arguments, "s") => {
                let targets = cmd_targets(arguments);
                self.deletion(&targets, dialect, cwd.as_deref(), shown());
            }
            // Deletions whose targets are only known when they run.
            "find" if find_deletes(arguments) => {
                self.found(IrreversibleKind::HiddenDelete, shown())
            }
            "xargs" if xargs_deletes(arguments) => {
                self.found(IrreversibleKind::HiddenDelete, shown())
            }
            // The shell scripts they run, where `{}` or the replace text
            // stands for what they found.
            "find" if depth < MAX_NESTING => {
                for (script, in_cwd) in find_shell_scripts(arguments) {
                    let script_cwd = if in_cwd { cwd.clone() } else { None };
                    self.placeholder_script(&script, vec!["{}".into()], script_cwd, depth);
                }
            }
            "xargs" if depth < MAX_NESTING => {
                if let Some((script, placeholder)) = xargs_shell_script(arguments) {
                    self.placeholder_script(
                        &script,
                        placeholder.into_iter().collect(),
                        cwd.clone(),
                        depth,
                    );
                }
            }
            "shred" => self.found(IrreversibleKind::Shred, shown()),
            // git commands that discard work or rewrite a remote.
            "git" => {
                if let Some((kind, command)) = git(arguments, cwd.as_deref()) {
                    self.found(kind, command);
                }
            }
            // Raw disk writes and disk erasure.
            "dd" if arguments
                .iter()
                .any(|argument| argument.text.starts_with("of=")) =>
            {
                self.found(IrreversibleKind::RawWrite, shown())
            }
            name if name == "mkfs" || name.starts_with("mkfs.") => {
                self.found(IrreversibleKind::EraseDisk, shown())
            }
            "diskutil"
                if first_positional(arguments)
                    .is_some_and(|verb| verb.to_ascii_lowercase().starts_with("erase")) =>
            {
                self.found(IrreversibleKind::EraseDisk, shown())
            }
            "format" | "format-volume" if windows => {
                self.found(IrreversibleKind::EraseDisk, shown())
            }
            // Remote deletions.
            "gh" => {
                let positionals = positionals(arguments);
                let kind = match positionals.as_slice() {
                    ["repo", "delete", ..] => Some(IrreversibleKind::DeleteRepository),
                    ["release", "delete", ..] => Some(IrreversibleKind::DeleteRelease),
                    _ => None,
                };
                if let Some(kind) = kind {
                    self.found(kind, shown());
                }
            }
            "kubectl" if has_word(arguments, "delete") => {
                self.found(IrreversibleKind::DeleteKubernetes, shown())
            }
            "terraform"
                if has_word(arguments, "destroy")
                    || (has_word(arguments, "apply") && has_go_flag(arguments, "destroy")) =>
            {
                self.found(IrreversibleKind::DestroyInfrastructure, shown())
            }
            "aws" => {
                let positionals = positionals(arguments);
                let kind = positionals.windows(2).find_map(|pair| match pair {
                    ["s3", "rm"] => Some(IrreversibleKind::DeleteS3Objects),
                    ["s3", "rb"] => Some(IrreversibleKind::DeleteS3Bucket),
                    _ => None,
                });
                if let Some(kind) = kind {
                    self.found(kind, shown());
                }
            }
            // Nested shells are read one level deep: the `-c` script, or what
            // they read on their input from a heredoc.
            "sh" | "bash" | "zsh" | "dash" | "ksh" if depth < MAX_NESTING => {
                let script = match posix_shell_runs(arguments) {
                    ShellRuns::Script(script) => Some(script),
                    ShellRuns::Input => input.map(str::to_string),
                    ShellRuns::File => None,
                };
                if let Some(script) = script {
                    self.script(&script, ShellDialect::Posix, cwd.clone(), depth + 1);
                }
            }
            // `su -c` runs its script in the user's shell; a login shell
            // starts in that user's home.
            "su" if dialect == ShellDialect::Posix && depth < MAX_NESTING => {
                if let Some((script, login)) = su_script(arguments) {
                    let script_cwd = if login { None } else { cwd.clone() };
                    self.script(&script, ShellDialect::Posix, script_cwd, depth + 1);
                }
            }
            "eval" if dialect == ShellDialect::Posix && depth < MAX_NESTING => {
                let script = joined(arguments);
                self.script(&script, ShellDialect::Posix, cwd.clone(), depth + 1);
            }
            "powershell" | "pwsh" if depth < MAX_NESTING => {
                if let Some(script) = powershell_script(arguments) {
                    self.script(&script, ShellDialect::PowerShell, cwd.clone(), depth + 1);
                }
            }
            "cmd" if depth < MAX_NESTING => {
                if let Some(script) = cmd_script(arguments) {
                    self.script(&script, ShellDialect::Cmd, cwd.clone(), depth + 1);
                }
            }
            _ => {}
        }
    }

    /// Reads the POSIX script a `find -exec` or `xargs` runs for each thing
    /// it finds, with `placeholders` standing for it.
    fn placeholder_script(
        &mut self,
        script: &str,
        placeholders: Vec<String>,
        cwd: Option<PathBuf>,
        depth: usize,
    ) {
        let outer = std::mem::replace(&mut self.placeholders, placeholders);
        self.script(script, ShellDialect::Posix, cwd, depth + 1);
        self.placeholders = outer;
    }

    /// Records a deletion: irreversible when any target is outside the
    /// workspace or cannot be resolved. Its targets inside the workspace are
    /// listed to copy first either way, since a person may let it run.
    fn deletion(
        &mut self,
        targets: &[ShellWord],
        dialect: ShellDialect,
        cwd: Option<&Path>,
        shown: String,
    ) {
        let mut inside = Vec::new();
        let mut irreversible = None;
        for target in targets {
            match self.resolve(target, dialect, cwd) {
                Resolved::Inside(target) => inside.push(target),
                Resolved::Outside => irreversible = Some(IrreversibleKind::DeleteOutside),
                Resolved::Unresolved => {
                    irreversible.get_or_insert(IrreversibleKind::DeleteUnresolved);
                }
            }
        }
        if let Some(kind) = irreversible {
            self.found(kind, shown.clone());
        }
        self.assessment
            .deletions
            .extend(inside.into_iter().map(|target| Deletion {
                command: shown.clone(),
                written: self.written.clone(),
                target,
            }));
    }

    /// The directory a `cd` moves to, or `None` when it cannot be followed.
    fn changed_directory(
        &self,
        arguments: &[ShellWord],
        dialect: ShellDialect,
        cwd: Option<&Path>,
    ) -> Option<PathBuf> {
        let mut operands = arguments.iter().filter(|argument| {
            !(argument.text.starts_with('-') && argument.text.len() > 1)
                && !(dialect == ShellDialect::Cmd && argument.text.starts_with('/'))
        });
        let Some(target) = operands.next() else {
            // A bare `cd` goes home in sh; it prints the directory in cmd.
            return match dialect {
                ShellDialect::Cmd => cwd.map(Path::to_path_buf),
                _ => self.home.map(Path::to_path_buf),
            };
        };
        if target.text == "-" {
            // The previous directory.
            return None;
        }
        let path = match self.resolve(target, dialect, cwd) {
            Resolved::Inside(DeletionTarget::Path(path)) => path,
            Resolved::Outside => self.path_of(target, dialect, cwd)?,
            _ => return None,
        };
        // Where the shell ends up, with a link to a folder resolved; a
        // folder that does not exist yet cannot be followed.
        path.canonicalize().ok()
    }

    /// The physical path `word` names, when it can be known statically.
    fn path_of(
        &self,
        word: &ShellWord,
        dialect: ShellDialect,
        cwd: Option<&Path>,
    ) -> Option<PathBuf> {
        if word.expands || word.glob || word.brace || word.text.is_empty() {
            return None;
        }
        let text = host_path_text(&word.text, dialect)?;
        let follow = text.ends_with('/') || text.ends_with(std::path::MAIN_SEPARATOR);
        let path = if word.tilde && dialect != ShellDialect::Cmd {
            let rest = text.strip_prefix('~')?;
            if !(rest.is_empty()
                || rest.starts_with('/')
                || rest.starts_with(std::path::MAIN_SEPARATOR))
            {
                return None;
            }
            self.home?
                .join(rest.trim_start_matches(['/', std::path::MAIN_SEPARATOR]))
        } else {
            let path = PathBuf::from(&text);
            if path.is_absolute() {
                path
            } else if path.has_root()
                || ((dialect != ShellDialect::Posix || cfg!(windows)) && has_drive_prefix(&text))
            {
                // A path from the root of the current drive, or relative to
                // another drive's directory: not resolved here.
                return None;
            } else {
                cwd?.join(path)
            }
        };
        physical_path(&path, follow)
    }

    fn resolve(&self, word: &ShellWord, dialect: ShellDialect, cwd: Option<&Path>) -> Resolved {
        // A brace list stands for several words, each of which may lie
        // anywhere.
        if word.expands
            || word.brace
            || self
                .placeholders
                .iter()
                .any(|placeholder| !placeholder.is_empty() && word.text.contains(placeholder))
        {
            return Resolved::Unresolved;
        }
        if word.glob {
            return self.resolve_pattern(word, dialect, cwd);
        }
        if word.tilde
            && dialect != ShellDialect::Cmd
            && !(word.text == "~" || word.text.starts_with("~/") || word.text.starts_with("~\\"))
        {
            // `~user`.
            return Resolved::Unresolved;
        }
        if dialect != ShellDialect::Posix && !cfg!(windows) && is_windows_absolute(&word.text) {
            return Resolved::Outside;
        }
        let Some(path) = self.path_of(word, dialect, cwd) else {
            return Resolved::Unresolved;
        };
        if self.inside(&path) {
            Resolved::Inside(DeletionTarget::Path(path))
        } else {
            Resolved::Outside
        }
    }

    /// A wildcard target: the directory before the first wildcard must be
    /// inside the workspace, and the rest must not climb out of it.
    fn resolve_pattern(
        &self,
        word: &ShellWord,
        dialect: ShellDialect,
        cwd: Option<&Path>,
    ) -> Resolved {
        let Some(text) = host_path_text(&word.text, dialect) else {
            return Resolved::Unresolved;
        };
        let separators: &[char] = &['/', std::path::MAIN_SEPARATOR];
        let components = text.split(separators).collect::<Vec<_>>();
        let Some(first_wildcard) = components
            .iter()
            .position(|component| component.contains(['*', '?', '[']))
        else {
            return Resolved::Unresolved;
        };
        let mut pattern = components[first_wildcard..]
            .iter()
            .filter(|component| !component.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join("/");
        if pattern.split('/').any(|component| component == "..") {
            return Resolved::Unresolved;
        }
        if text.ends_with(separators) {
            pattern.push('/');
        }
        let base_text = components[..first_wildcard].join("/");
        let base_word = ShellWord {
            text: if base_text.is_empty() {
                if text.starts_with(separators) {
                    "/".into()
                } else {
                    "./".into()
                }
            } else {
                format!("{base_text}/")
            },
            tilde: word.tilde,
            ..ShellWord::default()
        };
        if dialect != ShellDialect::Posix && !cfg!(windows) && is_windows_absolute(&base_word.text)
        {
            return Resolved::Outside;
        }
        let Some(base) = self.path_of(&base_word, dialect, cwd) else {
            return Resolved::Unresolved;
        };
        if !self.inside(&base) {
            return Resolved::Outside;
        }
        // What it matches must stay below the base.
        match expand_pattern(&base, &pattern) {
            Ok(_) => Resolved::Inside(DeletionTarget::Pattern { base, pattern }),
            Err(_) => Resolved::Unresolved,
        }
    }

    fn inside(&self, path: &Path) -> bool {
        self.roots
            .iter()
            .any(|root| orca_platform::fs::path_starts_with(path, root))
    }
}

/// What [`skip_prefixes`] found before the program.
struct Prefixes {
    /// Where the program is.
    program: usize,
    /// The folders a wrapper moves to before it runs the program
    /// (`env -C dir`, `sudo -D dir`), in order.
    directories: Vec<ShellWord>,
    /// An `env -S` split string and the words its option takes up. When
    /// there is one, `program` is where the option starts.
    split_string: Option<(std::ops::Range<usize>, ShellWord)>,
}

/// Skips assignments, shell keywords, function heads, and wrappers that
/// run the program after them (`sudo`, `env`, `nohup`, …), up to the
/// program or an `env -S` split string.
fn skip_prefixes(words: &[ShellWord], dialect: ShellDialect) -> Prefixes {
    let mut index = 0;
    let mut directories = Vec::new();
    while let Some(word) = words.get(index) {
        let text = word.text.as_str();
        let lower = text.to_ascii_lowercase();
        if dialect == ShellDialect::Posix && crate::shell_words::assignment_name(text).is_some() {
            index += 1;
            continue;
        }
        match lower.as_str() {
            "!" | "{" | "}" | "then" | "do" | "else" | "elif" | "if" | "while" | "until"
                if dialect == ShellDialect::Posix =>
            {
                index += 1;
            }
            // `function name { …; }`: the body follows the name.
            "function" if dialect == ShellDialect::Posix => index += 2,
            "call" | "@" if dialect == ShellDialect::Cmd => index += 1,
            "." | "&" if dialect == ShellDialect::PowerShell => index += 1,
            "command" | "builtin" | "exec" | "nohup" | "time" | "setsid" => {
                index += 1;
                while words
                    .get(index)
                    .is_some_and(|word| word.text.starts_with('-'))
                {
                    index += 1;
                }
            }
            "sudo" | "doas" | "nice" | "timeout" | "stdbuf" | "ionice" => {
                index += 1;
                // The options of each wrapper that take a value as the next word.
                let with_value: &[&str] = match lower.as_str() {
                    "sudo" => &[
                        "-u",
                        "-g",
                        "-C",
                        "-D",
                        "-p",
                        "-r",
                        "-R",
                        "-t",
                        "-U",
                        "-T",
                        "--user",
                        "--group",
                        "--chdir",
                        "--chroot",
                        "--prompt",
                        "--role",
                        "--type",
                        "--other-user",
                        "--command-timeout",
                        "--close-from",
                    ],
                    "doas" => &["-u", "-C"],
                    "nice" => &["-n", "--adjustment"],
                    "timeout" => &["-s", "-k", "--signal", "--kill-after"],
                    "stdbuf" => &["-i", "-o", "-e"],
                    _ => &[
                        "-c",
                        "-n",
                        "-p",
                        "-P",
                        "-u",
                        "--class",
                        "--classdata",
                        "--pid",
                    ],
                };
                while let Some(word) = words.get(index) {
                    if lower == "sudo"
                        && let Some(directory) = option_value(words, index, "-D", "--chdir")
                    {
                        directories.push(directory);
                    }
                    if with_value.contains(&word.text.as_str()) {
                        index += 2;
                    } else if word.text.starts_with('-') {
                        index += 1;
                    } else {
                        break;
                    }
                }
                // `timeout` takes a duration before the program.
                if lower == "timeout"
                    && words
                        .get(index)
                        .is_some_and(|word| word.text.starts_with(|c: char| c.is_ascii_digit()))
                {
                    index += 1;
                }
            }
            "env" => {
                index += 1;
                while let Some(word) = words.get(index) {
                    if let Some(split_string) = env_split_string(words, index) {
                        return Prefixes {
                            program: index,
                            directories,
                            split_string: Some(split_string),
                        };
                    }
                    if let Some(directory) = option_value(words, index, "-C", "--chdir") {
                        directories.push(directory);
                    }
                    if matches!(word.text.as_str(), "-u" | "--unset" | "-C" | "--chdir") {
                        index += 2;
                    } else if word.text.starts_with('-')
                        || crate::shell_words::assignment_name(&word.text).is_some()
                    {
                        index += 1;
                    } else {
                        break;
                    }
                }
            }
            _ => break,
        }
    }
    Prefixes {
        program: index,
        directories,
        split_string: None,
    }
}

/// The split string of `env` at `words[index]`, with the words it takes up:
/// `-S string`, `-Sstring`, `--split-string string`, `--split-string=string`,
/// or `-S` closing a group of options without a value (`-iS string`).
fn env_split_string(
    words: &[ShellWord],
    index: usize,
) -> Option<(std::ops::Range<usize>, ShellWord)> {
    let word = words.get(index)?;
    let text = word.text.as_str();
    let attached = |value: &str| {
        Some((
            index..index + 1,
            ShellWord {
                text: value.to_string(),
                ..word.clone()
            },
        ))
    };
    if text == "--split-string" {
        return Some((index..index + 2, words.get(index + 1)?.clone()));
    }
    if let Some(value) = text.strip_prefix("--split-string=") {
        return attached(value);
    }
    let group = text
        .strip_prefix('-')
        .filter(|group| !group.starts_with('-'))?;
    let (flags, value) = group.split_once('S')?;
    if !flags.chars().all(|flag| matches!(flag, 'i' | '0' | 'v')) {
        return None;
    }
    if value.is_empty() {
        Some((index..index + 2, words.get(index + 1)?.clone()))
    } else {
        attached(value)
    }
}

/// The value of the option at `words[index]` when it is `short` or `long`:
/// `-C dir`, `-Cdir`, `--chdir dir`, or `--chdir=dir`.
fn option_value(words: &[ShellWord], index: usize, short: &str, long: &str) -> Option<ShellWord> {
    let word = words.get(index)?;
    let text = word.text.as_str();
    if text == short || text == long {
        return words.get(index + 1).cloned();
    }
    let value = text
        .strip_prefix(long)
        .and_then(|rest| rest.strip_prefix('='))
        .or_else(|| text.strip_prefix(short).filter(|_| !text.starts_with("--")))?;
    Some(ShellWord {
        text: value.to_string(),
        ..word.clone()
    })
}

/// Whether this host's volumes usually ignore case, so `RM` runs `rm`.
const CASE_INSENSITIVE_HOST: bool = cfg!(windows) || cfg!(target_os = "macos");

/// The program a command runs: its file name, lowercased without a Windows
/// executable suffix. Only sh on a host whose volumes keep case (Unix other
/// than macOS) keeps the name as written.
fn program_name(text: &str, dialect: ShellDialect) -> String {
    program_name_on_host(text, dialect, CASE_INSENSITIVE_HOST)
}

fn program_name_on_host(text: &str, dialect: ShellDialect, case_insensitive: bool) -> String {
    let name = text
        .rsplit(|character| {
            character == '/' || (dialect != ShellDialect::Posix && character == '\\')
        })
        .next()
        .unwrap_or(text);
    let name = if dialect == ShellDialect::Posix && !case_insensitive {
        name.to_string()
    } else {
        name.to_ascii_lowercase()
    };
    [".exe", ".com", ".cmd", ".bat"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .map(str::to_string)
        .unwrap_or(name)
}

fn shown_command(program: &str, arguments: &[ShellWord]) -> String {
    let mut shown = program.to_string();
    for argument in arguments {
        shown.push(' ');
        shown.push_str(&argument.text);
    }
    shorten(shown)
}

fn shorten(text: String) -> String {
    if text.chars().count() <= MAX_SHOWN_CHARS {
        return text;
    }
    let mut short = text.chars().take(MAX_SHOWN_CHARS - 1).collect::<String>();
    short.push('…');
    short
}

fn joined(arguments: &[ShellWord]) -> String {
    arguments
        .iter()
        .map(|argument| argument.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn positionals(arguments: &[ShellWord]) -> Vec<&str> {
    arguments
        .iter()
        .map(|argument| argument.text.as_str())
        .filter(|argument| !argument.starts_with('-'))
        .collect()
}

fn first_positional(arguments: &[ShellWord]) -> Option<&str> {
    positionals(arguments).into_iter().next()
}

fn has_word(arguments: &[ShellWord], word: &str) -> bool {
    arguments.iter().any(|argument| argument.text == word)
}

/// `rm`'s operands: every word after `--`, and every word before it that is
/// not an option.
fn posix_delete_targets(arguments: &[ShellWord]) -> Vec<ShellWord> {
    let mut targets = Vec::new();
    let mut options_ended = false;
    for argument in arguments {
        if !options_ended && argument.text == "--" {
            options_ended = true;
        } else if options_ended || !(argument.text.starts_with('-') && argument.text.len() > 1) {
            targets.push(argument.clone());
        }
    }
    targets
}

/// `Remove-Item`'s paths, or `None` for `-WhatIf`, which deletes nothing.
fn powershell_delete_targets(arguments: &[ShellWord]) -> Option<Vec<ShellWord>> {
    let mut targets = Vec::new();
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        index += 1;
        let Some(parameter) = argument
            .text
            .strip_prefix('-')
            .filter(|name| !name.is_empty())
        else {
            targets.push(argument.clone());
            continue;
        };
        let (name, inline) = match parameter.split_once(':') {
            Some((name, value)) => (name.to_ascii_lowercase(), Some(value)),
            None => (parameter.to_ascii_lowercase(), None),
        };
        let abbreviates =
            |full: &str, shortest: usize| name.len() >= shortest && full.starts_with(&name);
        if abbreviates("whatif", 2) {
            return None;
        }
        let path = abbreviates("path", 1) || abbreviates("literalpath", 1);
        let takes_value = path
            || ["include", "exclude", "filter", "credential", "stream"]
                .iter()
                .any(|full| abbreviates(full, 3));
        if !takes_value {
            continue;
        }
        let value = match inline {
            Some(value) => Some(ShellWord {
                text: value.to_string(),
                ..argument.clone()
            }),
            None => {
                index += 1;
                arguments.get(index - 1).cloned()
            }
        };
        if path {
            targets.extend(value);
        }
    }
    Some(targets)
}

/// Whether a cmd command has the switch `/name`, alone or joined with
/// others (`/s/q`).
fn has_cmd_switch(arguments: &[ShellWord], name: &str) -> bool {
    arguments.iter().any(|argument| {
        argument.text.starts_with('/')
            && argument
                .text
                .split('/')
                .skip(1)
                .any(|switch| switch.eq_ignore_ascii_case(name))
    })
}

/// cmd reads `rd/s/q` as `rd /s/q`: splits the switches off a built-in
/// command's name at `words[start]`.
fn split_cmd_switches(words: &mut Vec<ShellWord>, start: usize) {
    let Some(word) = words.get(start) else {
        return;
    };
    let Some((name, switches)) = word.text.split_once('/') else {
        return;
    };
    if !["rd", "rmdir", "del", "erase", "cd", "chdir"]
        .iter()
        .any(|builtin| name.eq_ignore_ascii_case(builtin))
    {
        return;
    }
    let switches = ShellWord {
        text: format!("/{switches}"),
        ..word.clone()
    };
    words[start].text = name.to_string();
    words.insert(start + 1, switches);
}

/// Whether a Go-style boolean flag is set: `-name`, `--name`, or
/// `-name=true`.
fn has_go_flag(arguments: &[ShellWord], name: &str) -> bool {
    arguments.iter().any(|argument| {
        let Some(flag) = argument
            .text
            .strip_prefix("--")
            .or_else(|| argument.text.strip_prefix('-'))
        else {
            return false;
        };
        match flag.split_once('=') {
            None => flag == name,
            Some((flag, value)) => {
                flag == name && matches!(value, "1" | "t" | "T" | "true" | "TRUE" | "True")
            }
        }
    })
}

/// cmd's operands: the words that are not `/switches`.
fn cmd_targets(arguments: &[ShellWord]) -> Vec<ShellWord> {
    arguments
        .iter()
        .filter(|argument| !argument.text.starts_with('/'))
        .cloned()
        .collect()
}

/// Whether a `find` deletes what it finds.
fn find_deletes(arguments: &[ShellWord]) -> bool {
    arguments
        .iter()
        .enumerate()
        .any(|(index, argument)| match argument.text.as_str() {
            "-delete" => true,
            "-exec" | "-execdir" | "-ok" | "-okdir" => arguments
                .get(index + 1)
                .is_some_and(|program| deletes(&program_name(&program.text, ShellDialect::Posix))),
            _ => false,
        })
}

/// Whether an `xargs` runs a deletion.
fn xargs_deletes(arguments: &[ShellWord]) -> bool {
    xargs_program(arguments).is_some_and(|(index, _)| {
        deletes(&program_name(&arguments[index].text, ShellDialect::Posix))
    })
}

/// Where the program an `xargs` runs starts, and the text it replaces with
/// each input (`-I`, `-J`, `-i`, `--replace`).
fn xargs_program(arguments: &[ShellWord]) -> Option<(usize, Option<String>)> {
    const WITH_VALUE: &[&str] = &[
        "-I",
        "-J",
        "-R",
        "-S",
        "-L",
        "-n",
        "-P",
        "-s",
        "-d",
        "-E",
        "-a",
        "--arg-file",
        "--delimiter",
        "--max-args",
        "--max-procs",
    ];
    let mut index = 0;
    let mut placeholder = None;
    while let Some(argument) = arguments.get(index) {
        let text = argument.text.as_str();
        if matches!(text, "-I" | "-J") {
            placeholder = arguments.get(index + 1).map(|value| value.text.clone());
        } else if let Some(value) = text.strip_prefix("--replace") {
            placeholder = Some(value.strip_prefix('=').unwrap_or("{}").to_string());
        } else if let Some(value) = text.strip_prefix("-i") {
            placeholder = Some(if value.is_empty() { "{}" } else { value }.to_string());
        }
        if WITH_VALUE.contains(&text) {
            index += 2;
        } else if text.starts_with('-') {
            index += 1;
        } else {
            return Some((index, placeholder));
        }
    }
    None
}

/// The script of `xargs … sh -c 'script'`, with the text xargs replaces in
/// it.
fn xargs_shell_script(arguments: &[ShellWord]) -> Option<(String, Option<String>)> {
    let (index, placeholder) = xargs_program(arguments)?;
    if !is_posix_shell(&program_name(&arguments[index].text, ShellDialect::Posix)) {
        return None;
    }
    match posix_shell_runs(&arguments[index + 1..]) {
        ShellRuns::Script(script) => Some((script, placeholder)),
        _ => None,
    }
}

/// The scripts `find … -exec sh -c 'script' … ;` runs, each with whether it
/// runs in find's folder (`-exec`, `-ok`) rather than in the folder of what
/// it found (`-execdir`, `-okdir`).
fn find_shell_scripts(arguments: &[ShellWord]) -> Vec<(String, bool)> {
    let mut scripts = Vec::new();
    for (index, argument) in arguments.iter().enumerate() {
        let in_cwd = match argument.text.as_str() {
            "-exec" | "-ok" => true,
            "-execdir" | "-okdir" => false,
            _ => continue,
        };
        let command = &arguments[index + 1..];
        let end = command
            .iter()
            .position(|word| matches!(word.text.as_str(), ";" | "+"))
            .unwrap_or(command.len());
        let Some((program, rest)) = command[..end].split_first() else {
            continue;
        };
        if is_posix_shell(&program_name(&program.text, ShellDialect::Posix))
            && let ShellRuns::Script(script) = posix_shell_runs(rest)
        {
            scripts.push((script, in_cwd));
        }
    }
    scripts
}

/// The script of `su -c 'script'`, and whether it runs in a login shell
/// (`-`, `-l`), which starts in the user's home.
fn su_script(arguments: &[ShellWord]) -> Option<(String, bool)> {
    let mut login = false;
    let mut script = None;
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        index += 1;
        let text = argument.text.as_str();
        match text {
            "-" | "-l" | "--login" => login = true,
            "-c" | "--command" | "--session-command" => {
                script = arguments.get(index).map(|value| value.text.clone());
                index += 1;
            }
            "-s"
            | "--shell"
            | "-g"
            | "--group"
            | "-G"
            | "--supp-group"
            | "-w"
            | "--whitelist-environment" => index += 1,
            _ => {
                if let Some(value) = text
                    .strip_prefix("--command=")
                    .or_else(|| text.strip_prefix("--session-command="))
                {
                    script = Some(value.to_string());
                } else if let Some(group) = text
                    .strip_prefix('-')
                    .filter(|group| !group.starts_with('-'))
                {
                    // A group of short options: `c` takes the rest or the
                    // next word.
                    login |= group
                        .split('c')
                        .next()
                        .is_some_and(|before| before.contains('l'));
                    if let Some((_, rest)) = group.split_once('c') {
                        if rest.is_empty() {
                            script = arguments.get(index).map(|value| value.text.clone());
                            index += 1;
                        } else {
                            script = Some(rest.to_string());
                        }
                    }
                }
            }
        }
    }
    script.map(|script| (script, login))
}

fn is_posix_shell(program: &str) -> bool {
    matches!(program, "sh" | "bash" | "zsh" | "dash" | "ksh")
}

fn deletes(program: &str) -> bool {
    matches!(program, "rm" | "rmdir" | "unlink" | "shred")
}

/// What a `sh`, `bash`, `zsh`, `dash` or `ksh` call runs.
enum ShellRuns {
    /// The script of `-c 'script'`.
    Script(String),
    /// A script file, which Risso does not read.
    File,
    /// What it reads on its input: no script file was named, or `-s`.
    Input,
}

/// Reads a POSIX shell's options the way the shell does: `-o`, `-O`, `+o`
/// and `+O` take the next word, also at the end of a group such as `-euo`,
/// and `-c` takes the first word after the options as its script.
fn posix_shell_runs(arguments: &[ShellWord]) -> ShellRuns {
    let mut index = 0;
    let mut command = false;
    let mut input = false;
    while let Some(argument) = arguments.get(index) {
        let text = argument.text.as_str();
        if text == "--" || text == "-" {
            index += 1;
            break;
        }
        if let Some(long) = text.strip_prefix("--") {
            index += 1 + usize::from(matches!(long, "rcfile" | "init-file"));
            continue;
        }
        let Some(group) = text
            .strip_prefix('-')
            .or_else(|| text.strip_prefix('+'))
            .filter(|group| !group.is_empty())
        else {
            break;
        };
        if text.starts_with('-') {
            command |= group.contains('c');
            input |= group.contains('s');
        }
        index += 1 + group
            .chars()
            .filter(|option| matches!(option, 'o' | 'O'))
            .count();
    }
    let first = arguments.get(index).map(|argument| argument.text.clone());
    match first {
        Some(script) if command => ShellRuns::Script(script),
        // `-c` without a script fails before it runs anything.
        _ if command => ShellRuns::File,
        Some(_) if !input => ShellRuns::File,
        _ => ShellRuns::Input,
    }
}

/// The script of `powershell -Command …`: everything after the option.
fn powershell_script(arguments: &[ShellWord]) -> Option<String> {
    let index = arguments.iter().position(|argument| {
        let lower = argument.text.to_ascii_lowercase();
        lower.len() >= 2 && "-command".starts_with(&lower)
    })?;
    Some(joined(&arguments[index + 1..]))
}

/// The script of `cmd /c …`: everything after the switch.
fn cmd_script(arguments: &[ShellWord]) -> Option<String> {
    let index = arguments.iter().position(|argument| {
        argument.text.eq_ignore_ascii_case("/c") || argument.text.eq_ignore_ascii_case("/k")
    })?;
    Some(joined(&arguments[index + 1..]))
}

/// The word of a `git checkout` or `git switch` that makes it throw away
/// uncommitted changes: `--<long>` for one of `longs`, or `-f` in a group of
/// short options before one that takes the rest as its value (`with_value`,
/// as in `-bfix`).
fn forcing_word<'w>(rest: &[&'w str], longs: &[&str], with_value: &[char]) -> Option<&'w str> {
    rest.iter()
        .copied()
        .find(|word| match word.strip_prefix("--") {
            Some(long) => longs.contains(&long),
            None => word.strip_prefix('-').is_some_and(|short| {
                short
                    .chars()
                    .take_while(|option| !with_value.contains(option))
                    .any(|option| option == 'f')
            }),
        })
}

/// The irreversible part of a git command run in `cwd`, with the command to
/// show.
fn git(arguments: &[ShellWord], cwd: Option<&Path>) -> Option<(IrreversibleKind, String)> {
    const WITH_VALUE: &[&str] = &[
        "-C",
        "-c",
        "--git-dir",
        "--work-tree",
        "--namespace",
        "--exec-path",
        "--config-env",
        "--super-prefix",
        "--attr-source",
    ];
    let words = arguments
        .iter()
        .map(|argument| argument.text.as_str())
        .collect::<Vec<_>>();
    let mut index = 0;
    // `-C dir` moves where git runs, one after another.
    let mut git_cwd = cwd.map(Path::to_path_buf);
    while let Some(word) = words.get(index) {
        if !word.starts_with('-') {
            break;
        }
        if *word == "-C" {
            git_cwd = match arguments.get(index + 1) {
                Some(directory) if !directory.expands && !directory.glob && !directory.brace => {
                    git_cwd.map(|cwd| cwd.join(&directory.text))
                }
                _ => None,
            };
        }
        index += if WITH_VALUE.contains(word) { 2 } else { 1 };
    }
    let subcommand = *words.get(index)?;
    let rest = &words[index + 1..];
    let shown = |part: &str| shorten(format!("git {subcommand} {part}"));
    let option = |long: &str, short: char| {
        rest.iter().copied().find(|word| {
            word.split('=').next() == Some(long)
                || (word.starts_with('-') && !word.starts_with("--") && word.contains(short))
        })
    };
    let dry_run = || option("--dry-run", 'n').is_some();
    match subcommand {
        "reset" if rest.contains(&"--hard") => {
            Some((IrreversibleKind::DiscardChanges, shown("--hard")))
        }
        "checkout" => {
            if let Some(separator) = rest.iter().position(|word| *word == "--")
                && separator + 1 < rest.len()
            {
                return Some((
                    IrreversibleKind::DiscardChanges,
                    shown(&rest[separator..].join(" ")),
                ));
            }
            if rest.contains(&".") {
                return Some((IrreversibleKind::DiscardChanges, shown(".")));
            }
            if let Some(list) = rest
                .iter()
                .find(|word| word.starts_with("--pathspec-from-file"))
            {
                return Some((IrreversibleKind::DiscardChanges, shown(list)));
            }
            // `-f` switches over uncommitted changes, throwing them away.
            if let Some(force) = forcing_word(rest, &["force"], &['b', 'B']) {
                return Some((IrreversibleKind::DiscardChanges, shown(force)));
            }
            // A new or detached branch is not a path.
            if rest.iter().any(|word| {
                matches!(*word, "--orphan" | "--detach")
                    || (word.starts_with('-')
                        && !word.starts_with("--")
                        && word.contains(['b', 'B']))
            }) {
                return None;
            }
            // Without `--`, git reads the words after a commit as paths, and
            // a lone word naming a file or folder as a path too.
            let positionals = rest
                .iter()
                .copied()
                .filter(|word| !word.starts_with('-'))
                .collect::<Vec<_>>();
            let path = match positionals.as_slice() {
                [] => None,
                [_, paths @ ..] if !paths.is_empty() => Some(paths.join(" ")),
                [only] => match &git_cwd {
                    Some(cwd) => std::fs::symlink_metadata(cwd.join(only))
                        .is_ok()
                        .then(|| only.to_string()),
                    None => None,
                },
                _ => None,
            };
            path.map(|path| (IrreversibleKind::DiscardChanges, shown(&path)))
        }
        "switch" => forcing_word(rest, &["discard-changes", "force"], &['c', 'C'])
            .map(|force| (IrreversibleKind::DiscardChanges, shown(force))),
        "restore" => {
            let staged = option("--staged", 'S').is_some();
            let worktree = option("--worktree", 'W').is_some();
            (!staged || worktree)
                .then(|| (IrreversibleKind::DiscardChanges, shown(&rest.join(" "))))
        }
        "clean" => {
            let force = option("--force", 'f')?;
            (!dry_run()).then(|| (IrreversibleKind::CleanUntracked, shown(force)))
        }
        "stash" => match rest.iter().copied().find(|word| !word.starts_with('-')) {
            Some(verb @ ("drop" | "clear")) => Some((IrreversibleKind::DropStash, shown(verb))),
            _ => None,
        },
        "push" => {
            if dry_run() {
                return None;
            }
            if let Some(force) = option("--force", 'f').or_else(|| {
                rest.iter()
                    .copied()
                    .find(|word| word.split('=').next() == Some("--force-with-lease"))
            }) {
                return Some((IrreversibleKind::ForcePush, shown(force)));
            }
            if rest.contains(&"--mirror") {
                return Some((IrreversibleKind::MirrorPush, shown("--mirror")));
            }
            if let Some(delete) = option("--delete", 'd') {
                return Some((IrreversibleKind::DeleteRemoteRef, shown(delete)));
            }
            // `-o <option>` and `--push-option <option>` take a value.
            let mut positionals = Vec::new();
            let mut skip = false;
            for word in rest {
                if std::mem::take(&mut skip) {
                    continue;
                }
                if matches!(
                    *word,
                    "-o" | "--push-option" | "--repo" | "--receive-pack" | "--exec"
                ) {
                    skip = true;
                } else if !word.starts_with('-') {
                    positionals.push(*word);
                }
            }
            positionals.iter().skip(1).find_map(|refspec| {
                if refspec.starts_with('+') {
                    Some((IrreversibleKind::ForcePush, shown(refspec)))
                } else if refspec.starts_with(':') {
                    Some((IrreversibleKind::DeleteRemoteRef, shown(refspec)))
                } else {
                    None
                }
            })
        }
        _ => None,
    }
}

/// `text` as a path on this host: on a host that is not Windows, a Windows
/// shell's backslashes become slashes.
fn host_path_text(text: &str, dialect: ShellDialect) -> Option<String> {
    if dialect != ShellDialect::Posix && !cfg!(windows) {
        Some(text.replace('\\', "/"))
    } else {
        Some(text.to_string())
    }
}

/// `C:…`.
fn has_drive_prefix(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// A Windows path that names a drive, a share, or the root of the current
/// drive, read on a host that is not Windows. A path starting with `/` is
/// read as a path on this host.
fn is_windows_absolute(text: &str) -> bool {
    has_drive_prefix(text) || text.starts_with('\\')
}

/// The entry `path` names, with every link in its folders resolved; the last
/// name is resolved too when `follow` is set (a trailing separator). Names
/// below a missing folder are taken as written.
fn physical_path(path: &Path, follow: bool) -> Option<PathBuf> {
    use std::path::Component;
    let components = path.components().collect::<Vec<_>>();
    let last = components
        .iter()
        .rposition(|component| matches!(component, Component::Normal(_)));
    let mut current = PathBuf::new();
    let mut exists = true;
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(_) | Component::RootDir => current.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if exists {
                    current = current.join("..").canonicalize().ok()?;
                } else {
                    current.pop();
                }
            }
            Component::Normal(name) => {
                current.push(name);
                if !exists {
                    continue;
                }
                match std::fs::symlink_metadata(&current) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        if Some(index) != last || follow {
                            current = current.canonicalize().ok()?;
                        }
                    }
                    Ok(_) => {}
                    Err(_) => exists = false,
                }
            }
        }
    }
    Some(current)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{CommandScope, IrreversibleKind, assess};
    use crate::shell_words::ShellDialect;

    /// What a deletion at `/srv/x` is for a POSIX shell: outside the
    /// workspace; on Windows, where the shell's `/` is a folder of its own,
    /// such as Git's, Risso cannot tell where it is.
    const AT_THE_ROOT: IrreversibleKind = if cfg!(windows) {
        IrreversibleKind::DeleteUnresolved
    } else {
        IrreversibleKind::DeleteOutside
    };

    /// `path` as a POSIX shell takes it, on Windows too: `C:/Users/me`.
    fn posix_text(path: &Path) -> String {
        let text = path.display().to_string();
        if cfg!(windows) {
            text.trim_start_matches(r"\\?\").replace('\\', "/")
        } else {
            text
        }
    }

    struct Workspace {
        _root: tempfile::TempDir,
        _home: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
    }

    fn workspace() -> Workspace {
        let root_dir = tempfile::tempdir().unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        let root = root_dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("notes.txt"), "new").unwrap();
        Workspace {
            home: home_dir.path().canonicalize().unwrap(),
            root,
            _root: root_dir,
            _home: home_dir,
        }
    }

    fn kinds(
        workspace: &Workspace,
        cwd: &Path,
        command: &str,
        dialect: ShellDialect,
    ) -> Vec<IrreversibleKind> {
        let roots = [workspace.root.clone()];
        assess(
            command,
            dialect,
            &CommandScope {
                cwd,
                roots: &roots,
                home: Some(&workspace.home),
            },
        )
        .irreversible
        .into_iter()
        .map(|irreversible| irreversible.kind)
        .collect()
    }

    /// The cases whose kinds differ from the expected ones, so one run shows
    /// every miss.
    fn mismatches(
        workspace: &Workspace,
        cwd: &Path,
        cases: Vec<(ShellDialect, String, Vec<IrreversibleKind>)>,
    ) -> Vec<String> {
        cases
            .into_iter()
            .filter_map(|(dialect, command, expected)| {
                let actual = kinds(workspace, cwd, &command, dialect);
                (actual != expected).then(|| {
                    format!("{dialect:?}: {command:?} gave {actual:?}, expected {expected:?}")
                })
            })
            .collect()
    }

    #[test]
    fn irreversible_commands_are_caught_and_ordinary_ones_are_not() {
        use IrreversibleKind::*;
        use ShellDialect::{Cmd, Posix, PowerShell};
        let workspace = workspace();
        let outside = posix_text(&workspace.home.join("project"));
        let caught: Vec<(ShellDialect, String, IrreversibleKind)> = vec![
            (Posix, "rm -rf ~/x".into(), DeleteOutside),
            (Posix, format!("rm -rf {outside}"), DeleteOutside),
            (Posix, "rm -rf ../sibling".into(), DeleteOutside),
            (Posix, "rm -r src/../../sibling".into(), DeleteOutside),
            (Posix, "rmdir /tmp/empty".into(), AT_THE_ROOT),
            (Posix, "unlink /etc/hosts".into(), AT_THE_ROOT),
            (Posix, "rm -rf \"$BUILD_DIR\"".into(), DeleteUnresolved),
            (Posix, "rm -rf $(cat list)".into(), DeleteUnresolved),
            (Posix, "rm -f `ls`".into(), DeleteUnresolved),
            (Posix, "rm -rf ~other/x".into(), DeleteUnresolved),
            (Posix, "rm -rf ../*".into(), DeleteOutside),
            (Posix, "rm -rf */../../x".into(), DeleteUnresolved),
            (Posix, "cd .. && rm -rf sibling".into(), DeleteOutside),
            (Posix, "cd \"$X\" && rm -rf build".into(), DeleteUnresolved),
            (Posix, "sudo rm -rf /var/lib/x".into(), AT_THE_ROOT),
            (
                Posix,
                "env A=1 nohup time rm -rf /opt/x".into(),
                AT_THE_ROOT,
            ),
            (Posix, "command rm -- -/x /srv".into(), AT_THE_ROOT),
            (Posix, "cargo build; rm -rf /srv/data".into(), AT_THE_ROOT),
            (
                Posix,
                "true && rm -rf /srv/data || echo no".into(),
                AT_THE_ROOT,
            ),
            (Posix, "ls | xargs rm".into(), HiddenDelete),
            (Posix, "find . -name '*.o' -delete".into(), HiddenDelete),
            (Posix, "find . -type f -exec rm {} +".into(), HiddenDelete),
            (Posix, "shred -u secrets.txt".into(), Shred),
            (Posix, "sh -c 'rm -rf /srv/data'".into(), AT_THE_ROOT),
            (
                Posix,
                "bash -lc \"git push --force origin main\"".into(),
                ForcePush,
            ),
            (Posix, "echo $(git reset --hard)".into(), DiscardChanges),
            (Posix, "git reset --hard HEAD~1".into(), DiscardChanges),
            (Posix, "git -C sub reset --hard".into(), DiscardChanges),
            (Posix, "git checkout -- src/lib.rs".into(), DiscardChanges),
            (Posix, "git checkout HEAD -- .".into(), DiscardChanges),
            (Posix, "git checkout .".into(), DiscardChanges),
            (Posix, "git restore src/lib.rs".into(), DiscardChanges),
            (
                Posix,
                "git restore --staged --worktree .".into(),
                DiscardChanges,
            ),
            (Posix, "git clean -fd".into(), CleanUntracked),
            (Posix, "git clean --force -x".into(), CleanUntracked),
            (Posix, "git stash drop".into(), DropStash),
            (Posix, "git stash clear".into(), DropStash),
            (Posix, "git push --force origin main".into(), ForcePush),
            (Posix, "git push -f".into(), ForcePush),
            (Posix, "git push -uf origin main".into(), ForcePush),
            (
                Posix,
                "git push --force-with-lease=main origin main".into(),
                ForcePush,
            ),
            (Posix, "git push origin +main".into(), ForcePush),
            (Posix, "git push --mirror backup".into(), MirrorPush),
            (
                Posix,
                "git push origin --delete old".into(),
                DeleteRemoteRef,
            ),
            (Posix, "git push -d origin old".into(), DeleteRemoteRef),
            (Posix, "git push origin :old".into(), DeleteRemoteRef),
            (Posix, "dd if=/dev/zero of=/dev/sda bs=1M".into(), RawWrite),
            (Posix, "mkfs.ext4 /dev/sdb1".into(), EraseDisk),
            (Posix, "diskutil eraseDisk APFS X disk2".into(), EraseDisk),
            (
                Posix,
                "gh repo delete owner/repo --yes".into(),
                DeleteRepository,
            ),
            (Posix, "gh release delete v1.0".into(), DeleteRelease),
            (
                Posix,
                "kubectl -n prod delete pod web-1".into(),
                DeleteKubernetes,
            ),
            (
                Posix,
                "terraform destroy -auto-approve".into(),
                DestroyInfrastructure,
            ),
            (
                Posix,
                "terraform apply -destroy".into(),
                DestroyInfrastructure,
            ),
            (Posix, "aws s3 rm s3://bucket/key".into(), DeleteS3Objects),
            (
                Posix,
                "aws --profile p s3 rb s3://bucket --force".into(),
                DeleteS3Bucket,
            ),
            (
                PowerShell,
                "Remove-Item -Recurse -Force Z:\\shared\\x".into(),
                DeleteOutside,
            ),
            (PowerShell, "rm -r ..\\sibling".into(), DeleteOutside),
            (PowerShell, "del $env:TEMP\\x".into(), DeleteUnresolved),
            (PowerShell, "ri -Path ~\\x".into(), DeleteOutside),
            (
                PowerShell,
                "Get-ChildItem | ForEach-Object { Remove-Item $_ }".into(),
                DeleteUnresolved,
            ),
            (
                PowerShell,
                "Remove-Item -LiteralPath:\\\\server\\share\\x".into(),
                DeleteOutside,
            ),
            (PowerShell, "git push --force origin main".into(), ForcePush),
            (PowerShell, "Format-Volume -DriveLetter D".into(), EraseDisk),
            (
                PowerShell,
                "cmd /c \"rd /s /q Z:\\x\"".into(),
                DeleteOutside,
            ),
            (Cmd, "rd /s /q Z:\\x".into(), DeleteOutside),
            (Cmd, "rmdir /S ..\\sibling".into(), DeleteOutside),
            (Cmd, "del /f /q %TEMP%\\x".into(), DeleteUnresolved),
            (Cmd, "erase Z:\\x.txt".into(), DeleteOutside),
            (Cmd, "format D: /q".into(), EraseDisk),
            (Cmd, "git clean -fdx".into(), CleanUntracked),
        ];
        for (dialect, command, kind) in caught {
            assert_eq!(
                kinds(&workspace, &workspace.root, &command, dialect),
                [kind],
                "{dialect:?}: {command}"
            );
        }
        let ordinary: Vec<(ShellDialect, String)> = vec![
            (Posix, "rm -rf target/".into()),
            (Posix, "rm notes.txt".into()),
            (Posix, "rm -f does-not-exist.txt".into()),
            (Posix, format!("rm -rf {}/src", posix_text(&workspace.root))),
            (Posix, "rm -rf src/*.o build/*".into()),
            (Posix, "cd src && rm -rf gen".into()),
            (Posix, "git rm --cached notes.txt".into()),
            (Posix, "git reset --soft HEAD~1".into()),
            (Posix, "git reset HEAD notes.txt".into()),
            (Posix, "git push".into()),
            (Posix, "git push -u origin feature".into()),
            (Posix, "git push --force --dry-run".into()),
            (Posix, "git checkout main".into()),
            (Posix, "git checkout -b feature".into()),
            (Posix, "git restore --staged notes.txt".into()),
            (Posix, "git clean -n".into()),
            (Posix, "git clean -fn".into()),
            (Posix, "git stash".into()),
            (Posix, "git stash pop".into()),
            (Posix, "cargo clean".into()),
            (Posix, "echo rm -rf / && printf 'git push --force'".into()),
            (Posix, "find . -name '*.rs'".into()),
            (Posix, "dd if=/dev/zero bs=1 count=1".into()),
            (Posix, "kubectl get pods".into()),
            (Posix, "terraform plan".into()),
            (Posix, "aws s3 ls s3://bucket".into()),
            (Posix, "gh repo view".into()),
            (
                Posix,
                "cat > clean.sh <<'EOF'\nrm -rf \"$TMP\"\ngit push --force\nEOF".into(),
            ),
            (Posix, "format notes.txt".into()),
            (PowerShell, "Remove-Item -Recurse -Force target".into()),
            (PowerShell, "rm notes.txt".into()),
            (PowerShell, "Remove-Item Z:\\x -WhatIf".into()),
            (PowerShell, "Get-ChildItem src".into()),
            (Cmd, "del /q notes.txt".into()),
            (Cmd, "rd /s /q target".into()),
            (Cmd, "rd Z:\\empty".into()),
            (Cmd, "git status".into()),
        ];
        for (dialect, command) in ordinary {
            assert_eq!(
                kinds(&workspace, &workspace.root, &command, dialect),
                [],
                "{dialect:?}: {command}"
            );
        }
    }

    #[test]
    fn a_relative_target_follows_the_working_directory_and_its_links() {
        let workspace = workspace();
        let src = workspace.root.join("src");
        assert_eq!(
            kinds(&workspace, &src, "rm -rf ../target", ShellDialect::Posix),
            []
        );
        assert_eq!(
            kinds(&workspace, &src, "rm -rf ../../x", ShellDialect::Posix),
            [IrreversibleKind::DeleteOutside]
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&workspace.home, workspace.root.join("home-link")).unwrap();
            // The link itself is inside; what it points to is not.
            assert_eq!(
                kinds(
                    &workspace,
                    &workspace.root,
                    "rm home-link",
                    ShellDialect::Posix
                ),
                []
            );
            assert_eq!(
                kinds(
                    &workspace,
                    &workspace.root,
                    "rm -rf home-link/",
                    ShellDialect::Posix
                ),
                [IrreversibleKind::DeleteOutside]
            );
            assert_eq!(
                kinds(
                    &workspace,
                    &workspace.root,
                    "rm -rf home-link/x",
                    ShellDialect::Posix
                ),
                [IrreversibleKind::DeleteOutside]
            );
        }
    }

    #[test]
    fn in_workspace_deletions_are_listed_with_their_command() {
        use super::{Deletion, DeletionTarget};
        let workspace = workspace();
        let roots = [workspace.root.clone()];
        let assessment = assess(
            "rm -rf src build/*.o && git push",
            ShellDialect::Posix,
            &CommandScope {
                cwd: &workspace.root,
                roots: &roots,
                home: Some(&workspace.home),
            },
        );
        assert_eq!(assessment.irreversible, []);
        assert_eq!(
            assessment.deletions,
            [
                Deletion {
                    command: "rm -rf src build/*.o".into(),
                    written: "rm -rf src build/*.o".into(),
                    target: DeletionTarget::Path(workspace.root.join("src")),
                },
                Deletion {
                    command: "rm -rf src build/*.o".into(),
                    written: "rm -rf src build/*.o".into(),
                    target: DeletionTarget::Pattern {
                        base: workspace.root.join("build"),
                        pattern: "*.o".into(),
                    },
                },
            ]
        );
    }

    #[test]
    fn the_confirmation_and_the_denial_say_what_and_why() {
        let workspace = workspace();
        let roots = [workspace.root.clone()];
        let assessment = assess(
            "git push --force origin main",
            ShellDialect::Posix,
            &CommandScope {
                cwd: &workspace.root,
                roots: &roots,
                home: None,
            },
        );
        let [irreversible] = assessment.irreversible.as_slice() else {
            panic!("{assessment:?}");
        };
        assert_eq!(
            irreversible.confirmation(),
            "Irreversible: git push --force rewrites the remote branch."
        );
        assert_eq!(
            irreversible.denial(),
            "Denied: git push --force rewrites the remote branch, and nobody is here to confirm it. Do not retry it; push without --force, or tell the person what needs a force push."
        );
    }

    #[test]
    fn program_names_ignore_case_where_the_filesystem_does() {
        use super::program_name_on_host;
        use ShellDialect::{Cmd, Posix, PowerShell};
        // macOS and Windows volumes ignore case: `RM` runs rm.
        assert_eq!(program_name_on_host("RM", Posix, true), "rm");
        assert_eq!(program_name_on_host("/bin/GIT", Posix, true), "git");
        assert_eq!(
            program_name_on_host("Remove-Item", PowerShell, false),
            "remove-item"
        );
        assert_eq!(program_name_on_host("RD.EXE", Cmd, false), "rd");
        // Other Unix volumes keep case: `RM` is another program.
        assert_eq!(program_name_on_host("RM", Posix, false), "RM");
    }

    #[test]
    fn brace_lists_and_ansi_c_quotes_are_not_read_as_plain_paths() {
        use IrreversibleKind::*;
        use ShellDialect::Posix;
        let workspace = workspace();
        let failures = mismatches(
            &workspace,
            &workspace.root,
            vec![
                (
                    Posix,
                    "rm -rf {/srv/outside,x}".into(),
                    vec![DeleteUnresolved],
                ),
                (
                    Posix,
                    "rm -rf {..,.}/sibling".into(),
                    vec![DeleteUnresolved],
                ),
                (
                    Posix,
                    "rm -rf src/*.o build/{a,b}".into(),
                    vec![DeleteUnresolved],
                ),
                (Posix, "rm -rf x{1..3}".into(), vec![DeleteUnresolved]),
                (Posix, "rm -rf $'/srv/outside'".into(), vec![AT_THE_ROOT]),
                (Posix, "rm -rf $'\\x2fsrv'".into(), vec![AT_THE_ROOT]),
                (Posix, "rm -rf $'..'/sibling".into(), vec![DeleteOutside]),
                (Posix, "rm -rf \"$'..'\"/x".into(), vec![]),
                // Not a brace list: bash keeps these words as written.
                (Posix, "rm -f 'a{b,c}' x{} y{z}".into(), vec![]),
                (Posix, "rm -f $'notes.txt' $\"src\"".into(), vec![]),
            ],
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn a_nested_shell_script_is_read_past_options_and_from_a_heredoc() {
        use IrreversibleKind::*;
        use ShellDialect::Posix;
        let workspace = workspace();
        let failures = mismatches(
            &workspace,
            &workspace.root,
            vec![
                (
                    Posix,
                    "bash -o pipefail -c 'rm -rf /srv/x'".into(),
                    vec![AT_THE_ROOT],
                ),
                (
                    Posix,
                    "bash -euo pipefail -c 'rm -rf /srv/x'".into(),
                    vec![AT_THE_ROOT],
                ),
                (
                    Posix,
                    "bash -O extglob -c 'git push --force'".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "bash +o posix -ec 'git push --force'".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "bash <<'EOF'\nrm -rf /srv/x\nEOF".into(),
                    vec![AT_THE_ROOT],
                ),
                (
                    Posix,
                    "sh <<EOF\ngit push --force\nEOF".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "zsh <<-END\n\trm -rf /srv/x\n\tEND\necho done".into(),
                    vec![AT_THE_ROOT],
                ),
                (
                    Posix,
                    "bash -s <<\"EOF\"\nrm -rf /srv/x\nEOF".into(),
                    vec![AT_THE_ROOT],
                ),
                (Posix, "bash <<< 'rm -rf /srv/x'".into(), vec![AT_THE_ROOT]),
                // An unquoted heredoc runs its substitutions as it is read.
                (
                    Posix,
                    "cat <<EOF\n$(git push --force)\nEOF".into(),
                    vec![ForcePush],
                ),
                // Neither runs the heredoc as a script.
                (Posix, "cat <<'EOF'\nrm -rf /srv/x\nEOF".into(), vec![]),
                (Posix, "cat <<'EOF'\n$(rm -rf /srv/x)\nEOF".into(), vec![]),
                (
                    Posix,
                    "bash -c 'echo hi' <<'EOF'\nrm -rf /srv/x\nEOF".into(),
                    vec![],
                ),
                (Posix, "bash -o pipefail build.sh".into(), vec![]),
            ],
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn each_irreversible_part_keeps_the_command_it_was_written_in() {
        let workspace = workspace();
        let roots = [workspace.root.clone()];
        let written = |command: &str| {
            let assessment = assess(
                command,
                ShellDialect::Posix,
                &CommandScope {
                    cwd: &workspace.root,
                    roots: &roots,
                    home: Some(&workspace.home),
                },
            );
            assessment
                .irreversible
                .into_iter()
                .map(|part| part.written)
                .chain(assessment.deletions.into_iter().map(|part| part.written))
                .collect::<Vec<_>>()
        };
        // Each simple command of a line, with its prefixes.
        assert_eq!(
            written("cargo build && git push --force origin main"),
            ["git push --force origin main"]
        );
        assert_eq!(
            written("echo start; sudo rm -rf /srv/x"),
            ["sudo rm -rf /srv/x"]
        );
        assert_eq!(written("echo start; rm -rf src"), ["rm -rf src"]);
        // A line that is one command is kept as written.
        assert_eq!(
            written("git push --force origin 'main' 2>&1"),
            ["git push --force origin 'main' 2>&1"]
        );
        // A nested script's commands are their own.
        assert_eq!(
            written("bash -c 'git push --force'; rm -rf /srv/x"),
            ["git push --force", "rm -rf /srv/x"]
        );
    }

    #[test]
    fn functions_and_wrappers_are_read_through() {
        use IrreversibleKind::*;
        use ShellDialect::Posix;
        let workspace = workspace();
        let failures = mismatches(
            &workspace,
            &workspace.root,
            vec![
                (
                    Posix,
                    "function f { rm -rf /srv/x; }; f".into(),
                    vec![AT_THE_ROOT],
                ),
                (
                    Posix,
                    "function f() { git push --force; }".into(),
                    vec![ForcePush],
                ),
                (Posix, "f() { rm -rf /srv/x; }; f".into(), vec![AT_THE_ROOT]),
                (Posix, "f(){ rm -rf /srv/x;}".into(), vec![AT_THE_ROOT]),
                (
                    Posix,
                    "env -C .. rm -rf sibling".into(),
                    vec![DeleteOutside],
                ),
                (
                    Posix,
                    "env --chdir=.. rm -rf sibling".into(),
                    vec![DeleteOutside],
                ),
                (Posix, "env -C/usr rm -rf data".into(), vec![AT_THE_ROOT]),
                (Posix, "env -C src rm -rf gen".into(), vec![]),
                (Posix, "setsid rm -rf /srv/x".into(), vec![AT_THE_ROOT]),
                (Posix, "setsid -f git push --force".into(), vec![ForcePush]),
                (Posix, "su -c 'rm -rf /srv/x'".into(), vec![AT_THE_ROOT]),
                (
                    Posix,
                    "su - root -c 'git push --force'".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "su --command='rm -rf /srv/x' root".into(),
                    vec![AT_THE_ROOT],
                ),
                (Posix, "su -lc 'rm -rf /srv/x'".into(), vec![AT_THE_ROOT]),
                (Posix, "xargs -J % rm %".into(), vec![HiddenDelete]),
                (
                    Posix,
                    "xargs --replace rm -rf {}".into(),
                    vec![HiddenDelete],
                ),
                (Posix, "xargs -R 2 -J % rm -rf %".into(), vec![HiddenDelete]),
                (
                    Posix,
                    "xargs -I % sh -c 'rm -rf %'".into(),
                    vec![DeleteUnresolved],
                ),
                (
                    Posix,
                    "xargs sh -c 'git push --force \"$@\"' _".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "su - root -c 'rm -rf build'".into(),
                    vec![DeleteUnresolved],
                ),
                (Posix, "sudo -D / rm -rf srv".into(), vec![AT_THE_ROOT]),
                (
                    Posix,
                    "find . -exec sh -c 'rm -rf /srv/x' \\;".into(),
                    vec![AT_THE_ROOT],
                ),
                (
                    Posix,
                    "find . -name '*.tmp' -exec sh -c 'rm -f {}' \\;".into(),
                    vec![DeleteUnresolved],
                ),
                (
                    Posix,
                    "find . -execdir bash -c 'git push --force' \\;".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "find . -exec sh -c 'echo \"$1\"' _ {} \\;".into(),
                    vec![],
                ),
            ],
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn listed_forms_the_first_reading_missed_are_caught() {
        use IrreversibleKind::*;
        use ShellDialect::{Cmd, Posix, PowerShell};
        let workspace = workspace();
        let failures = mismatches(
            &workspace,
            &workspace.root,
            vec![
                (
                    PowerShell,
                    "Get-ChildItem *.log | Remove-Item".into(),
                    vec![DeleteUnresolved],
                ),
                (
                    PowerShell,
                    "ls | rm -Recurse -Force".into(),
                    vec![DeleteUnresolved],
                ),
                (PowerShell, "Remove-Item -WhatIf".into(), vec![]),
                (Cmd, "rd /s/q Z:\\x".into(), vec![DeleteOutside]),
                (Cmd, "rmdir /S/Q ..\\sibling".into(), vec![DeleteOutside]),
                (Cmd, "rd /q/s Z:\\x".into(), vec![DeleteOutside]),
                (Cmd, "rd/s/q Z:\\x".into(), vec![DeleteOutside]),
                (Cmd, "rd /s/q target".into(), vec![]),
                (Cmd, "rd /q Z:\\empty".into(), vec![]),
                (
                    Posix,
                    "terraform apply --destroy".into(),
                    vec![DestroyInfrastructure],
                ),
                (
                    Posix,
                    "terraform apply -destroy=true -auto-approve".into(),
                    vec![DestroyInfrastructure],
                ),
                (Posix, "terraform apply -destroy=false".into(), vec![]),
                (Posix, "git checkout notes.txt".into(), vec![DiscardChanges]),
                (Posix, "git checkout src".into(), vec![DiscardChanges]),
                (
                    Posix,
                    "git checkout HEAD~1 notes.txt".into(),
                    vec![DiscardChanges],
                ),
                (
                    Posix,
                    "git -C src checkout ../notes.txt".into(),
                    vec![DiscardChanges],
                ),
                (Posix, "git checkout main".into(), vec![]),
                (
                    Posix,
                    "git checkout --pathspec-from-file=list".into(),
                    vec![DiscardChanges],
                ),
                (
                    Posix,
                    "cd \"$X\" && git checkout HEAD a b".into(),
                    vec![DiscardChanges],
                ),
                (Posix, "cd \"$X\" && git checkout main".into(), vec![]),
                (Posix, "git checkout -b notes.txt".into(), vec![]),
                (Posix, "git checkout -B feature origin/main".into(), vec![]),
            ],
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn an_env_split_string_is_read_as_the_command() {
        use IrreversibleKind::*;
        use ShellDialect::Posix;
        let workspace = workspace();
        let failures = mismatches(
            &workspace,
            &workspace.root,
            vec![
                (Posix, "env -S 'rm -rf /srv/x'".into(), vec![AT_THE_ROOT]),
                (
                    Posix,
                    "env -S \"git push --force origin main\"".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "env --split-string='git push --force'".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "env --split-string 'rm -rf /srv/x'".into(),
                    vec![AT_THE_ROOT],
                ),
                (Posix, "env -S'rm -rf /srv/x'".into(), vec![AT_THE_ROOT]),
                (Posix, "env -iS 'rm -rf /srv/x'".into(), vec![AT_THE_ROOT]),
                // The split string starts the command; the words after it
                // follow.
                (Posix, "env -S 'rm -rf' /srv/x".into(), vec![AT_THE_ROOT]),
                (
                    Posix,
                    "env -S 'FOO=1 sudo git push --force'".into(),
                    vec![ForcePush],
                ),
                (
                    Posix,
                    "env -S 'bash -c \"rm -rf /srv/x\"'".into(),
                    vec![AT_THE_ROOT],
                ),
                (
                    Posix,
                    "env -C .. -S 'rm -rf sibling'".into(),
                    vec![DeleteOutside],
                ),
                (
                    Posix,
                    "env -S 'env -S \"rm -rf /srv/x\"'".into(),
                    vec![AT_THE_ROOT],
                ),
                (Posix, "env -S 'rm -rf src/gen'".into(), vec![]),
                (Posix, "env -S 'echo rm -rf /srv/x'".into(), vec![]),
                (Posix, "env -u -S git push --force".into(), vec![ForcePush]),
            ],
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn a_forced_checkout_or_switch_discards_changes_like_a_reset() {
        use IrreversibleKind::*;
        use ShellDialect::Posix;
        let workspace = workspace();
        let failures = mismatches(
            &workspace,
            &workspace.root,
            vec![
                (Posix, "git checkout -f main".into(), vec![DiscardChanges]),
                (
                    Posix,
                    "git checkout --force main".into(),
                    vec![DiscardChanges],
                ),
                (Posix, "git checkout -f".into(), vec![DiscardChanges]),
                (Posix, "git checkout -qf main".into(), vec![DiscardChanges]),
                (
                    Posix,
                    "git checkout -f -b feature".into(),
                    vec![DiscardChanges],
                ),
                (
                    Posix,
                    "git -C src checkout -f main".into(),
                    vec![DiscardChanges],
                ),
                (
                    Posix,
                    "git switch --discard-changes main".into(),
                    vec![DiscardChanges],
                ),
                (Posix, "git switch -f main".into(), vec![DiscardChanges]),
                (
                    Posix,
                    "git switch --force main".into(),
                    vec![DiscardChanges],
                ),
                (Posix, "git switch -fc feature".into(), vec![DiscardChanges]),
                (
                    Posix,
                    "bash -c 'git switch -f main'".into(),
                    vec![DiscardChanges],
                ),
                // A value that holds an `f` is not the option.
                (Posix, "git checkout -bfix".into(), vec![]),
                (Posix, "git switch -cfix".into(), vec![]),
                (Posix, "git switch -c feature".into(), vec![]),
                (Posix, "git switch main".into(), vec![]),
                (Posix, "git switch --detach v1.0".into(), vec![]),
                (Posix, "git checkout main".into(), vec![]),
            ],
        );
        assert!(failures.is_empty(), "{failures:#?}");
        let roots = [workspace.root.clone()];
        let scope = CommandScope {
            cwd: &workspace.root,
            roots: &roots,
            home: Some(&workspace.home),
        };
        let shown = |command: &str| {
            assess(command, ShellDialect::Posix, &scope)
                .irreversible
                .into_iter()
                .map(|irreversible| irreversible.confirmation())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shown("git switch --discard-changes main"),
            ["Irreversible: git switch --discard-changes discards uncommitted changes."]
        );
        assert_eq!(
            shown("git checkout -f main"),
            ["Irreversible: git checkout -f discards uncommitted changes."]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_wildcard_or_a_cd_through_a_link_is_not_read_as_inside() {
        use IrreversibleKind::*;
        use ShellDialect::Posix;
        let workspace = workspace();
        let outside = workspace.home.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("a.log"), "kept").unwrap();
        std::os::unix::fs::symlink(&outside, workspace.root.join("ext")).unwrap();
        let failures = mismatches(
            &workspace,
            &workspace.root,
            vec![
                (Posix, "rm -f */*.log".into(), vec![DeleteUnresolved]),
                (Posix, "rm -f e*/a.log".into(), vec![DeleteUnresolved]),
                (Posix, "rm -rf */".into(), vec![DeleteUnresolved]),
                (Posix, "rm -rf .*/x".into(), vec![DeleteUnresolved]),
                (Posix, "cd ext && rm -rf *".into(), vec![DeleteOutside]),
                (Posix, "cd ext/ && rm -f *.log".into(), vec![DeleteOutside]),
                (
                    Posix,
                    "cd missing && rm -rf x".into(),
                    vec![DeleteUnresolved],
                ),
                // The link itself is inside.
                (Posix, "rm -rf *".into(), vec![]),
                (Posix, "rm -f src/*.rs".into(), vec![]),
                (Posix, "cd src && rm -rf *".into(), vec![]),
            ],
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn a_deletion_with_targets_outside_still_lists_the_ones_inside() {
        use super::{Deletion, DeletionTarget};
        let workspace = workspace();
        let roots = [workspace.root.clone()];
        for (command, kind) in [
            ("rm -rf /srv/outside src notes.txt", AT_THE_ROOT),
            (
                "rm -rf \"$X\" src notes.txt",
                IrreversibleKind::DeleteUnresolved,
            ),
        ] {
            let assessment = assess(
                command,
                ShellDialect::Posix,
                &CommandScope {
                    cwd: &workspace.root,
                    roots: &roots,
                    home: Some(&workspace.home),
                },
            );
            assert_eq!(
                assessment
                    .irreversible
                    .iter()
                    .map(|irreversible| irreversible.kind.clone())
                    .collect::<Vec<_>>(),
                [kind],
                "{command}"
            );
            assert_eq!(
                assessment
                    .deletions
                    .iter()
                    .map(|Deletion { target, .. }| target.clone())
                    .collect::<Vec<_>>(),
                [
                    DeletionTarget::Path(workspace.root.join("src")),
                    DeletionTarget::Path(workspace.root.join("notes.txt")),
                ],
                "{command}"
            );
        }
    }

    /// A bash call in a workspace whose path leads to another folder than
    /// the one Risso accepted is held for a person, even in `full-auto`,
    /// whatever the command: nothing in it can be checked against the
    /// workspace, and the path may lead back before it runs.
    #[test]
    fn a_call_in_a_moved_workspace_is_held_for_a_person() {
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let mut config = crate::runtime_tool_call::tests::test_config();
        config.approval_mode = orca_core::approval_types::ApprovalMode::FullAuto;
        crate::command::config::accept_workspace(&mut config, &workspace).unwrap();
        std::fs::rename(&workspace, fixture.path().join("moved")).unwrap();
        let elsewhere = fixture.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        crate::runtime_normal_tool::link_folder_for_test(&workspace, &elsewhere);
        let arguments = serde_json::json!({ "command": "git reset --hard" }).to_string();
        let request = orca_core::tool_types::ToolRequest {
            id: "call-1".to_string(),
            name: orca_core::tool_types::ToolName::Bash,
            action: orca_core::approval_types::ActionKind::Shell,
            target: None,
            raw_arguments: Some(arguments.clone()),
        };

        let check = super::check_shell_call(&config, &workspace, &request, None)
            .expect("the call is checked");

        assert_eq!(
            check
                .irreversible
                .iter()
                .map(|part| part.kind.clone())
                .collect::<Vec<_>>(),
            [IrreversibleKind::WorkspaceMoved]
        );
        assert!(super::background_shell_call_needs_person(
            &orca_approval::ApprovalPolicy::new(config.approval_mode),
            &config,
            &workspace,
            "bash",
            &arguments,
        ));
    }
}
