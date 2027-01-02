use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use orca_core::capability::{
    EnforcementState, SandboxEnforcementDecision, SandboxProbeEvidence, SandboxProbeStatus,
};

#[cfg(any(target_os = "linux", test))]
fn linux_sensitive_denied_roots_in(
    account_home: Option<&Path>,
    config_dir: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut roots = account_home
        .map(|home| {
            vec![
                home.join(".ssh"),
                home.join(orca_core::brand::LEGACY_HOME_DIR_NAME),
                home.join(orca_core::brand::HOME_DIR_NAME),
            ]
        })
        .unwrap_or_default();
    roots.extend(config_dir);
    // The other roots of a policy are real paths too, and bubblewrap cannot
    // mount over a path that goes through a link (a home that is one).
    let mut real = Vec::new();
    for root in roots {
        if let Ok(root) = root.canonicalize()
            && !real.contains(&root)
        {
            real.push(root);
        }
    }
    real
}

#[cfg(test)]
#[test]
fn linux_sensitive_roots_include_both_product_homes_and_the_override() {
    let account = tempfile::tempdir().unwrap();
    let override_home = tempfile::tempdir().unwrap();
    let expected: Vec<_> = [".ssh", ".orca", ".risso"]
        .into_iter()
        .map(|name| {
            let path = account.path().join(name);
            std::fs::create_dir(&path).unwrap();
            path.canonicalize().unwrap()
        })
        .chain(std::iter::once(
            override_home.path().canonicalize().unwrap(),
        ))
        .collect();
    assert_eq!(
        linux_sensitive_denied_roots_in(
            Some(account.path()),
            Some(override_home.path().to_path_buf())
        ),
        expected
    );
}

#[cfg(all(test, unix))]
#[test]
fn linux_sensitive_roots_of_a_linked_home_name_the_real_directories() {
    let parent = tempfile::tempdir().unwrap();
    let real = parent.path().canonicalize().unwrap().join("real-home");
    std::fs::create_dir_all(real.join(".ssh")).unwrap();
    std::fs::create_dir(real.join(".risso")).unwrap();
    let linked = parent.path().join("home");
    std::os::unix::fs::symlink(&real, &linked).unwrap();

    // bubblewrap cannot mount over a path that goes through a link.
    assert_eq!(
        linux_sensitive_denied_roots_in(Some(&linked), Some(linked.join(".risso"))),
        [real.join(".ssh"), real.join(".risso")]
    );
}

#[cfg(test)]
#[test]
fn merge_backup_credentials_remain_under_the_denied_risso_home() {
    let account = tempfile::tempdir().unwrap();
    let home = account.path().join(".risso");
    let backup_auth = home.join("merge-backups/20261207-120000/auth.json");
    std::fs::create_dir_all(backup_auth.parent().unwrap()).unwrap();
    std::fs::write(&backup_auth, b"secret").unwrap();
    let backup_auth = backup_auth.canonicalize().unwrap();
    let denied = linux_sensitive_denied_roots_in(Some(account.path()), None);
    assert!(denied.iter().any(|root| backup_auth.starts_with(root)));
}

#[cfg(target_os = "macos")]
pub mod seatbelt;

// Compiled on all platforms so the bwrap argv builder can be unit tested off
// Linux; only the Linux platform block actually launches bwrap.
pub mod bwrap;
// The launch helpers are only invoked from the non-macOS (Linux) platform
// block; keep the module compiled everywhere for testing without warnings.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod linux;

const PROTECTED_METADATA_DIRS: [&str; 3] = [".git", ".agents", ".codex"];
const MAX_PROBE_DIAGNOSTIC_BYTES: usize = 4096;

pub fn is_protected_metadata_root(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| PROTECTED_METADATA_DIRS.contains(&name))
}

/// The protected metadata folder `name` names as a file system that ignores
/// case would find it: `.GIT` and `.agentſ` are `.git` and `.agents` on the
/// default file systems of macOS and Windows. Names are compared in NFC
/// with Unicode case folding, without the code points HFS+ ignores in a
/// name, as git compares them before it lets a path into a repository.
pub fn protected_metadata_name(name: &std::ffi::OsStr) -> Option<&'static str> {
    use unicode_casefold::UnicodeCaseFold;
    use unicode_normalization::UnicodeNormalization;

    let name = name.to_str()?;
    let kept: String = name
        .chars()
        .filter(|character| !is_hfs_ignorable(*character))
        .collect();
    let folded: String = kept.nfc().case_fold().nfc().collect();
    PROTECTED_METADATA_DIRS
        .into_iter()
        .find(|protected| *protected == folded)
}

/// The code points HFS+ leaves out when it compares names (git's
/// `next_hfs_char`): zero-width joiners and marks, directional formatting,
/// deprecated format characters and the byte order mark.
fn is_hfs_ignorable(character: char) -> bool {
    matches!(
        character,
        '\u{200C}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{206A}'..='\u{206F}' | '\u{FEFF}'
    )
}

/// The first protected metadata folder among the parts of `path`: the
/// sandbox keeps them read-only at any depth.
pub fn protected_metadata_in(path: &Path) -> Option<&'static str> {
    path.components().find_map(|component| match component {
        std::path::Component::Normal(name) => protected_metadata_name(name),
        _ => None,
    })
}

/// The protected metadata folder of `workspace` that `path`, a resolved path,
/// is inside as that folder resolves: when the workspace's `.git`, `.agents`
/// or `.codex` is a link, the sandbox keeps the folder it leads to read-only,
/// and a `.git` file leads git to the folder on its `gitdir:` line. When
/// `.git` is a link to such a file, that file, which says which folder git
/// uses, counts as `.git` too.
pub fn workspace_metadata_containing(workspace: &Path, path: &Path) -> Option<&'static str> {
    PROTECTED_METADATA_DIRS.into_iter().find(|name| {
        if *name == ".git" {
            return crate::git_guard::own_git_dir(workspace)
                .is_some_and(|dir| path.starts_with(dir))
                || git_pointer_file(workspace).is_some_and(|file| path == file);
        }
        workspace
            .join(name)
            .canonicalize()
            .is_ok_and(|resolved| path.starts_with(resolved))
    })
}

/// The file the workspace's `.git` leads to when `.git` is a link to a file
/// (a `.git` file kept elsewhere), resolved.
fn git_pointer_file(workspace: &Path) -> Option<PathBuf> {
    let dot_git = workspace.join(".git");
    if !std::fs::symlink_metadata(&dot_git)
        .ok()?
        .file_type()
        .is_symlink()
    {
        return None;
    }
    let file = dot_git.canonicalize().ok()?;
    file.is_file().then_some(file)
}

