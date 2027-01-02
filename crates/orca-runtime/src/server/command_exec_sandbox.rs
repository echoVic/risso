use std::collections::HashMap;
use std::path::{Path, PathBuf};

use globset::GlobBuilder;
use orca_core::approval_types::ApprovalMode;
use orca_core::config::{DEFAULT_PERMISSION_PROFILE_GLOB_SCAN_MAX_DEPTH, RunConfig};
use walkdir::WalkDir;

use crate::protocol;
use crate::shell_session::ShellSandboxMode;
use orca_core::config::ActivePermissionProfile;

fn shell_sandbox_mode_from_command_policy(
    policy: &protocol::CommandSandboxPolicy,
) -> ShellSandboxMode {
    match policy {
        protocol::CommandSandboxPolicy::DangerFullAccess => ShellSandboxMode::DangerFullAccess,
        protocol::CommandSandboxPolicy::ExternalSandbox { .. } => {
            // External sandboxes have no enforcement seam in this runtime;
            // never reinterpret one as host full access.
            ShellSandboxMode::ReadOnly {
                network_access: false,
                allow_global_read: false,
            }
        }
        protocol::CommandSandboxPolicy::ReadOnly { network_access } => ShellSandboxMode::ReadOnly {
            network_access: *network_access,
            allow_global_read: true,
        },
        protocol::CommandSandboxPolicy::WorkspaceWrite {
            network_access,
            exclude_tmpdir_env_var,
            exclude_slash_tmp,
            ..
        } => ShellSandboxMode::WorkspaceWrite {
            network_access: *network_access,
            exclude_tmpdir_env_var: *exclude_tmpdir_env_var,
            exclude_slash_tmp: *exclude_slash_tmp,
        },
        protocol::CommandSandboxPolicy::Default | protocol::CommandSandboxPolicy::Other => {
            ShellSandboxMode::WorkspaceWrite {
                network_access: false,
                exclude_tmpdir_env_var: false,
                exclude_slash_tmp: false,
            }
        }
    }
}

/// Derive the bash sandbox for a working directory from the config's active
/// permission profile, exactly as `command/exec` does for the JSONL server.
/// Frontends that execute bash themselves (e.g. the TUI) use this so profile
/// modes and roots behave the same across entry points.
pub fn bash_sandbox_for_cwd(
    config: &RunConfig,
    cwd: &std::path::Path,
) -> Result<CommandExecSandbox, String> {
    let runtime_workspace_roots = config.runtime_workspace_roots.clone().unwrap_or_default();
    let profile = config.active_permission_profile.as_ref();
    let options = protocol::CommandExecOptions::default();
    command_exec_sandbox_mode(
        config,
        &options,
        profile,
        cwd,
        &runtime_workspace_roots,
        std::env::var_os("TMPDIR").map(PathBuf::from).as_deref(),
    )
}

/// Whether `write_file`, `edit` and `apply_patch` in `cwd` may write in
/// `.git`, `.agents` and `.codex`: exactly where the sandbox a bash command
/// there gets lets it. Commands without the sandbox (`full-auto`) may; in
/// every sandbox the folders are read-only except those granted for writing
/// by the permission profile or, for the turn, by `request_permissions`
/// (`turn_grants`). A sandbox that cannot be decided keeps them read-only.
pub(crate) fn protected_metadata_for_writes(
    config: &RunConfig,
    cwd: &Path,
    turn_grants: &[PathBuf],
) -> orca_tools::ProtectedMetadata {
    match bash_sandbox_for_cwd(config, cwd) {
        Ok(sandbox) if sandbox.mode == ShellSandboxMode::DangerFullAccess => {
            orca_tools::ProtectedMetadata::Writable
        }
        Ok(sandbox) => {
            let mut granted = sandbox.metadata_writable_roots;
            for folder in &granted {
                crate::runtime_permission::note_metadata_opened(folder);
            }
            for folder in turn_grants {
                if !granted.contains(folder) {
                    granted.push(folder.clone());
                }
            }
            orca_tools::ProtectedMetadata::ReadOnly { granted }
        }
        Err(_) => orca_tools::ProtectedMetadata::default(),
    }
}

