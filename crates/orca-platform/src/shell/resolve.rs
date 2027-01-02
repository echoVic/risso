use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::PlatformError;
use crate::host::{HostPlatform, OperatingSystem};

use super::{PowerShellEdition, ShellKind, ShellSpec};

pub struct ShellResolver<P> {
    host: HostPlatform,
    probe: P,
}

impl<P> ShellResolver<P>
where
    P: Fn(&str) -> Option<PathBuf>,
{
    pub fn new(host: HostPlatform, probe: P) -> Self {
        Self { host, probe }
    }

    pub fn resolve(&self, explicit_override: Option<&str>) -> Result<ShellSpec, PlatformError> {
        if let Some(value) = explicit_override {
            return self.resolve_override(value);
        }
        match self.host.os {
            OperatingSystem::Windows => self.resolve_windows_default(),
            OperatingSystem::MacOs | OperatingSystem::Linux => self.resolve_unix_default(),
            _ => Err(PlatformError::UnsupportedHost {
                platform: self.host.clone(),
            }),
        }
    }

    pub fn resolve_from_environment(&self) -> Result<ShellSpec, PlatformError> {
        let override_value = crate::brand::env_var_os("SHELL")
            .map(|value| {
                value
                    .into_string()
                    .map_err(|_| PlatformError::InvalidShellOverride {
                        value: "<non-utf8>".to_string(),
                        reason: "RISSO_SHELL (or ORCA_SHELL) must be valid UTF-8".to_string(),
                    })
            })
            .transpose()?;
        self.resolve(override_value.as_deref())
    }

    fn resolve_override(&self, value: &str) -> Result<ShellSpec, PlatformError> {
        if value.trim().is_empty() {
            return Err(PlatformError::InvalidShellOverride {
                value: value.to_string(),
                reason: "the value is empty".to_string(),
            });
        }
        let executable =
            (self.probe)(value).ok_or_else(|| PlatformError::InvalidShellOverride {
                value: value.to_string(),
                reason: "the executable does not exist or is not available".to_string(),
            })?;
        let kind = match self.host.os {
            OperatingSystem::Windows => windows_override_kind(value)?,
            OperatingSystem::MacOs | OperatingSystem::Linux => ShellKind::Posix,
            _ => {
                return Err(PlatformError::UnsupportedHost {
                    platform: self.host.clone(),
                });
            }
        };
        Ok(ShellSpec::new(executable, kind))
    }

    fn resolve_windows_default(&self) -> Result<ShellSpec, PlatformError> {
        // Windows PowerShell 5.1 enters ConstrainedLanguage inside Orca's
        // AppContainer sandbox, which cannot satisfy the general shell
        // contract. Prefer cmd.exe as the built-in restricted-mode fallback;
        // callers can still select powershell.exe explicitly for full access.
        for (candidate, kind) in [
            ("pwsh.exe", ShellKind::PowerShell(PowerShellEdition::Core)),
            ("cmd.exe", ShellKind::Cmd),
            (
                "powershell.exe",
                ShellKind::PowerShell(PowerShellEdition::Windows),
            ),
        ] {
            if let Some(executable) = (self.probe)(candidate) {
                return Ok(ShellSpec::new(executable, kind));
            }
        }
        Err(PlatformError::ExecutableNotFound {
            executable: "pwsh.exe, cmd.exe, or powershell.exe".to_string(),
        })
    }

    fn resolve_unix_default(&self) -> Result<ShellSpec, PlatformError> {
        (self.probe)("sh")
            .map(|executable| ShellSpec::new(executable, ShellKind::Posix))
            .ok_or_else(|| PlatformError::ExecutableNotFound {
                executable: "sh".to_string(),
            })
    }
}

impl ShellResolver<fn(&str) -> Option<PathBuf>> {
    pub fn for_current_host() -> Self {
        Self::new(HostPlatform::current(), find_executable)
    }

    /// Like [`Self::for_current_host`], but the executable guard also rejects anything inside
    /// `workspace` — which is the directory the caller actually runs in, and is frequently not
    /// the process working directory (`orca exec --cwd …` from elsewhere).
    pub fn for_current_host_in(
        workspace: impl Into<PathBuf>,
    ) -> ShellResolver<impl Fn(&str) -> Option<PathBuf>> {
        let workspace = workspace.into();
        ShellResolver::new(HostPlatform::current(), move |candidate: &str| {
            find_executable_in(candidate, Some(&workspace))
        })
    }

