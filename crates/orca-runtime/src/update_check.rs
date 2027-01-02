use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use orca_core::brand::{self, GITHUB_REPO, LEGACY_NPM_PACKAGE, NPM_PACKAGE, SITE_URL};
use orca_core::capability::CapabilitySet;
use orca_core::execution_broker::{ExecutionBroker, LaunchError};
use serde::{Deserialize, Serialize};

use orca_platform::host::{HostPlatform, OperatingSystem};

const RELEASES_URL: &str = "https://api.github.com/repos/echoVic/risso/releases/latest";
const NPM_REGISTRY_URL: &str = "https://registry.npmjs.org/@blade-ai/risso/latest";
const NPM_REGISTRY: &str = "https://registry.npmjs.org";
const UPDATE_USER_AGENT: &str = "risso-update-check";
const UPDATE_CACHE_FILE: &str = "update-cache.json";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub url: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdatePreflight {
    Continue,
    Prompt(UpdateInfo),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateAction {
    NpmGlobalLatest,
    SwitchNpmPackage { spec: String },
    StandaloneInstaller { install_dir: Option<PathBuf> },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateCommand {
    pub program: &'static str,
    pub args: Vec<String>,
    pub display: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateRunOutcome {
    Updated,
    Started,
    Failed(Option<i32>),
    StartFailed(String),
}

impl UpdateAction {
    pub fn command(&self) -> UpdateCommand {
        self.command_for_os(HostPlatform::current().os)
    }

    fn command_for_os(&self, os: OperatingSystem) -> UpdateCommand {
        match self {
            Self::NpmGlobalLatest => npm_update_command(os, "latest", false),
            Self::SwitchNpmPackage { spec } => npm_update_command(os, spec, true),
            Self::StandaloneInstaller { install_dir } => {
                standalone_update_command_for_os(install_dir.clone(), os)
            }
        }
    }

    pub fn command_display(&self) -> String {
        self.command().display
    }
}

pub fn current_update_action() -> UpdateAction {
    let current_exe = std::env::current_exe().ok();
    update_action_from_env_and_exe(|name| std::env::var_os(name), current_exe.as_deref())
}

fn update_action_from_env_and_exe(
    get_env: impl Fn(&str) -> Option<std::ffi::OsString>,
    current_exe: Option<&Path>,
) -> UpdateAction {
    if get_env(brand::RISSO_MANAGED_BY_NPM_ENV).is_some()
        || get_env(brand::ORCA_MANAGED_BY_NPM_ENV).is_some()
    {
        if brand::launched_through_npm_bridge_with(&get_env) {
            UpdateAction::SwitchNpmPackage { spec: "0.6".into() }
        } else {
            UpdateAction::NpmGlobalLatest
        }
    } else {
        UpdateAction::StandaloneInstaller {
            install_dir: current_exe.and_then(|path| path.parent().map(Path::to_path_buf)),
        }
    }
}

fn standalone_update_command_for_os(
    install_dir: Option<PathBuf>,
    os: OperatingSystem,
) -> UpdateCommand {
    if os == OperatingSystem::Windows {
        return windows_standalone_update_command(install_dir);
    }

    let install_dir_arg = if install_dir.is_some() {
        " INSTALL_DIR=\"$1\""
    } else {
        ""
    };
    let script = format!(
        "tmp=$(mktemp) && trap 'rm -f \"$tmp\"' EXIT INT TERM && curl -fsSL {SITE_URL}/install.sh -o \"$tmp\" && RISSO_NON_INTERACTIVE=1{install_dir_arg} sh \"$tmp\""
    );
    let mut args = vec!["-c".to_string(), script, "orca-update".to_string()];
    let display = if let Some(install_dir) = install_dir {
        args.push(install_dir.display().to_string());
        format!(
            "curl -fsSL {SITE_URL}/install.sh -o <tmp> && RISSO_NON_INTERACTIVE=1 INSTALL_DIR={} sh <tmp>",
            install_dir.display()
        )
    } else {
        format!("curl -fsSL {SITE_URL}/install.sh -o <tmp> && RISSO_NON_INTERACTIVE=1 sh <tmp>")
    };

    UpdateCommand {
        program: "sh",
        args,
        display,
    }
}

fn windows_powershell_args(script: String) -> Vec<String> {
    vec![
        "-NoLogo".to_string(),
        "-NoProfile".to_string(),
        "-NonInteractive".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-Command".to_string(),
        script,
    ]
}

fn powershell_single_quoted(value: &Path) -> String {
    format!("'{}'", value.to_string_lossy().replace('\'', "''"))
}

fn windows_standalone_update_command(install_dir: Option<PathBuf>) -> UpdateCommand {
    windows_standalone_update_command_from_site(install_dir.as_deref(), SITE_URL)
}

fn windows_standalone_update_command_from_site(
    install_dir: Option<&Path>,
    site_url: &str,
) -> UpdateCommand {
    let install_dir_arg = install_dir
        .map(|path| format!(" -InstallDir {}", powershell_single_quoted(path)))
        .unwrap_or_default();
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('risso-install-' + [guid]::NewGuid() + '.ps1'); \
         try {{ Invoke-WebRequest -UseBasicParsing -Uri '{site_url}/install.ps1' -OutFile $tmp; \
         & $tmp{install_dir_arg} -WaitForPid {} -NonInteractive; if (-not $?) {{ exit 1 }} }} \
         finally {{ Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }}",
        std::process::id()
    );
    let args = windows_powershell_args(script);
    let (script, options) = args.split_last().expect("PowerShell command has a script");
    let display = format!("powershell.exe {} \"{script}\"", options.join(" "));

    UpdateCommand {
        program: "powershell.exe",
        args,
        display,
    }
}

fn npm_update_command(os: OperatingSystem, spec: &str, switch_package: bool) -> UpdateCommand {
    let package = format!("{NPM_PACKAGE}@{spec}");
    let display = if switch_package {
        format!("`npm install -g {NPM_PACKAGE}@0.6`, then `npm uninstall -g {LEGACY_NPM_PACKAGE}`")
    } else {
        format!("npm install -g {package} --registry {NPM_REGISTRY}")
    };

    if os == OperatingSystem::Windows {
        let mut script = format!(
            "$ErrorActionPreference = 'Stop'; Wait-Process -Id {} -ErrorAction SilentlyContinue; npm install -g '{package}' --registry '{NPM_REGISTRY}'; ",
            std::process::id()
        );
        if switch_package {
            script.push_str(&format!(
                "if ($LASTEXITCODE -eq 0) {{ npm uninstall -g '{LEGACY_NPM_PACKAGE}' }}; "
            ));
        }
        script.push_str("exit $LASTEXITCODE");
        UpdateCommand {
            program: "powershell.exe",
            args: windows_powershell_args(script),
            display,
        }
    } else if switch_package {
        let command = format!(
            "npm install -g {package} --registry {NPM_REGISTRY} && npm uninstall -g {LEGACY_NPM_PACKAGE}"
        );
        UpdateCommand {
            program: "sh",
            args: vec!["-c".to_string(), command],
            display,
        }
    } else {
        UpdateCommand {
            program: "npm",
            args: vec![
                "install".to_string(),
                "-g".to_string(),
                package,
                "--registry".to_string(),
                NPM_REGISTRY.to_string(),
            ],
            display,
        }
    }
}

pub fn is_dev_build_run() -> bool {
    cfg!(debug_assertions)
        || std::env::current_exe()
            .ok()
            .is_some_and(|exe| exe_in_cargo_target(&exe))
}

fn exe_in_cargo_target(exe: &Path) -> bool {
    exe.ancestors()
        .any(|ancestor| ancestor.file_name().is_some_and(|name| name == "target"))
}

pub fn update_preflight(enabled: bool, current_version: &str) -> UpdatePreflight {
    update_preflight_with(enabled && !is_dev_build_run(), current_version, |version| {
        check_latest_for_prompt(version)
    })
}

fn update_preflight_with(
    enabled: bool,
    current_version: &str,
    check_latest: impl FnOnce(&str) -> Result<Option<UpdateInfo>, String>,
) -> UpdatePreflight {
    if !enabled {
        return UpdatePreflight::Continue;
    }
    match check_latest(current_version) {
        Ok(Some(info)) => UpdatePreflight::Prompt(info),
        Ok(None) | Err(_) => UpdatePreflight::Continue,
    }
}

pub fn run_update(action: &UpdateAction) -> UpdateRunOutcome {
    run_update_command(action.command())
}

#[cfg(any(windows, test))]
const WINDOWS_UPDATER_PROCESS_GROUP: orca_platform::process::WindowsProcessGroup =
    orca_platform::process::WindowsProcessGroup::New;

/// The installer's process: it needs none of Risso's credentials.
fn update_process(update_command: &UpdateCommand) -> Command {
    let mut command = Command::new(update_command.program);
    command.args(&update_command.args);
    for name in orca_platform::process::CREDENTIAL_ENV_VARS {
        command.env_remove(name);
    }
    command
}

fn run_update_command(update_command: UpdateCommand) -> UpdateRunOutcome {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let command = update_process(&update_command);
    // The Windows installer waits for this process to exit before replacing
    // the installed executable. It has its own lifetime after reporting start.
    #[cfg(windows)]
    let launched = launch_windows_update(command, cwd, WINDOWS_UPDATER_PROCESS_GROUP);
    #[cfg(not(windows))]
    let launched = ExecutionBroker::with_backend(
        orca_core::capability::EnforcementState::Advisory,
        "update-user-trusted",
    )
    .launch_user_trusted(command, "update-check", cwd, CapabilitySet::read_only());

    match launched {
        #[cfg(windows)]
        Ok(_) => UpdateRunOutcome::Started,
        #[cfg(not(windows))]
        Ok(mut launched) => match launched.child.wait() {
            Ok(status) if status.success() => UpdateRunOutcome::Updated,
            Ok(status) => UpdateRunOutcome::Failed(status.code()),
            Err(error) => UpdateRunOutcome::StartFailed(error.to_string()),
        },
        Err(LaunchError::Spawn(error)) => UpdateRunOutcome::StartFailed(error.to_string()),
        Err(error) => UpdateRunOutcome::StartFailed(format!("{error:?}")),
    }
}

#[cfg(windows)]
fn launch_windows_update(
    command: Command,
    cwd: PathBuf,
    process_group: orca_platform::process::WindowsProcessGroup,
) -> Result<orca_platform::process::ScopedChild, LaunchError> {
    use orca_platform::process::{DetachedProcessOptions, ProcessStdio};

    ExecutionBroker::with_backend(
        orca_core::capability::EnforcementState::Advisory,
        "update-user-trusted",
    )
    .launch_user_trusted_detached(
        command,
        "update-check",
        cwd,
        CapabilitySet::read_only(),
        DetachedProcessOptions {
            streams: std::array::from_fn(|_| ProcessStdio::Inherit),
            process_group,
        },
    )
    .map(|launched| launched.child)
}

#[derive(Clone, Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
}

#[derive(Clone, Debug, Deserialize)]
struct NpmPackage {
    version: String,
}

pub fn check_latest(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    match check_latest_npm(current_version) {
        Ok(result) => Ok(result),
        Err(_) => check_latest_github(current_version),
    }
}

fn check_latest_npm(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let response = orca_mcp::http::blocking_client()
        .map_err(|error| format!("npm registry check failed: {error}"))?
        .get(NPM_REGISTRY_URL)
        .header("User-Agent", UPDATE_USER_AGENT)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .map_err(|error| format!("npm registry check failed: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("npm registry returned HTTP {}", response.status()));
    }
    let pkg: NpmPackage = response
        .json()
        .map_err(|error| format!("invalid npm registry response: {error}"))?;
    let latest = normalize_version(&pkg.version);
    let current = normalize_version(current_version);
    if !is_newer_version(&latest, &current) {
        return Ok(None);
    }
    Ok(Some(UpdateInfo {
        current,
        url: format!("https://github.com/{GITHUB_REPO}/releases/tag/v{latest}"),
        latest,
    }))
}

fn check_latest_github(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let response = orca_mcp::http::blocking_client()
        .map_err(|error| format!("failed to check latest release: {error}"))?
        .get(RELEASES_URL)
        .header("User-Agent", UPDATE_USER_AGENT)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .map_err(|error| format!("failed to check latest release: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("release check returned HTTP {}", response.status()));
    }
    let release: GitHubRelease = response
        .json()
        .map_err(|error| format!("invalid release response: {error}"))?;
    Ok(update_info_from_release(current_version, release))
}

pub fn check_latest_for_prompt(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let Some(info) = check_latest(current_version)? else {
        return Ok(None);
    };
    if should_prompt_for_update(&info, read_update_cache().skip_until_version.as_deref()) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

pub fn dismiss_version(version: &str) -> Result<(), String> {
    write_update_cache(&UpdatePromptCache {
        skip_until_version: Some(normalize_version(version)),
    })
}

fn update_info_from_release(current_version: &str, release: GitHubRelease) -> Option<UpdateInfo> {
    let latest = normalize_version(&release.tag_name);
    let current = normalize_version(current_version);
    if !is_newer_version(&latest, &current) {
        return None;
    }
    Some(UpdateInfo {
        current,
        latest,
        url: release.html_url,
    })
}

fn normalize_version(version: &str) -> String {
    version.trim().trim_start_matches('v').to_string()
}

fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver_core(latest), parse_semver_core(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => latest != current,
    }
}

fn parse_semver_core(version: &str) -> Option<(u64, u64, u64)> {
    let core = version
        .split_once('-')
        .map(|(core, _)| core)
        .unwrap_or(version);
    let core = core.split_once('+').map(|(core, _)| core).unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn should_prompt_for_update(info: &UpdateInfo, skip_until_version: Option<&str>) -> bool {
    match skip_until_version {
        Some(skipped) => is_newer_version(&info.latest, &normalize_version(skipped)),
        None => true,
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct UpdatePromptCache {
    skip_until_version: Option<String>,
}

fn read_update_cache() -> UpdatePromptCache {
    let Some(path) = update_cache_path() else {
        return UpdatePromptCache::default();
    };
    let Ok(contents) = fs::read_to_string(path) else {
        return UpdatePromptCache::default();
    };
    serde_json::from_str(&contents).unwrap_or_default()
}

fn write_update_cache(cache: &UpdatePromptCache) -> Result<(), String> {
    let Some(path) = update_cache_path() else {
        return Err("cannot determine RISSO_HOME (or ORCA_HOME) or home directory".to_string());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create update cache directory: {error}"))?;
    }
    let contents = serde_json::to_string_pretty(cache)
        .map_err(|error| format!("failed to serialize update cache: {error}"))?;
    fs::write(path, format!("{contents}\n"))
        .map_err(|error| format!("failed to write update cache: {error}"))
}

fn update_cache_path() -> Option<PathBuf> {
    orca_core::home::orca_home().map(|home| home.join(UPDATE_CACHE_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The installer does not inherit Risso's provider keys.
    #[test]
    fn the_installer_gets_none_of_the_provider_keys() {
        let command = update_process(&UpdateCommand {
            program: "npm",
            args: vec!["install".to_string()],
            display: "npm install".to_string(),
        });
        let removed = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        for name in orca_platform::process::CREDENTIAL_ENV_VARS {
            assert!(removed.iter().any(|removed| removed == name), "{name}");
        }
    }

    #[test]
    fn preflight_prompts_when_update_is_available() {
        let outcome = update_preflight_with(true, "0.1.7", |_| {
            Ok(Some(UpdateInfo {
                current: "0.1.7".to_string(),
                latest: "0.1.8".to_string(),
                url: "https://example.test/releases/tag/v0.1.8".to_string(),
            }))
        });

        assert!(matches!(
            outcome,
            UpdatePreflight::Prompt(UpdateInfo { latest, .. }) if latest == "0.1.8"
        ));
    }

    #[test]
    fn preflight_continues_when_disabled_or_check_fails() {
        assert_eq!(
            update_preflight_with(false, "0.1.7", |_| {
                panic!("disabled update check must not run")
            }),
            UpdatePreflight::Continue
        );
        assert_eq!(
            update_preflight_with(true, "0.1.7", |_| Err("offline".to_string())),
            UpdatePreflight::Continue
        );
    }

    #[test]
    fn npm_channel_is_the_risso_package() {
        assert!(NPM_REGISTRY_URL.ends_with("/@blade-ai/risso/latest"));
        assert!(RELEASES_URL.contains("/repos/echoVic/risso/"));
        assert!(
            UpdateAction::NpmGlobalLatest
                .command_display()
                .contains("@blade-ai/risso@latest")
        );
    }

    fn npm_bridge_action() -> UpdateAction {
        update_action_from_env_and_exe(
            |name| match name {
                "RISSO_MANAGED_BY_NPM" | "RISSO_NPM_BRIDGE" => Some("1".into()),
                _ => None,
            },
            None,
        )
    }

    #[test]
    fn bridge_installs_switch_packages() {
        let action = npm_bridge_action();
        assert_eq!(
            action,
            UpdateAction::SwitchNpmPackage { spec: "0.6".into() }
        );
        assert!(
            action
                .command_display()
                .contains("install -g @blade-ai/risso@0.6")
        );
        let action = UpdateAction::SwitchNpmPackage {
            spec: "0.6.0-rc.1".into(),
        };
        let display = action.command_display();
        assert_eq!(
            display,
            "`npm install -g @blade-ai/risso@0.6`, then `npm uninstall -g @blade-ai/orca`"
        );
        assert_eq!(
            action.command_for_os(OperatingSystem::Linux).args,
            [
                "-c",
                "npm install -g @blade-ai/risso@0.6.0-rc.1 --registry https://registry.npmjs.org && npm uninstall -g @blade-ai/orca"
            ]
        );
    }

    #[test]
    fn windows_npm_bridge_waits_and_uninstalls_only_after_successful_install() {
        let action = UpdateAction::SwitchNpmPackage {
            spec: "0.6.0-rc.1".into(),
        };
        let command = action.command_for_os(OperatingSystem::Windows);
        assert_eq!(
            command.display,
            "`npm install -g @blade-ai/risso@0.6`, then `npm uninstall -g @blade-ai/orca`"
        );
        assert_eq!(command.program, "powershell.exe");
        let script = command.args.last().unwrap();
        let wait = script.find("Wait-Process -Id").unwrap();
        let install = script
            .find("npm install -g '@blade-ai/risso@0.6.0-rc.1' --registry 'https://registry.npmjs.org'")
            .unwrap();
        let uninstall = script
            .find("if ($LASTEXITCODE -eq 0) { npm uninstall -g '@blade-ai/orca' }")
            .unwrap();
        assert!(wait < install && install < uninstall);
        assert!(script.ends_with("exit $LASTEXITCODE"));
    }

    #[test]
    fn bridge_flag_alone_does_not_mark_a_standalone_install_as_npm_managed() {
        let action = update_action_from_env_and_exe(
            |name| (name == "RISSO_NPM_BRIDGE").then(|| "1".into()),
            None,
        );
        assert_eq!(
            action,
            UpdateAction::StandaloneInstaller { install_dir: None }
        );
    }

    #[test]
    fn legacy_npm_flag_still_marks_npm_installs() {
        let action = update_action_from_env_and_exe(
            |name| (name == "ORCA_MANAGED_BY_NPM").then(|| "1".into()),
            None,
        );
        assert_eq!(action, UpdateAction::NpmGlobalLatest);
    }

    #[test]
    fn standalone_installer_comes_from_rissoagent_dev() {
        let command = UpdateAction::StandaloneInstaller { install_dir: None }
            .command_for_os(OperatingSystem::Linux);
        assert!(
            command
                .display
                .contains("https://rissoagent.dev/install.sh")
        );
        assert!(command.display.contains("RISSO_NON_INTERACTIVE=1"));
        assert!(command.args[1].contains("https://rissoagent.dev/install.sh"));
        assert!(command.args[1].contains("RISSO_NON_INTERACTIVE=1"));
    }

    #[test]
    fn update_action_uses_npm_when_launched_from_npm_wrapper() {
        let action = update_action_from_env_and_exe(
            |name| match name {
                "ORCA_MANAGED_BY_NPM" => Some("1".into()),
                _ => None,
            },
            Some(std::path::Path::new("/custom/bin/orca")),
        );

        assert_eq!(
            action.command().display,
            "npm install -g @blade-ai/risso@latest --registry https://registry.npmjs.org"
        );
    }

    #[test]
    fn update_action_recognizes_the_risso_npm_marker() {
        let action = update_action_from_env_and_exe(
            |name| (name == "RISSO_MANAGED_BY_NPM").then(std::ffi::OsString::new),
            None,
        );

        assert_eq!(action, UpdateAction::NpmGlobalLatest);
    }

    #[test]
    fn update_action_reruns_standalone_installer_for_current_executable_dir() {
        let action = update_action_from_env_and_exe(
            |_| None,
            Some(std::path::Path::new("/custom/bin/orca")),
        );

        assert_eq!(
            action.command_for_os(OperatingSystem::Linux).display,
            "curl -fsSL https://rissoagent.dev/install.sh -o <tmp> && RISSO_NON_INTERACTIVE=1 INSTALL_DIR=/custom/bin sh <tmp>"
        );
    }

    #[test]
    fn standalone_update_command_downloads_before_running_installer() {
        let action = update_action_from_env_and_exe(
            |_| None,
            Some(std::path::Path::new("/custom/bin/orca")),
        );
        let command = action.command_for_os(OperatingSystem::Linux);

        assert_eq!(command.program, "sh");
        assert!(command.args.iter().any(|arg| arg.contains("mktemp")));
        assert!(command.args.iter().any(|arg| {
            arg.contains("curl -fsSL https://rissoagent.dev/install.sh -o \"$tmp\"")
        }));
        assert!(command.args.iter().any(|arg| {
            arg.contains("&& RISSO_NON_INTERACTIVE=1 INSTALL_DIR=\"$1\" sh \"$tmp\"")
        }));
        assert!(
            !command
                .args
                .iter()
                .any(|arg| arg.contains("| RISSO_NON_INTERACTIVE"))
        );
    }

    #[test]
    fn windows_standalone_update_uses_downloaded_powershell_installer() {
        let command = standalone_update_command_for_os(
            Some(std::path::PathBuf::from(r"C:\Program Files\O'rka\bin")),
            orca_platform::host::OperatingSystem::Windows,
        );

        assert_eq!(command.program, "powershell.exe");
        let script = command.args.last().unwrap();
        assert!(script.contains("[guid]::NewGuid()"));
        assert!(script.contains("'.ps1'"));
        assert!(command.display.starts_with(
            "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \""
        ));
        assert!(command.display.ends_with(&format!("{script}\"")));
        assert!(command.args.iter().any(|arg| {
            arg.contains("Invoke-WebRequest")
                && arg.contains("https://rissoagent.dev/install.ps1")
                && arg.contains("-OutFile $tmp")
        }));
        assert!(command.args.iter().any(|arg| {
            arg.contains("& $tmp -InstallDir 'C:\\Program Files\\O''rka\\bin'")
                && arg.contains("-WaitForPid")
                && arg.contains("-NonInteractive")
        }));
        assert!(
            command
                .args
                .iter()
                .any(|arg| arg.contains("Remove-Item -LiteralPath $tmp"))
        );
        assert!(!command.args.iter().any(|arg| arg.contains("install.sh")));
        assert!(
            !command
                .args
                .iter()
                .any(|arg| arg.contains("Invoke-Expression"))
        );
    }

    #[test]
    fn windows_updater_uses_a_new_process_group() {
        assert_eq!(
            WINDOWS_UPDATER_PROCESS_GROUP.creation_flags(),
            0x0000_0200,
            "Windows installer must ignore Ctrl+C sent to the shell's process group",
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_updater_survives_launcher_exit() {
        const MARKER_ENV: &str = "RISSO_TEST_UPDATER_FINISHED";
        if let Some(marker) = std::env::var_os(MARKER_ENV) {
            let script = format!(
                "Wait-Process -Id {} -ErrorAction SilentlyContinue; Set-Content -LiteralPath {} -Value finished",
                std::process::id(),
                powershell_single_quoted(Path::new(&marker)),
            );
            assert_eq!(
                run_update_command(UpdateCommand {
                    program: "powershell.exe",
                    args: windows_powershell_args(script),
                    display: String::new(),
                }),
                UpdateRunOutcome::Started,
            );
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("finished");
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "update_check::tests::windows_updater_survives_launcher_exit",
            ])
            .env(MARKER_ENV, &marker)
            .env_remove("ORCA_HOME")
            .env_remove("RISSO_HOME")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !fs::read_to_string(&marker).is_ok_and(|text| text.trim() == "finished") {
            assert!(
                std::time::Instant::now() < deadline,
                "the updater did not finish after the launcher exited",
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[cfg(windows)]
    mod console_ctrl_c {
        use std::process::Stdio;
        use std::time::{Duration, Instant};

        use orca_core::capability::EnforcementState;
        use orca_platform::process::WindowsProcessGroup;
        use windows_sys::Win32::System::Console::{
            AllocConsole, CTRL_C_EVENT, FreeConsole, GenerateConsoleCtrlEvent,
            GetConsoleProcessList, SetConsoleCtrlHandler,
        };

        use super::*;

        const ROLE_ENV: &str = "RISSO_TEST_UPDATER_CTRL_C_DIR";
        const WAIT: Duration = Duration::from_secs(30);

        #[test]
        fn windows_updater_ignores_console_ctrl_c() {
            if let Some(root) = std::env::var_os(ROLE_ENV) {
                check_console_ctrl_c(Path::new(&root));
                return;
            }

            let temp = tempfile::tempdir().unwrap();
            let log_path = temp.path().join("console-role.log");
            let log = fs::File::create(&log_path).unwrap();
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    concat!(module_path!(), "::windows_updater_ignores_console_ctrl_c")
                        .trim_start_matches("orca_runtime::"),
                    "--nocapture",
                ])
                .env(ROLE_ENV, temp.path())
                .env_remove("ORCA_HOME")
                .env_remove("RISSO_HOME")
                .stdin(Stdio::null())
                .stdout(Stdio::from(log.try_clone().unwrap()))
                .stderr(Stdio::from(log));
            let mut role = ExecutionBroker::new(EnforcementState::Advisory)
                .launch_user_trusted(
                    command,
                    "updater-console-role",
                    temp.path(),
                    CapabilitySet::read_only(),
                )
                .expect("start the Ctrl+C console role in a cleanup job");
            let status = wait_for(Duration::from_secs(110), || role.child.try_wait().unwrap());
            assert!(
                status.is_some_and(|status| status.success()),
                "Ctrl+C console role failed ({status:?}):\n{}",
                fs::read_to_string(log_path).unwrap_or_default(),
            );
            assert!(
                temp.path().join("updater-finished").is_file(),
                "Ctrl+C console role did not exercise the updater"
            );
        }

        fn check_console_ctrl_c(root: &Path) {
            // Only the role handles the event. A NULL handler would set the
            // ignore flag that both PowerShell children would inherit.
            unsafe extern "system" fn ignore_ctrl_c(event: u32) -> i32 {
                i32::from(event == CTRL_C_EVENT)
            }

            // SAFETY: These calls change the console of this isolated role only.
            assert_ne!(
                unsafe { FreeConsole() },
                0,
                "Ctrl+C harness could not detach: {}",
                std::io::Error::last_os_error()
            );
            assert_ne!(
                unsafe { AllocConsole() },
                0,
                "Ctrl+C harness could not allocate a private console: {}",
                std::io::Error::last_os_error()
            );
            // Clear an inherited Ctrl+C-ignore attribute before launching the
            // PowerShell control and updater.
            // SAFETY: The null-handler form clears this process's inherited
            // Ctrl+C-ignore attribute.
            assert_ne!(
                unsafe { SetConsoleCtrlHandler(None, 0) },
                0,
                "Ctrl+C harness could not enable console Ctrl+C handling: {}",
                std::io::Error::last_os_error()
            );
            // SAFETY: The callback is static and does no work on the console thread.
            assert_ne!(
                unsafe { SetConsoleCtrlHandler(Some(ignore_ctrl_c), 1) },
                0,
                "Ctrl+C harness could not install its handler: {}",
                std::io::Error::last_os_error()
            );

            let powershell = |name| {
                let ready = powershell_single_quoted(&root.join(format!("{name}-ready")));
                let finished = powershell_single_quoted(&root.join(format!("{name}-finished")));
                let release = powershell_single_quoted(&root.join("release"));
                windows_powershell_args(format!(
                    r#"
$ErrorActionPreference = 'Stop'
$wait = [Diagnostics.Stopwatch]::StartNew()
[IO.File]::WriteAllText({ready}, [string]$PID)
while (-not [IO.File]::Exists({release})) {{
    if ($wait.Elapsed.TotalSeconds -ge 90) {{ exit 42 }}
    Start-Sleep -Milliseconds 50
}}
Start-Sleep -Seconds 3
[IO.File]::WriteAllText({finished}, 'finished')
"#
                ))
            };
            assert_eq!(
                run_update_command(UpdateCommand {
                    program: "powershell.exe",
                    args: powershell("updater"),
                    display: String::new(),
                }),
                UpdateRunOutcome::Started,
                "Ctrl+C fixture must launch through the real updater path"
            );
            let mut command = Command::new("powershell.exe");
            command.args(powershell("control"));
            let mut control =
                launch_windows_update(command, root.to_path_buf(), WindowsProcessGroup::Inherit)
                    .expect("launch the control PowerShell in the inherited console group");
            let updater = wait_for(WAIT, || {
                assert!(
                    control.try_wait().unwrap().is_none(),
                    "Ctrl+C harness control exited before the event"
                );
                fs::read_to_string(root.join("control-ready"))
                    .ok()?
                    .parse::<u32>()
                    .ok()?;
                fs::read_to_string(root.join("updater-ready"))
                    .ok()?
                    .parse::<u32>()
                    .ok()
            })
            .expect("Ctrl+C harness: both PowerShell scripts must start before the event");

            let mut attached = [0; 16];
            // SAFETY: The buffer is writable for the given number of process IDs.
            let count =
                unsafe { GetConsoleProcessList(attached.as_mut_ptr(), attached.len() as u32) }
                    as usize;
            assert!(
                count <= attached.len()
                    && attached[..count].contains(&control.id())
                    && attached[..count].contains(&updater),
                "Ctrl+C harness requires both PowerShell processes on its private console (count {count}, PIDs {attached:?})"
            );
            // SAFETY: Group 0 broadcasts to processes attached to the private console.
            assert_ne!(
                unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) },
                0,
                "Ctrl+C harness could not broadcast the event: {}",
                std::io::Error::last_os_error()
            );
            let status = wait_for(WAIT, || control.try_wait().unwrap()).expect(
                "Ctrl+C harness did not deliver Ctrl+C to the control PowerShell: it stayed alive",
            );
            assert!(
                status.code() != Some(42) && !root.join("control-finished").exists(),
                "Ctrl+C harness did not interrupt the control PowerShell (status {status})"
            );

            fs::write(root.join("release"), b"finish").unwrap();
            wait_for(WAIT, || {
                fs::read_to_string(root.join("updater-finished"))
                    .is_ok_and(|marker| marker == "finished")
                    .then_some(())
            })
            .expect(
                "the Windows updater did not finish after Ctrl+C stopped the control PowerShell",
            );
        }

        fn wait_for<T>(timeout: Duration, mut check: impl FnMut() -> Option<T>) -> Option<T> {
            let deadline = Instant::now() + timeout;
            loop {
                if let Some(value) = check() {
                    return Some(value);
                }
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_standalone_update_executes_and_cleans_up_downloaded_script() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let temp = tempfile::tempdir().unwrap();
        let output_path = temp.path().join("received.json");
        let install_dir = temp.path().join("O'Risso bin");
        let (params, _) = include_str!("../../../install.ps1")
            .split_once("$ErrorActionPreference")
            .expect("installer parameter block");
        let stub = format!(
            r#"{params}
@{{ File = $PSCommandPath; InstallDir = $InstallDir; WaitForPid = $WaitForPid; NonInteractive = [bool]$NonInteractive }} |
    ConvertTo-Json -Compress | Set-Content -LiteralPath $env:RISSO_TEST_INSTALL_RECEIPT -Encoding ASCII
"#
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let site_url = format!("http://{}", listener.local_addr().unwrap());
        let command = windows_standalone_update_command_from_site(Some(&install_dir), &site_url);
        let mut child = Command::new(command.program)
            .args(command.args)
            .env("TEMP", temp.path())
            .env("TMP", temp.path())
            .env("RISSO_TEST_INSTALL_RECEIPT", &output_path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start Windows PowerShell");
        let deadline = Instant::now() + Duration::from_secs(20);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    break Some(stream);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept installer request: {error}"),
            }
        };
        if let Some(mut stream) = stream {
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut headers = BufReader::new(&stream);
            let mut line = String::new();
            headers.read_line(&mut line).unwrap();
            assert!(line.starts_with("GET /install.ps1 "), "{line}");
            loop {
                line.clear();
                if headers.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stub}",
                stub.len()
            )
            .unwrap();
        }
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("Windows PowerShell did not finish running the installer command");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let received: serde_json::Value =
            serde_json::from_slice(&std::fs::read(output_path).expect("downloaded installer ran"))
                .unwrap();
        assert_eq!(received["InstallDir"], install_dir.to_str().unwrap());
        assert_eq!(received["WaitForPid"], std::process::id());
        assert_eq!(received["NonInteractive"], true);
        let script = Path::new(received["File"].as_str().unwrap());
        assert_eq!(script.extension().unwrap(), "ps1");
        assert!(!script.exists(), "downloaded script was cleaned up");
    }

    #[test]
    fn windows_npm_update_waits_for_running_orca_before_replacing_package() {
        let command = UpdateAction::NpmGlobalLatest
            .command_for_os(orca_platform::host::OperatingSystem::Windows);

        assert_eq!(command.program, "powershell.exe");
        assert!(
            command
                .args
                .iter()
                .any(|arg| arg.contains("Wait-Process -Id"))
        );
        assert!(command.args.iter().any(|arg| {
            arg.contains(
                "npm install -g '@blade-ai/risso@latest' --registry 'https://registry.npmjs.org'",
            )
        }));
    }

    #[test]
    fn development_executables_are_not_update_eligible() {
        assert!(exe_in_cargo_target(std::path::Path::new(
            "/repo/target/debug/orca"
        )));
        assert!(exe_in_cargo_target(std::path::Path::new(
            "/repo/target/aarch64-apple-darwin/release/orca"
        )));
        assert!(!exe_in_cargo_target(std::path::Path::new(
            "/Users/dev/.orca/bin/orca"
        )));
    }

    #[test]
    fn normalize_version_strips_v_prefix() {
        assert_eq!(normalize_version("v1.2.3"), "1.2.3");
        assert_eq!(normalize_version(" 0.1.0 "), "0.1.0");
    }

    #[test]
    fn release_equal_to_current_version_is_not_an_update() {
        let release = GitHubRelease {
            tag_name: "v0.1.6".to_string(),
            html_url: "https://example.test/releases/tag/v0.1.6".to_string(),
        };

        assert_eq!(update_info_from_release("0.1.6", release), None);
    }

    #[test]
    fn release_older_than_current_version_is_not_an_update() {
        let release = GitHubRelease {
            tag_name: "v0.1.6".to_string(),
            html_url: "https://example.test/releases/tag/v0.1.6".to_string(),
        };

        assert_eq!(update_info_from_release("0.1.7", release), None);
    }

    #[test]
    fn release_newer_than_current_version_is_an_update() {
        let release = GitHubRelease {
            tag_name: "v0.1.7".to_string(),
            html_url: "https://example.test/releases/tag/v0.1.7".to_string(),
        };

        assert_eq!(
            update_info_from_release("0.1.6", release),
            Some(UpdateInfo {
                current: "0.1.6".to_string(),
                latest: "0.1.7".to_string(),
                url: "https://example.test/releases/tag/v0.1.7".to_string(),
            })
        );
    }

    #[test]
    fn prerelease_suffix_does_not_force_a_false_update_for_same_core_version() {
        let release = GitHubRelease {
            tag_name: "v0.1.7".to_string(),
            html_url: "https://example.test/releases/tag/v0.1.7".to_string(),
        };

        assert_eq!(update_info_from_release("0.1.7-dev", release), None);
    }

    #[test]
    fn skipped_version_suppresses_prompt_until_newer_release_exists() {
        let info = UpdateInfo {
            current: "0.1.7".to_string(),
            latest: "0.1.8".to_string(),
            url: "https://example.test/releases/tag/v0.1.8".to_string(),
        };

        assert!(!should_prompt_for_update(&info, Some("0.1.8")));
        assert!(!should_prompt_for_update(&info, Some("0.1.9")));
        assert!(should_prompt_for_update(&info, Some("0.1.7")));
        assert!(should_prompt_for_update(&info, None));
    }
}