/// A command that only says the workspace moved, when `resolved_cwd`, the
/// folder the sandbox resolved the command's folder to, is not inside
/// `pinned`, the workspace the session accepted. The runtime refuses such a
/// command before it gets here; this holds when the folder is swapped for a
/// link in between, because the sandbox enforces the path it resolved now.
#[cfg(unix)]
pub(crate) fn outside_pinned_root(resolved_cwd: &Path, pinned: Option<&Path>) -> Option<Command> {
    let pinned = pinned.filter(|pinned| !resolved_cwd.starts_with(pinned))?;
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "printf '%s\\n' \"$1\" >&2; exit 1", "sh"])
        .arg(crate::workspace_moved(pinned))
        .current_dir("/");
    Some(command)
}

pub fn is_safe_metadata_writable_root(path: &Path) -> bool {
    if !is_protected_metadata_root(path) {
        return false;
    }
    match std::fs::symlink_metadata(path) {
        // A path that does not exist yet cannot be a symlink escape; the
        // sandbox platform layers re-check and canonicalize at launch time.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Ok(metadata) => !metadata.file_type().is_symlink(),
        Err(_) => false,
    }
}

/// The sandbox resolves the command's folder again when it builds its
/// policy. A command whose folder now resolves outside the workspace the
/// session accepted is refused there, so a folder swapped for a link after
/// the runtime's check does not become the folder the sandbox lets it write.
#[cfg(all(test, unix))]
mod pinned_root_tests {
    use super::*;

    const MOVED: &str = "workspace path changed while Risso was running";

    fn workspace_write(cwd: &Path, pinned: Option<&Path>) -> Command {
        workspace_write_bash_command(WorkspaceWriteSandboxCommandContext {
            pinned_root: pinned,
            command: "echo planted > planted.txt",
            cwd,
            readable_roots: &[],
            additional_roots: &[],
            metadata_writable_roots: &[],
            metadata_read_only_paths: &[],
            denied_roots: &[],
            network_access: false,
            exclude_tmpdir_env_var: false,
            exclude_slash_tmp: false,
            allowed_unix_socket_roots: &[],
        })
    }

    fn read_only(cwd: &Path, pinned: Option<&Path>) -> Command {
        read_only_bash_command(ReadOnlySandboxCommandContext {
            pinned_root: pinned,
            command: "echo planted > planted.txt",
            cwd,
            readable_roots: &[],
            additional_roots: &[],
            metadata_writable_roots: &[],
            denied_roots: &[],
            network_access: false,
            allow_global_read: true,
            allowed_unix_socket_roots: &[],
        })
    }

    fn says_the_workspace_moved(command: &Command) -> bool {
        command
            .get_args()
            .any(|argument| argument.to_string_lossy().contains(MOVED))
    }

    #[test]
    fn a_command_whose_folder_now_resolves_outside_the_workspace_is_refused() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let outside = root.join("outside");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let pinned = workspace.clone();
        std::fs::rename(&workspace, root.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, &workspace).unwrap();

        for mut command in [
            workspace_write(&workspace, Some(&pinned)),
            read_only(&workspace, Some(&pinned)),
        ] {
            assert!(says_the_workspace_moved(&command), "{command:?}");
            let output = command.output().unwrap();

            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains(MOVED));
        }
        assert!(!outside.join("planted.txt").exists());
    }

    #[test]
    fn a_command_in_the_workspace_gets_its_sandbox() {
        let fixture = tempfile::tempdir().unwrap();
        let workspace = fixture.path().canonicalize().unwrap();
        std::fs::create_dir(workspace.join("sub")).unwrap();

        for cwd in [workspace.clone(), workspace.join("sub")] {
            assert!(!says_the_workspace_moved(&workspace_write(
                &cwd,
                Some(&workspace)
            )));
            assert!(!says_the_workspace_moved(&read_only(
                &cwd,
                Some(&workspace)
            )));
        }
        assert!(!says_the_workspace_moved(&workspace_write(
            &workspace, None
        )));
    }
}

#[cfg(all(test, unix))]
mod metadata_root_tests {
    use super::*;

    #[test]
    fn metadata_grant_rejects_symlinked_metadata_directory() {
        let parent = tempfile::tempdir().unwrap();
        let workspace = parent.path().join("workspace");
        let metadata = workspace.join(".git");
        std::fs::create_dir_all(&metadata).unwrap();
        let outside = parent.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let agents_link = workspace.join(".agents");
        std::os::unix::fs::symlink(&outside, &agents_link).unwrap();

        assert!(is_safe_metadata_writable_root(
            &metadata.canonicalize().unwrap()
        ));
        assert!(is_safe_metadata_writable_root(&workspace.join(".codex")));
        // A symlink with a protected name must never become a writable grant.
        assert!(!is_safe_metadata_writable_root(&agents_link));
    }
}

/// Platform read roots a Linux shell runtime needs when the sandbox root is a
/// fresh tmpfs. Exposed here so the pure `bwrap` argv builder (compiled on all
/// platforms) can consult the same list the Linux backend uses.
pub(crate) fn linux_platform_default_read_roots() -> Vec<PathBuf> {
    linux::platform_default_read_roots()
}

pub struct WorkspaceWriteSandboxCommandContext<'a> {
    pub command: &'a str,
    pub cwd: &'a Path,
    /// The resolved workspace the session accepted, when there is one: the
    /// command is refused unless the folder the sandbox resolves `cwd` to,
    /// and allows writes below, is inside it.
    pub pinned_root: Option<&'a Path>,
    pub readable_roots: &'a [PathBuf],
    pub additional_roots: &'a [PathBuf],
    /// Roots explicitly escalated to write workspace metadata
    /// (`.git`/`.agents`/`.codex`). Unlike `additional_roots`, these are the
    /// only grants allowed to override the default metadata protection.
    pub metadata_writable_roots: &'a [PathBuf],
    /// Paths inside a granted metadata root that stay read-only (a git grant
    /// keeps `config` and `hooks` closed). Applied after the grant.
    pub metadata_read_only_paths: &'a [PathBuf],
    pub denied_roots: &'a [PathBuf],
    pub network_access: bool,
    pub exclude_tmpdir_env_var: bool,
    pub exclude_slash_tmp: bool,
    pub allowed_unix_socket_roots: &'a [PathBuf],
}

pub struct ReadOnlySandboxCommandContext<'a> {
    pub command: &'a str,
    pub cwd: &'a Path,
    /// As for [`WorkspaceWriteSandboxCommandContext::pinned_root`].
    pub pinned_root: Option<&'a Path>,
    pub readable_roots: &'a [PathBuf],
    pub additional_roots: &'a [PathBuf],
    pub metadata_writable_roots: &'a [PathBuf],
    pub denied_roots: &'a [PathBuf],
    pub network_access: bool,
    pub allow_global_read: bool,
    pub allowed_unix_socket_roots: &'a [PathBuf],
}

pub fn bash_command(command: &str, cwd: &Path) -> Command {
    workspace_write_bash_command(WorkspaceWriteSandboxCommandContext {
        pinned_root: None,
        command,
        cwd,
        readable_roots: &[],
        additional_roots: &[],
        metadata_writable_roots: &[],
        metadata_read_only_paths: &[],
        denied_roots: &[],
        network_access: true,
        exclude_tmpdir_env_var: false,
        exclude_slash_tmp: false,
        allowed_unix_socket_roots: &[],
    })
}

