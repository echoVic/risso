//! The git commands Risso runs outside the sandbox (creating and removing a
//! subagent's worktree, where the sandbox cannot write the repository's
//! `.git`), kept to repositories the session's commands could not have made
//! or changed, with nothing the repository names to start on its own, and
//! run by a git program those commands could not have put on the search
//! path.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Options for every git run outside the sandbox, before the subcommand: no
/// bare repository found by searching (a folder that only looks like one is
/// not a repository), and no file system monitor program.
pub const GUARD_ARGS: [&str; 4] = [
    "-c",
    "safe.bareRepository=explicit",
    "-c",
    "core.fsmonitor=false",
];

/// `-c core.hooksPath=/dev/null`: no hook of the repository runs. `/dev/null`
/// holds no hooks on any platform.
pub const NO_HOOKS: [&str; 2] = ["-c", "core.hooksPath=/dev/null"];

/// The environment variables that point git at another repository, work tree
/// or configuration (`git rev-parse --local-env-vars`), cleared so that only
/// the options Risso passes, or the folder git runs in, decide.
pub const GIT_REPOSITORY_ENV: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

const GUARD_TIMEOUT: Duration = Duration::from_secs(30);
const GUARD_OUTPUT_BYTES: usize = 1024 * 1024;
/// The most of a `.git` file read to find the folder it names.
const GIT_FILE_BYTES: u64 = 4096;

/// What a session lets git run in outside the sandbox.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GitTrust {
    /// The folder the workspace's own `.git` resolved to when the session
    /// accepted the workspace, or `None` when it had none.
    pub accepted_git_dir: Option<PathBuf>,
    /// The folders the session's commands can write. `None` when they run
    /// without a sandbox and can write anywhere, so nothing here is
    /// narrower than what they can do already.
    pub writable_roots: Option<Vec<PathBuf>>,
    /// The folder is one the person has not trusted, in a session whose
    /// commands run in its sandbox: its repository may have come with it,
    /// so no git runs outside the sandbox for it.
    pub folder_untrusted: bool,
    /// Protected folders (`.git` and the like) a permission profile or a
    /// `request_permissions` approval opened for the session's commands to
    /// write. A repository whose git folders lie in one, or hold one, is
    /// refused, the workspace's own as accepted too: they could have changed
    /// its configuration, and the exception for the workspace's own holds
    /// only while the sandbox keeps its git folder read-only.
    pub opened_metadata: Vec<PathBuf>,
}

/// A repository git may run in outside the sandbox: the git program that
/// runs for it, found where the session's commands cannot have put it, and
/// the folders git printed for it, which are passed back to git as they are.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrustedRepository {
    pub program: PathBuf,
    pub git_dir: PathBuf,
    pub work_tree: PathBuf,
    /// The git folder its linked worktrees share (`--git-common-dir`),
    /// resolved: where git keeps a worktree's own folder.
    pub common_dir: PathBuf,
    /// The search path the programs the repository names, its content
    /// filters and hooks, are looked up on: without the folders the
    /// session's commands can write, or `None` where those commands run
    /// without a sandbox.
    pub search_path: Option<OsString>,
}

impl GitTrust {
    /// The repository git finds from `cwd`, when git may run in it outside
    /// the sandbox. In a session whose commands run in a sandbox that is the
    /// workspace's own repository as it was when the session accepted the
    /// workspace, or one whose folder the session's commands cannot write;
    /// no grant opened its git folders for them to write; every
    /// configuration file git reads for it is inside that folder or outside
    /// what the commands can write; and a configuration file in the
    /// repository's git folders has no other name, a hard link through
    /// which it could be changed. Otherwise the commands could have made the
    /// repository, or changed what it runs.
    ///
    /// The git that runs is looked up once, by [`git_program_in`], outside
    /// the folders the session's commands can write; the repository's
    /// commands run it by its path.
    pub fn repository(&self, cwd: &Path) -> Result<TrustedRepository, String> {
        self.repository_on(cwd, std::env::var_os("PATH").as_deref())
    }

