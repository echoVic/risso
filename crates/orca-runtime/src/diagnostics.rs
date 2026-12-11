//! Read-only diagnostics shared by the CLI and first-run surfaces.
//!
//! The doctor command reports local facts. It does not start MCP, provision
//! sandbox capabilities, or mutate configuration/trust state, and it contacts
//! the provider only when asked to (`--online`), with one free `GET /models`
//! that checks the API key.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use orca_core::brand::launched_command_name;
#[cfg(not(windows))]
use orca_core::capability::{EnforcementState, SandboxEnforcementDecision};
use orca_core::config::file::{self, ConfigOverrides, FileConfig};
use orca_core::config::folder_trust::{self, TrustLevel};
use orca_core::config::toml_text::crlf_to_lf;
use orca_core::home::{default_home_in, home_override_with};
use orca_platform::host::HostPlatform;
use orca_provider::key_check::{self, KeyCheck};
use serde::Serialize;

use crate::command::migrate::{
    clash_lines, conflict_message, default_paths, display_error, display_path, incomplete_guidance,
    legacy_link_in_place, migration_date, plural_suffix,
};
use crate::home_migration::{self, MARKER_FILE, MigrationStatus, PendingShape};

pub const DOCTOR_SCHEMA_VERSION: u32 = 1;
pub const CANONICAL_PACKAGE: &str = "@blade-ai/risso";
pub const CANONICAL_WEBSITE: &str = "https://rissoagent.dev";