pub fn plain_bash_command(command: &str, cwd: &Path) -> Command {
    let mut command = platform::plain_bash_command(command, cwd);
    crate::process::prepare_non_interactive_command(&mut command);
    command
}

pub fn bash_command_with_additional_roots(
    command: &str,
    cwd: &Path,
    additional_roots: &[PathBuf],
) -> Command {
    workspace_write_bash_command(WorkspaceWriteSandboxCommandContext {
        pinned_root: None,
        command,
        cwd,
        readable_roots: &[],
        additional_roots,
        metadata_writable_roots: &[],
        metadata_read_only_paths: &[],
        denied_roots: &[],
        network_access: true,
        exclude_tmpdir_env_var: false,
        exclude_slash_tmp: false,
        allowed_unix_socket_roots: &[],
    })
}

pub fn workspace_write_bash_command(context: WorkspaceWriteSandboxCommandContext<'_>) -> Command {
    let mut command = platform::workspace_write_bash_command(context);
    crate::process::prepare_non_interactive_command(&mut command);
    command
}

pub fn read_only_bash_command(context: ReadOnlySandboxCommandContext<'_>) -> Command {
    let mut command = platform::read_only_bash_command(context);
    crate::process::prepare_non_interactive_command(&mut command);
    command
}

/// Why a host whose sandbox backend enforces still refuses commands under a
/// policy, in the launch's own words, and what would let them run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SandboxPolicyRefusal {
    pub detail: String,
    pub remediation: String,
}

/// Why commands under this workspace-write policy would be refused on a host
/// whose sandbox `decision` describes, or `None` when they would run. A
/// decision that enforces nothing is not a policy refusal: it refuses every
/// policy and is reported as such.
pub fn workspace_write_policy_refusal(
    context: &WorkspaceWriteSandboxCommandContext<'_>,
    decision: &SandboxEnforcementDecision,
) -> Option<SandboxPolicyRefusal> {
    platform::workspace_write_policy_refusal(context, decision)
}

/// [`workspace_write_policy_refusal`] for a read-only policy.
pub fn read_only_policy_refusal(
    context: &ReadOnlySandboxCommandContext<'_>,
    decision: &SandboxEnforcementDecision,
) -> Option<SandboxPolicyRefusal> {
    platform::read_only_policy_refusal(context, decision)
}

pub fn platform_default_read_roots() -> Vec<PathBuf> {
    platform::platform_default_read_roots()
}

/// Report whether this crate's sandbox command builders can enforce a
/// non-dangerous profile on the current host. A command that cannot be
/// enforced must be rejected by the broker instead of being mislabeled as a
/// successful sandbox launch.
pub fn enforcement_decision() -> SandboxEnforcementDecision {
    platform_enforcement_decision()
}

#[cfg(target_os = "macos")]
fn platform_enforcement_decision() -> SandboxEnforcementDecision {
    seatbelt::enforcement_decision().clone()
}

#[cfg(target_os = "linux")]
fn platform_enforcement_decision() -> SandboxEnforcementDecision {
    linux::enforcement_decision(std::path::Path::new(".")).clone()
}

#[cfg(target_os = "windows")]
fn platform_enforcement_decision() -> SandboxEnforcementDecision {
    // The Windows runtime owns the AppContainer/Job launch path; these generic
    // builders intentionally return an error command.
    SandboxEnforcementDecision::new(
        EnforcementState::Unavailable,
        "windows-sandbox-adapter",
        vec![SandboxProbeEvidence {
            backend: "windows-sandbox-adapter".to_string(),
            executable: None,
            status: SandboxProbeStatus::UnsupportedPlatform,
            exit_code: None,
            signal: None,
            stderr: None,
            io_error: None,
        }],
    )
}

#[cfg(all(
    not(target_os = "macos"),
    not(target_os = "linux"),
    not(target_os = "windows")
))]
fn platform_enforcement_decision() -> SandboxEnforcementDecision {
    SandboxEnforcementDecision::new(
        EnforcementState::Unavailable,
        "unsupported-platform",
        vec![SandboxProbeEvidence {
            backend: "unsupported-platform".to_string(),
            executable: None,
            status: SandboxProbeStatus::UnsupportedPlatform,
            exit_code: None,
            signal: None,
            stderr: None,
            io_error: None,
        }],
    )
}

pub fn enforcement_state() -> EnforcementState {
    enforcement_decision().state
}

pub fn enforcement_evidence() -> Vec<SandboxProbeEvidence> {
    enforcement_decision().probes
}

pub fn enforcement_unavailable_message(backend: &str, evidence: &[SandboxProbeEvidence]) -> String {
    let details = if evidence.is_empty() {
        format!("{backend} did not provide probe evidence")
    } else {
        evidence
            .iter()
            .map(format_probe_evidence)
            .collect::<Vec<_>>()
            .join("; ")
    };
    format!("no OS-enforced sandbox backend on this host: {details} (backend={backend})")
}

pub fn enforcement_unavailable_remediation(evidence: &[SandboxProbeEvidence]) -> String {
    if evidence
        .iter()
        .any(|probe| probe.status == SandboxProbeStatus::BackendMissing)
    {
        return "install or enable the missing platform sandbox backend; folder trust does not install sandbox support".to_string();
    }
    if evidence
        .iter()
        .any(|probe| probe.status == SandboxProbeStatus::ProbeDenied)
    {
        return "run Risso on a host that permits OS sandbox enforcement; a parent sandbox or container may forbid nested profiles, and /trust does not change that boundary".to_string();
    }
    if evidence
        .iter()
        .any(|probe| probe.status == SandboxProbeStatus::ProbeFailed)
    {
        return "inspect the backend executable and OS error; /trust only controls project configuration and cannot repair sandbox startup".to_string();
    }
    "use a platform with a supported OS sandbox backend; /trust does not enable kernel enforcement"
        .to_string()
}

pub(crate) fn command_probe_evidence(
    backend: impl Into<String>,
    executable: Option<PathBuf>,
    output: std::io::Result<Output>,
) -> SandboxProbeEvidence {
    let backend = backend.into();
    match output {
        Ok(output) => completed_probe_evidence(
            backend,
            executable,
            output.status.success(),
            output.status.code(),
            exit_signal(&output.status),
            &output.stderr,
        ),
        Err(error) => SandboxProbeEvidence {
            backend,
            executable,
            status: if error.kind() == std::io::ErrorKind::NotFound {
                SandboxProbeStatus::BackendMissing
            } else {
                SandboxProbeStatus::ProbeFailed
            },
            exit_code: None,
            signal: None,
            stderr: None,
            io_error: Some(error.to_string()),
        },
    }
}

fn completed_probe_evidence(
    backend: String,
    executable: Option<PathBuf>,
    success: bool,
    exit_code: Option<i32>,
    signal: Option<i32>,
    stderr: &[u8],
) -> SandboxProbeEvidence {
    SandboxProbeEvidence {
        backend,
        executable,
        status: if success {
            SandboxProbeStatus::Available
        } else {
            SandboxProbeStatus::ProbeDenied
        },
        exit_code,
        signal,
        stderr: bounded_probe_text(stderr),
        io_error: None,
    }
}