    /// [`GitTrust::repository`] with git looked up on the search path `path`.
    fn repository_on(&self, cwd: &Path, path: Option<&OsStr>) -> Result<TrustedRepository, String> {
        if self.folder_untrusted {
            return Err(format!(
                "refusing to run git outside the sandbox: {} is in a folder that is not trusted, so its repository's configuration does not run outside the sandbox; trust the folder to give a subagent its own worktree",
                cwd.display()
            ));
        }
        let program = git_program_in(path, self.writable_roots.as_deref().unwrap_or_default())?;
        let mut command = guarded_command(&program, cwd);
        command.args([
            "rev-parse",
            "--absolute-git-dir",
            "--show-toplevel",
            "--git-common-dir",
        ]);
        let output = run(command, cwd)?;
        let mut lines = output.lines().filter(|line| !line.is_empty());
        let (Some(git_dir), Some(work_tree)) = (lines.next(), lines.next()) else {
            return Err(format!(
                "git found no repository with a work tree in {}",
                cwd.display()
            ));
        };
        // The folder a linked worktree shares with its repository, printed
        // relative to `cwd` or absolute.
        let common_dir = lines.next().map_or_else(
            || resolved(Path::new(git_dir)),
            |common| resolved(&cwd.join(common)),
        );
        let repository = TrustedRepository {
            program,
            git_dir: PathBuf::from(git_dir),
            work_tree: PathBuf::from(work_tree),
            common_dir: common_dir.clone(),
            search_path: self.writable_roots.as_ref().map(|roots| {
                orca_platform::shell::search_path_outside(path.unwrap_or_default(), roots)
            }),
        };
        let Some(roots) = &self.writable_roots else {
            return Ok(repository);
        };
        // A git folder opened for the commands to write is theirs to change,
        // so the exception below for the workspace's own does not hold.
        self.refuse_opened(&repository)?;
        let roots: Vec<PathBuf> = roots.iter().map(|root| resolved(root)).collect();
        let git_dir = resolved(&repository.git_dir);
        let accepted = self.accepted_git_dir.as_deref().map(resolved);
        if inside_any(&git_dir, &roots) {
            if accepted.as_ref() != Some(&git_dir) {
                return Err(format!(
                    "refusing to run git outside the sandbox: the repository at {} is in a folder this session's commands can change",
                    repository.git_dir.display()
                ));
            }
            accepted_path_is_kept(&git_dir, &resolved(&repository.work_tree), &roots)?;
        }
        // The git folder it shares with its linked worktrees, where git reads
        // hooks from and, when there is one, configuration: it must be the
        // repository's own git folder, checked above, or one the commands
        // cannot change, also with no configuration file in it.
        if common_dir != git_dir && inside_any(&common_dir, &roots) {
            return Err(format!(
                "refusing to run git outside the sandbox: the repository at {} shares the git folder {}, which this session's commands can change",
                repository.git_dir.display(),
                common_dir.display()
            ));
        }
        let git_dirs: Vec<PathBuf> = vec![git_dir.clone(), common_dir];
        let check = |written: &Path| -> Result<PathBuf, String> {
            let file = follow_checked(written, &roots, &git_dir)?;
            if !file.starts_with(&git_dir) && inside_any(&file, &roots) {
                return Err(format!(
                    "refusing to run git outside the sandbox: the repository's configuration reads {}, which this session's commands can change",
                    file.display()
                ));
            }
            if inside_any(&file, &git_dirs) && file.is_file() && !has_one_name(&file)? {
                return Err(format!(
                    "refusing to run git outside the sandbox: the repository's configuration file {} has another name (a hard link), through which it can be changed",
                    file.display()
                ));
            }
            Ok(file)
        };
        let sources = repository.config_sources()?;
        let mut read = Vec::new();
        for file in &sources.files {
            read.push(check(file)?);
        }
        // Every include git reads or would read: one whose file sets
        // nothing, or is missing, leaves no origin above, and a conditional
        // one counts whatever its condition. What an include git does not
        // follow now includes in turn is listed from its file.
        let mut pending: Vec<(PathBuf, String, usize)> = sources
            .includes
            .into_iter()
            .map(|(including, value)| (including, value, 0))
            .collect();
        let mut listed = Vec::new();
        while let Some((including, value, depth)) = pending.pop() {
            let written = include_target(&including, &value)?;
            let target = check(&written)?;
            if target.is_file() && !read.contains(&target) && !listed.contains(&target) {
                if depth >= MAX_INCLUDE_DEPTH {
                    return Err(format!(
                        "refusing to run git outside the sandbox: the repository's configuration includes files more than {MAX_INCLUDE_DEPTH} deep"
                    ));
                }
                listed.push(target);
                for value in repository.include_directives(&written)? {
                    pending.push((written.clone(), value, depth + 1));
                }
            }
        }
        Ok(repository)
    }

    /// Refuses `repository` when a grant opened one of its git folders for
    /// the session's commands to write ([`GitTrust::opened_metadata`]): git
    /// runs outside the sandbox for it only while they could not have
    /// changed its configuration. [`GitTrust::repository`] checks this, and
    /// it is checked again before git runs for a repository found earlier,
    /// since a grant can come in between.
    pub fn refuse_opened(&self, repository: &TrustedRepository) -> Result<(), String> {
        if self.writable_roots.is_none() {
            return Ok(());
        }
        let dirs = [
            resolved(&repository.git_dir),
            resolved(&repository.common_dir),
        ];
        match self.opened_metadata.iter().find(|folder| {
            let folder = resolved(folder);
            dirs.iter()
                .any(|dir| dir.starts_with(&folder) || folder.starts_with(dir))
        }) {
            Some(folder) => Err(format!(
                "refusing to run git outside the sandbox: a permission profile or a request_permissions approval opened {} for this session's commands to write, so they could have changed the configuration of the repository at {}",
                folder.display(),
                repository.git_dir.display()
            )),
            None => Ok(()),
        }
    }
}

impl TrustedRepository {
    /// This repository's git program with [`GUARD_ARGS`], its git folder and
    /// work tree named explicitly, and `args`, run in the work tree.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = guarded_command(&self.program, &self.work_tree);
        command
            .arg(prefixed("--git-dir=", &self.git_dir))
            .arg(prefixed("--work-tree=", &self.work_tree))
            .args(args);
        if let Some(path) = &self.search_path {
            command.env("PATH", path);
        }
        command
    }

    /// The configuration git reads for this repository: each file as git
    /// names it (the system and global files, the repository's own, and
    /// every file they include that sets something), and each include
    /// directive in them with the file it is in.
    fn config_sources(&self) -> Result<ConfigSources, String> {
        let output = run(
            self.command(&["config", "--list", "--show-origin", "-z"]),
            &self.work_tree,
        )?;
        // `-z` with `--show-origin`: the origin, then the entry (the key, a
        // newline and the value), each ended by a NUL.
        let mut sources = ConfigSources::default();
        let mut fields = output.split('\0');
        while let (Some(origin), Some(entry)) = (fields.next(), fields.next()) {
            if origin == "command line:" {
                continue;
            }
            let Some(file) = origin.strip_prefix("file:") else {
                return Err(format!(
                    "refusing to run git outside the sandbox: the repository's configuration comes from {origin}"
                ));
            };
            let file = Path::new(file);
            let file = if file.is_absolute() {
                file.to_path_buf()
            } else {
                self.work_tree.join(file)
            };
            if let Some((key, value)) = entry.split_once('\n')
                && is_include_key(key)
            {
                sources.includes.push((file.clone(), value.to_string()));
            }
            if !sources.files.contains(&file) {
                sources.files.push(file);
            }
        }
        Ok(sources)
    }

    /// The paths the include directives in the configuration file `file`
    /// name, conditional ones too, without following any of them.
    fn include_directives(&self, file: &Path) -> Result<Vec<String>, String> {
        let file_argument = file.as_os_str().to_string_lossy();
        let output = run_output(
            self.command(&[
                "config",
                "--file",
                &file_argument,
                "--no-includes",
                "-z",
                "--get-regexp",
                INCLUDE_KEYS,
            ]),
            &self.work_tree,
        )?;
        let stdout = output.stdout_text();
        match output.status.code() {
            _ if output.timed_out || output.output_was_omitted() => Err(format!(
                "refusing to run git outside the sandbox: could not read the includes of {}",
                file.display()
            )),
            Some(0) => Ok(stdout
                .split('\0')
                .filter_map(|entry| entry.split_once('\n'))
                .map(|(_, value)| value.to_string())
                .collect()),
            // No include in the file.
            Some(1) if stdout.is_empty() => Ok(Vec::new()),
            _ => Err(format!(
                "refusing to run git outside the sandbox: could not read the includes of {}: {}",
                file.display(),
                output.stderr_text().trim()
            )),
        }
    }
}