/// What git may run in outside the sandbox for a session with `config` in
/// `cwd`: the repository the workspace had when the session accepted it, or
/// one outside every folder the session's commands can write; nothing in a
/// folder the person has not trusted, where the folder trust gate applies;
/// and nothing whose git folder a grant opened for those commands to write:
/// the permission profile in use, or a `request_permissions` approval in
/// this process, whose turn may be over while what was written stays.
/// Commands without a sandbox can write anywhere, so then nothing is
/// narrowed; a sandbox that cannot be decided counts as one.
pub(crate) fn git_trust_for_cwd(config: &RunConfig, cwd: &Path) -> orca_tools::git_guard::GitTrust {
    // A folder the person has not trusted may have come with its
    // repository, so where its sandbox applies no git runs outside it.
    let folder_untrusted = should_apply_folder_trust_gate(
        config.approval_mode,
        &protocol::CommandExecOptions::default(),
        config.active_permission_profile.as_ref(),
    ) && !orca_core::config::folder_trust::is_trusted(cwd);
    let accepted_git_dir = config
        .tools
        .workspace_git_dir
        .clone()
        .filter(|_| !folder_untrusted);
    let sandbox = bash_sandbox_for_cwd(config, cwd).ok();
    if sandbox
        .as_ref()
        .is_some_and(|sandbox| sandbox.mode == ShellSandboxMode::DangerFullAccess)
    {
        return orca_tools::git_guard::GitTrust {
            accepted_git_dir,
            writable_roots: None,
            folder_untrusted: false,
            opened_metadata: Vec::new(),
        };
    }
    // As many folders as a command of the session can write, and more: the
    // workspace, the temporary folders, and every folder granted, by the
    // settings or by an approval in any turn of this process.
    let mut roots = vec![cwd.to_path_buf()];
    roots.extend(config.tools.workspace_read_root.clone());
    roots.extend(
        config
            .additional_working_directories
            .iter()
            .map(|directory| directory.path.clone()),
    );
    roots.extend(config.runtime_workspace_roots.iter().flatten().cloned());
    roots.extend(orca_tools::git_guard::temporary_roots());
    roots.extend(crate::runtime_permission::write_opened_by_approvals());
    let mut opened_metadata = crate::runtime_permission::metadata_opened_by_approvals();
    if let Some(sandbox) = sandbox {
        roots.extend(sandbox.additional_writable_roots);
        for folder in &sandbox.metadata_writable_roots {
            crate::runtime_permission::note_metadata_opened(folder);
            if !opened_metadata.contains(folder) {
                opened_metadata.push(folder.clone());
            }
        }
    }
    roots.extend(opened_metadata.iter().cloned());
    orca_tools::git_guard::GitTrust {
        accepted_git_dir,
        writable_roots: Some(roots),
        folder_untrusted,
        opened_metadata,
    }
}

/// The folders a program Risso starts outside the sandbox for the person (a
/// hook, an external tool, a desktop notification) is not looked up in, and
/// which its search path leaves out: as many as the session's commands in
/// `cwd` can write, the folders [`git_trust_for_cwd`] keeps git out of.
/// `None` where those commands run without a sandbox and can write
/// anywhere, so nothing is narrowed.
pub(crate) fn host_program_guard_roots(config: &RunConfig, cwd: &Path) -> Option<Vec<PathBuf>> {
    git_trust_for_cwd(config, cwd).writable_roots
}

pub(crate) fn command_exec_sandbox_mode(
    config: &RunConfig,
    options: &protocol::CommandExecOptions,
    thread_permission_profile: Option<&ActivePermissionProfile>,
    cwd: &std::path::Path,
    runtime_workspace_roots: &[PathBuf],
    tmpdir: Option<&std::path::Path>,
) -> Result<CommandExecSandbox, String> {
    let resolved = command_exec_sandbox_mode_inner(
        config,
        options,
        thread_permission_profile,
        cwd,
        runtime_workspace_roots,
        tmpdir,
    )?;
    if should_apply_folder_trust_gate(config.approval_mode, options, thread_permission_profile) {
        Ok(apply_folder_trust_gate(
            resolved,
            orca_core::config::folder_trust::is_trusted(cwd),
            cwd,
        ))
    } else {
        Ok(resolved)
    }
}

fn uses_default_folder_policy(
    options: &protocol::CommandExecOptions,
    thread_permission_profile: Option<&ActivePermissionProfile>,
) -> bool {
    options.permission_profile.is_none()
        && options.sandbox_policy == protocol::CommandSandboxPolicy::Default
        && thread_permission_profile.is_none()
}

fn should_apply_folder_trust_gate(
    approval_mode: ApprovalMode,
    options: &protocol::CommandExecOptions,
    thread_permission_profile: Option<&ActivePermissionProfile>,
) -> bool {
    approval_mode != ApprovalMode::FullAuto
        && uses_default_folder_policy(options, thread_permission_profile)
}

/// Unknown and explicitly untrusted folders get a strict default. Explicit
/// sandbox/profile selections remain authoritative and continue through the
/// existing approval and capability paths.
fn apply_folder_trust_gate(
    sandbox: CommandExecSandbox,
    folder_is_trusted: bool,
    cwd: &Path,
) -> CommandExecSandbox {
    if folder_is_trusted {
        return sandbox;
    }

    let mut additional_readable_roots = sandbox.additional_readable_roots;
    push_unique_path(&mut additional_readable_roots, cwd.to_path_buf());
    for root in orca_tools::sandbox::platform_default_read_roots() {
        push_unique_path(&mut additional_readable_roots, root);
    }

    CommandExecSandbox {
        mode: ShellSandboxMode::ReadOnly {
            network_access: false,
            allow_global_read: false,
        },
        additional_readable_roots,
        additional_writable_roots: Vec::new(),
        metadata_writable_roots: Vec::new(),
        denied_writable_roots: sandbox.denied_writable_roots,
        allowed_unix_socket_roots: Vec::new(),
        network_policy_domains: HashMap::new(),
    }
}