fn format_probe_evidence(evidence: &SandboxProbeEvidence) -> String {
    let executable = evidence
        .executable
        .as_deref()
        .map(|path| format!(" at {}", path.display()))
        .unwrap_or_default();
    let mut detail = match evidence.status {
        SandboxProbeStatus::Available => {
            format!("{} probe succeeded{executable}", evidence.backend)
        }
        SandboxProbeStatus::BackendMissing => {
            format!("{} backend is missing{executable}", evidence.backend)
        }
        SandboxProbeStatus::ProbeDenied => {
            let termination = match (evidence.exit_code, evidence.signal) {
                (Some(code), _) => format!("exited {code}"),
                (None, Some(signal)) => format!("terminated by signal {signal}"),
                (None, None) => "terminated unsuccessfully".to_string(),
            };
            format!("{} probe {termination}{executable}", evidence.backend)
        }
        SandboxProbeStatus::ProbeFailed => {
            format!("{} probe could not start{executable}", evidence.backend)
        }
        SandboxProbeStatus::UnsupportedPlatform => {
            format!("{} is unsupported on this platform", evidence.backend)
        }
    };
    if let Some(stderr) = evidence.stderr.as_deref() {
        detail.push_str(&format!(": {stderr}"));
    } else if let Some(error) = evidence.io_error.as_deref() {
        detail.push_str(&format!(": {error}"));
    }
    detail
}

fn bounded_probe_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    let mut result = text
        .chars()
        .map(|character| {
            if character.is_control() && !matches!(character, '\n' | '\t') {
                '\u{fffd}'
            } else {
                character
            }
        })
        .collect::<String>();
    if result.len() > MAX_PROBE_DIAGNOSTIC_BYTES {
        let mut boundary = MAX_PROBE_DIAGNOSTIC_BYTES;
        while !result.is_char_boundary(boundary) {
            boundary -= 1;
        }
        result.truncate(boundary);
        result.push_str("...");
    }
    let result = result.trim().to_string();
    (!result.is_empty()).then_some(result)
}

#[cfg(unix)]
fn exit_signal(status: &std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

#[cfg(not(unix))]
fn exit_signal(_status: &std::process::ExitStatus) -> Option<i32> {
    None
}

#[cfg(test)]
mod enforcement_evidence_tests {
    use super::*;

    #[test]
    fn rejected_probe_preserves_backend_status_and_stderr() {
        let evidence = completed_probe_evidence(
            "seatbelt".to_string(),
            Some(PathBuf::from("/usr/bin/sandbox-exec")),
            false,
            Some(7),
            None,
            b"profile rejected",
        );

        assert_eq!(evidence.status, SandboxProbeStatus::ProbeDenied);
        assert_eq!(evidence.exit_code, Some(7));
        assert_eq!(evidence.signal, None);
        assert_eq!(evidence.stderr.as_deref(), Some("profile rejected"));
        let message = enforcement_unavailable_message("seatbelt", std::slice::from_ref(&evidence));
        assert!(message.contains("backend=seatbelt"));
        assert!(message.contains("seatbelt probe exited 7"));
        assert!(message.contains("profile rejected"));
    }

    #[test]
    fn missing_probe_executable_has_a_distinct_reason() {
        let evidence = command_probe_evidence(
            "bwrap",
            Some(PathBuf::from("bwrap")),
            Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing")),
        );

        assert_eq!(evidence.status, SandboxProbeStatus::BackendMissing);
        assert!(
            enforcement_unavailable_remediation(std::slice::from_ref(&evidence))
                .contains("folder trust does not install sandbox support")
        );
    }

    #[test]
    fn probe_start_failure_and_unsupported_platform_remain_distinct() {
        let failed = command_probe_evidence(
            "seatbelt",
            Some(PathBuf::from("/usr/bin/sandbox-exec")),
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "launch blocked",
            )),
        );
        assert_eq!(failed.status, SandboxProbeStatus::ProbeFailed);
        assert_eq!(failed.io_error.as_deref(), Some("launch blocked"));

        let unsupported = SandboxProbeEvidence {
            backend: "platform-process".to_string(),
            executable: None,
            status: SandboxProbeStatus::UnsupportedPlatform,
            exit_code: None,
            signal: None,
            stderr: None,
            io_error: None,
        };
        assert!(
            enforcement_unavailable_message("platform-process", std::slice::from_ref(&unsupported))
                .contains("unsupported on this platform")
        );
    }

    #[test]
    fn compatibility_state_matches_the_typed_decision() {
        assert_eq!(enforcement_state(), enforcement_decision().state);
        assert_eq!(enforcement_evidence(), enforcement_decision().probes);
    }
}

#[cfg(test)]
pub fn seatbelt_available() -> bool {
    let available = platform::seatbelt_available();
    available
}