/// What git reads for a repository's configuration.
#[derive(Default)]
struct ConfigSources {
    /// Each file, as git names it.
    files: Vec<PathBuf>,
    /// Each include directive's path, with the file it is in as git names
    /// it.
    includes: Vec<(PathBuf, String)>,
}

/// The keys of git's include directives, for `git config --get-regexp`.
const INCLUDE_KEYS: &str = r"^include(if\..*)?\.path$";

/// How deep includes are followed, as git follows them.
const MAX_INCLUDE_DEPTH: usize = 10;

/// Whether `key`, as git lists it (lowercase section and name), is an
/// include directive: `include.path`, or `includeIf.<condition>.path`.
fn is_include_key(key: &str) -> bool {
    key == "include.path" || (key.starts_with("includeif.") && key.ends_with(".path"))
}

/// The file an include directive with the path `value`, in the file
/// `including` as git names it, leads git to: `~/` from the home folder, a
/// relative path from `including`'s folder. A path Risso cannot place, such
/// as `~user/` or `%(prefix)/`, is refused.
fn include_target(including: &Path, value: &str) -> Result<PathBuf, String> {
    let home = || {
        git_home().ok_or_else(|| {
            "refusing to run git outside the sandbox: an include starts from the home folder, which is not known".to_string()
        })
    };
    if value == "~" {
        return home();
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return Ok(home()?.join(rest));
    }
    if value.starts_with('~') || value.starts_with("%(") {
        return Err(format!(
            "refusing to run git outside the sandbox: the repository's configuration includes {value}, a path Risso does not follow"
        ));
    }
    let path = Path::new(value);
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        including
            .parent()
            .map_or_else(|| path.to_path_buf(), |folder| folder.join(path))
    })
}

/// The home folder git takes `~/` from: `$HOME`; on Windows, where Git for
/// Windows sets it when it is missing, from `%HOMEDRIVE%%HOMEPATH%` when that
/// folder exists, and else the profile folder.
fn git_home() -> Option<PathBuf> {
    git_home_from(|name| std::env::var_os(name), cfg!(windows), dirs::home_dir)
}

/// [`git_home`] with the environment read through `variable`, on Windows
/// when `windows`, and the profile folder from `profile`.
fn git_home_from(
    variable: impl Fn(&str) -> Option<OsString>,
    windows: bool,
    profile: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let set = |name: &str| variable(name).filter(|value| !value.is_empty());
    if let Some(home) = set("HOME") {
        return Some(PathBuf::from(home));
    }
    if windows && let (Some(drive), Some(path)) = (set("HOMEDRIVE"), set("HOMEPATH")) {
        let mut home = drive;
        home.push(path);
        let home = PathBuf::from(home);
        if home.is_dir() {
            return Some(home);
        }
    }
    profile()
}

/// Follows `path`, a file git reads, one name at a time as the system does,
/// and returns where it leads. Each name on the way that lies in a folder
/// the session's commands can write, outside the repository's own git
/// folder `git_dir`, is refused: they could put another file or link in its
/// place before git reads it again. A link is followed through its target
/// the same way, name by name, so a name inside the target is checked too,
/// up to [`MAX_LINKS`] links.
fn follow_checked(path: &Path, roots: &[PathBuf], git_dir: &Path) -> Result<PathBuf, String> {
    let mut links = 0;
    follow_from(PathBuf::new(), path, roots, git_dir, path, &mut links)
}

/// How many links [`follow_checked`] follows, as many as the system does.
const MAX_LINKS: usize = 40;

/// [`follow_checked`] of `path` from the folder `current`, counting the
/// links followed in `links`; `read` is the path git reads, for the refusal.
fn follow_from(
    mut current: PathBuf,
    path: &Path,
    roots: &[PathBuf],
    git_dir: &Path,
    read: &Path,
    links: &mut usize,
) -> Result<PathBuf, String> {
    for component in path.components() {
        match component {
            // An absolute path, a link's target among them, starts again.
            Component::Prefix(_) => current = PathBuf::from(component.as_os_str()),
            Component::RootDir => {
                if !is_bare_prefix(&current) {
                    current = PathBuf::new();
                }
                current.push(component);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                current.pop();
            }
            Component::Normal(name) => {
                let entry = current.join(name);
                if !entry.starts_with(git_dir) && inside_any(&current, roots) {
                    return Err(format!(
                        "refusing to run git outside the sandbox: the repository's configuration reads {}, through {}, which this session's commands can change",
                        read.display(),
                        entry.display()
                    ));
                }
                let is_link = std::fs::symlink_metadata(&entry)
                    .is_ok_and(|metadata| metadata.file_type().is_symlink());
                current = if is_link {
                    *links += 1;
                    if *links > MAX_LINKS {
                        return Err(format!(
                            "refusing to run git outside the sandbox: the repository's configuration reads {}, through more than {MAX_LINKS} links",
                            read.display()
                        ));
                    }
                    let target = std::fs::read_link(&entry).map_err(|error| {
                        format!(
                            "refusing to run git outside the sandbox: cannot read the link {}: {error}",
                            entry.display()
                        )
                    })?;
                    // A relative target starts in the link's folder.
                    follow_from(current, &target, roots, git_dir, read, links)?
                } else {
                    // Not a link: only its spelling is settled here.
                    entry.canonicalize().unwrap_or(entry)
                };
            }
        }
    }
    Ok(current)
}

/// Whether `path` is only a Windows prefix (`C:`, `\\?\C:`): the root
/// that follows it stays on that drive.
fn is_bare_prefix(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Prefix(_))) && components.next().is_none()
}

/// The name git has on the search path.
const GIT_PROGRAM: &str = if cfg!(windows) { "git.exe" } else { "git" };