    /// Like [`Self::for_current_host`], for a shell that runs outside the
    /// sandbox while the session's commands can write `guard_roots`: the
    /// POSIX shell is `/bin/sh` itself, and another name is looked up only
    /// in the absolute folders of `PATH` outside every one of them
    /// ([`resolve_program_outside`]), then in the standard Windows install
    /// folders outside them. A shell named by its path is taken as named.
    pub fn for_current_host_outside(
        guard_roots: Vec<PathBuf>,
    ) -> ShellResolver<impl Fn(&str) -> Option<PathBuf>> {
        ShellResolver::new(HostPlatform::current(), move |candidate: &str| {
            find_executable_outside(candidate, env::var_os("PATH").as_deref(), &guard_roots)
        })
    }
}

/// `candidate` as [`ShellResolver::for_current_host_outside`] finds it, on
/// the search path `path`.
fn find_executable_outside(
    candidate: &str,
    path: Option<&OsStr>,
    guard_roots: &[PathBuf],
) -> Option<PathBuf> {
    let candidate_path = Path::new(candidate);
    if candidate_path.components().count() > 1 {
        return absolute_existing_path(candidate_path);
    }
    // Named by its path, so that a multi-call shell (BusyBox) sees the name
    // it runs as, and nothing on the search path stands in for it.
    if cfg!(unix) && candidate == "sh" && Path::new("/bin/sh").is_file() {
        return Some(PathBuf::from("/bin/sh"));
    }
    resolve_program_outside(candidate, path, guard_roots)
        .map(|program| ordinary_program_path(&program))
        .or_else(|| find_standard_windows_executable_outside(candidate, guard_roots))
}

/// `path` without the `\\?\` prefix `canonicalize` gives on Windows, which
/// some programs do not take as their own name; as it is elsewhere.
fn ordinary_program_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(text) = path.to_str()
        && let Ok(ordinary) = crate::fs::ordinary_windows_path(text)
    {
        return PathBuf::from(ordinary.as_ref());
    }
    path.to_path_buf()
}

/// The search path `path` without its relative folders and the folders that
/// resolve inside one of `guard_roots`: the search path of a program that
/// runs outside the sandbox and looks up programs by name, which must not
/// find one the session's commands could have put there.
pub fn search_path_outside(path: &OsStr, guard_roots: &[PathBuf]) -> OsString {
    let kept = env::split_paths(path)
        .filter(|directory| {
            directory.is_absolute()
                && !guard_roots
                    .iter()
                    .any(|root| is_current_directory_executable(directory, root))
        })
        .collect::<Vec<_>>();
    env::join_paths(kept).unwrap_or_default()
}

fn windows_override_kind(value: &str) -> Result<ShellKind, PlatformError> {
    let normalized = value.replace('\\', "/");
    let name = normalized.rsplit('/').next().unwrap_or(&normalized);
    match name.to_ascii_lowercase().as_str() {
        "pwsh" | "pwsh.exe" => Ok(ShellKind::PowerShell(PowerShellEdition::Core)),
        "powershell" | "powershell.exe" => Ok(ShellKind::PowerShell(PowerShellEdition::Windows)),
        "cmd" | "cmd.exe" => Ok(ShellKind::Cmd),
        "bash" | "bash.exe" => Ok(ShellKind::GitBash),
        _ => Err(PlatformError::InvalidShellOverride {
            value: value.to_string(),
            reason: "expected pwsh.exe, powershell.exe, cmd.exe, or explicitly selected bash.exe"
                .to_string(),
        }),
    }
}