#[cfg(test)]
pub(crate) fn sandbox_test_parent(prefix: &str) -> tempfile::TempDir {
    #[cfg(target_os = "macos")]
    {
        let home = PathBuf::from(
            std::env::var_os("HOME").expect("HOME is required for macOS Seatbelt tests"),
        )
        .canonicalize()
        .expect("canonical macOS HOME");
        for root in [
            Some(PathBuf::from("/tmp")),
            std::env::var_os("TMPDIR").map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        {
            let root = root.canonicalize().unwrap_or(root);
            assert!(
                !home.starts_with(&root),
                "macOS Seatbelt fixtures require HOME outside temporary allow root {}",
                root.display()
            );
        }
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(home)
            .expect("sandbox parent outside temporary allow roots")
    }
    #[cfg(not(target_os = "macos"))]
    {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir()
            .expect("sandbox parent")
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn workspace_write_bash_command(
        context: WorkspaceWriteSandboxCommandContext<'_>,
    ) -> Command {
        crate::sandbox::seatbelt::workspace_write_bash_command(context)
    }

    pub fn read_only_bash_command(context: ReadOnlySandboxCommandContext<'_>) -> Command {
        crate::sandbox::seatbelt::read_only_bash_command(context)
    }

    // Seatbelt expresses every policy these builders produce.
    pub fn workspace_write_policy_refusal(
        _context: &WorkspaceWriteSandboxCommandContext<'_>,
        _decision: &SandboxEnforcementDecision,
    ) -> Option<SandboxPolicyRefusal> {
        None
    }

    pub fn read_only_policy_refusal(
        _context: &ReadOnlySandboxCommandContext<'_>,
        _decision: &SandboxEnforcementDecision,
    ) -> Option<SandboxPolicyRefusal> {
        None
    }

    pub fn plain_bash_command(command: &str, cwd: &Path) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command).current_dir(cwd);
        cmd
    }

    pub fn platform_default_read_roots() -> Vec<PathBuf> {
        crate::sandbox::seatbelt::platform_default_read_roots()
    }

    #[cfg(test)]
    pub fn seatbelt_available() -> bool {
        crate::sandbox::seatbelt::enforced_available()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::process::Output;

        #[test]
        fn sandbox_blocks_writes_outside_workspace() {
            if !seatbelt_available() {
                return;
            }

            let parent = crate::sandbox::sandbox_test_parent("sandbox-module-deny-");
            let workspace_path = parent.path().join("workspace");
            std::fs::create_dir(&workspace_path).unwrap();
            let outside = parent.path().join("blocked.txt");

            let output: Output = bash_command(
                &format!("printf blocked > {}", outside.display()),
                &workspace_path,
            )
            .output()
            .unwrap();

            assert!(!output.status.success());
            assert!(!outside.exists());
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    #[cfg(target_os = "linux")]
    fn canonicalize_all(roots: &[PathBuf]) -> Vec<PathBuf> {
        roots
            .iter()
            .map(|root| root.canonicalize().unwrap_or_else(|_| root.clone()))
            .collect()
    }

    #[cfg(target_os = "linux")]
    fn linux_sensitive_denied_roots() -> Vec<PathBuf> {
        linux_sensitive_denied_roots_in(
            dirs::home_dir().as_deref(),
            orca_core::config::folder_trust::config_dir(),
        )
    }

    #[cfg(target_os = "linux")]
    pub fn workspace_write_bash_command(
        context: WorkspaceWriteSandboxCommandContext<'_>,
    ) -> Command {
        let request = workspace_write_request(&context);
        if let Some(refusal) = outside_pinned_root(&request.policy.cwd, context.pinned_root) {
            return refusal;
        }
        let command = crate::sandbox::linux::sandbox_command(request);
        // Once more after the policy walk, the slow part, just before the
        // launch: what bubblewrap resolves next is what was checked last.
        let cwd = context
            .cwd
            .canonicalize()
            .unwrap_or_else(|_| context.cwd.to_path_buf());
        if let Some(refusal) = outside_pinned_root(&cwd, context.pinned_root) {
            return refusal;
        }
        command
    }

    #[cfg(target_os = "linux")]
    pub fn workspace_write_policy_refusal(
        context: &WorkspaceWriteSandboxCommandContext<'_>,
        decision: &SandboxEnforcementDecision,
    ) -> Option<SandboxPolicyRefusal> {
        crate::sandbox::linux::policy_refusal(decision, &workspace_write_request(context))
    }

    /// The policy a workspace-write command runs under: what the launch
    /// enforces and what the readiness checks evaluate.
    #[cfg(target_os = "linux")]
    fn workspace_write_request(
        context: &WorkspaceWriteSandboxCommandContext<'_>,
    ) -> crate::sandbox::linux::LinuxSandboxRequest {
        use crate::sandbox::bwrap::{LinuxReadScope, LinuxSandboxPolicy};
        use crate::sandbox::linux::LinuxSandboxRequest;

        let cwd = context
            .cwd
            .canonicalize()
            .unwrap_or_else(|_| context.cwd.to_path_buf());

        // Writable: the workspace cwd plus any explicit additional roots, plus
        // temp dirs unless excluded.
        let additional_roots = canonicalize_all(context.additional_roots);
        let metadata_writable_roots = canonicalize_all(
            &context
                .metadata_writable_roots
                .iter()
                .filter(|root| is_safe_metadata_writable_root(root))
                .cloned()
                .collect::<Vec<_>>(),
        );
        // A command in a subfolder of the workspace writes the workspace:
        // binding the accepted root rather than the subfolder means a
        // subfolder swapped for a link after the check cannot redirect the
        // writable bind; the workspace root cannot be swapped unless its
        // parent is writable.
        let write_root = match context.pinned_root {
            Some(pinned) if cwd.starts_with(pinned) => pinned.to_path_buf(),
            _ => cwd.clone(),
        };
        let mut writable_roots = vec![write_root];
        for root in &additional_roots {
            if !writable_roots.contains(root) {
                writable_roots.push(root.clone());
            }
        }
        let metadata_protection_roots = writable_roots.clone();
        if !context.exclude_slash_tmp {
            writable_roots.push(PathBuf::from("/tmp"));
        }
        if !context.exclude_tmpdir_env_var
            && let Some(tmpdir) = std::env::var_os("TMPDIR").map(PathBuf::from)
        {
            let tmpdir = tmpdir.canonicalize().unwrap_or(tmpdir);
            if !writable_roots.contains(&tmpdir) {
                writable_roots.push(tmpdir);
            }
        }

        // Protect workspace metadata (readable, not writable) unless the caller
        // explicitly granted that exact metadata directory through the
        // dedicated escalation channel. A broad ordinary writable root never
        // re-opens workspace metadata.
        let mut read_only_roots = Vec::new();
        for name in PROTECTED_METADATA_DIRS {
            let metadata = cwd.join(name);
            let canonical_metadata = metadata.canonicalize().unwrap_or_else(|_| metadata.clone());
            if metadata.exists() && !metadata_writable_roots.contains(&canonical_metadata) {
                read_only_roots.push(canonical_metadata);
            }
        }
        // A granted `.git` keeps its config and hooks read-only. The ro-bind
        // covers only paths that exist, which the runtime checks before it
        // grants.
        for path in canonicalize_all(context.metadata_read_only_paths) {
            if !read_only_roots.contains(&path) {
                read_only_roots.push(path);
            }
        }

        let mut denied_roots = canonicalize_all(context.denied_roots);
        // The selected cwd is an explicit user capability. Do not mask it
        // when a custom ORCA_HOME happens to contain the project; sibling
        // sensitive roots such as `.ssh`, `.orca` and `.risso` remain denied.
        for root in linux_sensitive_denied_roots()
            .into_iter()
            .filter(|root| !cwd.starts_with(root))
        {
            if !denied_roots.contains(&root) {
                denied_roots.push(root);
            }
        }

        LinuxSandboxRequest {
            command: context.command.to_string(),
            policy: LinuxSandboxPolicy {
                cwd,
                read_scope: LinuxReadScope::Global,
                readable_roots: canonicalize_all(context.readable_roots),
                allowed_unix_socket_roots: canonicalize_all(context.allowed_unix_socket_roots),
                writable_roots,
                metadata_protection_roots,
                metadata_writable_roots,
                read_only_roots,
                denied_roots,
                network_access: context.network_access,
            },
            // Workspace-write is still a security-sensitive profile. A
            // partially enforced Landlock ruleset must never become a host
            // shell, even when the profile allows writes inside the workspace.
            strict: true,
        }
    }

    #[cfg(target_os = "windows")]
    fn resolved_windows_shell_command(script: &str, cwd: &Path) -> Command {
        let shell = match orca_platform::shell::ShellResolver::for_current_host()
            .resolve_from_environment()
        {
            Ok(shell) => shell,
            Err(_) => {
                let mut command = Command::new("cmd.exe");
                command
                    .args(["/D", "/S", "/C", "exit /b 1"])
                    .current_dir(cwd);
                return command;
            }
        };
        let spec = shell.command(script);
        let mut command = Command::new(spec.program);
        command.args(spec.args).current_dir(cwd);
        command
    }

    #[cfg(target_os = "windows")]
    fn unsupported_windows_sandbox_command(cwd: &Path) -> Command {
        let shell =
            orca_platform::shell::ShellResolver::for_current_host().resolve_from_environment();
        let script = match shell.as_ref().map(|shell| shell.kind()) {
            Ok(orca_platform::shell::ShellKind::Cmd) => {
                "echo Windows sandbox commands must be launched through the runtime Windows sandbox 1>&2 & exit /b 1"
            }
            Ok(orca_platform::shell::ShellKind::PowerShell(_)) => {
                "Write-Error 'Windows sandbox commands must be launched through the runtime Windows sandbox'; exit 1"
            }
            Ok(
                orca_platform::shell::ShellKind::Posix | orca_platform::shell::ShellKind::GitBash,
            ) => {
                "printf '%s\\n' 'Windows sandbox commands must be launched through the runtime Windows sandbox' >&2; exit 1"
            }
            Err(_) => "exit /b 1",
        };
        resolved_windows_shell_command(script, cwd)
    }

    #[cfg(target_os = "linux")]
    pub fn plain_bash_command(command: &str, cwd: &Path) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command).current_dir(cwd);
        cmd
    }

    #[cfg(target_os = "windows")]
    pub fn workspace_write_bash_command(
        context: WorkspaceWriteSandboxCommandContext<'_>,
    ) -> Command {
        unsupported_windows_sandbox_command(context.cwd)
    }

    #[cfg(target_os = "windows")]
    pub fn read_only_bash_command(context: ReadOnlySandboxCommandContext<'_>) -> Command {
        unsupported_windows_sandbox_command(context.cwd)
    }

    #[cfg(target_os = "windows")]
    pub fn plain_bash_command(command: &str, cwd: &Path) -> Command {
        resolved_windows_shell_command(command, cwd)
    }

    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    pub fn workspace_write_bash_command(
        context: WorkspaceWriteSandboxCommandContext<'_>,
    ) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(context.command).current_dir(context.cwd);
        cmd
    }

    #[cfg(target_os = "linux")]
    pub fn read_only_bash_command(context: ReadOnlySandboxCommandContext<'_>) -> Command {
        let request = read_only_request(&context);
        if let Some(refusal) = outside_pinned_root(&request.policy.cwd, context.pinned_root) {
            return refusal;
        }
        crate::sandbox::linux::sandbox_command(request)
    }

    #[cfg(target_os = "linux")]
    pub fn read_only_policy_refusal(
        context: &ReadOnlySandboxCommandContext<'_>,
        decision: &SandboxEnforcementDecision,
    ) -> Option<SandboxPolicyRefusal> {
        crate::sandbox::linux::policy_refusal(decision, &read_only_request(context))
    }

    /// The policy a read-only command runs under.
    #[cfg(target_os = "linux")]
    fn read_only_request(
        context: &ReadOnlySandboxCommandContext<'_>,
    ) -> crate::sandbox::linux::LinuxSandboxRequest {
        use crate::sandbox::bwrap::{LinuxReadScope, LinuxSandboxPolicy};
        use crate::sandbox::linux::LinuxSandboxRequest;

        let cwd = context
            .cwd
            .canonicalize()
            .unwrap_or_else(|_| context.cwd.to_path_buf());

        // Additional roots are writable even in read-only mode (e.g. an
        // explicitly granted output directory), matching the Seatbelt profile.
        let writable_roots = canonicalize_all(context.additional_roots);
        let metadata_protection_roots = writable_roots.clone();
        let metadata_writable_roots = canonicalize_all(
            &context
                .metadata_writable_roots
                .iter()
                .filter(|root| is_safe_metadata_writable_root(root))
                .cloned()
                .collect::<Vec<_>>(),
        );

        let mut read_only_roots = Vec::new();
        for name in PROTECTED_METADATA_DIRS {
            let metadata = cwd.join(name);
            let canonical_metadata = metadata.canonicalize().unwrap_or_else(|_| metadata.clone());
            if metadata.exists() && !metadata_writable_roots.contains(&canonical_metadata) {
                read_only_roots.push(canonical_metadata);
            }
        }

        // A restricted read scope (allow_global_read == false) is fail-closed:
        // only listed roots are visible.
        let read_scope = if context.allow_global_read {
            LinuxReadScope::Global
        } else {
            LinuxReadScope::Restricted
        };

        let mut denied_roots = canonicalize_all(context.denied_roots);
        // The selected cwd is an explicit user capability. Do not mask it
        // when a custom ORCA_HOME happens to contain the project; sibling
        // sensitive roots such as `.ssh`, `.orca` and `.risso` remain denied.
        for root in linux_sensitive_denied_roots()
            .into_iter()
            .filter(|root| !cwd.starts_with(root))
        {
            if !denied_roots.contains(&root) {
                denied_roots.push(root);
            }
        }

        LinuxSandboxRequest {
            command: context.command.to_string(),
            policy: LinuxSandboxPolicy {
                cwd,
                read_scope,
                readable_roots: canonicalize_all(context.readable_roots),
                allowed_unix_socket_roots: canonicalize_all(context.allowed_unix_socket_roots),
                writable_roots,
                metadata_protection_roots,
                metadata_writable_roots,
                read_only_roots,
                denied_roots,
                network_access: context.network_access,
            },
            // Every non-dangerous profile must be fully enforced. Global read
            // is an intentional capability, but it does not make additional
            // writes or network filtering safe to run best-effort.
            strict: true,
        }
    }

    // Outside Linux these builders return an error command for every
    // non-dangerous policy; that is reported with the backend decision.
    #[cfg(not(target_os = "linux"))]
    pub fn workspace_write_policy_refusal(
        _context: &WorkspaceWriteSandboxCommandContext<'_>,
        _decision: &SandboxEnforcementDecision,
    ) -> Option<SandboxPolicyRefusal> {
        None
    }

    #[cfg(not(target_os = "linux"))]
    pub fn read_only_policy_refusal(
        _context: &ReadOnlySandboxCommandContext<'_>,
        _decision: &SandboxEnforcementDecision,
    ) -> Option<SandboxPolicyRefusal> {
        None
    }

    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    pub fn read_only_bash_command(context: ReadOnlySandboxCommandContext<'_>) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(context.command).current_dir(context.cwd);
        cmd
    }

    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    pub fn plain_bash_command(command: &str, cwd: &Path) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command).current_dir(cwd);
        cmd
    }

    #[cfg(all(test, target_os = "linux"))]
    mod linux_tests {
        use super::*;

        #[test]
        fn plain_commands_use_the_native_posix_shell() {
            let cwd = std::env::current_dir().expect("current directory");
            let command = plain_bash_command("printf orca", &cwd);

            assert_eq!(command.get_program(), "sh");
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                [
                    std::ffi::OsStr::new("-c"),
                    std::ffi::OsStr::new("printf orca")
                ]
            );
            assert_eq!(command.get_current_dir(), Some(cwd.as_path()));
        }

        #[test]
        fn a_subfolder_command_writes_through_the_accepted_root_not_the_subfolder() {
            let fixture = tempfile::tempdir().unwrap();
            let workspace = fixture.path().canonicalize().unwrap();
            std::fs::create_dir(workspace.join("sub")).unwrap();
            let sub = workspace.join("sub");
            let context = WorkspaceWriteSandboxCommandContext {
                pinned_root: Some(&workspace),
                command: "true",
                cwd: &sub,
                readable_roots: &[],
                additional_roots: &[],
                metadata_writable_roots: &[],
                metadata_read_only_paths: &[],
                denied_roots: &[],
                network_access: false,
                exclude_tmpdir_env_var: true,
                exclude_slash_tmp: true,
                allowed_unix_socket_roots: &[],
            };

            let request = workspace_write_request(&context);

            assert_eq!(request.policy.writable_roots, vec![workspace.clone()]);
            assert_eq!(request.policy.cwd, sub);
            let unpinned = workspace_write_request(&WorkspaceWriteSandboxCommandContext {
                pinned_root: None,
                ..context
            });
            assert_eq!(unpinned.policy.writable_roots, vec![sub]);
        }

        #[test]
        fn a_subfolder_swapped_for_a_link_after_the_check_gets_no_write_outside() {
            let parent = crate::sandbox::sandbox_test_parent("bwrap-swapped-subfolder-");
            let workspace = parent.path().join("workspace");
            let outside = parent.path().join("outside");
            std::fs::create_dir_all(workspace.join("sub")).unwrap();
            std::fs::create_dir_all(&outside).unwrap();
            let workspace = workspace.canonicalize().unwrap();
            let outside = outside.canonicalize().unwrap();
            let sub = workspace.join("sub");
            let context = WorkspaceWriteSandboxCommandContext {
                pinned_root: Some(&workspace),
                command: "echo planted > planted.txt",
                cwd: &sub,
                readable_roots: &[],
                additional_roots: &[],
                metadata_writable_roots: &[],
                metadata_read_only_paths: &[],
                denied_roots: &[],
                network_access: false,
                exclude_tmpdir_env_var: true,
                exclude_slash_tmp: true,
                allowed_unix_socket_roots: &[],
            };
            if !bubblewrap_runs(&context) {
                eprintln!("skipped: bubblewrap does not run commands here");
                return;
            }
            let mut command = workspace_write_bash_command(context);
            // The swap lands between the check and bubblewrap's own lookup.
            std::fs::remove_dir(&sub).unwrap();
            std::os::unix::fs::symlink(&outside, &sub).unwrap();

            let _ = command.output();

            assert!(!outside.join("planted.txt").exists());
        }

        #[test]
        fn metadata_grant_writes_git_but_not_its_read_only_paths() {
            let parent = crate::sandbox::sandbox_test_parent("bwrap-git-grant-");
            let workspace = parent.path().join("workspace");
            std::fs::create_dir_all(workspace.join(".git/hooks")).unwrap();
            std::fs::write(workspace.join(".git/config"), "[core]\n").unwrap();
            let git_dir = workspace.join(".git").canonicalize().unwrap();
            let read_only = [git_dir.join("config"), git_dir.join("hooks")];
            let context = WorkspaceWriteSandboxCommandContext {
                pinned_root: None,
                command: "printf ok > .git/probe; printf x >> .git/config; printf y > .git/hooks/pre-commit; true",
                cwd: &workspace,
                readable_roots: &[],
                additional_roots: &[],
                metadata_writable_roots: std::slice::from_ref(&git_dir),
                metadata_read_only_paths: &read_only,
                denied_roots: &[],
                network_access: false,
                exclude_tmpdir_env_var: false,
                exclude_slash_tmp: false,
                allowed_unix_socket_roots: &[],
            };
            // Keeping .git/config read-only inside the granted .git needs
            // bubblewrap; a host with only Landlock refuses the command.
            let decision = crate::sandbox::enforcement_decision();
            if decision.state != EnforcementState::Enforced
                || crate::sandbox::workspace_write_policy_refusal(&context, &decision).is_some()
            {
                return;
            }

            let output = crate::sandbox::workspace_write_bash_command(context)
                .output()
                .unwrap();

            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                std::fs::read_to_string(git_dir.join("probe")).unwrap(),
                "ok"
            );
            assert_eq!(
                std::fs::read_to_string(git_dir.join("config")).unwrap(),
                "[core]\n"
            );
            assert!(!git_dir.join("hooks/pre-commit").exists());
        }

        fn workspace_write_context<'a>(
            command: &'a str,
            cwd: &'a Path,
            additional_roots: &'a [PathBuf],
        ) -> WorkspaceWriteSandboxCommandContext<'a> {
            WorkspaceWriteSandboxCommandContext {
                pinned_root: None,
                command,
                cwd,
                readable_roots: &[],
                additional_roots,
                metadata_writable_roots: &[],
                metadata_read_only_paths: &[],
                denied_roots: &[],
                network_access: false,
                exclude_tmpdir_env_var: false,
                exclude_slash_tmp: false,
                allowed_unix_socket_roots: &[],
            }
        }

        /// Whether this host runs a workspace-write command under
        /// bubblewrap; where only Landlock works such commands are refused,
        /// which a test below checks.
        fn bubblewrap_runs(context: &WorkspaceWriteSandboxCommandContext<'_>) -> bool {
            let decision = crate::sandbox::enforcement_decision();
            decision.state == EnforcementState::Enforced
                && decision.backend == "bwrap"
                && crate::sandbox::workspace_write_policy_refusal(context, &decision).is_none()
        }

        fn run(command: Command) -> std::process::Output {
            let mut command = command;
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            output
        }

        fn is_empty_folder(path: &Path) -> bool {
            path.is_dir() && std::fs::read_dir(path).unwrap().next().is_none()
        }

        #[test]
        fn a_workspace_write_command_cannot_make_missing_protected_folders() {
            let parent = crate::sandbox::sandbox_test_parent("bwrap-missing-metadata-");
            let workspace = parent.path().join("workspace");
            let extra = parent.path().join("extra");
            std::fs::create_dir_all(&workspace).unwrap();
            std::fs::create_dir_all(&extra).unwrap();
            let extra = extra.canonicalize().unwrap();
            let extra_roots = [extra.clone()];
            let command = format!(
                "mkdir .git; printf x > .git/config; mkdir -p .agents/skills/x; \
                 printf x > .codex/config.toml; mkdir {extra}/.git; \
                 printf x > {extra}/.git/config; printf ok > written; printf ok > {extra}/written",
                extra = extra.display()
            );
            let context = workspace_write_context(&command, &workspace, &extra_roots);
            if !bubblewrap_runs(&context) {
                return;
            }

            run(crate::sandbox::workspace_write_bash_command(context));

            for root in [&workspace, &extra] {
                assert_eq!(std::fs::read_to_string(root.join("written")).unwrap(), "ok");
                for name in [".git", ".agents", ".codex"] {
                    assert!(
                        is_empty_folder(&root.join(name)),
                        "{} stays an empty folder",
                        root.join(name).display()
                    );
                }
            }
        }

        #[test]
        fn existing_protected_folders_stay_readable_and_read_only() {
            let parent = crate::sandbox::sandbox_test_parent("bwrap-existing-metadata-");
            let workspace = parent.path().join("workspace");
            std::fs::create_dir_all(workspace.join(".git")).unwrap();
            std::fs::write(workspace.join(".git/config"), "[core]\n").unwrap();
            let command = "cat .git/config > copy; printf x >> .git/config; mkdir .git/hooks; \
                           printf ok > written";
            let context = workspace_write_context(command, &workspace, &[]);
            if !bubblewrap_runs(&context) {
                return;
            }

            run(crate::sandbox::workspace_write_bash_command(context));

            assert_eq!(
                std::fs::read_to_string(workspace.join("copy")).unwrap(),
                "[core]\n"
            );
            assert_eq!(
                std::fs::read_to_string(workspace.join(".git/config")).unwrap(),
                "[core]\n"
            );
            assert!(!workspace.join(".git/hooks").exists());
            assert_eq!(
                std::fs::read_to_string(workspace.join("written")).unwrap(),
                "ok"
            );
        }

        /// git passes over the empty `.git` the sandbox keeps in a
        /// workspace inside a repository, inside the sandbox and outside.
        #[test]
        fn a_workspace_inside_a_repository_stays_in_it() {
            let parent = crate::sandbox::sandbox_test_parent("bwrap-subfolder-workspace-");
            let repo = parent.path().join("repo");
            let workspace = repo.join("sub");
            std::fs::create_dir_all(&workspace).unwrap();
            let repo = repo.canonicalize().unwrap();
            let git = |cwd: &Path, args: &[&str]| {
                let mut command = Command::new("git");
                command.current_dir(cwd).args(args);
                run(command)
            };
            git(&repo, &["init", "-q"]);
            let command = "git rev-parse --show-toplevel > top";
            let context = workspace_write_context(command, &workspace, &[]);
            if !bubblewrap_runs(&context) {
                return;
            }

            run(crate::sandbox::workspace_write_bash_command(context));

            assert!(is_empty_folder(&workspace.join(".git")));
            assert_eq!(
                std::fs::read_to_string(workspace.join("top"))
                    .unwrap()
                    .trim_end(),
                repo.display().to_string()
            );
            let outside = git(&workspace, &["rev-parse", "--show-toplevel"]);
            assert_eq!(
                String::from_utf8_lossy(&outside.stdout).trim_end(),
                repo.display().to_string()
            );
        }

        #[test]
        fn a_read_only_command_cannot_make_protected_folders_in_its_output_root() {
            let parent = crate::sandbox::sandbox_test_parent("bwrap-read-only-output-");
            let workspace = parent.path().join("workspace");
            let output = parent.path().join("output");
            std::fs::create_dir_all(&workspace).unwrap();
            std::fs::create_dir_all(&output).unwrap();
            let output = output.canonicalize().unwrap();
            let roots = [output.clone()];
            let command = format!(
                "mkdir {output}/.git; printf x > {output}/.git/config; printf ok > {output}/written",
                output = output.display()
            );
            let context = ReadOnlySandboxCommandContext {
                pinned_root: None,
                command: &command,
                cwd: &workspace,
                readable_roots: &[],
                additional_roots: &roots,
                metadata_writable_roots: &[],
                denied_roots: &[],
                network_access: false,
                allow_global_read: true,
                allowed_unix_socket_roots: &[],
            };
            let decision = crate::sandbox::enforcement_decision();
            if decision.state != EnforcementState::Enforced
                || decision.backend != "bwrap"
                || crate::sandbox::read_only_policy_refusal(&context, &decision).is_some()
            {
                return;
            }

            run(crate::sandbox::read_only_bash_command(context));

            assert_eq!(
                std::fs::read_to_string(output.join("written")).unwrap(),
                "ok"
            );
            assert!(is_empty_folder(&output.join(".git")));
            assert!(!workspace.join(".git").exists());
        }

        /// Where bubblewrap cannot run and only Landlock works, as in a
        /// default Docker container, a command that may write is refused,
        /// and the refusal says what would let it run.
        #[test]
        fn a_landlock_only_host_refuses_a_workspace_write_command() {
            let decision = crate::sandbox::enforcement_decision();
            if decision.state != EnforcementState::Enforced
                || decision.backend != "landlock+seccomp"
            {
                return;
            }
            let parent = crate::sandbox::sandbox_test_parent("landlock-workspace-write-");
            let workspace = parent.path().join("workspace");
            std::fs::create_dir_all(&workspace).unwrap();
            let context = workspace_write_context("printf ok > written", &workspace, &[]);
            assert!(crate::sandbox::workspace_write_policy_refusal(&context, &decision).is_some());

            let output = crate::sandbox::workspace_write_bash_command(context)
                .output()
                .unwrap();

            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(126), "{stderr}");
            assert!(stderr.contains("bubblewrap"), "{stderr}");
            assert!(stderr.contains("full-auto"), "{stderr}");
            assert!(!workspace.join("written").exists());
            assert!(!workspace.join(".git").exists());
        }
    }

    pub fn platform_default_read_roots() -> Vec<PathBuf> {
        #[cfg(target_os = "linux")]
        {
            crate::sandbox::linux::platform_default_read_roots()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Vec::new()
        }
    }

    #[cfg(test)]
    pub fn seatbelt_available() -> bool {
        false
    }

    #[cfg(all(test, target_os = "windows"))]
    mod windows_tests {
        use super::*;

        #[test]
        fn plain_commands_use_the_resolved_windows_shell() {
            let cwd = std::env::current_dir().expect("current directory");
            let command = plain_bash_command("Write-Output orca", &cwd);
            let program = command.get_program().to_string_lossy().to_ascii_lowercase();
            assert!(!program.ends_with("\\sh"));
            assert!(!program.ends_with("/sh"));
            assert!(program.ends_with(".exe"));
        }

        #[test]
        fn restricted_compatibility_commands_fail_closed() {
            let cwd = std::env::current_dir().expect("current directory");
            let command = workspace_write_bash_command(WorkspaceWriteSandboxCommandContext {
                pinned_root: None,
                command: "Write-Output orca",
                cwd: &cwd,
                readable_roots: &[],
                additional_roots: &[],
                metadata_writable_roots: &[],
                metadata_read_only_paths: &[],
                denied_roots: &[],
                network_access: false,
                exclude_tmpdir_env_var: false,
                exclude_slash_tmp: false,
                allowed_unix_socket_roots: &[],
            });
            let program = command.get_program().to_string_lossy().to_ascii_lowercase();
            assert!(!program.ends_with("\\sh"));
            assert!(!program.ends_with("/sh"));
        }
    }
}