/// The check `--online` adds.
const CREDENTIALS_ONLINE: &str = "credentials-online";
/// How long `--online` waits for the provider.
const ONLINE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticCheck {
    pub id: String,
    pub status: DiagnosticStatus,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticCwd {
    pub requested: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canonical: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub schema_version: u32,
    pub package: &'static str,
    pub website: &'static str,
    pub version: String,
    pub platform: String,
    pub cwd: DiagnosticCwd,
    pub checks: Vec<DiagnosticCheck>,
}

impl DiagnosticReport {
    pub fn exit_code(&self) -> i32 {
        if self
            .checks
            .iter()
            .any(|check| check.status == DiagnosticStatus::Fail)
        {
            1
        } else {
            0
        }
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn to_text(&self) -> String {
        let mut output = String::new();
        let _ = writeln!(output, "Risso doctor {}", self.version);
        let _ = writeln!(output, "Package: {}", self.package);
        let _ = writeln!(output, "Website: {}", self.website);
        let _ = writeln!(output, "Platform: {}", self.platform);
        let _ = writeln!(output, "CWD: {}", self.cwd.requested);
        if let Some(canonical) = &self.cwd.canonical {
            let _ = writeln!(output, "Canonical CWD: {canonical}");
        }
        for check in &self.checks {
            let marker = match check.status {
                DiagnosticStatus::Pass => "PASS",
                DiagnosticStatus::Warn => "WARN",
                DiagnosticStatus::Fail => "FAIL",
            };
            let _ = writeln!(output, "[{marker}] {}: {}", check.id, check.detail);
            if let Some(remediation) = &check.remediation {
                let _ = writeln!(output, "      remedy: {remediation}");
            }
        }
        output
    }
}

#[derive(Clone, Debug, Default)]
pub struct DoctorOptions {
    pub cwd: Option<PathBuf>,
    /// Also ask the provider whether it accepts the API key.
    pub online: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DoctorOutputFormat {
    Json,
    Text,
}

#[derive(Clone, Debug)]
pub struct DoctorRequest {
    pub cwd: Option<PathBuf>,
    pub format: DoctorOutputFormat,
    pub app_version: String,
    /// Also ask the provider whether it accepts the API key.
    pub online: bool,
}

/// Render one read-only diagnostic report to stdout. Diagnostics are
/// intentionally never emitted to stderr because callers can parse one
/// complete text or JSON report without mixing it with progress output.
pub fn run(request: DoctorRequest) -> i32 {
    let report = collect_doctor_with_version(
        DoctorOptions {
            cwd: request.cwd,
            online: request.online,
        },
        request.app_version,
    );
    let output = match request.format {
        DoctorOutputFormat::Json => match report.to_json() {
            Ok(json) => format!("{json}\n"),
            Err(error) => {
                // Serialization only contains owned scalar fields; still make
                // an unexpected failure explicit without falling into TUI.
                format!(
                    "{{\"schemaVersion\":1,\"error\":{}}}\n",
                    json_string(&error.to_string())
                )
            }
        },
        DoctorOutputFormat::Text => report.to_text(),
    };
    let mut stdout = std::io::stdout().lock();
    if stdout.write_all(output.as_bytes()).is_err() || stdout.flush().is_err() {
        return 1;
    }
    report.exit_code()
}

pub fn collect_doctor(options: DoctorOptions) -> DiagnosticReport {
    collect_doctor_with_version(options, env!("CARGO_PKG_VERSION"))
}

pub fn collect_doctor_with_version(
    options: DoctorOptions,
    version: impl Into<String>,
) -> DiagnosticReport {
    let requested = options
        .cwd
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let canonical = requested.canonicalize().ok();
    let cwd = DiagnosticCwd {
        requested: requested.to_string_lossy().into_owned(),
        canonical: canonical
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
    };
    let effective_cwd = canonical.as_deref().unwrap_or(&requested);

    let mut checks = Vec::new();
    let config_check = check_config(effective_cwd);
    let config_is_usable = config_check.status != DiagnosticStatus::Fail;
    checks.push(config_check);
    checks.push(check_credentials(config_is_usable));
    if options.online {
        checks.push(check_credentials_online(effective_cwd, config_is_usable));
    }
    checks.push(check_model(effective_cwd, config_is_usable));
    checks.push(check_pricing(effective_cwd, config_is_usable));
    checks.push(check_folder_trust(effective_cwd));
    #[cfg(not(test))]
    checks.push(check_home_migration());
    checks.push(check_sandbox(effective_cwd));

    DiagnosticReport {
        schema_version: DOCTOR_SCHEMA_VERSION,
        package: CANONICAL_PACKAGE,
        website: CANONICAL_WEBSITE,
        version: version.into(),
        platform: HostPlatform::current().to_string(),
        cwd,
        checks,
    }
}

fn check_config(cwd: &Path) -> DiagnosticCheck {
    let path = file::user_config_path();
    let Some(path) = path else {
        return fail_check(
            "config",
            "cannot resolve the Risso configuration directory",
            Some("set RISSO_HOME to a writable configuration directory"),
        );
    };
    let source = path.to_string_lossy();
    if path.exists() {
        match fs::read_to_string(&path).and_then(|content| {
            toml::from_str::<FileConfig>(&crlf_to_lf(&content))
                .map(|_| ())
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
        }) {
            Ok(()) => pass_check("config", format!("{source} (valid)")),
            Err(_) => fail_check(
                "config",
                format!("{source} has invalid TOML"),
                Some(&format!(
                    "fix the TOML syntax, then rerun `{} doctor`",
                    launched_command_name()
                )),
            ),
        }
    } else {
        let detail = if file::project_config_path(cwd).exists() {
            format!(
                "{source} not found; project config exists but is loaded only for trusted folders"
            )
        } else {
            format!("{source} not found (built-in defaults are active)")
        };
        warn_check("config", detail, None)
    }
}

fn check_credentials(config_is_usable: bool) -> DiagnosticCheck {
    check_credentials_with(config_is_usable, |name| std::env::var_os(name))
}

fn check_credentials_with(
    config_is_usable: bool,
    get_env: impl Fn(&str) -> Option<OsString>,
) -> DiagnosticCheck {
    for name in ["RISSO_API_KEY", "ORCA_API_KEY", "DEEPSEEK_API_KEY"] {
        if let Some(value) = get_env(name).and_then(|value| value.into_string().ok()) {
            if value.trim().is_empty() {
                return fail_check(
                    "credentials",
                    format!("{name} is set but empty and takes precedence over other credentials"),
                    Some("set a usable key or unset the empty variable"),
                );
            }
            return pass_check("credentials", format!("configured via {name}"));
        }
    }
    if let Some(path) = file::auth_path()
        && path.exists()
    {
        let has_key = fs::read_to_string(&path)
            .ok()
            .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
            .and_then(|value| {
                value
                    .get("DEEPSEEK_API_KEY")
                    .and_then(serde_json::Value::as_str)
                    .map(|value| !value.trim().is_empty())
            })
            .unwrap_or(false);
        match has_key {
            true => {
                return pass_check("credentials", format!("configured via {}", path.display()));
            }
            false => {
                return fail_check(
                    "credentials",
                    format!(
                        "{} exists but has no usable DEEPSEEK_API_KEY",
                        path.display()
                    ),
                    Some("set RISSO_API_KEY or add DEEPSEEK_API_KEY to auth.json"),
                );
            }
        }
    }
    if config_is_usable
        && let Some(path) = file::user_config_path()
        && let Ok(content) = fs::read_to_string(&path)
        && let Ok(config) = toml::from_str::<FileConfig>(&crlf_to_lf(&content))
        && config.api_key.is_some_and(|value| !value.trim().is_empty())
    {
        return pass_check("credentials", format!("configured via {}", path.display()));
    }
    fail_check(
        "credentials",
        "no API key configured",
        Some("set RISSO_API_KEY or DEEPSEEK_API_KEY"),
    )
}

/// Whether the provider accepts the API key, from one `GET /models`: the
/// list uses no model and is not billed. Only `--online` runs it.
fn check_credentials_online(cwd: &Path, config_is_usable: bool) -> DiagnosticCheck {
    if !config_is_usable {
        return warn_check(
            CREDENTIALS_ONLINE,
            "not evaluated because the configuration is invalid",
            Some(&format!(
                "fix the config check first, then rerun `{} doctor --online`",
                launched_command_name()
            )),
        );
    }
    match file::load_effective_config(cwd, ConfigOverrides::default()) {
        Ok(config) => credentials_online_check_for(&config),
        Err(error) => warn_check(
            CREDENTIALS_ONLINE,
            format!("not evaluated: cannot resolve effective configuration: {error}"),
            Some(&format!(
                "fix configuration errors, then rerun `{} doctor --online`",
                launched_command_name()
            )),
        ),
    }
}

/// The online key check with the key and endpoint `config` gives the
/// provider.
fn credentials_online_check_for(config: &FileConfig) -> DiagnosticCheck {
    let Some(api_key) = config
        .api_key
        .as_deref()
        .filter(|key| !key.trim().is_empty())
    else {
        return warn_check(
            CREDENTIALS_ONLINE,
            "skipped: no API key configured",
            Some(&format!(
                "set RISSO_API_KEY or DEEPSEEK_API_KEY, then rerun `{} doctor --online`",
                launched_command_name()
            )),
        );
    };
    let base_url = config.base_url.as_deref();
    key_check_result(
        &key_check::models_url(base_url),
        key_check::check_api_key(base_url, api_key, ONLINE_CHECK_TIMEOUT),
        launched_command_name(),
    )
}

fn key_check_result(url: &str, outcome: KeyCheck, command: &str) -> DiagnosticCheck {
    match outcome {
        KeyCheck::Valid => pass_check(CREDENTIALS_ONLINE, format!("{url} accepted the API key")),
        // A 403 can come from the account, a firewall, a region block or a
        // gateway in between, so it does not send a good key away.
        KeyCheck::Rejected(403) => fail_check(
            CREDENTIALS_ONLINE,
            format!(
                "{url} refused the request (HTTP 403): the account may lack access, or a firewall, region block or gateway refused it"
            ),
            Some(&format!(
                "check the key's account and any proxy or gateway in between, then rerun `{command} doctor --online`"
            )),
        ),
        KeyCheck::Rejected(status) => fail_check(
            CREDENTIALS_ONLINE,
            format!("{url} rejected the API key (HTTP {status})"),
            Some(&format!(
                "replace the key (RISSO_API_KEY, ORCA_API_KEY, DEEPSEEK_API_KEY, api_key in config.toml, or auth.json), then rerun `{command} doctor --online`"
            )),
        ),
        KeyCheck::Unexpected(status) => warn_check(
            CREDENTIALS_ONLINE,
            format!("{url} answered HTTP {status}, which does not tell whether the key works"),
            Some(&format!(
                "the endpoint may not serve /models; if it does, rerun `{command} doctor --online` later"
            )),
        ),
        KeyCheck::Unreachable(reason) => warn_check(
            CREDENTIALS_ONLINE,
            format!("cannot reach {url}: {reason}"),
            Some(&format!(
                "check the network, any proxy and base_url, then rerun `{command} doctor --online`"
            )),
        ),
    }
}

fn check_model(cwd: &Path, config_is_usable: bool) -> DiagnosticCheck {
    if !config_is_usable {
        return warn_check(
            "model",
            "not evaluated because the configuration is invalid",
            Some(&format!(
                "fix the config check first, then rerun `{} doctor`",
                launched_command_name()
            )),
        );
    }
    match file::load_effective_config(cwd, ConfigOverrides::default()) {
        Ok(config) => {
            let model = config.model.as_deref().unwrap_or("auto");
            let configured_base_url = config
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty());
            let base_url = configured_base_url.unwrap_or("https://api.deepseek.com");
            let detail = if configured_base_url.is_some() {
                format!(
                    "{model}; endpoint {base_url} (custom; third-party endpoints usually do not support /beta strict tools)"
                )
            } else {
                format!("{model}; endpoint {base_url}")
            };
            pass_check("model", detail)
        }
        Err(error) => fail_check(
            "model",
            format!("cannot resolve effective configuration: {error}"),
            Some(&format!(
                "fix configuration errors, then rerun `{} doctor`",
                launched_command_name()
            )),
        ),
    }
}

/// Which prices cost estimates use and whether they refresh. Read-only: it
/// never fetches or writes the cache.
fn check_pricing(cwd: &Path, config_is_usable: bool) -> DiagnosticCheck {
    use crate::pricing::book::{self, PriceSource};

    let now = chrono::Utc::now();
    let cache = book::cache_path().and_then(|path| book::read_cache(&path, now));
    let source = match book::merge(cache.as_ref()).source {
        PriceSource::Builtin { as_of } => format!("built-in prices as of {as_of}"),
        PriceSource::Fetched { source, fetched_at } => format!(
            "{source} prices fetched {}",
            fetched_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        ),
    };
    let refresh = if !config_is_usable {
        "refresh not evaluated"
    } else if file::load_effective_config(cwd, ConfigOverrides::default())
        .map(|config| config.pricing.refresh)
        .unwrap_or(true)
    {
        "daily refresh on"
    } else {
        "refresh off"
    };
    let tier = if crate::pricing::rates::is_peak(now) {
        "peak"
    } else {
        "off-peak"
    };
    pass_check(
        "pricing",
        format!("{source}; {refresh}; DeepSeek {tier} hours now"),
    )
}

fn check_folder_trust(cwd: &Path) -> DiagnosticCheck {
    match folder_trust::trust_level(cwd) {
        Some(TrustLevel::Trusted) => {
            pass_check("folder-trust", format!("{} is trusted", cwd.display()))
        }
        Some(TrustLevel::Untrusted) => fail_check(
            "folder-trust",
            format!(
                "{} is explicitly untrusted; restricted runs remain fail-closed",
                cwd.display()
            ),
            Some(&format!(
                "run `{} trust add --cwd <PATH>` only after reviewing the folder",
                launched_command_name()
            )),
        ),
        None => warn_check(
            "folder-trust",
            format!(
                "{} has no trust decision; treated as untrusted",
                cwd.display()
            ),
            Some(&format!(
                "run `{} trust add --cwd <PATH>` only after reviewing the folder",
                launched_command_name()
            )),
        ),
    }
}

const HOME_MIGRATION: &str = "home-migration";

#[cfg(not(test))]
fn check_home_migration() -> DiagnosticCheck {
    let env = |name: &str| std::env::var_os(name);
    if let Some(account_home) = dirs::home_dir() {
        check_home_migration_in(&account_home, &env, launched_command_name())
    } else if let Some((name, home)) = home_override_with(env) {
        pass_check(
            HOME_MIGRATION,
            format!("home {} (set by {name})", home.display()),
        )
    } else {
        warn_check(HOME_MIGRATION, "cannot resolve the account home", None)
    }
}

pub fn check_home_migration_in(
    account_home: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
    command: &str,
) -> DiagnosticCheck {
    if let Some((name, home)) = home_override_with(env) {
        let home = display_path(account_home, &home);
        return pass_check(HOME_MIGRATION, format!("home {home} (set by {name})"));
    }
    let home = default_home_in(account_home);
    let paths = default_paths(account_home);
    let mut check = match home_migration::migration_status_in(account_home, env) {
        MigrationStatus::Pending(_, shape) | MigrationStatus::Dismissed(_, shape) => {
            let action = match shape {
                PendingShape::Absent | PendingShape::Empty => "Orca data is still in ~/.orca",
                PendingShape::Stray => {
                    "Merge files from ~/.risso into the Orca home before it moves to ~/.risso"
                }
                PendingShape::RissoHome => {
                    "Merge data left by an older Orca into the Risso home at ~/.risso"
                }
            };
            warn_check(
                HOME_MIGRATION,
                format!("{action}; run `{command} migrate`"),
                None,
            )
        }
        MigrationStatus::Incomplete { paths, direction } => fail_check(
            HOME_MIGRATION,
            format!(
                "A migration stopped part-way. {}",
                incomplete_guidance(command, &paths, direction)
            ),
            None,
        ),
        MigrationStatus::Conflict(paths) => {
            warn_check(HOME_MIGRATION, conflict_message(command, &paths), None)
        }
        MigrationStatus::NotNeeded
            if home == paths.from
                && orca_core::home::is_external_legacy_home(&paths.from, &paths.to) =>
        {
            let target = paths
                .from
                .canonicalize()
                .map(|path| display_path(account_home, &path))
                .unwrap_or_else(|_| display_path(account_home, &paths.from));
            pass_check(
                HOME_MIGRATION,
                format!(
                    "~/.orca links to {target}. Risso keeps using it. Set RISSO_HOME or move the folder to switch."
                ),
            )
        }
        MigrationStatus::NotNeeded if home.join(MARKER_FILE).is_file() => {
            check_completed_migration(account_home, &paths, &home, command)
        }
        MigrationStatus::NotNeeded => pass_check(
            HOME_MIGRATION,
            format!("home {}", display_path(account_home, &home)),
        ),
    };
    if let Ok(clashes) = home_migration::completed_clashes(&home) {
        for line in clash_lines(account_home, &clashes, 20) {
            check.detail.push('\n');
            check.detail.push_str(&line);
        }
    }
    check
}

fn check_completed_migration(
    account_home: &Path,
    paths: &home_migration::MigrationPaths,
    home: &Path,
    command: &str,
) -> DiagnosticCheck {
    if !legacy_link_in_place(paths) {
        return warn_check(
            HOME_MIGRATION,
            format!(
                "~/.orca link is missing; Orca 0.5.x will not find your data. Run `{command} migrate` to recreate it"
            ),
            None,
        );
    }
    let mut check = match migration_date(home) {
        Ok(date) => pass_check(HOME_MIGRATION, format!("migrated from ~/.orca on {date}")),
        Err(_) => warn_check(
            HOME_MIGRATION,
            "cannot read the migration date from the home marker",
            None,
        ),
    };
    match home_migration::plan(paths) {
        Ok(plan) if plan.sessions_to_rewrite > 0 => warn_check(
            HOME_MIGRATION,
            format!(
                "{} session{} {} recorded through ~/.orca by an older Orca; run `{command} migrate` to update the recorded paths",
                plan.sessions_to_rewrite,
                plural_suffix(plan.sessions_to_rewrite),
                if plan.sessions_to_rewrite == 1 {
                    "was"
                } else {
                    "were"
                }
            ),
            None,
        ),
        Ok(plan) => {
            for warning in &plan.warnings {
                check.detail.push_str(&format!(
                    "\nWarning: {}",
                    display_error(account_home, warning)
                ));
            }
            if !plan.warnings.is_empty() {
                check.detail.push_str(&format!("\nFix the task files named above, then run `{command} migrate` if their paths need updating."));
            }
            check
        }
        Err(error) => {
            let (path, cause) =
                home_migration::path_error_details(&error).unwrap_or((home, &error));
            warn_check(
                HOME_MIGRATION,
                format!(
                    "cannot read the migration plan at {}: {}",
                    display_path(account_home, path),
                    display_error(account_home, cause)
                ),
                None,
            )
        }
    }
}

#[cfg(windows)]
fn check_sandbox(cwd: &Path) -> DiagnosticCheck {
    let Some(home) = folder_trust::config_dir() else {
        return fail_check(
            "sandbox",
            "cannot resolve the Windows sandbox capability directory",
            Some("set RISSO_HOME and run the Windows sandbox setup helper"),
        );
    };
    let store = orca_windows_sandbox::CapabilityStore::new(home.join("windows-capabilities"));
    match store.verify_setup_for_workspace(cwd, orca_windows_sandbox::SETUP_HELPER_VERSION) {
        Ok(_) => pass_check("sandbox", "Windows AppContainer capability setup is valid"),
        Err(error) => fail_check(
            "sandbox",
            format!("Windows sandbox setup is not ready: {error}"),
            Some("run the Windows installer with -SetupSandbox from this workspace"),
        ),
    }
}

#[cfg(not(windows))]
fn check_sandbox(cwd: &Path) -> DiagnosticCheck {
    sandbox_check(cwd, orca_tools::sandbox::enforcement_decision())
}

/// A backend that enforces is not enough: the shell of a session started in
/// `cwd`, with the configured approval mode, has to be one the launch runs.
/// The check asks the shell's own readiness, which asks the launch's
/// question of that shell's policy (issue #118).
#[cfg(not(windows))]
fn sandbox_check(cwd: &Path, decision: SandboxEnforcementDecision) -> DiagnosticCheck {
    if decision.state == EnforcementState::Enforced
        && let crate::shell_readiness::ShellReadiness::Blocked {
            detail,
            remediation,
        } = default_shell_readiness(cwd, &decision)
    {
        return fail_check(
            "sandbox",
            format!("{} is available, but {detail}", decision.backend),
            Some(&remediation),
        );
    }
    sandbox_check_from_decision(decision)
}

#[cfg(not(windows))]
fn default_shell_readiness(
    cwd: &Path,
    decision: &SandboxEnforcementDecision,
) -> crate::shell_readiness::ShellReadiness {
    let mut config = orca_core::config::RunConfig {
        cwd: Some(cwd.to_path_buf()),
        ..orca_core::config::RunConfig::default()
    };
    if let Ok(effective) = file::load_effective_config(cwd, ConfigOverrides::default())
        && let Some(mode) = effective.mode
    {
        config.approval_mode = mode;
    }
    config.tools.shell_enforcement_decision = Some(decision.clone());
    crate::shell_readiness::ShellReadiness::for_config(&config)
}

#[cfg(not(windows))]
fn sandbox_check_from_decision(decision: SandboxEnforcementDecision) -> DiagnosticCheck {
    match decision.state {
        EnforcementState::Enforced => pass_check(
            "sandbox",
            format!(
                "OS-enforced restricted backend available: {}",
                decision.backend
            ),
        ),
        EnforcementState::Advisory => warn_check(
            "sandbox",
            format!(
                "restricted backend is advisory on this host: {}",
                decision.backend
            ),
            Some("use a host with an OS-enforced sandbox for restricted runs"),
        ),
        EnforcementState::Unavailable => fail_check(
            "sandbox",
            orca_tools::sandbox::enforcement_unavailable_message(
                &decision.backend,
                &decision.probes,
            ),
            Some(&orca_tools::sandbox::enforcement_unavailable_remediation(
                &decision.probes,
            )),
        ),
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"serialization failed\"".to_string())
}

fn pass_check(id: impl Into<String>, detail: impl Into<String>) -> DiagnosticCheck {
    DiagnosticCheck {
        id: id.into(),
        status: DiagnosticStatus::Pass,
        detail: detail.into(),
        remediation: None,
    }
}

fn warn_check(
    id: impl Into<String>,
    detail: impl Into<String>,
    remediation: Option<&str>,
) -> DiagnosticCheck {
    DiagnosticCheck {
        id: id.into(),
        status: DiagnosticStatus::Warn,
        detail: detail.into(),
        remediation: remediation.map(str::to_string),
    }
}

fn fail_check(
    id: impl Into<String>,
    detail: impl Into<String>,
    remediation: Option<&str>,
) -> DiagnosticCheck {
    DiagnosticCheck {
        id: id.into(),
        status: DiagnosticStatus::Fail,
        detail: detail.into(),
        remediation: remediation.map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::migrate::tests::{account, add_session, no_processes, write_journal};
    use crate::home_migration::{DISMISSED_FILE, MARKER_FILE, MigrationPaths, migrate};

    fn no_home_env(_: &str) -> Option<OsString> {
        None
    }

    #[test]
    fn check_home_migration_defaults_to_risso_or_reports_an_override() {
        let home = account();
        let check = check_home_migration_in(home.path(), &no_home_env, "orca");
        assert_eq!(check.id, "home-migration");
        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert_eq!(check.detail, "home ~/.risso");

        let legacy = home.path().join(".orca");
        fs::create_dir(&legacy).unwrap();
        let outside = account();
        for (name, path, expected) in [
            (
                "RISSO_HOME",
                home.path().join("custom"),
                "home ~/custom (set by RISSO_HOME)".to_string(),
            ),
            (
                "ORCA_HOME",
                outside.path().join("custom"),
                format!(
                    "home {} (set by ORCA_HOME)",
                    outside.path().join("custom").display()
                ),
            ),
        ] {
            let check = check_home_migration_in(
                home.path(),
                &|candidate| (candidate == name).then(|| path.clone().into_os_string()),
                "orca",
            );
            assert_eq!(check.status, DiagnosticStatus::Pass);
            assert_eq!(check.detail, expected);
            assert!(!path.exists());
        }
    }

    #[test]
    fn blank_risso_home_does_not_activate_the_legacy_override() {
        let home = account();
        fs::create_dir(home.path().join(".orca")).unwrap();
        for blank in ["", "  "] {
            let env = |name: &str| match name {
                "RISSO_HOME" => Some(blank.into()),
                "ORCA_HOME" => Some("/x".into()),
                _ => None,
            };
            let check = check_home_migration_in(home.path(), &env, "orca");
            assert_eq!(check.status, DiagnosticStatus::Warn);
            assert!(check.detail.contains("`orca migrate`"));
        }
    }

    #[test]
    fn check_home_migration_reports_pending_dismissed_and_conflict() {
        let home = account();
        let legacy = home.path().join(".orca");
        fs::create_dir(&legacy).unwrap();
        let detail = format!("Orca data is still in ~/.orca; run `{} migrate`", "orca");
        for dismissed in [false, true] {
            if dismissed {
                fs::write(legacy.join(DISMISSED_FILE), b"").unwrap();
            }
            let check = check_home_migration_in(home.path(), &no_home_env, "orca");
            assert_eq!(check.status, DiagnosticStatus::Warn);
            assert_eq!(check.detail, detail);
        }
        let risso = home.path().join(".risso");
        fs::write(&risso, b"obstruction").unwrap();
        let check = check_home_migration_in(home.path(), &no_home_env, "orca");
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert_eq!(
            check.detail,
            conflict_message("orca", &default_paths(home.path()))
        );
    }

    #[test]
    fn check_home_migration_reports_both_incomplete_directions_as_errors() {
        for rollback in [false, true] {
            let home = account();
            write_journal(home.path(), rollback);
            let check = check_home_migration_in(home.path(), &no_home_env, "orca");
            assert_eq!(check.status, DiagnosticStatus::Fail);
            let expected = match rollback {
                false => "Run `orca migrate` to finish.",
                true => "Run `orca migrate --rollback` to finish the rollback.",
            };
            assert_eq!(
                check.detail,
                format!("A migration stopped part-way. {expected}")
            );
        }
    }

    #[test]
    fn check_home_migration_reports_marker_date_legacy_rows_and_missing_link() {
        let home = account();
        let paths = MigrationPaths {
            from: home.path().join(".orca"),
            to: home.path().join(".risso"),
        };
        fs::create_dir(&paths.from).unwrap();
        migrate(&paths, no_processes, &mut |_| {}).unwrap();
        let marker = paths.to.join(MARKER_FILE);
        let time = chrono::DateTime::parse_from_rfc3339("2026-12-06T23:30:00Z").unwrap();
        fs::write(
            &marker,
            format!(r#"{{"migratedAtMs":{}}}"#, time.timestamp_millis()),
        )
        .unwrap();
        let before = fs::read(&marker).unwrap();

        let check = check_home_migration_in(home.path(), &no_home_env, "orca");
        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert_eq!(
            check.detail,
            format!(
                "migrated from ~/.orca on {}",
                time.with_timezone(&chrono::Local).format("%Y-%m-%d")
            )
        );

        add_session(&paths.from);
        let check = check_home_migration_in(home.path(), &no_home_env, "orca");
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert_eq!(
            check.detail,
            format!(
                "1 session was recorded through ~/.orca by an older Orca; run `{} migrate` to update the recorded paths",
                "orca"
            )
        );

        #[cfg(unix)]
        fs::remove_file(&paths.from).unwrap();
        #[cfg(windows)]
        fs::remove_dir(&paths.from).unwrap();
        let check = check_home_migration_in(home.path(), &no_home_env, "orca");
        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert_eq!(
            check.detail,
            "~/.orca link is missing; Orca 0.5.x will not find your data. Run `orca migrate` to recreate it"
        );
        assert!(!paths.from.exists());
        assert_eq!(fs::read(marker).unwrap(), before);
    }

    #[test]
    fn check_home_migration_names_the_index_path_when_its_plan_cannot_be_read() {
        let home = account();
        let paths = MigrationPaths {
            from: home.path().join(".orca"),
            to: home.path().join(".risso"),
        };
        fs::create_dir(&paths.from).unwrap();
        migrate(&paths, no_processes, &mut |_| {}).unwrap();
        let index = paths
            .to
            .join(crate::thread_store::session_index::DATABASE_FILENAME);
        fs::write(&index, b"not a sqlite database").unwrap();

        let check = check_home_migration_in(home.path(), &no_home_env, "orca");

        assert_eq!(check.status, DiagnosticStatus::Warn);
        assert!(
            check
                .detail
                .contains("cannot read the migration plan at ~/.risso/sessions-index.sqlite3"),
            "{}",
            check.detail
        );
    }

    #[test]
    fn credentials_report_an_empty_environment_key_that_takes_precedence() {
        let names = ["RISSO_API_KEY", "ORCA_API_KEY", "DEEPSEEK_API_KEY"];
        for (values, expected, empty) in [
            (
                [Some("new"), Some("old"), Some("provider")],
                names[0],
                false,
            ),
            ([Some(""), Some("old"), Some("provider")], names[0], true),
            ([None, Some(""), Some("provider")], names[1], true),
            ([None, None, Some("provider")], names[2], false),
        ] {
            let check = check_credentials_with(false, |name| {
                names
                    .iter()
                    .position(|candidate| *candidate == name)
                    .and_then(|index| values[index])
                    .map(OsString::from)
            });
            if empty {
                assert_eq!(check.status, DiagnosticStatus::Fail);
                assert!(
                    check
                        .detail
                        .starts_with(&format!("{expected} is set but empty"))
                );
            } else {
                assert_eq!(check.status, DiagnosticStatus::Pass);
                assert_eq!(check.detail, format!("configured via {expected}"));
            }
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn unavailable_sandbox_check_includes_probe_evidence_and_trust_boundary() {
        let decision = SandboxEnforcementDecision::new(
            EnforcementState::Unavailable,
            "seatbelt",
            vec![orca_core::capability::SandboxProbeEvidence {
                backend: "seatbelt".to_string(),
                executable: Some("/usr/bin/sandbox-exec".into()),
                status: orca_core::capability::SandboxProbeStatus::ProbeDenied,
                exit_code: None,
                signal: Some(6),
                stderr: None,
                io_error: None,
            }],
        );

        let check = sandbox_check_from_decision(decision);
        assert_eq!(check.status, DiagnosticStatus::Fail);
        assert!(check.detail.contains("backend=seatbelt"));
        assert!(check.detail.contains("signal 6"));
        assert!(
            check
                .remediation
                .as_deref()
                .is_some_and(|message| message.contains("/trust does not change that boundary"))
        );
    }

    #[cfg(not(windows))]
    fn landlock_only_decision() -> SandboxEnforcementDecision {
        SandboxEnforcementDecision::new(
            EnforcementState::Enforced,
            "landlock+seccomp",
            vec![orca_core::capability::SandboxProbeEvidence {
                backend: "bwrap".to_string(),
                executable: Some("/usr/bin/bwrap".into()),
                status: orca_core::capability::SandboxProbeStatus::ProbeDenied,
                exit_code: Some(1),
                signal: None,
                stderr: Some(
                    "bwrap: Can't mount proc on /newroot/proc: Operation not permitted".to_string(),
                ),
                io_error: None,
            }],
        )
    }

    #[cfg(not(windows))]
    #[test]
    fn an_untrusted_folder_passes_with_a_backend_that_enforces_its_policy() {
        let home = tempfile::tempdir().unwrap();
        let _home = crate::history::redirect_test_orca_home(home.path());
        let cwd = tempfile::tempdir().unwrap();
        std::fs::create_dir(cwd.path().join(".git")).unwrap();

        let check = sandbox_check(cwd.path(), landlock_only_decision());

        assert_eq!(check.status, DiagnosticStatus::Pass, "{}", check.detail);
        assert!(
            check.detail.contains("landlock+seccomp"),
            "{}",
            check.detail
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_landlock_only_host_fails_for_a_trusted_workspace_whose_policy_needs_bubblewrap() {
        let home = tempfile::tempdir().unwrap();
        let _home = crate::history::redirect_test_orca_home(home.path());
        let cwd = tempfile::tempdir().unwrap();
        std::fs::create_dir(cwd.path().join(".git")).unwrap();
        folder_trust::set_trust_with_config_dir(cwd.path(), home.path(), TrustLevel::Trusted)
            .unwrap();

        let check = sandbox_check(cwd.path(), landlock_only_decision());

        assert_eq!(check.status, DiagnosticStatus::Fail);
        assert!(
            check
                .detail
                .starts_with("landlock+seccomp is available, but this shell policy"),
            "{}",
            check.detail
        );
        assert!(
            check.detail.contains("Can't mount proc"),
            "{}",
            check.detail
        );
        assert!(
            check
                .remediation
                .as_deref()
                .is_some_and(|remedy| remedy.contains("bubblewrap")),
            "{:?}",
            check.remediation
        );
    }

    #[test]
    fn report_serialization_redacts_credential_values() {
        let report = collect_doctor_with_version(DoctorOptions::default(), "test-version");
        let json = report.to_json().unwrap();
        assert!(!json.contains("DEEPSEEK_API_KEY=\""));
        assert_eq!(report.schema_version, DOCTOR_SCHEMA_VERSION);
        assert_eq!(report.package, CANONICAL_PACKAGE);
    }

    #[test]
    fn doctor_stays_offline_without_online() {
        let report = collect_doctor_with_version(DoctorOptions::default(), "test-version");

        assert!(
            report
                .checks
                .iter()
                .all(|check| check.id != CREDENTIALS_ONLINE),
            "{:?}",
            report.checks
        );
    }

    #[test]
    fn every_key_check_outcome_maps_to_a_credentials_online_check() {
        let url = "https://api.deepseek.com/models";
        let cases = [
            (KeyCheck::Valid, DiagnosticStatus::Pass, "accepted"),
            (KeyCheck::Rejected(401), DiagnosticStatus::Fail, "HTTP 401"),
            (
                KeyCheck::Unexpected(502),
                DiagnosticStatus::Warn,
                "HTTP 502",
            ),
            (
                KeyCheck::Unreachable("connection refused".to_string()),
                DiagnosticStatus::Warn,
                "connection refused",
            ),
        ];
        for (outcome, status, phrase) in cases {
            let check = key_check_result(url, outcome, "orca");

            assert_eq!(check.id, CREDENTIALS_ONLINE);
            assert_eq!(check.status, status, "{}", check.detail);
            assert!(check.detail.contains(url), "{}", check.detail);
            assert!(check.detail.contains(phrase), "{}", check.detail);
            assert_eq!(
                check.remediation.is_some(),
                status != DiagnosticStatus::Pass,
                "{check:?}"
            );
        }

        // A 401 means the key; a 403 may be the account, a firewall, a
        // region block or a gateway, so it must not send a good key away.
        let unauthorized = key_check_result(url, KeyCheck::Rejected(401), "orca");
        assert!(
            unauthorized
                .remediation
                .as_deref()
                .is_some_and(|remedy| remedy.contains("replace the key")),
            "{unauthorized:?}"
        );
        let forbidden = key_check_result(url, KeyCheck::Rejected(403), "orca");
        assert_eq!(forbidden.status, DiagnosticStatus::Fail);
        assert_eq!(
            forbidden.detail,
            format!(
                "{url} refused the request (HTTP 403): the account may lack access, or a firewall, region block or gateway refused it"
            )
        );
        assert_eq!(
            forbidden.remediation.as_deref(),
            Some(
                "check the key's account and any proxy or gateway in between, then rerun `orca doctor --online`"
            )
        );
    }

    #[test]
    fn the_online_check_is_skipped_without_a_key() {
        for api_key in [None, Some("  ".to_string())] {
            let config = FileConfig {
                api_key,
                ..FileConfig::default()
            };

            let check = credentials_online_check_for(&config);

            assert_eq!(check.status, DiagnosticStatus::Warn, "{}", check.detail);
            assert!(check.detail.contains("no API key"), "{}", check.detail);
        }
    }

    #[test]
    fn the_online_check_asks_the_configured_endpoint_for_its_models() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = [0_u8; 2048];
            let read = stream.read(&mut request).unwrap_or(0);
            let body = r#"{"object":"list","data":[]}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            String::from_utf8_lossy(&request[..read]).into_owned()
        });
        let config = FileConfig {
            api_key: Some("sk-test".to_string()),
            base_url: Some(base_url.clone()),
            ..FileConfig::default()
        };

        let check = credentials_online_check_for(&config);

        assert_eq!(check.status, DiagnosticStatus::Pass, "{}", check.detail);
        assert!(
            check.detail.contains(&format!("{base_url}/models")),
            "{}",
            check.detail
        );
        let request = server.join().unwrap();
        assert!(
            request.starts_with("GET /v1/models HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains("\r\nauthorization: bearer sk-test\r\n"),
            "{request}"
        );
    }

    #[test]
    fn warnings_do_not_change_success_exit_code() {
        let report = DiagnosticReport {
            schema_version: DOCTOR_SCHEMA_VERSION,
            package: CANONICAL_PACKAGE,
            website: CANONICAL_WEBSITE,
            version: "test".to_string(),
            platform: "test".to_string(),
            cwd: DiagnosticCwd {
                requested: "/workspace".to_string(),
                canonical: None,
            },
            checks: vec![warn_check("folder-trust", "unknown", None)],
        };
        assert_eq!(report.exit_code(), 0);
    }
}
