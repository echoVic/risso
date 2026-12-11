use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatingSystem {
    MacOs,
    Linux,
    Windows,
    Other(String),
}

impl OperatingSystem {
    fn current() -> Self {
        match std::env::consts::OS {
            "macos" => Self::MacOs,
            "linux" => Self::Linux,
            "windows" => Self::Windows,
            other => Self::Other(other.to_string()),
        }
    }
}

impl fmt::Display for OperatingSystem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MacOs => formatter.write_str("macOS"),
            Self::Linux => formatter.write_str("Linux"),
            Self::Windows => formatter.write_str("Windows"),
            Self::Other(name) => formatter.write_str(name),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Architecture {
    X86_64,
    Aarch64,
    Other(String),
}

impl Architecture {
    fn current() -> Self {
        match std::env::consts::ARCH {
            "x86_64" => Self::X86_64,
            "aarch64" => Self::Aarch64,
            other => Self::Other(other.to_string()),
        }
    }
}

impl fmt::Display for Architecture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::X86_64 => formatter.write_str("x86_64"),
            Self::Aarch64 => formatter.write_str("aarch64"),
            Self::Other(name) => formatter.write_str(name),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct HostPlatform {
    pub os: OperatingSystem,
    pub architecture: Architecture,
}

impl HostPlatform {
    pub fn new(os: OperatingSystem, architecture: Architecture) -> Self {
        Self { os, architecture }
    }

    pub fn current() -> Self {
        Self::new(OperatingSystem::current(), Architecture::current())
    }

    pub fn is_supported(&self) -> bool {
        matches!(
            (&self.os, &self.architecture),
            (
                OperatingSystem::MacOs | OperatingSystem::Linux | OperatingSystem::Windows,
                Architecture::X86_64 | Architecture::Aarch64
            )
        )
    }
}

impl fmt::Display for HostPlatform {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.os, self.architecture)
    }
}

/// Windows account name in the `DOMAIN\user` form accepted by `tasklist`.
#[cfg(windows)]
pub fn windows_account_name() -> std::io::Result<std::ffi::OsString> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Security::Authentication::Identity::{
        GetUserNameExW, NameSamCompatible,
    };

    // A SAM-compatible name combines a NetBIOS domain with a username.
    let mut name = [0u16; 512];
    let mut len = name.len() as u32;
    if !unsafe { GetUserNameExW(NameSamCompatible, name.as_mut_ptr(), &mut len) } {
        return Err(std::io::Error::last_os_error());
    }
    Ok(std::ffi::OsString::from_wide(&name[..len as usize]))
}

#[cfg(all(test, windows))]
#[test]
fn windows_account_name_is_domain_qualified() {
    let account = windows_account_name().unwrap();
    let account = account.to_string_lossy();
    let (domain, user) = account
        .split_once('\\')
        .expect("SAM-compatible account name");
    assert!(!domain.is_empty() && !user.is_empty() && !user.contains('\0'));
}