/// The git to run outside the sandbox: the first on the search path `path`
/// in an absolute folder that, resolved, is outside every one of `roots`,
/// the folders the session's commands can write, itself resolving outside
/// them too, named as it resolves (see
/// [`orca_platform::shell::resolve_program_outside`]) in the spelling git
/// takes ([`for_git`]). A folder those commands can write is passed over
/// whole, whatever it holds; with no git elsewhere, git is refused.
pub fn git_program_in(path: Option<&OsStr>, roots: &[PathBuf]) -> Result<PathBuf, String> {
    orca_platform::shell::resolve_program_outside(GIT_PROGRAM, path, roots)
        .map(|program| for_git(&program))
        .ok_or_else(|| {
            "refusing to run git outside the sandbox: found no git on the search path (PATH) outside the folders this session's commands can change".to_string()
        })
}

/// The temporary folders a sandbox lets commands write unless its settings
/// leave them out: `/tmp`, the system's temporary folder and `$TMPDIR`.
pub fn temporary_roots() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/tmp"), std::env::temp_dir()];
    roots.extend(std::env::var_os("TMPDIR").map(PathBuf::from));
    roots
}

/// For the workspace's own repository as accepted, in a folder the
/// session's commands can write: git takes it by the paths `git_dir` and
/// `work_tree`, so they must be paths the commands cannot give to another
/// folder between the check and git. That holds for the work tree's own
/// `.git`, which every sandbox keeps, in a work tree whose parent folder is
/// outside what they can write; otherwise the repository is refused.
fn accepted_path_is_kept(
    git_dir: &Path,
    work_tree: &Path,
    roots: &[PathBuf],
) -> Result<(), String> {
    if git_dir != work_tree.join(".git") {
        return Err(format!(
            "refusing to run git outside the sandbox: the repository's git folder {} is not its work tree's own .git folder, and it is in a folder this session's commands can change",
            git_dir.display()
        ));
    }
    let parent = work_tree.parent().unwrap_or(work_tree);
    if let Some(root) = roots.iter().find(|root| parent.starts_with(root)) {
        return Err(format!(
            "refusing to run git outside the sandbox: the repository at {} is inside {}, a folder this session's commands can change, so another folder could take its path before git runs; worktree isolation is not available for a repository there",
            work_tree.display(),
            root.display()
        ));
    }
    Ok(())
}

/// Whether `file` has one name only: no hard link to it elsewhere.
fn has_one_name(file: &Path) -> Result<bool, String> {
    std::fs::File::open(file)
        .and_then(|opened| orca_platform::fs::file_links(&opened))
        .map(|links| links.count == 1)
        .map_err(|error| {
            format!(
                "refusing to run git outside the sandbox: cannot check the repository's configuration file {}: {error}",
                file.display()
            )
        })
}

/// The folder `root`'s own `.git` resolves to, as git finds it: the `.git`
/// folder, or the folder a `.git` file names on its `gitdir:` line, also
/// when `.git` is a link to such a file (git follows it, and takes a
/// relative `gitdir:` from `root`). `None` when there is none, and for an
/// empty `.git` folder, which git passes over
/// ([`orca_core::project_dirs::is_empty_git_folder`]).
pub fn own_git_dir(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if orca_core::project_dirs::is_empty_git_folder(&dot_git) {
        return None;
    }
    let metadata = std::fs::metadata(&dot_git).ok()?;
    if metadata.is_file() {
        let named = read_git_file(&dot_git)?;
        let named = if named.is_absolute() {
            named
        } else {
            root.join(named)
        };
        return Some(resolved(&named));
    }
    dot_git.canonicalize().ok()
}

/// The folder a `.git` file names on its `gitdir:` line.
fn read_git_file(file: &Path) -> Option<PathBuf> {
    use std::io::Read;

    let mut text = String::new();
    std::fs::File::open(file)
        .ok()?
        .take(GIT_FILE_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    let named = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    (!named.is_empty()).then(|| PathBuf::from(named))
}

/// The git `program` in `cwd` with [`GUARD_ARGS`], without the variables
/// that would point it elsewhere, and without a terminal to ask on.
fn guarded_command(program: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .args(GUARD_ARGS)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in GIT_REPOSITORY_ENV {
        command.env_remove(name);
    }
    crate::process::prepare_non_interactive_command(&mut command);
    command
}

/// Runs `command`, a git command for `cwd`, and returns what it printed.
fn run_output(command: Command, cwd: &Path) -> Result<crate::process::CommandOutput, String> {
    crate::process::spawn_user_trusted(command, "git-guard", cwd)
        .and_then(|(child, process_job, _receipt)| {
            crate::process::wait_for_child_output_with_timeout_or_cancel_and_limit(
                child,
                process_job,
                GUARD_TIMEOUT,
                || false,
                GUARD_OUTPUT_BYTES,
            )
        })
        .map_err(|error| format!("failed to run git: {error}"))
}

/// Runs `command`, a git command for `cwd`, and returns its standard output,
/// or its error.
fn run(command: Command, cwd: &Path) -> Result<String, String> {
    let output = run_output(command, cwd)?;
    if output.status.success() && !output.timed_out && !output.output_was_omitted() {
        Ok(output.stdout_text())
    } else {
        let stderr = output.stderr_text();
        Err(if stderr.trim().is_empty() {
            "git failed".to_string()
        } else {
            stderr.trim().to_string()
        })
    }
}

/// `path` as git takes it: on Windows without the `\\?\` prefix that
/// `canonicalize` adds and git refuses.
pub fn for_git(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(text) = path.to_str()
        && let Ok(ordinary) = orca_platform::fs::ordinary_windows_path(text)
    {
        return PathBuf::from(ordinary.as_ref());
    }
    path.to_path_buf()
}

fn prefixed(prefix: &str, path: &Path) -> OsString {
    let mut argument = OsString::from(prefix);
    argument.push(path);
    argument
}

/// `path` canonical, or with `.` and `..` taken out when it does not exist.
fn resolved(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| {
        let mut normalized = PathBuf::new();
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    normalized.pop();
                }
                Component::CurDir => {}
                component => normalized.push(component),
            }
        }
        normalized
    })
}