fn command_exec_sandbox_mode_inner(
    config: &RunConfig,
    options: &protocol::CommandExecOptions,
    thread_permission_profile: Option<&ActivePermissionProfile>,
    cwd: &std::path::Path,
    runtime_workspace_roots: &[PathBuf],
    tmpdir: Option<&std::path::Path>,
) -> Result<CommandExecSandbox, String> {
    if let Some(profile) = options.permission_profile.as_deref() {
        return shell_sandbox_mode_from_permission_profile(
            config,
            profile,
            cwd,
            runtime_workspace_roots,
            tmpdir,
        );
    }
    if options.sandbox_policy != protocol::CommandSandboxPolicy::Default {
        if matches!(
            options.sandbox_policy,
            protocol::CommandSandboxPolicy::ExternalSandbox { .. }
        ) {
            return Err(
                "external sandbox policy requires a broker-owned backend; refusing host execution"
                    .to_string(),
            );
        }
        return Ok(CommandExecSandbox::new(
            shell_sandbox_mode_from_command_policy(&options.sandbox_policy),
        ));
    }
    if let Some(profile) = thread_permission_profile {
        let inherited_profile = profile.extends.as_deref().unwrap_or(&profile.id);
        return shell_sandbox_mode_from_permission_profile(
            config,
            inherited_profile,
            cwd,
            runtime_workspace_roots,
            tmpdir,
        );
    }
    Ok(CommandExecSandbox::new(default_sandbox_mode(
        config.approval_mode,
    )))
}