/// Check whether a bare command can be found on the supplied PATH. Windows
/// checks the supplied PATHEXT or the conventional extensions if it is unset.
pub fn executable_on_path(command: &str, path: Option<&OsStr>, pathext: Option<&OsStr>) -> bool {
    let Some(path) = path else { return false };
    let candidates = if cfg!(windows) {
        let extensions = pathext
            .and_then(OsStr::to_str)
            .unwrap_or(".COM;.EXE;.BAT;.CMD");
        extensions
            .split(';')
            .map(str::trim)
            .filter(|extension| !extension.is_empty())
            .map(|extension| format!("{command}{extension}"))
            .collect::<Vec<_>>()
    } else {
        vec![command.to_owned()]
    };
    std::env::split_paths(path).any(|directory| {
        candidates
            .iter()
            .any(|candidate| is_executable(&directory.join(candidate)))
    })
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

fn find_executable(candidate: &str) -> Option<PathBuf> {
    find_executable_in(candidate, None)
}

/// Resolve `candidate` on `PATH`, refusing anything that lives inside the process working
/// directory *or* inside `workspace` (the caller's actual project root).
///
/// Both roots are checked on purpose: the process cwd is a shadowing vector of its own, and a
/// workspace passed via `--cwd` is the directory whose executables the guard is really about
/// (issue #71 — a repository-supplied `sh` used to win whenever the two differed).
fn find_executable_in(candidate: &str, workspace: Option<&Path>) -> Option<PathBuf> {
    let candidate_path = Path::new(candidate);
    if candidate_path.components().count() > 1 {
        return absolute_existing_path(candidate_path);
    }
    let guard_roots = executable_guard_roots(workspace);
    let path = env::var_os("PATH");
    find_on_path(
        &[candidate_path],
        path.as_deref().into_iter().flat_map(env::split_paths),
        &guard_roots,
        absolute_existing_path,
    )
    .or_else(|| {
        find_standard_windows_executable(candidate, guard_roots.first().map(PathBuf::as_path))
    })
}

pub(crate) fn executable_guard_roots(workspace: Option<&Path>) -> Vec<PathBuf> {
    let mut guard_roots: Vec<PathBuf> = Vec::new();
    if let Some(current_directory) = env::current_dir().ok() {
        guard_roots.push(current_directory);
    }
    if let Some(workspace) = workspace {
        guard_roots.push(workspace.to_path_buf());
    }
    guard_roots
}

fn find_on_path(
    candidates: &[impl AsRef<Path>],
    mut directories: impl Iterator<Item = PathBuf>,
    guard_roots: &[PathBuf],
    resolve_candidate: impl Fn(&Path) -> Option<PathBuf>,
) -> Option<PathBuf> {
    directories.find_map(|directory| {
        candidates.iter().find_map(|candidate| {
            let candidate_path = directory.join(candidate.as_ref());
            if guard_roots
                .iter()
                .any(|root| is_current_directory_executable(&candidate_path, root))
            {
                return None;
            }
            resolve_candidate(&candidate_path)
        })
    })
}

#[cfg(any(windows, test))]
/// Resolve a Windows command name in PATH directory order. An explicit `.com`,
/// `.exe`, `.bat`, or `.cmd` suffix is tried as-is. For a bare name or a name
/// ending in another suffix (such as `pip3.12`), try those four launchable
/// suffixes in PATHEXT order within each directory. Other PATHEXT entries,
/// such as `.JS`, are skipped because they need a file association, which
/// these launchers don't use. If no directory has a launchable candidate,
/// try the name as written, again in PATH order. Skip files shorter than two
/// bytes or with a readable prefix other than `MZ`. If opening the file fails
/// or a read error other than an early EOF occurs, leave the decision to Windows.
/// Both passes apply the caller's guard roots. Native launchers first run their
/// original std-style lookup.
pub(crate) fn find_windows_program_on_path(
    program: &OsStr,
    pathext: Option<&OsStr>,
    directories: impl Iterator<Item = PathBuf>,
    guard_roots: &[PathBuf],
) -> Option<PathBuf> {
    if program
        .as_encoded_bytes()
        .last_chunk::<4>()
        .is_some_and(|suffix| is_launchable_windows_extension(suffix))
    {
        return find_on_path(&[program], directories, guard_roots, absolute_existing_path);
    }
    let directories = directories.collect::<Vec<_>>();
    let candidates = pathext
        .and_then(OsStr::to_str)
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .map(str::trim)
        .filter(|extension| is_launchable_windows_extension(extension.as_bytes()))
        .map(|extension| {
            let mut name = OsString::from(program);
            name.push(extension);
            name
        })
        .collect::<Vec<_>>();
    find_on_path(
        &candidates,
        directories.iter().cloned(),
        guard_roots,
        absolute_existing_path,
    )
    .or_else(|| {
        find_on_path(&[program], directories.into_iter(), guard_roots, |path| {
            absolute_existing_path(path).filter(|path| could_be_windows_image(path))
        })
    })
}

#[cfg(any(windows, test))]
fn could_be_windows_image(path: &Path) -> bool {
    use std::io::{ErrorKind, Read};

    let Ok(mut file) = std::fs::File::open(path) else {
        return true;
    };
    let mut prefix = [0; 2];
    match file.read_exact(&mut prefix) {
        Ok(()) => prefix == *b"MZ",
        Err(error) => error.kind() != ErrorKind::UnexpectedEof,
    }
}

#[cfg(any(windows, test))]
fn is_launchable_windows_extension(extension: &[u8]) -> bool {
    [b".com", b".exe", b".bat", b".cmd"]
        .iter()
        .any(|allowed| extension.eq_ignore_ascii_case(*allowed))
}

#[cfg(windows)]
fn find_standard_windows_executable(candidate: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let program_files = env::var_os("ProgramFiles").map(PathBuf::from);
    let system_root = env::var_os("SystemRoot").map(PathBuf::from);
    let comspec = env::var_os("COMSPEC").map(PathBuf::from);
    standard_windows_executable_candidates(
        candidate,
        program_files.as_deref(),
        system_root.as_deref(),
        comspec.as_deref(),
    )
    .into_iter()
    .find_map(|candidate_path| {
        if cwd.is_some_and(|cwd| is_current_directory_executable(&candidate_path, cwd)) {
            return None;
        }
        absolute_existing_path(&candidate_path)
    })
}

#[cfg(not(windows))]
fn find_standard_windows_executable(_candidate: &str, _cwd: Option<&Path>) -> Option<PathBuf> {
    None
}

/// The standard Windows install of the shell `candidate`, outside every one
/// of `guard_roots`.
#[cfg(windows)]
fn find_standard_windows_executable_outside(
    candidate: &str,
    guard_roots: &[PathBuf],
) -> Option<PathBuf> {
    let program_files = env::var_os("ProgramFiles").map(PathBuf::from);
    let system_root = env::var_os("SystemRoot").map(PathBuf::from);
    let comspec = env::var_os("COMSPEC").map(PathBuf::from);
    standard_windows_executable_candidates(
        candidate,
        program_files.as_deref(),
        system_root.as_deref(),
        comspec.as_deref(),
    )
    .into_iter()
    .find_map(|candidate_path| {
        if guard_roots
            .iter()
            .any(|root| is_current_directory_executable(&candidate_path, root))
        {
            return None;
        }
        absolute_existing_path(&candidate_path)
    })
}

#[cfg(not(windows))]
fn find_standard_windows_executable_outside(
    _candidate: &str,
    _guard_roots: &[PathBuf],
) -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn standard_windows_executable_candidates(
    candidate: &str,
    program_files: Option<&Path>,
    system_root: Option<&Path>,
    comspec: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    match candidate.to_ascii_lowercase().as_str() {
        "pwsh" | "pwsh.exe" => {
            if let Some(program_files) = program_files {
                candidates.push(program_files.join("PowerShell").join("7").join("pwsh.exe"));
            }
            candidates.push(PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe"));
        }
        "powershell" | "powershell.exe" => {
            if let Some(system_root) = system_root {
                candidates.push(
                    system_root
                        .join("System32")
                        .join("WindowsPowerShell")
                        .join("v1.0")
                        .join("powershell.exe"),
                );
            }
            candidates.push(PathBuf::from(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            ));
        }
        "cmd" | "cmd.exe" => {
            if let Some(comspec) = comspec {
                candidates.push(comspec.to_path_buf());
            }
            if let Some(system_root) = system_root {
                candidates.push(system_root.join("System32").join("cmd.exe"));
            }
            candidates.push(PathBuf::from(r"C:\Windows\System32\cmd.exe"));
        }
        _ => {}
    }
    candidates
}

/// Resolve a bare child-process name to an absolute executable path before a
/// broker clears the child environment. On Windows this also handles
/// `.cmd`/`.bat` launchers exposed through `PATHEXT` (for example npm's
/// `npx.cmd`).
pub fn resolve_program(program: &str) -> Option<PathBuf> {
    resolve_program_in(program, None)
}

/// Like [`resolve_program`], with the workspace root added to the shadowing guard.
pub fn resolve_program_in(program: &str, workspace: Option<&Path>) -> Option<PathBuf> {
    if program.contains('/') || program.contains('\\') {
        return None;
    }
    #[cfg(windows)]
    {
        let guard_roots = executable_guard_roots(workspace);
        let path = env::var_os("PATH");
        find_windows_program_on_path(
            OsStr::new(program),
            env::var_os("PATHEXT").as_deref(),
            path.as_deref().into_iter().flat_map(env::split_paths),
            &guard_roots,
        )
        .or_else(|| {
            find_standard_windows_executable(program, guard_roots.first().map(PathBuf::as_path))
        })
    }
    #[cfg(not(windows))]
    {
        find_executable_in(program, workspace)
    }
}

/// Resolve the bare program name `program` on the absolute folders of
/// `path`, outside every one of `guard_roots`, and return it as it resolves.
/// A folder that resolves inside a guard root is passed over whole, and so
/// is a candidate that resolves inside one: what such a folder holds can
/// change before the program runs, also when it holds a link that leads
/// outside. The candidate is returned resolved, links and all, so running
/// it does not go through a path a guard root could change; for the same
/// reason relative folders on `path` (`.`, an empty entry, `bin`) are
/// skipped. On Unix the candidate must be executable, as the operating
/// system's own search requires; on Windows `program` is looked up as
/// written, so it names its extension (`git.exe`), and the result is in the
/// `\\?\` form `canonicalize` gives.
pub fn resolve_program_outside(
    program: &str,
    path: Option<&OsStr>,
    guard_roots: &[PathBuf],
) -> Option<PathBuf> {
    if program.contains('/') || program.contains('\\') {
        return None;
    }
    let inside_a_guard_root = |path: &Path| {
        guard_roots
            .iter()
            .any(|root| is_current_directory_executable(path, root))
    };
    path.into_iter()
        .flat_map(env::split_paths)
        .filter(|directory| directory.is_absolute() && !inside_a_guard_root(directory))
        .find_map(|directory| {
            let candidate = directory.join(program);
            if !candidate.is_file() || !is_executable(&candidate) {
                return None;
            }
            let resolved = std::fs::canonicalize(&candidate).ok()?;
            (!inside_a_guard_root(&resolved)).then_some(resolved)
        })
}

#[cfg(all(test, windows))]
fn plan_program(
    program: &str,
    is_windows: bool,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    if !is_windows || program.contains('/') || program.contains('\\') {
        return None;
    }
    resolve(program)
}

fn is_current_directory_executable(path: &Path, cwd: &Path) -> bool {
    let candidate = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let current = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    #[cfg(windows)]
    {
        let candidate = candidate
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        let current = current
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        return candidate == current || candidate.starts_with(&format!("{current}\\"));
    }
    #[cfg(not(windows))]
    {
        candidate.starts_with(&current)
    }
}

fn absolute_existing_path(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    // Keep the path that was found instead of its canonical target. BusyBox-style multicall
    // binaries pick their applet from argv[0], so canonicalising `/bin/sh` (a symlink to
    // `/bin/busybox`) made every shell command run as `/bin/busybox -c …` and fail with
    // `-c: applet not found` (exit 127) — issue #70. The kernel still resolves the symlink at
    // exec time and argv[0] keeps the invoked name.
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        env::current_dir().ok().map(|cwd| cwd.join(path))
    }
}

#[cfg(all(test, not(windows)))]
mod multicall_shell_tests {
    use super::absolute_existing_path;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn symlinked_shell_keeps_its_invoked_name() {
        let dir = tempfile::tempdir().unwrap();
        let multicall = dir.path().join("busybox");
        std::fs::write(&multicall, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&multicall, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sh = dir.path().join("sh");
        symlink(&multicall, &sh).unwrap();

        // BusyBox decides its applet from argv[0]; resolving `/bin/sh` to `/bin/busybox`
        // turned `-c` into an applet lookup (issue #70).
        assert_eq!(absolute_existing_path(&sh), Some(sh.clone()));
        assert_ne!(absolute_existing_path(&sh), Some(multicall));
    }
}

#[cfg(all(test, not(windows)))]
mod workspace_guard_tests {
    use super::{find_executable_in, resolve_program_in};

    #[test]
    fn workspace_executable_is_not_resolved_even_when_the_process_cwd_differs() {
        let workspace = tempfile::tempdir().unwrap();
        let bin = workspace.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let shim = bin.join("orca-guard-probe");
        std::fs::write(&shim, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let previous = std::env::var_os("PATH").unwrap_or_default();
        let mut entries = vec![bin.clone()];
        entries.extend(std::env::split_paths(&previous));
        let patched_path = std::env::join_paths(entries).unwrap();

        // SAFETY: the variable is restored before the test returns.
        unsafe { std::env::set_var("PATH", &patched_path) };
        let guarded = find_executable_in("orca-guard-probe", Some(workspace.path()));
        let unguarded = find_executable_in("orca-guard-probe", None);

        unsafe { std::env::set_var("PATH", &previous) };

        assert!(
            guarded.is_none(),
            "an executable inside the configured workspace must be rejected"
        );
        assert!(
            unguarded.is_some(),
            "the guard is scoped to the workspace root and the process cwd"
        );
        assert!(resolve_program_in("orca-guard-probe", Some(workspace.path())).is_none());
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::{
        is_current_directory_executable, plan_program, standard_windows_executable_candidates,
    };
    use std::path::Path;

    #[test]
    fn shell_lookup_rejects_current_directory_and_descendants() {
        let cwd = Path::new(r"C:\Work\repo");
        assert!(is_current_directory_executable(
            Path::new(r"C:\Work\repo\pwsh.exe"),
            cwd,
        ));
        assert!(is_current_directory_executable(
            Path::new(r"C:\Work\repo\tools\cmd.exe"),
            cwd,
        ));
        assert!(!is_current_directory_executable(
            Path::new(r"C:\Windows\System32\cmd.exe"),
            cwd,
        ));
    }

    #[test]
    fn bare_windows_launcher_can_be_resolved_without_touching_absolute_paths() {
        let resolved = plan_program("npx", true, |program| {
            assert_eq!(program, "npx");
            Some(Path::new(r"C:\Node\npx.cmd").to_path_buf())
        });
        assert_eq!(resolved, Some(Path::new(r"C:\Node\npx.cmd").to_path_buf()));
        assert_eq!(
            plan_program(r"C:\Node\npx.cmd", true, |_| {
                panic!("absolute launcher paths must not be resolved")
            }),
            None,
        );
    }

    #[test]
    fn native_shell_fallbacks_use_standard_windows_install_roots() {
        let program_files = Path::new(r"D:\Program Files");
        let system_root = Path::new(r"D:\Windows");
        let comspec = Path::new(r"D:\Windows\System32\cmd.exe");

        assert_eq!(
            standard_windows_executable_candidates(
                "pwsh.exe",
                Some(program_files),
                Some(system_root),
                Some(comspec),
            )[0],
            Path::new(r"D:\Program Files\PowerShell\7\pwsh.exe")
        );
        assert_eq!(
            standard_windows_executable_candidates(
                "powershell.exe",
                Some(program_files),
                Some(system_root),
                Some(comspec),
            )[0],
            Path::new(r"D:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        );
        assert_eq!(
            standard_windows_executable_candidates(
                "cmd.exe",
                Some(program_files),
                Some(system_root),
                Some(comspec),
            )[0],
            comspec
        );
    }
}

#[cfg(all(test, unix))]
mod outside_guard_tests {
    use super::{find_executable_outside, search_path_outside};
    use std::path::{Path, PathBuf};

    fn program(path: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.canonicalize().unwrap()
    }

    #[test]
    fn a_shell_is_not_looked_up_in_a_folder_the_commands_can_write() {
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        let planted = program(&workspace.join("bin").join("zsh"));
        let system = program(&fixture.path().join("system").join("zsh"));
        let path =
            std::env::join_paths([planted.parent().unwrap(), system.parent().unwrap()]).unwrap();

        assert_eq!(
            find_executable_outside("zsh", Some(&path), std::slice::from_ref(&workspace)),
            Some(system)
        );
        assert_eq!(
            find_executable_outside("zsh", Some(&path), &[]),
            Some(planted)
        );
    }

    #[test]
    fn the_posix_shell_is_bin_sh_itself() {
        let fixture = tempfile::tempdir().unwrap();
        let elsewhere = program(&fixture.path().join("bin").join("sh"));
        let path = std::env::join_paths([elsewhere.parent().unwrap()]).unwrap();

        assert_eq!(
            find_executable_outside("sh", Some(&path), &[]),
            Some(PathBuf::from("/bin/sh"))
        );
        assert_eq!(
            find_executable_outside("/bin/sh", Some(&path), &[]),
            Some(PathBuf::from("/bin/sh"))
        );
    }

    #[test]
    fn the_search_path_outside_leaves_out_relative_and_guarded_folders() {
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().join("workspace");
        let inside = workspace.join("node_modules").join(".bin");
        let outside = fixture.path().join("tools");
        for folder in [&inside, &outside] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let path = std::env::join_paths([
            Path::new("bin"),
            Path::new("."),
            inside.as_path(),
            outside.as_path(),
            Path::new("/usr/bin"),
        ])
        .unwrap();

        let kept = search_path_outside(&path, std::slice::from_ref(&workspace));

        assert_eq!(
            std::env::split_paths(&kept).collect::<Vec<_>>(),
            [outside, PathBuf::from("/usr/bin")]
        );
    }
}

#[cfg(all(test, unix))]
mod unix_tests {
    use super::resolve_program;

    #[test]
    fn bare_program_resolves_to_an_absolute_path_for_cleared_child_environments() {
        let resolved = resolve_program("sh").expect("the POSIX shell must be discoverable");
        assert!(resolved.is_absolute());
        assert!(resolved.is_file());
    }
}

#[cfg(test)]
mod path_lookup_tests {
    use super::*;

    #[test]
    fn windows_dotted_name_tries_pathext() {
        let directory = tempfile::tempdir().unwrap();
        let expected = directory.path().join("tool3.12.exe");
        std::fs::write(&expected, b"").unwrap();
        let resolved = find_windows_program_on_path(
            OsStr::new("tool3.12"),
            Some(OsStr::new(".exe;.cmd")),
            [directory.path().to_path_buf()].into_iter(),
            &[],
        );
        assert_eq!(
            resolved,
            Some(expected),
            "a dotted tool name can omit its .exe suffix"
        );
    }

    #[test]
    fn windows_path_skips_shell_associations() {
        let root = tempfile::tempdir().unwrap();
        let early = root.path().join("early");
        let late = root.path().join("late");
        std::fs::create_dir(&early).unwrap();
        std::fs::create_dir(&late).unwrap();
        std::fs::write(early.join("tool.Js"), b"\n").unwrap();
        let expected = late.join("tool.exe");
        std::fs::write(&expected, b"").unwrap();
        let resolved = find_windows_program_on_path(
            OsStr::new("tool"),
            Some(OsStr::new(".exe;.Js;.VBS")),
            [early, late].into_iter(),
            &[],
        );
        assert_eq!(
            resolved,
            Some(expected),
            "file associations cannot shadow a native program"
        );
    }

    #[test]
    fn windows_bare_name_prefers_launchable_suffixes_and_keeps_path_guards() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        for directory in [&workspace, &first, &second] {
            std::fs::create_dir(directory).unwrap();
        }
        std::fs::write(workspace.join("npx.exe"), b"workspace executable").unwrap();
        std::fs::write(first.join("npx"), b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::write(first.join("npx.cmd"), b"@exit /b 0\r\n").unwrap();
        std::fs::write(second.join("npx.exe"), b"other executable").unwrap();

        let located = find_windows_program_on_path(
            OsStr::new("npx"),
            Some(OsStr::new(".exe;.cmd")),
            [workspace.clone(), first.clone(), second].into_iter(),
            &[workspace],
        );
        assert_eq!(
            located,
            Some(first.join("npx.cmd")),
            "Windows lookup must prefer a launchable .cmd over a POSIX script and keep the guards"
        );
    }

    #[test]
    fn windows_path_falls_back_to_an_extensionless_file() {
        let directory = tempfile::tempdir().unwrap();
        let expected = directory.path().join("tool");
        std::fs::write(&expected, b"MZfixture").unwrap();
        assert_eq!(
            find_windows_program_on_path(
                OsStr::new("tool"),
                None,
                [directory.path().to_owned()].into_iter(),
                &[]
            ),
            Some(expected),
            "an extensionless PE must resolve when every suffixed candidate misses"
        );
    }

    #[test]
    fn windows_path_falls_back_to_a_name_with_another_suffix() {
        let directory = tempfile::tempdir().unwrap();
        let expected = directory.path().join("tool.v2");
        std::fs::write(&expected, b"MZfixture").unwrap();
        assert_eq!(
            find_windows_program_on_path(
                OsStr::new("tool.v2"),
                None,
                [directory.path().to_owned()].into_iter(),
                &[]
            ),
            Some(expected),
            "the resolver must preserve an as-written PE filename with an uncommon suffix"
        );
    }

    #[test]
    fn windows_path_prefers_a_later_executable_to_an_early_extensionless_file() {
        let early = tempfile::tempdir().unwrap();
        let late = tempfile::tempdir().unwrap();
        std::fs::write(early.path().join("tool"), b"MZfixture").unwrap();
        let expected = late.path().join("tool.exe");
        std::fs::write(&expected, b"fixture").unwrap();
        assert_eq!(
            find_windows_program_on_path(
                OsStr::new("tool"),
                Some(OsStr::new(".exe")),
                [early.path().to_owned(), late.path().to_owned()].into_iter(),
                &[],
            ),
            Some(expected),
            "an extensionless PE must wait until the suffix search has exhausted PATH"
        );
    }

    #[test]
    fn windows_path_misses_when_only_as_written_match_is_a_script() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("tool"), b"#!/bin/sh\nexit 0\n").unwrap();
        assert_eq!(
            find_windows_program_on_path(
                OsStr::new("tool"),
                Some(OsStr::new(".exe")),
                [directory.path().to_owned()].into_iter(),
                &[],
            ),
            None,
            "the as-written fallback must skip a script that CreateProcessW cannot start"
        );
    }

    #[test]
    fn windows_path_skips_an_early_as_written_script_for_a_later_pe() {
        let early = tempfile::tempdir().unwrap();
        let late = tempfile::tempdir().unwrap();
        let programs = ["tool", "tool.v2"];
        let resolved = programs.map(|program| {
            std::fs::write(early.path().join(program), b"#!/bin/sh\nexit 0\n").unwrap();
            std::fs::write(late.path().join(program), b"MZfixture").unwrap();
            find_windows_program_on_path(
                OsStr::new(program),
                Some(OsStr::new(".exe")),
                [early.path().to_owned(), late.path().to_owned()].into_iter(),
                &[],
            )
        });
        assert_eq!(
            resolved,
            programs.map(|program| Some(late.path().join(program))),
            "an early script must not hide a later as-written PE for either name"
        );
    }

    #[test]
    fn windows_path_skips_as_written_files_shorter_than_a_header() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("empty"), b"").unwrap();
        std::fs::write(directory.path().join("short"), b"M").unwrap();
        let resolved = ["empty", "short"].map(|program| {
            find_windows_program_on_path(
                OsStr::new(program),
                None,
                [directory.path().to_owned()].into_iter(),
                &[],
            )
        });
        assert_eq!(resolved, [None, None]);
    }

    #[test]
    fn windows_path_guards_a_later_as_written_pe_after_a_script() {
        let early = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let late = tempfile::tempdir().unwrap();
        std::fs::write(early.path().join("tool"), b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::write(workspace.path().join("tool"), b"MZworkspace").unwrap();
        let expected = late.path().join("tool");
        std::fs::write(&expected, b"MZfixture").unwrap();
        assert_eq!(
            find_windows_program_on_path(
                OsStr::new("tool"),
                None,
                [early.path(), workspace.path(), late.path()]
                    .map(Path::to_owned)
                    .into_iter(),
                &[workspace.path().to_owned()],
            ),
            Some(expected),
            "skipping a script must still exclude PEs under the guard roots"
        );
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn windows_path_keeps_an_as_written_file_that_cannot_be_read() {
        let directory = tempfile::tempdir().unwrap();
        let unreadable = directory.path().join("tool");
        std::fs::write(&unreadable, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::File::open(&unreadable).is_ok() {
                eprintln!("mode 000 is readable with this test user's privileges");
                return;
            }
        }
        #[cfg(windows)]
        let _lock = {
            use std::os::windows::fs::OpenOptionsExt;
            // Keep the file visible to metadata lookups while denying a data read.
            std::fs::OpenOptions::new()
                .write(true)
                .share_mode(0)
                .open(&unreadable)
                .unwrap()
        };
        assert!(std::fs::File::open(&unreadable).is_err());
        assert_eq!(
            find_windows_program_on_path(
                OsStr::new("tool"),
                None,
                [directory.path().to_owned()].into_iter(),
                &[],
            ),
            Some(unreadable),
            "a file with unreadable contents may still be launchable"
        );
    }

    #[test]
    fn windows_path_guards_the_as_written_fallback() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("tool"), b"MZfixture").unwrap();
        let workspace = workspace.path().to_owned();
        assert_eq!(
            find_windows_program_on_path(
                OsStr::new("tool"),
                None,
                [workspace.clone()].into_iter(),
                &[workspace],
            ),
            None,
            "the fallback must also exclude files under the guard roots"
        );
    }

    #[test]
    fn path_lookup_requires_an_executable_risso() {
        let temp = tempfile::tempdir().unwrap();
        let path = std::env::join_paths([temp.path()]).unwrap();
        let pathext = Some(OsStr::new(".CMD"));
        assert!(!executable_on_path("risso", Some(&path), pathext));
        let risso = temp
            .path()
            .join(if cfg!(windows) { "risso.CMD" } else { "risso" });
        std::fs::write(&risso, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(!executable_on_path("risso", Some(&path), pathext));
            std::fs::set_permissions(&risso, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert!(executable_on_path("risso", Some(&path), pathext));
    }
}