fn inside_any(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{GitTrust, TrustedRepository, git_program_in, own_git_dir};

    /// A program named as git is on this platform, in `folder`.
    fn fake_git(folder: &Path) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let program = folder.join(if cfg!(windows) { "git.exe" } else { "git" });
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        program
    }

    /// `program` as the guard runs it: resolved, in the spelling git takes.
    fn as_run(program: &Path) -> PathBuf {
        super::for_git(&program.canonicalize().unwrap())
    }

    /// `path` as git takes it on its command line and in a configuration
    /// file: on Windows without the `\\?\` prefix git refuses, and with `/`
    /// between names (a `\` in a configuration value starts an escape).
    fn git_path(path: &Path) -> String {
        let text = super::for_git(path).display().to_string();
        if cfg!(windows) {
            text.replace('\\', "/")
        } else {
            text
        }
    }

    fn search_path(folders: &[&Path]) -> std::ffi::OsString {
        std::env::join_paths(folders).unwrap()
    }

    fn git(cwd: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {}", args.join(" "));
    }

    /// A resolved folder holding a repository with one commit.
    fn repository() -> (tempfile::TempDir, PathBuf) {
        let fixture = crate::workspace_tempdir().unwrap();
        let repo = fixture.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("tracked.txt"), "one\n").unwrap();
        git(&repo, &["add", "tracked.txt"]);
        git(
            &repo,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "init",
            ],
        );
        (fixture, repo)
    }

    fn confined(accepted: Option<PathBuf>, writable: &[&Path]) -> GitTrust {
        GitTrust {
            accepted_git_dir: accepted,
            writable_roots: Some(writable.iter().map(|root| root.to_path_buf()).collect()),
            folder_untrusted: false,
            opened_metadata: Vec::new(),
        }
    }

    fn assert_refused(result: Result<TrustedRepository, String>) -> String {
        let error = result.expect_err("refused");
        assert!(
            error.contains("refusing to run git outside the sandbox"),
            "{error}"
        );
        error
    }

    #[test]
    fn a_repository_the_commands_cannot_write_is_used() {
        let (_fixture, repo) = repository();
        let workspace = repo.join("sub");
        std::fs::create_dir(&workspace).unwrap();

        let found = confined(None, &[&workspace])
            .repository(&workspace)
            .unwrap();

        assert_eq!(found.git_dir.canonicalize().unwrap(), repo.join(".git"));
        assert_eq!(found.work_tree.canonicalize().unwrap(), repo);
    }

    /// The sandbox keeps an empty `.git` folder in a workspace that has
    /// none; git passes over it, and so does the trust: a workspace inside
    /// a repository is in that repository as before.
    #[test]
    fn an_empty_git_folder_in_the_workspace_leaves_the_repository_above() {
        let (_fixture, repo) = repository();
        let workspace = repo.join("sub");
        std::fs::create_dir_all(workspace.join(".git")).unwrap();

        assert_eq!(own_git_dir(&workspace), None);
        let found = confined(own_git_dir(&workspace), &[&workspace])
            .repository(&workspace)
            .unwrap();

        assert_eq!(found.git_dir.canonicalize().unwrap(), repo.join(".git"));
        assert_eq!(found.work_tree.canonicalize().unwrap(), repo);
        // A repository the commands can write is still refused when an
        // empty `.git` was all the workspace had when it was accepted.
        assert_refused(confined(own_git_dir(&workspace), &[&repo]).repository(&workspace));
    }

    /// A repository in a folder the commands can write is used only when
    /// it is the workspace's own, there before they ran.
    #[test]
    fn a_repository_the_commands_can_write_is_used_only_as_accepted() {
        let (_fixture, repo) = repository();

        assert_refused(confined(None, &[&repo]).repository(&repo));
        let accepted = confined(own_git_dir(&repo), &[&repo]).repository(&repo);
        assert!(accepted.is_ok(), "{accepted:?}");
    }

    /// The workspace's own repository is used as accepted only while the
    /// folder that holds it is one the session's commands cannot change:
    /// git takes the repository by its path, and they could otherwise give
    /// that path to another folder between the check and git.
    #[test]
    fn an_accepted_repository_in_a_folder_the_commands_can_write_is_refused() {
        let (fixture, repo) = repository();

        let error =
            assert_refused(confined(own_git_dir(&repo), &[fixture.path()]).repository(&repo));

        assert!(
            error.contains("worktree isolation is not available"),
            "{error}"
        );
        let workspace_only = confined(own_git_dir(&repo), &[&repo]).repository(&repo);
        assert!(workspace_only.is_ok(), "{workspace_only:?}");
    }

    /// An accepted git folder that is not the work tree's own `.git` (a
    /// `.git` file names it) is refused when it lies in a folder the
    /// commands can write: its path is not one the sandbox keeps.
    #[test]
    fn an_accepted_git_folder_elsewhere_in_a_writable_folder_is_refused() {
        let fixture = crate::workspace_tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        let holder = fixture.path().join("holder");
        std::fs::create_dir(&holder).unwrap();
        git(
            fixture.path(),
            &[
                "init",
                "-q",
                "--separate-git-dir",
                &git_path(&holder.join("separate.git")),
                &git_path(&workspace),
            ],
        );
        assert!(workspace.join(".git").is_file());

        let error = assert_refused(
            confined(own_git_dir(&workspace), &[&workspace, &holder]).repository(&workspace),
        );

        assert!(error.contains("own .git folder"), "{error}");
    }

    /// A git folder a permission profile or a `request_permissions` approval
    /// opened for the session's commands to write is theirs to change: its
    /// repository is refused, the workspace's own as accepted too, and so is
    /// a linked worktree whose git folder lies in it. Without such a grant
    /// both are used.
    #[test]
    fn a_repository_whose_git_folder_a_grant_opened_is_refused() {
        let (_fixture, repo) = repository();
        let linked = repo.with_file_name("linked");
        git(
            &repo,
            &["worktree", "add", "-q", "--detach", &git_path(&linked)],
        );
        let opened = vec![repo.join(".git")];

        let error = assert_refused(
            GitTrust {
                opened_metadata: opened.clone(),
                ..confined(own_git_dir(&repo), &[&repo])
            }
            .repository(&repo),
        );

        assert!(
            error.contains("request_permissions approval opened"),
            "{error}"
        );
        assert_refused(
            GitTrust {
                opened_metadata: opened,
                ..confined(None, &[&linked])
            }
            .repository(&linked),
        );
        let accepted = confined(own_git_dir(&repo), &[&repo]).repository(&repo);
        assert!(accepted.is_ok(), "{accepted:?}");
        let from_linked = confined(None, &[&linked]).repository(&linked);
        assert!(from_linked.is_ok(), "{from_linked:?}");
    }

    /// In a folder the person has not trusted no git runs outside the
    /// sandbox at all: the refusal comes before git is even looked up.
    #[test]
    fn no_git_runs_outside_the_sandbox_for_a_folder_that_is_not_trusted() {
        let (fixture, repo) = repository();
        let nowhere = fixture.path().join("no-git-here");
        std::fs::create_dir(&nowhere).unwrap();
        let untrusted = GitTrust {
            folder_untrusted: true,
            ..confined(own_git_dir(&repo), &[&repo])
        };

        let error = assert_refused(untrusted.repository_on(&repo, Some(&search_path(&[&nowhere]))));

        assert!(error.contains("not trusted"), "{error}");
    }

    #[test]
    fn configuration_the_commands_can_change_is_refused() {
        let (_fixture, repo) = repository();
        std::fs::write(repo.join("shared.gitconfig"), "[user]\n\tname = shared\n").unwrap();
        git(
            &repo,
            &["config", "--local", "include.path", "../shared.gitconfig"],
        );

        let error = assert_refused(confined(own_git_dir(&repo), &[&repo]).repository(&repo));

        assert!(error.contains("shared.gitconfig"), "{error}");
    }

    /// git reads a configuration file by the path its include names, again
    /// on every run: a path through a folder the commands can write is
    /// refused even when it leads to a file outside, since they could put
    /// another file in its place.
    #[cfg(unix)]
    #[test]
    fn configuration_read_through_a_writable_alias_is_refused() {
        let (fixture, repo) = repository();
        let outside = fixture.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(
            outside.join("shared.gitconfig"),
            "[user]\n\tname = shared\n",
        )
        .unwrap();
        crate::tests::symlink(
            outside.join("shared.gitconfig"),
            repo.join("alias.gitconfig"),
        )
        .unwrap();
        git(
            &repo,
            &["config", "--local", "include.path", "../alias.gitconfig"],
        );

        let error = assert_refused(confined(own_git_dir(&repo), &[&repo]).repository(&repo));

        assert!(error.contains("alias.gitconfig"), "{error}");
    }

    /// A link on the way to a configuration file is followed one name at a
    /// time: a name inside its target that lies in a folder the commands can
    /// write is refused too, though the whole chain ends outside.
    #[cfg(unix)]
    #[test]
    fn a_link_through_a_writable_folder_to_configuration_outside_is_refused() {
        let (fixture, repo) = repository();
        let safe = fixture.path().join("safe");
        std::fs::create_dir(&safe).unwrap();
        std::fs::write(safe.join("shared.gitconfig"), "[user]\n\tname = shared\n").unwrap();
        // repo/pass -> safe, and safe/alias -> repo/pass/shared.gitconfig
        crate::tests::symlink(&safe, repo.join("pass")).unwrap();
        crate::tests::symlink(
            repo.join("pass").join("shared.gitconfig"),
            safe.join("alias.gitconfig"),
        )
        .unwrap();
        git(
            &repo,
            &[
                "config",
                "--local",
                "include.path",
                &git_path(&safe.join("alias.gitconfig")),
            ],
        );

        let error = assert_refused(confined(own_git_dir(&repo), &[&repo]).repository(&repo));

        assert!(error.contains("pass"), "{error}");
        let direct = confined(own_git_dir(&repo), &[&repo]);
        git(
            &repo,
            &[
                "config",
                "--local",
                "--replace-all",
                "include.path",
                &git_path(&safe.join("shared.gitconfig")),
            ],
        );
        let read = direct.repository(&repo);
        assert!(read.is_ok(), "{read:?}");
    }

    /// Links that lead round in a circle end the walk with a refusal, also
    /// behind a conditional include git does not read now (git refuses such
    /// a loop itself when it reads the include).
    #[cfg(unix)]
    #[test]
    fn configuration_behind_a_link_loop_is_refused() {
        let (fixture, repo) = repository();
        let one = fixture.path().join("one.gitconfig");
        let two = fixture.path().join("two.gitconfig");
        crate::tests::symlink(&two, &one).unwrap();
        crate::tests::symlink(&one, &two).unwrap();
        git(
            &repo,
            &[
                "config",
                "--local",
                "includeIf.gitdir:/nowhere/.path",
                &git_path(&one),
            ],
        );

        let error = assert_refused(confined(own_git_dir(&repo), &[&repo]).repository(&repo));

        assert!(error.contains("links"), "{error}");
    }

    /// An include whose file sets nothing, or does not exist yet, is still a
    /// file git reads: one in a folder the commands can write is refused,
    /// for a conditional include too, whatever its condition. An include
    /// outside every writable folder is read as before.
    #[test]
    fn includes_that_set_nothing_are_checked_too() {
        for (key, target) in [
            ("include.path", "../empty.gitconfig"),
            ("include.path", "../missing.gitconfig"),
            (
                "includeIf.gitdir:/nowhere/.path",
                "../conditional.gitconfig",
            ),
        ] {
            let (_fixture, repo) = repository();
            std::fs::write(repo.join("empty.gitconfig"), "").unwrap();
            git(&repo, &["config", "--local", key, target]);

            let error = assert_refused(confined(own_git_dir(&repo), &[&repo]).repository(&repo));

            let name = target.trim_start_matches("../");
            assert!(error.contains(name), "{key} = {target}: {error}");
        }
        let (fixture, repo) = repository();
        let outside = fixture.path().join("outside.gitconfig");
        std::fs::write(&outside, "").unwrap();
        git(
            &repo,
            &["config", "--local", "include.path", &git_path(&outside)],
        );
        let read = confined(own_git_dir(&repo), &[&repo]).repository(&repo);
        assert!(read.is_ok(), "{read:?}");
    }

    /// A conditional include that git does not follow now is still followed
    /// for the check: what it includes in turn counts.
    #[test]
    fn what_an_inactive_conditional_include_includes_is_checked() {
        let (fixture, repo) = repository();
        let outside = fixture.path().join("outside.gitconfig");
        std::fs::write(
            &outside,
            format!(
                "[include]\n\tpath = {}\n",
                git_path(&repo.join("planted.gitconfig"))
            ),
        )
        .unwrap();
        git(
            &repo,
            &[
                "config",
                "--local",
                "includeIf.gitdir:/nowhere/.path",
                &git_path(&outside),
            ],
        );

        let error = assert_refused(confined(own_git_dir(&repo), &[&repo]).repository(&repo));

        assert!(error.contains("planted.gitconfig"), "{error}");
    }

    #[test]
    fn a_folder_that_only_looks_like_a_bare_repository_is_no_repository() {
        let fixture = crate::workspace_tempdir().unwrap();
        git(fixture.path(), &["init", "--bare", "-q", "."]);

        let error = GitTrust::default()
            .repository(fixture.path())
            .expect_err("no repository");

        assert!(error.contains("safe.bareRepository"), "{error}");
    }

    /// Commands without a sandbox can write anywhere, so nothing narrower
    /// is asked of the repository.
    #[test]
    fn a_session_without_a_sandbox_uses_the_repository_git_finds() {
        let (_fixture, repo) = repository();

        assert!(GitTrust::default().repository(&repo).is_ok());
    }

    #[test]
    fn a_git_file_names_the_repository_folder() {
        let fixture = crate::workspace_tempdir().unwrap();
        let real = fixture.path().join("real-git");
        let workspace = fixture.path().join("workspace");
        std::fs::create_dir(&real).unwrap();
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(workspace.join(".git"), "gitdir: ../real-git\n").unwrap();

        assert_eq!(own_git_dir(&workspace), Some(real));
        assert_eq!(own_git_dir(fixture.path()), None);
    }

    /// git is never run from a folder the session's commands can write: a
    /// git there is passed over for the next on the search path, and with
    /// none elsewhere git is refused.
    #[test]
    fn git_is_not_run_from_a_folder_the_commands_can_write() {
        let fixture = crate::workspace_tempdir().unwrap();
        let writable = fixture.path().join("writable");
        let elsewhere = fixture.path().join("elsewhere");
        fake_git(&writable);
        let expected = fake_git(&elsewhere);
        let roots = [writable.clone()];

        let found = git_program_in(Some(&search_path(&[&writable, &elsewhere])), &roots);
        let refused = git_program_in(Some(&search_path(&[&writable])), &roots);

        assert_eq!(found, Ok(as_run(&expected)));
        let error = refused.expect_err("refused");
        assert!(
            error.contains("refusing to run git outside the sandbox"),
            "{error}"
        );
    }

    /// A folder on the search path that leads into a folder the commands
    /// can write, or a git that links to one there, is passed over too.
    #[cfg(unix)]
    #[test]
    fn git_reached_through_a_link_into_a_writable_folder_is_not_run() {
        let fixture = crate::workspace_tempdir().unwrap();
        let writable = fixture.path().join("writable");
        let planted = fake_git(&writable);
        let linked_folder = fixture.path().join("linked-folder");
        crate::tests::symlink(&writable, &linked_folder).unwrap();
        let linked_program = fixture.path().join("linked-program");
        std::fs::create_dir(&linked_program).unwrap();
        crate::tests::symlink(&planted, linked_program.join("git")).unwrap();

        let found = git_program_in(
            Some(&search_path(&[&linked_folder, &linked_program])),
            &[writable],
        );

        assert!(found.is_err(), "{found:?}");
    }

    /// A folder the commands can write is passed over whole, even when the
    /// git in it links to a git outside: what the folder holds can change
    /// before git runs. The git found after it is run as it resolves, and
    /// so is one that a folder outside reaches through a link.
    #[cfg(unix)]
    #[test]
    fn a_writable_folder_holding_a_link_to_a_real_git_is_passed_over() {
        let fixture = crate::workspace_tempdir().unwrap();
        let writable = fixture.path().join("writable");
        let system = fixture.path().join("system");
        let real = fake_git(&system);
        std::fs::create_dir(&writable).unwrap();
        crate::tests::symlink(&real, writable.join("git")).unwrap();
        let linked = fixture.path().join("linked");
        std::fs::create_dir(&linked).unwrap();
        crate::tests::symlink(&real, linked.join("git")).unwrap();
        let roots = [writable.clone()];

        let alone = git_program_in(Some(&search_path(&[&writable])), &roots);
        let first = git_program_in(Some(&search_path(&[&writable, &system])), &roots);
        let through_a_link = git_program_in(Some(&search_path(&[&linked])), &roots);

        assert!(alone.is_err(), "{alone:?}");
        assert_eq!(first, Ok(as_run(&real)));
        assert_eq!(through_a_link, Ok(as_run(&real)));
    }

    /// A relative folder on the search path names a folder relative to
    /// wherever git is looked up, so git is not looked up there.
    #[cfg(unix)]
    #[test]
    fn git_is_not_looked_up_in_a_relative_folder() {
        let fixture = crate::workspace_tempdir().unwrap();
        let folder = fixture.path().join("bin");
        let expected = fake_git(&folder);
        let current = std::env::current_dir().unwrap().canonicalize().unwrap();
        // The same folder, named from the working folder.
        let mut relative: PathBuf = current.components().skip(1).map(|_| "..").collect();
        relative.extend(folder.components().skip(1));
        assert!(relative.is_relative() && relative.join("git").is_file());

        assert_eq!(
            git_program_in(Some(&search_path(&[&folder])), &[]),
            Ok(as_run(&expected))
        );
        let found = git_program_in(Some(&search_path(&[&relative])), &[]);
        assert!(found.is_err(), "{found:?}");
    }

    /// The git a repository's commands run is looked up outside the folders
    /// the session's commands can write, and the commands run it by its
    /// path.
    #[test]
    fn a_repository_runs_only_a_git_found_outside_the_writable_folders() {
        let (fixture, repo) = repository();
        let bin = fixture.path().join("bin");
        fake_git(&bin);

        let confined = confined(own_git_dir(&repo), &[&repo, &bin]);
        let error = assert_refused(confined.repository_on(&repo, Some(&search_path(&[&bin]))));
        assert!(error.contains("no git"), "{error}");

        let found = GitTrust::default().repository(&repo).unwrap();
        assert_eq!(found.program, as_run(&found.program), "kept as it resolves");
        assert_eq!(
            found.command(&["status"]).get_program(),
            found.program.as_os_str()
        );
    }

    /// A repository whose git folder shares another one (`commondir`) in a
    /// folder the session's commands can write is refused, also when that
    /// folder holds no configuration file: git reads hooks from it.
    #[test]
    fn a_shared_git_folder_the_commands_can_write_is_refused() {
        let (fixture, repo) = repository();
        let writable = fixture.path().join("writable");
        std::fs::create_dir(&writable).unwrap();
        let shared = writable.join("shared.git");
        git(
            &writable,
            &["init", "-q", "--bare", shared.to_str().unwrap()],
        );
        std::fs::remove_file(shared.join("config")).unwrap();
        let git_dir = own_git_dir(&repo).unwrap();
        std::fs::write(git_dir.join("commondir"), shared.to_str().unwrap()).unwrap();
        let trust = confined(Some(git_dir), &[&repo, &writable]);

        let error = assert_refused(trust.repository(&repo));

        assert!(error.contains("shares the git folder"), "{error}");
    }

    /// The programs a repository names, its content filters and hooks, are
    /// looked up outside the folders the session's commands can write; where
    /// those commands run without a sandbox the search path is left alone.
    #[test]
    fn a_repository_s_programs_are_looked_up_outside_the_writable_folders() {
        let (fixture, repo) = repository();
        let planted = fixture.path().join("planted-bin");
        std::fs::create_dir(&planted).unwrap();
        let system = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(planted.clone()).chain(std::env::split_paths(&system)),
        )
        .unwrap();
        let trust = confined(own_git_dir(&repo), &[&repo, &planted]);

        let found = trust.repository_on(&repo, Some(&path)).unwrap();

        let narrowed = found
            .search_path
            .clone()
            .expect("the search path is narrowed");
        assert!(!std::env::split_paths(&narrowed).any(|folder| folder == planted));
        assert!(
            found
                .command(&["status"])
                .get_envs()
                .any(|(name, value)| name == "PATH" && value == Some(narrowed.as_os_str()))
        );
        let unconfined = GitTrust::default().repository(&repo).unwrap();
        assert!(unconfined.search_path.is_none());
    }

    /// A configuration file in the repository's git folder that has another
    /// name, a hard link, can be changed through that name wherever it is,
    /// so the repository is refused.
    #[test]
    fn a_configuration_file_with_another_name_is_refused() {
        let (_fixture, repo) = repository();
        let trust = confined(own_git_dir(&repo), &[&repo]);
        assert!(trust.repository(&repo).is_ok());

        std::fs::hard_link(repo.join(".git/config"), repo.join("config-link")).unwrap();

        let error = assert_refused(trust.repository(&repo));
        assert!(error.contains("hard link"), "{error}");
    }

    /// The same holds for the configuration a linked worktree shares with
    /// the repository it belongs to.
    #[test]
    fn a_shared_configuration_file_with_another_name_is_refused() {
        let (fixture, repo) = repository();
        let worktree = fixture.path().join("worktree");
        git(
            &repo,
            &["worktree", "add", "-q", "--detach", &git_path(&worktree)],
        );
        let trust = confined(own_git_dir(&worktree), &[&worktree]);
        assert!(trust.repository(&worktree).is_ok());

        std::fs::hard_link(repo.join(".git/config"), fixture.path().join("config-link")).unwrap();

        let error = assert_refused(trust.repository(&worktree));
        assert!(error.contains("hard link"), "{error}");
    }

    /// `~/` in an include starts where git starts it: `$HOME`, and on
    /// Windows without it `%HOMEDRIVE%%HOMEPATH%` when that folder exists,
    /// else the profile folder.
    #[test]
    fn an_include_s_home_folder_is_the_one_git_uses() {
        let fixture = crate::workspace_tempdir().unwrap();
        let drive_and_path = fixture.path().display().to_string();
        let (drive, path) = drive_and_path.split_at(2);
        let profile = || Some(PathBuf::from("/profile"));
        let variables = |home: Option<&str>, drive: &str, path: &str| {
            let (home, drive, path) = (
                home.map(str::to_string),
                drive.to_string(),
                path.to_string(),
            );
            move |name: &str| match name {
                "HOME" => home.clone().map(OsString::from),
                "HOMEDRIVE" => Some(OsString::from(&drive)),
                "HOMEPATH" => Some(OsString::from(&path)),
                _ => None,
            }
        };

        assert_eq!(
            super::git_home_from(variables(Some("/home/me"), drive, path), true, profile),
            Some(PathBuf::from("/home/me"))
        );
        assert_eq!(
            super::git_home_from(variables(None, drive, path), true, profile),
            Some(fixture.path().to_path_buf())
        );
        assert_eq!(
            super::git_home_from(variables(None, drive, "/missing-folder"), true, profile),
            Some(PathBuf::from("/profile"))
        );
        assert_eq!(
            super::git_home_from(variables(None, drive, path), false, profile),
            Some(PathBuf::from("/profile"))
        );
    }

    /// A `.git` that links to a `.git` file leads where the file says, as
    /// git follows it, a relative `gitdir:` taken from the workspace.
    #[cfg(unix)]
    #[test]
    fn a_git_link_to_a_git_file_names_the_repository_folder() {
        let fixture = crate::workspace_tempdir().unwrap();
        let real = fixture.path().join("real-git");
        let workspace = fixture.path().join("workspace");
        std::fs::create_dir(&real).unwrap();
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(workspace.join("gitfile"), "gitdir: ../real-git\n").unwrap();
        crate::tests::symlink("gitfile", workspace.join(".git")).unwrap();

        assert_eq!(own_git_dir(&workspace), Some(real));
    }

    #[test]
    fn a_command_names_the_repository_and_runs_no_monitor() {
        let repository = TrustedRepository {
            program: PathBuf::from("/usr/bin/git"),
            git_dir: PathBuf::from("/repo/.git"),
            work_tree: PathBuf::from("/repo"),
            common_dir: PathBuf::from("/repo/.git"),
            search_path: None,
        };

        let command = repository.command(&["status", "--short"]);

        assert_eq!(command.get_program(), "/usr/bin/git");
        let arguments: Vec<_> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            arguments,
            [
                "-c",
                "safe.bareRepository=explicit",
                "-c",
                "core.fsmonitor=false",
                "--git-dir=/repo/.git",
                "--work-tree=/repo",
                "status",
                "--short"
            ]
        );
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == "GIT_DIR" && value.is_none()),
            "a GIT_DIR in Risso's environment does not decide the repository"
        );
    }
}