fn default_sandbox_mode(mode: ApprovalMode) -> ShellSandboxMode {
    match mode {
        ApprovalMode::Plan => ShellSandboxMode::ReadOnly {
            network_access: false,
            allow_global_read: true,
        },
        ApprovalMode::Suggest | ApprovalMode::AutoEdit => ShellSandboxMode::WorkspaceWrite {
            network_access: false,
            exclude_tmpdir_env_var: false,
            exclude_slash_tmp: false,
        },
        ApprovalMode::FullAuto => ShellSandboxMode::DangerFullAccess,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandExecSandbox {
    pub mode: ShellSandboxMode,
    pub additional_readable_roots: Vec<PathBuf>,
    pub additional_writable_roots: Vec<PathBuf>,
    pub metadata_writable_roots: Vec<PathBuf>,
    pub denied_writable_roots: Vec<PathBuf>,
    pub allowed_unix_socket_roots: Vec<PathBuf>,
    pub network_policy_domains: HashMap<String, orca_core::config::PermissionProfileNetworkAccess>,
}

impl CommandExecSandbox {
    fn new(mode: ShellSandboxMode) -> Self {
        Self {
            mode,
            additional_readable_roots: Vec::new(),
            additional_writable_roots: Vec::new(),
            metadata_writable_roots: Vec::new(),
            denied_writable_roots: Vec::new(),
            allowed_unix_socket_roots: Vec::new(),
            network_policy_domains: HashMap::new(),
        }
    }
}

fn shell_sandbox_mode_from_permission_profile(
    config: &RunConfig,
    profile: &str,
    cwd: &std::path::Path,
    runtime_workspace_roots: &[PathBuf],
    tmpdir: Option<&std::path::Path>,
) -> Result<CommandExecSandbox, String> {
    let resolved =
        resolve_permission_profile(config, profile, cwd, runtime_workspace_roots, tmpdir)?;
    let mut mode = match resolved.builtin.as_deref() {
        Some("read-only") => ShellSandboxMode::ReadOnly {
            network_access: false,
            allow_global_read: false,
        },
        Some("workspace") => ShellSandboxMode::WorkspaceWrite {
            network_access: false,
            exclude_tmpdir_env_var: false,
            exclude_slash_tmp: false,
        },
        Some("danger-full-access") => ShellSandboxMode::DangerFullAccess,
        Some(_) | None => return Err(format!("unknown command/exec permissionProfile: {profile}")),
    };
    if let Some(network_access) = resolved.network_access {
        mode = match mode {
            ShellSandboxMode::WorkspaceWrite {
                exclude_tmpdir_env_var,
                exclude_slash_tmp,
                ..
            } => ShellSandboxMode::WorkspaceWrite {
                network_access,
                exclude_tmpdir_env_var,
                exclude_slash_tmp,
            },
            ShellSandboxMode::ReadOnly {
                allow_global_read, ..
            } => ShellSandboxMode::ReadOnly {
                network_access,
                allow_global_read,
            },
            ShellSandboxMode::DangerFullAccess => ShellSandboxMode::DangerFullAccess,
        };
    }
    let mut additional_readable_roots = resolved.additional_readable_roots;
    if matches!(
        mode,
        ShellSandboxMode::ReadOnly {
            allow_global_read: false,
            ..
        }
    ) {
        for root in orca_tools::sandbox::platform_default_read_roots() {
            push_unique_path(&mut additional_readable_roots, root);
        }
        if !resolved.additional_writable_roots.is_empty()
            || !resolved.denied_writable_roots.is_empty()
        {
            mode = match mode {
                ShellSandboxMode::ReadOnly { network_access, .. } => ShellSandboxMode::ReadOnly {
                    network_access,
                    allow_global_read: true,
                },
                other => other,
            };
        }
    }
    Ok(CommandExecSandbox {
        mode,
        additional_readable_roots,
        additional_writable_roots: resolved.additional_writable_roots,
        metadata_writable_roots: resolved.metadata_writable_roots,
        denied_writable_roots: resolved.denied_writable_roots,
        allowed_unix_socket_roots: resolved.allowed_unix_socket_roots,
        network_policy_domains: resolved.network_policy_domains,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ResolvedPermissionProfile {
    builtin: Option<String>,
    additional_readable_roots: Vec<PathBuf>,
    additional_writable_roots: Vec<PathBuf>,
    metadata_writable_roots: Vec<PathBuf>,
    denied_writable_roots: Vec<PathBuf>,
    allowed_unix_socket_roots: Vec<PathBuf>,
    network_access: Option<bool>,
    network_policy_domains: HashMap<String, orca_core::config::PermissionProfileNetworkAccess>,
}

fn resolve_permission_profile(
    config: &RunConfig,
    profile: &str,
    cwd: &std::path::Path,
    runtime_workspace_roots: &[PathBuf],
    tmpdir: Option<&std::path::Path>,
) -> Result<ResolvedPermissionProfile, String> {
    let mut current = normalize_permission_profile_name(profile).map(str::to_string);
    let mut seen = Vec::new();
    let mut additional_readable_roots = Vec::new();
    let mut additional_writable_roots = Vec::new();
    let mut metadata_writable_roots = Vec::new();
    let mut denied_writable_roots = Vec::new();
    let mut allowed_unix_socket_roots = Vec::new();
    let mut network_access = None;
    let mut network_policy_domains = HashMap::new();
    while let Some(name) = current {
        if is_builtin_permission_profile_name(&name) {
            return Ok(ResolvedPermissionProfile {
                builtin: Some(name),
                additional_readable_roots,
                additional_writable_roots,
                metadata_writable_roots,
                denied_writable_roots,
                allowed_unix_socket_roots,
                network_access,
                network_policy_domains,
            });
        }
        if seen.iter().any(|seen_name| seen_name == &name) {
            seen.push(name);
            return Err(format!(
                "command/exec permissionProfile cycle: {}",
                seen.join(" -> ")
            ));
        }
        seen.push(name.clone());
        let Some(profile) = config.permission_profiles.get(&name) else {
            return Err(format!("unknown command/exec permissionProfile: {name}"));
        };
        for (domain, access) in profile.network.domains.entries() {
            network_policy_domains
                .entry(domain.to_string())
                .or_insert(*access);
        }
        for (path, access) in profile.network.unix_sockets.entries() {
            if matches!(
                access,
                orca_core::config::PermissionProfileNetworkAccess::Allow
            ) {
                push_unique_path(&mut allowed_unix_socket_roots, path.to_path_buf());
            }
        }
        let glob_scan_max_depth = profile
            .filesystem
            .glob_scan_max_depth()
            .or_else(|| inherited_permission_profile_glob_scan_max_depth(config, profile, &seen))
            .unwrap_or(DEFAULT_PERMISSION_PROFILE_GLOB_SCAN_MAX_DEPTH);
        for (path, access) in profile.filesystem.entries() {
            if contains_glob_chars(path) {
                for pattern in materialize_permission_profile_glob_patterns(
                    &cwd.display().to_string(),
                    runtime_workspace_roots,
                    path,
                ) {
                    let roots =
                        expand_permission_profile_filesystem_glob(&pattern, glob_scan_max_depth)?;
                    for root in roots {
                        if access.allows_read() {
                            push_unique_path(&mut additional_readable_roots, root.clone());
                        }
                        if access.allows_write() {
                            push_writable_root(
                                &mut additional_writable_roots,
                                &mut metadata_writable_roots,
                                root.clone(),
                            );
                        }
                        if access.denies_write() {
                            push_unique_path(&mut denied_writable_roots, root);
                        }
                    }
                }
                continue;
            }
            let workspace_roots = materialize_workspace_roots_paths(
                &cwd.display().to_string(),
                runtime_workspace_roots,
                path,
            );
            let mut roots = Vec::new();
            for root in workspace_roots {
                roots.extend(materialize_profile_special_path(root, tmpdir)?);
            }
            for root in roots {
                if access.allows_read() && !additional_readable_roots.contains(&root) {
                    additional_readable_roots.push(root.clone());
                }
                if access.allows_write() {
                    push_writable_root(
                        &mut additional_writable_roots,
                        &mut metadata_writable_roots,
                        root.clone(),
                    );
                }
                if access.denies_write() && !denied_writable_roots.contains(&root) {
                    denied_writable_roots.push(root);
                }
            }
        }
        if network_access.is_none() {
            network_access = profile.network.enabled;
        }
        current = profile
            .extends
            .as_deref()
            .and_then(normalize_permission_profile_name)
            .map(str::to_string);
    }
    Ok(ResolvedPermissionProfile {
        builtin: None,
        additional_readable_roots,
        additional_writable_roots,
        metadata_writable_roots,
        denied_writable_roots,
        allowed_unix_socket_roots,
        network_access,
        network_policy_domains,
    })
}

fn inherited_permission_profile_glob_scan_max_depth(
    config: &RunConfig,
    profile: &orca_core::config::PermissionProfileConfig,
    seen: &[String],
) -> Option<usize> {
    let mut current = profile
        .extends
        .as_deref()
        .and_then(normalize_permission_profile_name)
        .map(str::to_string);
    let mut seen = seen.to_vec();
    while let Some(name) = current {
        if is_builtin_permission_profile_name(&name)
            || seen.iter().any(|seen_name| seen_name == &name)
        {
            return None;
        }
        seen.push(name.clone());
        let profile = config.permission_profiles.get(&name)?;
        if let Some(depth) = profile.filesystem.glob_scan_max_depth() {
            return Some(depth);
        }
        current = profile
            .extends
            .as_deref()
            .and_then(normalize_permission_profile_name)
            .map(str::to_string);
    }
    None
}

fn contains_glob_chars(path: &std::path::Path) -> bool {
    let path = path.to_string_lossy();
    let prefix_length = if path.starts_with(r"\\?\") { 4 } else { 0 };
    path[prefix_length..]
        .chars()
        .any(|ch| matches!(ch, '*' | '?' | '[' | ']'))
}

fn materialize_permission_profile_glob_patterns(
    cwd: &str,
    runtime_workspace_roots: &[PathBuf],
    path: &Path,
) -> Vec<PathBuf> {
    materialize_workspace_roots_paths(cwd, runtime_workspace_roots, path)
}

fn expand_permission_profile_filesystem_glob(
    pattern: &Path,
    max_depth: usize,
) -> Result<Vec<PathBuf>, String> {
    let Some((search_root, relative_pattern)) = split_permission_profile_glob(pattern) else {
        return Err(format!(
            "command/exec permissionProfile filesystem glob is too broad to scan safely: {}",
            pattern.display()
        ));
    };
    if !search_root.is_dir() {
        return Ok(Vec::new());
    }
    let matcher = GlobBuilder::new(&relative_pattern)
        .literal_separator(true)
        .allow_unclosed_class(true)
        .build()
        .map_err(|error| {
            format!(
                "invalid command/exec permissionProfile filesystem glob {}: {error}",
                pattern.display()
            )
        })?
        .compile_matcher();
    let mut matches = Vec::new();
    for entry in WalkDir::new(&search_root)
        .follow_links(false)
        .max_depth(max_depth)
    {
        let entry = entry.map_err(|error| {
            format!(
                "failed to scan command/exec permissionProfile filesystem glob {}: {error}",
                pattern.display()
            )
        })?;
        let file_type = entry.file_type();
        if !(file_type.is_file() || file_type.is_dir() || file_type.is_symlink()) {
            continue;
        }
        let path = entry.path();
        let relative = path.strip_prefix(&search_root).unwrap_or(path);
        if matcher.is_match(relative) {
            push_unique_path(&mut matches, path.to_path_buf());
            if let Ok(canonical) = path.canonicalize() {
                push_unique_path(&mut matches, canonical);
            }
        }
    }
    Ok(matches)
}

fn split_permission_profile_glob(pattern: &Path) -> Option<(PathBuf, String)> {
    let pattern = pattern.to_string_lossy();
    let first_glob_index = pattern
        .char_indices()
        .skip_while(|(index, _)| pattern.starts_with(r"\\?\") && *index < 4)
        .find_map(|(index, ch)| matches!(ch, '*' | '?' | '[' | ']').then_some(index))?;
    let static_prefix = &pattern[..first_glob_index];
    if static_prefix.is_empty() || static_prefix == "/" {
        return None;
    }
    let search_root_end = if static_prefix.ends_with(std::path::MAIN_SEPARATOR)
        || static_prefix.ends_with('/')
        || static_prefix.ends_with('\\')
    {
        static_prefix.len().saturating_sub(1)
    } else {
        static_prefix
            .rfind(std::path::MAIN_SEPARATOR)
            .or_else(|| static_prefix.rfind('/'))
            .or_else(|| static_prefix.rfind('\\'))?
    };
    if search_root_end == 0 {
        return None;
    }
    let search_root = PathBuf::from(&pattern[..search_root_end]);
    let relative_pattern = pattern[search_root_end + 1..].to_string();
    (!relative_pattern.is_empty()).then_some((search_root, relative_pattern))
}

fn push_unique_path(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.contains(&path) {
        paths.push(path);
    }
}

#[test]
fn profile_globs_keep_the_verbatim_workspace_prefix() {
    let pattern = Path::new(r"\\?\C:\workspace\src\*.rs");
    assert_eq!(
        split_permission_profile_glob(pattern),
        Some((PathBuf::from(r"\\?\C:\workspace\src"), "*.rs".into()))
    );
    assert!(!contains_glob_chars(Path::new(r"\\?\C:\workspace\src")));
}

fn push_writable_root(
    additional_writable_roots: &mut Vec<PathBuf>,
    metadata_writable_roots: &mut Vec<PathBuf>,
    root: PathBuf,
) {
    if orca_tools::sandbox::is_protected_metadata_root(&root) {
        if orca_tools::sandbox::is_safe_metadata_writable_root(&root) {
            push_unique_path(metadata_writable_roots, root);
        }
    } else {
        push_unique_path(additional_writable_roots, root);
    }
}

fn is_builtin_permission_profile_name(profile: &str) -> bool {
    matches!(profile, "read-only" | "workspace" | "danger-full-access")
}

fn normalize_permission_profile_name(profile: &str) -> Option<&str> {
    profile
        .strip_prefix(':')
        .or(Some(profile))
        .filter(|profile| !profile.is_empty())
}

pub(super) fn materialize_workspace_roots_paths(
    cwd: &str,
    runtime_workspace_roots: &[PathBuf],
    path: &std::path::Path,
) -> Vec<PathBuf> {
    let Some(rest) = path
        .to_str()
        .and_then(|path| path.strip_prefix(":workspace_roots"))
    else {
        return vec![path.to_path_buf()];
    };
    let roots = if runtime_workspace_roots.is_empty() {
        vec![PathBuf::from(cwd)]
    } else {
        runtime_workspace_roots.to_vec()
    };
    let subpath = rest
        .trim_start_matches(std::path::MAIN_SEPARATOR)
        .trim_start_matches('/');
    roots
        .into_iter()
        .map(|root| {
            if subpath.is_empty() {
                return root;
            }
            let mut materialized = root;
            for component in PathBuf::from(subpath).components() {
                if let std::path::Component::Normal(part) = component {
                    materialized.push(part);
                }
            }
            materialized
        })
        .collect()
}

fn materialize_profile_special_path(
    path: PathBuf,
    tmpdir: Option<&std::path::Path>,
) -> Result<Vec<PathBuf>, String> {
    match path.to_str() {
        Some(":root") => Ok(vec![PathBuf::from("/")]),
        Some(":slash_tmp") => Ok(vec![PathBuf::from("/tmp")]),
        Some(":tmpdir") => Ok(tmpdir
            .map(|path| vec![path.to_path_buf()])
            .unwrap_or_default()),
        Some(":minimal") => Ok(orca_tools::sandbox::platform_default_read_roots()),
        _ => Ok(vec![path]),
    }
}

#[cfg(test)]
mod folder_trust_tests {
    use super::*;

    fn test_run_config() -> RunConfig {
        crate::command::config::assemble_run_config(
            crate::command::config::RunConfigRequest::new(
                "0.0.0-test",
                std::env::current_dir().expect("cwd"),
            ),
            orca_core::config::file::FileConfig::default(),
        )
        .expect("test config")
    }

    #[test]
    fn default_sandbox_matches_approval_mode() {
        assert_eq!(
            default_sandbox_mode(ApprovalMode::Plan),
            ShellSandboxMode::ReadOnly {
                network_access: false,
                allow_global_read: true,
            }
        );
        assert_eq!(
            default_sandbox_mode(ApprovalMode::AutoEdit),
            ShellSandboxMode::WorkspaceWrite {
                network_access: false,
                exclude_tmpdir_env_var: false,
                exclude_slash_tmp: false,
            }
        );
        assert_eq!(
            default_sandbox_mode(ApprovalMode::FullAuto),
            ShellSandboxMode::DangerFullAccess
        );
    }

    #[test]
    fn full_auto_does_not_get_folder_trust_downgrade() {
        assert!(!should_apply_folder_trust_gate(
            ApprovalMode::FullAuto,
            &protocol::CommandExecOptions::default(),
            None,
        ));
        assert!(should_apply_folder_trust_gate(
            ApprovalMode::AutoEdit,
            &protocol::CommandExecOptions::default(),
            None,
        ));
    }

    #[test]
    fn untrusted_default_is_strict_read_only() {
        let sandbox = CommandExecSandbox {
            mode: ShellSandboxMode::WorkspaceWrite {
                network_access: true,
                exclude_tmpdir_env_var: false,
                exclude_slash_tmp: false,
            },
            additional_readable_roots: vec![PathBuf::from("/inputs")],
            additional_writable_roots: vec![PathBuf::from("/outputs")],
            metadata_writable_roots: vec![PathBuf::from("/workspace/.git")],
            denied_writable_roots: vec![PathBuf::from("/secret")],
            allowed_unix_socket_roots: vec![PathBuf::from("/run/service.sock")],
            network_policy_domains: HashMap::from([(
                "api.example.com".to_string(),
                orca_core::config::PermissionProfileNetworkAccess::Allow,
            )]),
        };

        let cwd = PathBuf::from("/workspace");
        let gated = apply_folder_trust_gate(sandbox, false, &cwd);

        assert_eq!(
            gated.mode,
            ShellSandboxMode::ReadOnly {
                network_access: false,
                allow_global_read: false,
            }
        );
        assert!(
            gated
                .additional_readable_roots
                .contains(&PathBuf::from("/inputs"))
        );
        assert!(gated.additional_readable_roots.contains(&cwd));
        assert!(gated.additional_writable_roots.is_empty());
        assert!(gated.metadata_writable_roots.is_empty());
        assert_eq!(gated.denied_writable_roots, vec![PathBuf::from("/secret")]);
        assert!(gated.allowed_unix_socket_roots.is_empty());
        assert!(gated.network_policy_domains.is_empty());
    }

    #[test]
    fn explicit_policy_and_profile_skip_the_folder_default() {
        let explicit_policy = protocol::CommandExecOptions {
            sandbox_policy: protocol::CommandSandboxPolicy::WorkspaceWrite {
                writable_roots: Vec::new(),
                network_access: false,
                exclude_tmpdir_env_var: false,
                exclude_slash_tmp: false,
            },
            ..Default::default()
        };
        assert!(!uses_default_folder_policy(&explicit_policy, None));

        let explicit_profile = protocol::CommandExecOptions {
            permission_profile: Some("locked-down".to_string()),
            ..Default::default()
        };
        assert!(!uses_default_folder_policy(&explicit_profile, None));
        assert!(uses_default_folder_policy(
            &protocol::CommandExecOptions::default(),
            None
        ));
    }

    #[test]
    fn external_sandbox_policy_fails_closed_without_backend() {
        let config = test_run_config();
        let options = protocol::CommandExecOptions {
            sandbox_policy: protocol::CommandSandboxPolicy::ExternalSandbox {
                network_access: protocol::NetworkAccess::Restricted,
            },
            ..Default::default()
        };

        let error = command_exec_sandbox_mode(
            &config,
            &options,
            None,
            config.cwd.as_deref().unwrap_or_else(|| Path::new(".")),
            &[],
            None,
        )
        .expect_err("external sandbox must not degrade to host execution");
        assert!(error.contains("external sandbox policy"));
    }
}

/// The write tools keep `.git`, `.agents` and `.codex` read-only exactly
/// where a bash command in the same folder gets a sandbox.
#[cfg(test)]
mod write_tool_tests {
    use orca_core::config::ActivePermissionProfile;
    use orca_tools::ProtectedMetadata;

    use super::*;

    fn config(mode: ApprovalMode, profile: Option<&str>) -> RunConfig {
        let mut config = crate::command::config::assemble_run_config(
            crate::command::config::RunConfigRequest::new(
                "0.0.0-test",
                std::env::current_dir().expect("cwd"),
            ),
            orca_core::config::file::FileConfig::default(),
        )
        .expect("test config");
        config.approval_mode = mode;
        config.active_permission_profile = profile.map(|id| ActivePermissionProfile {
            id: id.to_string(),
            extends: None,
        });
        config
    }

    #[test]
    fn protected_folders_follow_the_sandbox_a_command_gets() {
        let _home = crate::history::isolated_test_orca_home();
        let cwd = tempfile::tempdir().unwrap();
        let read_only = ProtectedMetadata::ReadOnly {
            granted: Vec::new(),
        };

        for (mode, profile, expected) in [
            (ApprovalMode::Suggest, None, read_only.clone()),
            (ApprovalMode::AutoEdit, None, read_only.clone()),
            (ApprovalMode::Plan, None, read_only.clone()),
            (ApprovalMode::FullAuto, None, ProtectedMetadata::Writable),
            // A permission profile decides the sandbox, whatever the mode.
            (
                ApprovalMode::FullAuto,
                Some(":workspace"),
                read_only.clone(),
            ),
            (
                ApprovalMode::FullAuto,
                Some(":read-only"),
                read_only.clone(),
            ),
            (
                ApprovalMode::AutoEdit,
                Some(":danger-full-access"),
                ProtectedMetadata::Writable,
            ),
            // A sandbox that cannot be decided keeps them read-only.
            (
                ApprovalMode::FullAuto,
                Some("no-such-profile"),
                read_only.clone(),
            ),
        ] {
            assert_eq!(
                protected_metadata_for_writes(&config(mode, profile), cwd.path(), &[]),
                expected,
                "{mode:?} with {profile:?}"
            );
        }
    }

    /// git outside the sandbox is kept to repositories the commands could
    /// not have made: in a sandbox it knows what they can write and which
    /// repository the workspace had when accepted.
    #[test]
    fn git_trust_follows_the_sandbox_a_command_gets() {
        let _home = crate::history::isolated_test_orca_home();
        let cwd = tempfile::tempdir().unwrap();
        let workspace = cwd.path().canonicalize().unwrap();
        std::fs::create_dir(workspace.join(".git")).unwrap();
        std::fs::write(workspace.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let mut sandboxed = config(ApprovalMode::AutoEdit, None);
        crate::command::config::accept_workspace(&mut sandboxed, &workspace).unwrap();

        orca_core::config::folder_trust::set_trust_with_config_dir(
            &workspace,
            crate::history::isolated_test_orca_home(),
            orca_core::config::folder_trust::TrustLevel::Trusted,
        )
        .unwrap();

        let trust = git_trust_for_cwd(&sandboxed, &workspace);

        assert!(!trust.folder_untrusted);
        assert_eq!(trust.accepted_git_dir, Some(workspace.join(".git")));
        let roots = trust.writable_roots.expect("a sandbox has writable roots");
        assert!(roots.contains(&workspace), "{roots:?}");
        assert!(roots.contains(&std::env::temp_dir()), "{roots:?}");
        let mut unconfined = sandboxed;
        unconfined.approval_mode = ApprovalMode::FullAuto;
        assert_eq!(
            git_trust_for_cwd(&unconfined, &workspace).writable_roots,
            None
        );
    }

    /// In a folder the person has not trusted, a session whose commands run
    /// in its sandbox runs no git outside the sandbox: its repository may
    /// have come with the folder. Without a sandbox nothing changes.
    #[test]
    fn git_trust_runs_no_host_git_for_a_folder_that_is_not_trusted() {
        let _home = crate::history::isolated_test_orca_home();
        let cwd = tempfile::tempdir().unwrap();
        let workspace = cwd.path().canonicalize().unwrap();
        std::fs::create_dir(workspace.join(".git")).unwrap();
        std::fs::write(workspace.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let mut sandboxed = config(ApprovalMode::AutoEdit, None);
        crate::command::config::accept_workspace(&mut sandboxed, &workspace).unwrap();

        let trust = git_trust_for_cwd(&sandboxed, &workspace);

        assert!(trust.folder_untrusted);
        assert_eq!(trust.accepted_git_dir, None);
        let mut unconfined = sandboxed;
        unconfined.approval_mode = ApprovalMode::FullAuto;
        assert!(!git_trust_for_cwd(&unconfined, &workspace).folder_untrusted);
    }

    /// The git folders a grant opened for the session's commands to write
    /// count for git outside the sandbox: one the permission profile in use
    /// opens, and one a `request_permissions` approval opened, also once the
    /// turn it was given for is over, since what the commands wrote there
    /// stays.
    #[test]
    fn git_trust_counts_the_git_folders_a_grant_opened() {
        let _home = crate::history::isolated_test_orca_home();
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let session = |name: &str| {
            let workspace = root.join(name);
            std::fs::create_dir_all(workspace.join(".git")).unwrap();
            orca_core::config::folder_trust::set_trust_with_config_dir(
                &workspace,
                crate::history::isolated_test_orca_home(),
                orca_core::config::folder_trust::TrustLevel::Trusted,
            )
            .unwrap();
            let mut sandboxed = config(ApprovalMode::AutoEdit, None);
            crate::command::config::accept_workspace(&mut sandboxed, &workspace).unwrap();
            (workspace, sandboxed)
        };

        let (plain, plain_config) = session("plain");
        let opened = git_trust_for_cwd(&plain_config, &plain).opened_metadata;
        assert!(!opened.contains(&plain.join(".git")), "{opened:?}");

        let (profiled, mut profiled_config) = session("profiled");
        profiled_config.permission_profiles.insert(
            "metadata".to_string(),
            orca_core::config::PermissionProfileConfig {
                extends: Some(":workspace".to_string()),
                filesystem: HashMap::from([(
                    profiled.join(".git"),
                    orca_core::config::PermissionProfileFileAccess::Write,
                )])
                .into(),
                ..Default::default()
            },
        );
        profiled_config.active_permission_profile = Some(ActivePermissionProfile {
            id: "metadata".to_string(),
            extends: None,
        });
        let opened = git_trust_for_cwd(&profiled_config, &profiled).opened_metadata;
        assert!(opened.contains(&profiled.join(".git")), "{opened:?}");

        let (approved, approved_config) = session("approved");
        let mut overlay = crate::runtime_permission::TurnPermissionOverlay::default();
        overlay.merge_permissions(&protocol::RequestPermissionProfile {
            file_system: Some(protocol::RequestFileSystemPermissions {
                read: None,
                write: Some(vec![approved.join(".git")]),
                entries: None,
            }),
            network: None,
        });
        drop(overlay);
        let trust = git_trust_for_cwd(&approved_config, &approved);
        assert!(
            trust.opened_metadata.contains(&approved.join(".git")),
            "{:?}",
            trust.opened_metadata
        );
        let roots = trust.writable_roots.expect("a sandbox has writable roots");
        assert!(roots.contains(&approved.join(".git")), "{roots:?}");
    }

    /// An ordinary folder a `request_permissions` approval opened for
    /// writing counts as one the session's commands can change, for git
    /// outside the sandbox, also once the turn it was given for is over.
    #[test]
    fn git_trust_counts_the_folders_an_approval_opened_for_writing() {
        let _home = crate::history::isolated_test_orca_home();
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let granted = root.join("granted");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&granted).unwrap();
        let mut sandboxed = config(ApprovalMode::AutoEdit, None);
        crate::command::config::accept_workspace(&mut sandboxed, &workspace).unwrap();
        let roots = |config: &RunConfig| {
            git_trust_for_cwd(config, &workspace)
                .writable_roots
                .expect("a sandbox has writable roots")
        };
        assert!(!roots(&sandboxed).contains(&granted));

        let mut overlay = crate::runtime_permission::TurnPermissionOverlay::default();
        overlay.merge_permissions(&protocol::RequestPermissionProfile {
            file_system: Some(protocol::RequestFileSystemPermissions {
                read: None,
                write: Some(vec![granted.clone()]),
                entries: None,
            }),
            network: None,
        });
        drop(overlay);
        let roots = roots(&sandboxed);
        assert!(roots.contains(&granted), "{roots:?}");
        assert!(crate::surface::RuntimeSurfaceHostHandle::opened_folders().contains(&granted));
    }

    #[test]
    fn the_turn_grants_open_protected_folders_inside_the_sandbox() {
        let _home = crate::history::isolated_test_orca_home();
        let cwd = tempfile::tempdir().unwrap();
        let grants = [cwd.path().join(".agents")];

        assert_eq!(
            protected_metadata_for_writes(
                &config(ApprovalMode::AutoEdit, None),
                cwd.path(),
                &grants
            ),
            ProtectedMetadata::ReadOnly {
                granted: grants.to_vec()
            }
        );
        assert_eq!(
            protected_metadata_for_writes(
                &config(ApprovalMode::FullAuto, None),
                cwd.path(),
                &grants
            ),
            ProtectedMetadata::Writable
        );
    }
}
